"""Check that the release oracle catches the failures this suite is meant to expose."""

import json
import unittest
from copy import deepcopy
from pathlib import Path
from tempfile import TemporaryDirectory

from fixtures import HERE
from inventory import load_case_inventory
from observations import artifacts, encoded
from workloads.torture.fixture import MERGED, reference_satisfies_contract


class TortureContract(unittest.TestCase):
    def test_stock_capture_and_deliberate_faults(self):
        _, cases = load_case_inventory()
        snapshot = json.loads((HERE / "torture-windows.json").read_text(encoding="utf-8"))
        for case in cases:
            if case.get("contract") == "release":
                with self.subTest(case=case["id"]):
                    self.assertTrue(reference_satisfies_contract(case, snapshot["cases"][case["id"]]["observation"]))

        case = next(case for case in cases if case["id"] == "torture.release.clean")
        clean = snapshot["cases"][case["id"]]["observation"]
        for fault in ("argument", "byte", "branch", "cleanup"):
            with self.subTest(fault=fault):
                result = deepcopy(clean)
                effects = result["artifacts"]
                if fault == "argument":
                    effects["audit work"]["tree"]["live.txt"] = {"bytes": encoded(b"argv=[wrong]\r\n")}
                elif fault == "byte":
                    effects["published"]["tree"]["release.bin"] = {"bytes": encoded(MERGED[:-1])}
                elif fault == "branch":
                    result["stdout"] = result["stdout"].replace("CHECKPOINT 90 published", "CHECKPOINT 93 rolled-back")
                else:
                    effects["staged"] = {"tree": {}}
                self.assertFalse(reference_satisfies_contract(case, result), fault)

    def test_only_declared_output_files_are_normalized(self):
        with TemporaryDirectory() as directory:
            root = Path(directory)
            work = root / "work"
            work.mkdir()
            raw = str(work / "example.txt").encode() + b"\r\n"
            (work / "paths.txt").write_bytes(raw)
            (work / "raw.txt").write_bytes(raw)
            result = artifacts(root, ["work"], text_paths=["work/paths.txt"])
        tree = result["work"]["tree"]
        self.assertEqual(tree["paths.txt"], {"text": "$ROOT/work/example.txt\n"})
        self.assertEqual(tree["raw.txt"], {"bytes": encoded(raw)})
