"""Checks for deterministic generation, confirmation, and reduction."""

from copy import deepcopy
import json
from pathlib import Path
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from differential import compare, inputs
from fixtures import prepare
from workloads import wildcard_matrix
from workloads.differential.cases import BATCH_COMMANDS, PROFILE_COMMANDS, build_case, generate
from workloads.differential.reduction import reduce_scenario, signature


class DifferentialTests(unittest.TestCase):
    def test_wildcard_matrix_keeps_alias_probes_optional(self):
        common = {case["id"]: case for case in wildcard_matrix.cases()}
        with_alias = list(wildcard_matrix.cases("LONGWI~1.TXT"))
        indexed = {case["id"]: case for case in with_alias}
        self.assertEqual(len(indexed), len(with_alias))
        self.assertTrue(all(indexed[name] == case for name, case in common.items()))
        self.assertEqual(
            {name.rsplit(".", 1)[-1].removesuffix("-directories")
             for name in indexed.keys() - common.keys()},
            {"short-alias-literal", "short-alias-pattern"},
        )

    def test_each_seeded_generator_builds_an_isolated_fixture(self):
        for profile in ("quick", "interactions", "extended"):
            for command in PROFILE_COMMANDS[profile]:
                with self.subTest(profile=profile, command=command), tempfile.TemporaryDirectory() as workspace:
                    spec = generate(command, 72, 0, profile)
                    self.assertEqual(generate(command, 72, 0, profile), spec)
                    self.assertNotEqual(generate(command, 72, 1, profile), spec)
                    case = build_case(json.loads(json.dumps(spec)), f"{command}-generated.72.0")
                    if command != "start":
                        prepare(Path(workspace), case, None)
                    self.assertEqual(case["covers"], [command.upper()])
                    self.assertEqual("script" in case, command in BATCH_COMMANDS)

    def test_extended_cases_cover_each_family_and_keep_existing_defaults(self):
        args = SimpleNamespace(command=None, seed=90, start=0, count=8, profile="extended")
        cases = list(inputs(args))
        self.assertEqual(len(cases), 56)
        for command in PROFILE_COMMANDS["extended"]:
            group = [spec for _, _, spec in cases if spec["command"] == command]
            if command != "more":
                self.assertGreaterEqual(len({tuple(spec["operands"]) for spec in group}), 5)
            if command in {"move", "ren", "del", "rd"}:
                self.assertTrue(all(spec["fixture"]["watch_attributes"] for spec in group))
                self.assertTrue(all("keep" in spec["fixture"]["watch"] for spec in group))
        pager = [spec for _, _, spec in cases if spec["command"] == "more"]
        self.assertEqual(sum("terminal_keys" in spec["fixture"] for spec in pager), 6)
        args.profile = "interactions"
        self.assertEqual(len(list(inputs(args))), 48)

    def test_start_keeps_bounded_launch_switches_and_empty_argument(self):
        spec = generate("start", 90, 0, "extended")
        spec["fixture"]["start_title"] = ""
        spec["options"] = [["/I"]]
        case = build_case(spec, "start-generated.extended.90.0")
        self.assertTrue(case["script"][2].startswith('start /B /WAIT "" /I ..\\start-probe.exe '))
        self.assertIn('"two words" ""', case["script"][2])

    def test_interactions_can_be_sharded_and_have_distinct_case_ids(self):
        args = SimpleNamespace(command=["copy"], seed=72, start=0, count=4, profile="interactions")
        all_cases = list(inputs(args))
        args.start, args.count = 2, 2
        self.assertEqual(list(inputs(args)), all_cases[2:])
        args.profile = "quick"
        self.assertNotEqual([case[0] for case in inputs(args)], [case[0] for case in all_cases[2:]])

    def test_interaction_inputs_keep_the_files_needed_to_exercise_the_options(self):
        for index in range(4):
            copy = generate("copy", 72, index, "interactions")
            masks = [part[0] for part in copy["source_parts"] if "*" in part[0]]
            self.assertEqual(len(masks), 2)
            for mask in masks:
                prefix = mask.replace("\\", "/").split("*", 1)[0]
                self.assertGreaterEqual(
                    sum(name.startswith(prefix) and name.endswith(".txt")
                        for name in copy["fixture"]["files_base64"]), 2,
                )

        for index, blocker in enumerate(("dst/deep", "dst/deep/inner")):
            xcopy = generate("xcopy", 72, index, "interactions")
            self.assertIn(blocker, xcopy["fixture"]["files"])
            self.assertFalse(any(name.startswith(blocker + "/") for name in xcopy["fixture"]["files"]))
            self.assertTrue(any(group[0].startswith("/EXCLUDE:") for group in xcopy["options"]))

        options = [generate("fc", 72, index, "interactions")["options"] for index in range(8)]
        self.assertEqual(
            {(tuple(groups[0]), ["/W"] in groups) for groups in options},
            {(mode, ignored) for mode in (("/L",), ("/U",)) for ignored in (False, True)},
        )

    def test_difference_is_confirmed_on_both_sides(self):
        spec = generate("fc", 72, 0)
        stock, candidate = {"exit": 0, "stdout": "stock"}, {"exit": 0, "stdout": "candidate"}
        for repeat, expected in ((stock, "difference"), ({"exit": 1}, "unstable")):
            with self.subTest(expected=expected), patch(
                "differential.observe",
                side_effect=[(entry, []) for entry in (stock, candidate, repeat, candidate)],
            ) as observe:
                status, _ = compare(spec, "fc-generated.72.0", None, None)
                self.assertEqual(status, expected)
                self.assertEqual(
                    [call.kwargs["use_reference"] for call in observe.call_args_list],
                    [True, False, True, False],
                )

    def test_signature_distinguishes_status_changes_from_output_changes(self):
        self.assertEqual(
            signature({"exit": 0, "stdout": "a"}, {"exit": 0, "stdout": "b"}), (0, 0, ("stdout",))
        )
        self.assertIsNone(signature({"timeout": True}, {"exit": 0}))
        self.assertIsNone(signature({"exit": 0}, {"exit": 0}))

    def test_reduce_removes_options_files_and_lines_and_preserves_input(self):
        spec = generate("fc", 72, 0)
        spec["options"] = [["/C"], ["/LB4"], ["/N"]]
        spec["fixture"].update(
            files={"left/a.txt": "intro\r\nneedle\r\nend\r\n", "right/a.txt": "unneeded\r\n"},
            mtimes={"left/a.txt": 10, "right/a.txt": 10},
            readonly=["right/a.txt"],
            hidden=["right/a.txt"],
        )
        original = deepcopy(spec)

        def reproduces(candidate):
            fixture = candidate["fixture"]
            return ["/LB4"] in candidate["options"] and "needle" in fixture["files"].get(
                "left/a.txt", ""
            )

        reduced, trials = reduce_scenario(spec, reproduces, 100)
        self.assertEqual(spec, original)
        self.assertEqual(reduced["options"], [["/LB4"]])
        self.assertEqual(reduced["fixture"]["files"], {"left/a.txt": "needle"})
        self.assertNotIn("right/a.txt", reduced["fixture"]["mtimes"])
        self.assertEqual(reduced["fixture"]["readonly"], [])
        self.assertEqual(reduced["fixture"]["hidden"], [])
        self.assertLessEqual(trials, 100)

    def test_copy_reduction_keeps_a_source_and_respects_budget(self):
        spec = generate("copy", 72, 0)
        spec["source_parts"] = [["a.txt"], ["b.txt"], ["c.txt"]]
        limited, trials = reduce_scenario(spec, lambda _: False, 1)
        self.assertEqual(spec, limited)
        self.assertEqual(trials, 1)
        reduced, _ = reduce_scenario(spec, lambda _: True, 100)
        self.assertEqual(len(reduced["source_parts"]), 1)
