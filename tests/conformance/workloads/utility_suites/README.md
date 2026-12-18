# Utility conformance suites

These independently runnable suites test option interactions, error paths, and file effects. Each case runs in an isolated workspace and compares its exit status, stdout, stderr, and declared artifacts to a stock Windows capture.

```sh
cargo build --release --locked
python3 tests/conformance/run.py run --suite fc --binary target/release/batchnix
python3 tests/conformance/run.py run --suite copy --only copy-torture.prompt. --show-output --binary target/release/batchnix
```

Select `attrib`, `comp`, `copy`, `dir`, `fc`, `forfiles`, `robocopy`, `sort`, or `xcopy` with `--suite`. Use the `.exe` binary on Windows. A mismatch prints a diff and retains the workspace. Set `BATCHNIX_STRESS_FAILURES` to choose the retention directory.

Use `record` on Windows to capture a suite and `reference` to verify it in fresh workspaces. Recording runs each case twice. The snapshots include the reference build, locale, and code page.

```powershell
py -3 tools/test_runner.py record --suite fc --output target/test-results/fc-record
py -3 tests/conformance/run.py reference --suite fc --expectations target/test-results/fc-record/fc-windows.json
```

All suites compare text after normalizing line endings and temporary paths. COMP, FC, and SORT also compare the redirected stream bytes on Windows. COPY compares exact output file bytes and watched trees. XCOPY compares destination bytes and tree shape, plus hashes and sparse status for the sparse cases. SORT's small fixtures compare exact output file bytes and verify the destination state on failure. DIR's long listings normalize machine-dependent volume information, free space, and directory timestamps. FORFILES fixtures fix directory timestamps when the child command prints them.

## Coverage

| Suite | Behavior covered |
| --- | --- |
| ATTRIB | Flag round trips, hidden and system updates, wildcard recursion, directory flags, pinned and unpinned behavior, and native junction attributes. |
| COMP | Buffer boundaries, numbered diagnostics, byte display, the mismatch cap, DOS pairing, and redirected interactive retries. |
| COPY | Eight concatenation transfer-mode combinations, wildcard destinations, redirected prompt exhaustion, and the `NUL` device as source and destination. |
| XCOPY | Grouped switches, duplicate and malformed switch diagnostics, destination-date filtering with `/D:date /U`, file blockers replaced by directories, read-only destinations, and output bytes and sparse status with and without allocation flags. |
| FC | Wildcard operands paired by name, bounded line resynchronization with repetitive input, binary offsets around 64 KiB, and Unicode and numbered reports. |
| SORT | OEM 437 punctuation collation, C ordering, tie order and case selection across runs, embedded NUL and Ctrl+Z, UTF-16LE input, the `/REC 128` boundary, and `/O` and `/T` behavior. |
| FORFILES | Inclusive date selection and subsecond cutoffs around midnight, recursion, mask behavior requiring a dot for `*.*`, placeholder and hex substitution, and child exit status. |
| DIR | Dot-prefixed names and wildcard selection, synthetic dot directories, ordering by size and extension, `DIRCMD` defaults, and wide layouts. |

## SORT merge check

The separate check generates 80,000 shuffled records totaling 81,200,000 bytes. Batchnix uses its default in-memory limit and stock Windows uses `/M 16384`. The input forces multiple runs under both budgets. The checker validates every output record's bytes, ordering by the selected column, and record conservation. The `/R /UNIQUE` run must return exactly one spelling of each logical record, including duplicates that reach different runs. It also checks that temporary run files are removed. Small cases in the snapshot check exact tie output.

```sh
python3 tests/conformance/workloads/sort_spill.py --binary target/release/batchnix
```

```powershell
py -3 tests/conformance/workloads/sort_spill.py --reference
```
