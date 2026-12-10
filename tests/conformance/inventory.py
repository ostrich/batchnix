"""Load and validate the command inventory before launching any cases."""

import base64
import json

from fixtures import HERE
from workloads import WORKLOADS
from workloads.findstr.cases import findstr_cases
from workloads.utility_suites import SUITES as UTILITY_SUITES
from workspace import fixture_path

CASE_FIELDS = {
    "id", "covers", "switches", "invocation", "script", "script_file", "direct",
    "candidate_line", "batch_quote", "args", "files", "files_base64", "directories",
    "stdin", "stdin_base64", "env", "mtimes", "readonly", "sparse_files", "sort_records",
    "watch", "watch_sha256", "watch_sparse", "archive_flags", "workload",
    "stress", "timeout", "host_expectations", "comparison",
    "help_command", "help_options", "console_output_page", "windows_bytes", "raw_bytes", "raw_stderr", "watch_text",
    "suite", "contract", "requires_windows", "watch_mtime", "streams", "watch_streams",
    "grant_builtin_users_read", "watch_builtin_users_read", "hidden", "watch_attributes",
}
COMPARISONS = {
    "help-options", "host-version", "copy-help-options", "dir-listing",
    "dir-listing-owner", "robocopy-job", "robocopy-parallel", "robocopy-report", "tree-header", "xcopy-source-drive",
}
STRESS_FIELDS = {"profile", "mode", "seed", "records", "depth", "checkpoint", "status"}
SUITE_PREFIXES = {
    "standard": "", "torture": "torture.", "findstr": "findstr-torture.",
    **{command: f"{command}-torture." for command in UTILITY_SUITES},
}


def read_json(path):
    return json.loads(path.read_text(encoding="utf-8"))


def validate_case(case, subjects, switches):
    def require(condition, message):
        if not condition:
            raise ValueError(f"{case.get('id', '<missing id>')}: {message}")

    require(not (unknown := set(case) - CASE_FIELDS), f"unknown fields {sorted(unknown)}")
    name = case.get("id")
    require(isinstance(name, str) and name and all(c.isascii() and (c.isalnum() or c in ".-_") for c in name),
            "invalid case ID")
    require(case.get("covers") and set(case["covers"]) <= subjects, "invalid command coverage")
    suite = case.get("suite", "standard")
    require(suite in SUITE_PREFIXES, "unknown suite")
    require(not case.get("requires_windows") or suite != "standard",
            "native-only probes belong to a standalone suite")
    require(all(name.startswith(prefix) == (suite == key)
                for key, prefix in SUITE_PREFIXES.items() if prefix), "incorrect suite case ID")
    require("contract" not in case or (case["contract"], case.get("workload"), case.get("suite"))
            == ("release", "torture", "torture"),
            "unknown workload contract")
    require(set(case.get("switches", ())) <= switches, "unknown switch coverage")
    batch = case.get("invocation") == "batch"
    direct = case.get("invocation") == "utility"
    require(batch or direct, "invocation must be batch or utility")
    require((batch and (("script" in case) != ("script_file" in case)) and "direct" not in case)
            or (direct and "script" not in case and "script_file" not in case and case.get("direct")),
            "invocation requires exactly one matching input")
    require(batch or "args" not in case, "args belong to a batch invocation")
    require(direct or not ({"candidate_line", "batch_quote"} & case.keys()), "utility quoting on a batch invocation")
    require("workload" not in case or case["workload"] in WORKLOADS, "unknown workload")
    require(case.get("comparison", "exact") in COMPARISONS | {"exact"}, "unknown comparison")
    require(("help_command" in case) == (case.get("comparison") == "help-options"),
            "help-options comparison requires help_command")
    if "console_output_page" in case:
        page = case["console_output_page"]
        require(type(page) is int and 1 <= page <= 65535, "invalid console output page")
    if "stress" in case:
        require(case.get("workload") == "stress" and set(case["stress"]) == STRESS_FIELDS
                and case["stress"]["profile"] in {"quick", "full"}, "invalid stress scenario")
    require(isinstance(case.get("timeout", 8), (int, float)) and case.get("timeout", 8) > 0,
            "timeout must be positive")
    for field in ("files", "files_base64", "directories", "mtimes", "readonly", "sparse_files",
                  "sort_records", "watch", "watch_text", "watch_sha256", "watch_sparse", "archive_flags", "watch_mtime", "hidden"):
        for name in case.get(field, ()):
            fixture_path(HERE, name)
    for field in ("grant_builtin_users_read", "watch_builtin_users_read"):
        for name in case.get(field, ()):
            require(case.get("requires_windows"), "ACL fixtures require Windows")
            fixture_path(HERE, name)
    require(not case.get("hidden") or case.get("requires_windows"), "hidden attributes require Windows")
    for field in ("streams", "watch_streams"):
        for name in case.get(field, ()):
            base, separator, stream = name.partition(":")
            require(case.get("requires_windows") and separator and stream.isascii()
                    and stream.replace("_", "").isalnum(), "invalid NTFS stream fixture")
            fixture_path(HERE, base)
    require(all(any(path == watched or path.startswith(watched + "/") for watched in case.get("watch", ()))
                for path in case.get("watch_text", ())), "normalized text must be inside a watched artifact")
    require(not (set(case.get("files", ())) & set(case.get("files_base64", ()))),
            "file specified as both text and bytes")
    for data in case.get("files_base64", {}).values():
        base64.b64decode(data, validate=True)
    if "stdin_base64" in case:
        require("stdin" not in case, "stdin specified as both text and bytes")
        base64.b64decode(case["stdin_base64"], validate=True)
    if "script_file" in case:
        source = fixture_path(HERE / "scripts", case["script_file"])
        require(source.is_file() and source.suffix.lower() in {".bat", ".cmd"}, "unknown batch fixture")


def load_case_inventory():
    catalog = read_json(HERE / "catalog.json")
    subjects = {name for entry in catalog for name in entry["names"]}
    switches = {entry["names"][0] + ":" + option for entry in catalog for option in entry["switches"]}
    cases = {}
    def add(case, source):
        validate_case(case, subjects, switches)
        if case["id"] in cases:
            raise ValueError(f"Duplicate case {case['id']} in {source}")
        cases[case["id"]] = case

    for path in sorted((HERE / "cases").glob("*.json")):
        for case in read_json(path):
            add(case, path.name)
    for case in findstr_cases():
        add(case, "FINDSTR torture cases")
    for command, generate in UTILITY_SUITES.items():
        for case in generate():
            add(case, f"{command.upper()} torture cases")
    return catalog, list(cases.values())
