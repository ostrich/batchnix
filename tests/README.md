# Batchnix tests

Run from the repository root. Use Python 3.12 or newer and a native Rust toolchain. On Windows, use `py -3` in place of `python3`.

| Task | Command |
| --- | --- |
| Run Rust unit and integration tests | `cargo test --locked` |
| Test Batchnix against saved Windows results on any supported host | `python3 tools/test_runner.py candidate --output target/test-results/candidate` |
| Check the saved results against stock commands on Windows | `py -3 tools/test_runner.py reference --output target/test-results/reference` |

By default, both jobs run the standard suite. Add `--suite all` to either job to replay every saved suite and include the torture terminal scenarios. The runner writes a separate log for each step, continues after independent test failures and reports them together. A failed build stops candidate replay. Use a single suite with `--only` or `record`.

The full candidate job uses rustfmt and Clippy, then runs Rust and Python tests, native terminal tests, and replay. Candidate replay works offline once build dependencies are cached. The reference job runs stock commands and ConPTY scenarios. Tests use disposable workspaces and project-owned fixtures.

Every job needs a fresh `--output` directory. It contains step logs and `summary.json`. Exit codes are 0 for success, 1 for a failed test step, 2 for a setup or argument error, and 3 for an SSH transport or result-transfer failure.

Review diagnostic files before sharing them. Logs and retained failure workspaces can include local paths, command lines and raw output. Windows reference snapshots keep the build, locale and code page. The recorder removes machine-specific fields such as volume serial numbers and file owners from formatted listings. Exact byte captures and fixture files can still contain identifying data.

## CMD, CALL and START quoting

Run `cargo build --locked`, then `python3 tests/quoting.py target/debug/batchnix tests/quoting-windows.json`. Append `.exe` to the binary path on Windows. The harness compares status, both output streams and redirected file contents. It also checks command echo inside blocks.

To refresh the observations, run `py -3 tests/quoting.py` without arguments in Windows Command Prompt and redirect stdout to a temporary JSON file. Compare it with [the saved reference](quoting-windows.json) before replacing it. The stock run passes raw command strings directly to CMD so Python does not add quotes.

## Run on another host

Use `--ssh` with an OpenSSH destination for the execution host. To run stock Windows tests from Linux or macOS, replace `windows.example.com` with your SSH destination.

```sh
python3 tools/test_runner.py reference --ssh windows.example.com --remote-python 'py -3' --output target/test-results/reference
```

Use the same option with `candidate` to test Batchnix on a remote Linux, macOS, or Windows host. Set up noninteractive SSH before running the job. The remote Python launcher defaults to `python3`. The runner stages the checkout, uses the execution host's toolchain and programs, retrieves results, and cleans up the remote workspace. With manual transfer, copy the checkout, run the job locally on the target, and copy back the results.

Pass `--binary PATH` to `candidate`, `differential`, or `wildcards` to supply a target-native build. A prebuilt candidate runs conformance and applicable terminal checks. Use `--fixture-dir DIR` to supply target-native helpers named `start-fixture.exe`, `stress-fixture.exe`, `torture-fixture.exe`, or `interrupt-fixture.exe`. Missing helpers are built with the execution host's `rustc`.

## Choose a test

| Behavior | Test location |
| --- | --- |
| Parser, matcher, or interpreter invariant | Rust unit test beside the implementation |
| Host-specific behavior across a process boundary | [Rust integration tests](integration/) |
| Behavior that should match stock CMD or a Windows utility | [Conformance cases](conformance/cases/) and their saved Windows observations |
| Prompts, keys, history, completion, or terminal recovery | [Terminal scenarios](conformance/console/) |
| Stepping, breakpoints, editor integration and execution with tracing enabled | [Debugger tests](#debugger-tests) |

Use `--only PREFIX` to replay a case or group. The direct `tests/conformance/run.py` harness also supports `--show-output` and a `coverage` report that lists command and switch links.

- Use `--only stress --stress-profile full` for [larger compound batch cases](conformance/workloads/stress/README.md).
- Use `--suite torture`, `--suite findstr`, or a utility suite name for [release torture](conformance/workloads/torture/README.md), [FINDSTR](conformance/workloads/findstr/README.md), or [utility-specific cases](conformance/workloads/utility_suites/README.md).
- Use the [compact switch harness](conformance/workloads/compact/README.md) for seeded file operations in disposable Linux sandboxes and offline Windows comparisons.
- On Windows, use the [generated differential runner](conformance/workloads/differential/README.md) to find and reduce new differences. The `wildcards` job compares the same wildcard patterns across commands, including real 8.3 aliases when available.

## Add a Windows comparison

Add a descriptive case ID and list the commands and switches the assertions exercise. For a batch case, give `script` as an array of lines. The harness writes a CRLF script with echo off. Use `script_file` if the fixture needs a particular file name or suffix. A `utility` case gives the stock executable and arguments in `direct`. Use `candidate_line` when Batchnix needs a specific CMD spelling to represent those operands.

Record the case on Windows or use the SSH options above.

```powershell
py -3 tools/test_runner.py record --only copy.missing-source-leaves-no-output --output target/test-results/record
```

Review the new snapshot. Check it on Windows with `run.py reference --expectations PATH --only PREFIX` before replacing the saved snapshot. Use `--refresh PREFIX` to re-record matching, new, or stale cases. Partial recordings keep the Windows build, locale, and code page of untouched observations.

Observations contain exit status, stdout, stderr, and declared filesystem effects. The default comparison normalizes line endings and temporary workspace paths in streams. Files use exact bytes unless listed in `watch_text`. Use `windows_bytes` for exact redirected stream bytes on Windows or `raw_bytes` and `raw_stderr` for exact bytes on every host. For binary fixtures use `files_base64` and `stdin_base64`. Set `console_output_page` for Windows fixtures whose output depends on the active console output code page. The runner restores the previous page after the case.

When a comparison fails, start with the case ID and observation diff. Compound workload failures retain their temporary files and report the first differing checkpoint. On failure, the CI job summary lists failed checks and shows excerpts from the first five mismatches per suite. CI uploads these results on failure and keeps them for seven days.

## Filesystem interactions and cancellation

On Linux or macOS, build with `cargo build --locked` and run `python3 tests/filesystem_stress.py`. The default seeds are 1729, 31415 and 65537. Repeat `--seed` to choose seeds and use `--count` to set the number of generated files per seed. Pass `--binary target/release/batchnix` for an optimized build.

The harness checks mapped names, binary data, hard and symbolic links, read-only flags, declined overwrites, dry runs and purge effects in temporary trees. A pseudo-terminal checks Ctrl+C during serial and parallel moves, purge, retry waits, paced transfers and low-space waits. It interrupts a restartable copy and verifies the resumed file contents. The low-space test requests a 100% floor so the transfer pauses without filling the disk. The retry case needs a non-root user to enforce mode 000. Linux integration tests also exercise cross-device file and directory moves when `/dev/shm` is writable and on a different filesystem.

## Continuous integration

Pull requests and pushes to `master` run the compatibility checks. Edits limited to established prose files run `git diff --check`. Changes limited to the manual page, its checker and optional prose also build Batchnix on Linux and compare the page with CLI help. The allowlist lives in `tools/ci_paths.py`. Additions, deletions, renames and unavailable comparisons keep the full matrix.

CI checks the minimum Rust and Python versions and runs release tests on Linux. Linux, macOS and Windows replay all saved suites against Batchnix. Windows also checks the references against stock commands. Manual and weekly CI runs always use the entire matrix and the extended stress profile. The Cargo audit job runs on weekly and manual runs, changes to Cargo files or CI selection, and when the comparison is unavailable.

### Dependency security updates

Dependabot groups security fixes separately for Cargo and GitHub Actions. Routine version PRs are disabled. Keep Dependabot alerts and security updates enabled in the repository settings.

The [security merge workflow](../.github/workflows/security-lockfiles.yml) runs after PR CI. It can squash a single verified Dependabot commit that modifies only `Cargo.lock` in the Cargo security group. The [merge policy](../tools/merge_security.py) requires the audit, both minimum-version checks, release tests, and all three platforms to pass in the same CI attempt. It reads GitHub metadata and runs only the policy from the default branch. It never runs the proposed code or downloads test artifacts.

If the base branch advances, ask Dependabot to rebase and run the complete checks again. Inspect the merge job log for the reason a PR needs manual review. Changes to manifests and GitHub Actions always require review. When renaming CI jobs or the security group, update the policy and its regression tests together.

## ROBOCOPY

The [compatibility guide](../docs/compatibility.md#robocopy) describes supported options and limitations. Replay the suite against a local Batchnix build.

```sh
python3 tools/test_runner.py candidate --suite robocopy --output target/test-results/robocopy
```

Verify the saved observations against stock ROBOCOPY on Windows.

```powershell
py -3 tools/test_runner.py reference --suite robocopy --output target/test-results/robocopy-reference
```

The alternate-stream and archive cases run on NTFS. Portable replay checks directory effects, exact log bytes, and batch exit codes. The suite compares filesystem effects separately from report text.

The `robocopy-torture.batch.stress` case runs [robostress.cmd](conformance/scripts/robostress.cmd)
under both Batchnix and stock CMD. It checks parallel copying, an unchanged rerun,
log append, dry-run and real mirrors with exclusions, and a filtered move. You can
also run the script directly from an empty directory. It leaves its files in `robo-work`.

Run the ROBOCOPY failure and scale checks from the repository root on Windows.
Use an NTFS volume and a Windows build of Batchnix.

```powershell
py -3 tests/conformance/robocopy_stress.py --binary target/debug/batchnix.exe --output target/robocopy-stress.json
```

The checks use disposable trees. They block source enumeration during a mirror,
hold a destination file open during a move, and terminate an in-flight overwrite.
The retry checks lock a source file, verify retry exhaustion, and release the
lock during a retry to verify recovery and the copied bytes. The report runs
the same probes against stock ROBOCOPY. The scale check compares hashes and modification times
for 10,003 files, then repeats the operation with unchanged input under
`/MT:1`, `/MT:8`, and `/MT:32`. Use `--only failures`, `--only retry`,
or `--only scale` to select a workload. The failures workload also runs the retry checks.

## Generated batch programs

The batch language harness covers expansion, scopes, FOR, IF, subroutines,
command chains, pipes, redirection, escaping and command echo. It compares
exit status, normalized stdout and stderr, selected batch variables and
file bytes. Each case is a finite program chosen from a closed grammar.
A failure report includes the shortest subset of setup lines that reproduces
the same differing fields and exit codes, when a shorter case exists.

Follow the [isolation instructions](conformance/workloads/compact/README.md)
for both systems. Record inside a disposable Windows guest with no host
storage attached. Transfer only the recording to Linux. Replay regenerates
all programs locally and rejects recordings that disagree with the grammar.
Never run generated scripts directly on the host.

```sh
# Windows guest
py -3 tests/conformance/batch_language.py record --disposable-vm --seed 1729 --profile standard --output language.jsonl

# Linux host
cargo build --release --locked
python3 tests/conformance/batch_language.py compare --binary target/release/batchnix --reference language.jsonl --output differences.jsonl
```

Use `--only INDEX` with `compare` to replay one recorded case.
For a candidate-only check use `smoke --binary target/release/batchnix`.
The quick, standard and extended profiles generate 120, 3,000 and 12,000
cases respectively. Use `--start` and `--count` for a specific range.

## Debugger tests

The standard candidate job runs [terminal debugger tests](integration/debugger.rs)
when building from source. With either a source build or a supplied binary,
it checks the [editor protocol](debug_adapter.py) and runs
[seeded batch programs](debugger_stress.py).

```sh
cargo test --locked debugger
cargo build --locked
python3 tests/debug_adapter.py target/debug/batchnix
python3 tests/debugger_stress.py target/debug/batchnix --seed 1729 --count 200
```

The generator varies literals and bounded loop counts. It compares exit status,
output and files across ordinary, traced and debugged runs in separate temporary
directories. On Windows, add `--reference` to include stock CMD. The candidate
job does this automatically.

For a [real editor session](editors/smoke.py), put `code` and `nvim` on PATH
and supply a checkout of nvim-dap. VS Code needs a graphical or virtual display.

```sh
python3 tests/editors/smoke.py target/debug/batchnix --nvim-dap /path/to/nvim-dap
```

The test uses a clean Neovim configuration and a temporary VS Code profile.
In each editor it launches a disposable script in an integrated terminal,
checks the first two stops and verifies the output file after continuing.
