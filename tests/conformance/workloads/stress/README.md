# Compound batch stress test

`stage.cmd` imports a manifest, stages an audit file, invokes a second batch file,
and commits or rolls back the staging tree. The manifest contains a skipped
header, suppressed comments and blank lines, and deterministic payloads. The
metacharacter variants put carets, percent signs, bangs, pipes, ampersands,
angle brackets, parentheses, and spaces into the same records.

The workflow passes data through nested FOR /F loops and child pipelines. It
combines scoped delayed expansion with CALL reparsing, SHIFT, recursive batch
frames, and a PATH modifier. Both descriptor orders run in the same redirected
block, which also opens handle 3. The fixture executable records the arguments it
receives and counts the raw bytes and lines reaching the pipe consumer.

The quick profile runs clean, metacharacter, malformed, empty, helper-failure,
and early-consumer cases. The full profile adds three seeded, 4,096-record
manifests of 1,306,660 bytes each and a 24-level recursion case. Each full case
runs twice in a fresh fixture. Windows recording observes every stress case
twice before accepting it.

```sh
cargo build --release --locked
python3 tests/conformance/run.py run --binary target/release/batchnix --only stress.
python3 tests/conformance/run.py run --binary target/release/batchnix --only stress --stress-profile full
```

The second command also selects the smaller cases under `stress-min.*`.
On Windows, use `target/release/batchnix.exe`. To compare stock Windows against
the same captures, run `py -3 tests/conformance/run.py reference --only stress
--stress-profile full` on the reference host.

A failed workload retains its input files, output tree, case specification, and
observation in a temporary directory. Reproduce it with the case ID passed to
`--only`. The runner prints the first divergent checkpoint when the control flow
differs. CI uploads the retained directory when a test fails.
