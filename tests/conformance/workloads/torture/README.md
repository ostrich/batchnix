# Release torture workload

The batch script builds a release from a local manifest and a miniature payload
tree. It stages assembled files, audits what would be copied, then publishes or
rolls back. The native helper writes its received arguments, environment, and
working directory and can consume either an entire pipe or its first 128 bytes.

| Stage | Evidence |
| --- | --- |
| Launch | `WHERE` and `%~$PATH:1` output, which of the same-named helpers ran, and how `START /I` changed the child's environment |
| Parse | Manifest bytes after `FOR /F`, `SHIFT` and `CALL` output, and separate witnesses for handles 1, 2, and 3 |
| Transform | Exact mixed-mode `COPY` bytes across Ctrl+Z, both `FC` reports, sorted output from shuffled rows with an exact duplicate, and how much of the producer's input crossed the pipe |
| Stage and publish | `DIR` inventory, `FORFILES` date and placeholder output, `XCOPY` dry-run and publish logs, staged cleanup, and complete published tree |

Run with the default manifest, metacharacters, no matching rows, an early pipe
consumer, or an injected child failure. Four cases start individual stages
with the required inputs already present. Focused cases isolate option and
boundary behavior from earlier stages. The terminal suite stages a small release, skips rows and advances to
its notes in `MORE`, then sends the key for publishing or discarding it.

The quoted START probe limits PATH to the fixture helpers so the result of
reparsing the script path stays the same across hosts.

## Run and record

```sh
cargo build --release --locked
python3 tests/conformance/run.py run --suite torture --binary target/release/batchnix
python3 tests/conformance/terminal.py --suite torture --binary target/release/batchnix
```

Use `target/release/batchnix.exe` on Windows. The runner accepts `--only` for
case prefixes, for example `--only torture.stage.transform`. A mismatch keeps
the resulting workspace under `BATCHNIX_STRESS_FAILURES`
if set, or a temporary directory otherwise. Each retained run includes the
case, invocation, and observation. Terminal failures also save the captured
console bytes.

On the Windows reference machine, run `py -3 tests/conformance/run.py record
--suite torture`, followed by `py -3 tests/conformance/run.py reference --suite
torture` and `py -3 tests/conformance/terminal.py --reference --suite torture`.
Recording requires two matching observations per command case. The compound
cases also check their intended checkpoints and file effects before accepting a
capture. Recorded text files with host paths normalize the workspace root and
line endings. Reports, arguments, exit values, and binary artifacts otherwise
retain their observed differences.
