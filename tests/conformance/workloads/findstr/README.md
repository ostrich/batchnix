# FINDSTR torture suite

The cases compare stock FINDSTR with Batchnix at the process boundary. They
record exit status, exact bytes from stdout and stderr, and any files written
by the pipeline or redirection under test. Each fixture runs in its own
temporary directory. The Windows capture must repeat before it is recorded.

| Case group | What it exercises |
| --- | --- |
| `anchors` | Beginning and end switches, whole-line selection, inversion, case folding, line numbers, and byte offsets in combination |
| `dialect` | Repeated classes, backtracking, word boundaries, range ordering, escaping, malformed patterns, and OEM bytes |
| `generated` | Fixed-seed overlapping matches and near misses using valid FINDSTR regex constructs |
| `input`, `records` | Named files, pipes, and input redirection with mixed line endings, BOMs, binary bytes, unterminated records, and long records |
| `limits` | Adjacent pattern length and character-class limits through command arguments and pattern files |
| `sources`, `options` | File and pattern list precedence, stdin lists, recursion, switch combinations, and diagnostics, including switches listed in the stock interface |
| `pipeline` | TYPE and FINDSTR pipes, chained filters, redirection, and FOR /F consuming numbered matches |

[Microsoft FINDSTR reference](https://learn.microsoft.com/en-us/windows-server/administration/windows-commands/findstr)

```sh
cargo build --release --locked
python3 tests/conformance/run.py run --suite findstr --binary target/release/batchnix
```

Use `target/release/batchnix.exe` on Windows. Filter by case ID with
`--only findstr-torture.records.`. Add `--show-output` to print the exit
status, stdout, and stderr of each case. Control characters display as
escapes. The runner keeps each failing fixture
under `BATCHNIX_STRESS_FAILURES` or the system temporary directory, including
the input bytes, observed result, and reproduction command. Nonzero exit
from the runner means a case diverged from stock.

Re-capture the oracle on Windows with
`py -3 tests/conformance/run.py record --suite findstr`, then replay it with
`py -3 tests/conformance/run.py reference --suite findstr`. The checked-in
snapshot records the build, code page, and locale. The offline switches are
probed on ordinary local files. Color is exercised with captured stdout.
