# Generated utility comparisons

The differential runner generates seeded scenarios and runs stock Windows and Batchnix in separate, freshly prepared workspaces. The default profile covers COPY, XCOPY, FC, SORT, FORFILES, and DIR.

| Utility | Generated inputs |
| --- | --- |
| COPY | Concatenation, wildcard destinations, transfer modes, device operands, and redirected overwrite answers |
| XCOPY | Directory trees with controlled timestamps, exclusions, blocking files, update-only selection, recursion, and dry runs |
| FC | Paired wildcard paths, missing counterparts, repetitive lines, tab and case handling, and resynchronization limits |
| SORT | Repeated keys, case variants, punctuation, column offsets, uniqueness, and limits on record size or memory |
| FORFILES | Recursive masks, dates around midnight, hidden-name and multi-dot names, and metacharacters in placeholder values |
| DIR | Mixed directory entries, wildcard masks, read-only attributes, timestamps, sort keys, and DIRCMD defaults |

## Discover differences

From the repository root on Windows, build Batchnix and run both implementations.

```powershell
cargo build --release --locked
py -3 tests/conformance/differential.py run --binary target/release/batchnix.exe --seed 72 --count 100 --output target/differential-72
```

`--count` is per command. The example runs 600 comparisons. Use `--command fc --command xcopy` to narrow the run or `--start 100` to start at a later case index. Use `--profile sort-memory --count 8` to generate larger SORT inputs around explicit `/M` limits, with SHA-256 comparisons for output files. The separate [SORT spill check](../utility_suites/README.md#sort-merge-check) exercises a larger fixed multi-run fixture.

Use `--profile interactions` to generate inputs that deliberately bring several rules into play in one command.

| Utility | Interactions exercised |
| --- | --- |
| COPY | Multiple or overlapping wildcard groups, source and destination modes, and overwrite answers for fixed names, directory targets, wildcard targets, and `NUL` |
| XCOPY | Writable and read-only directory blockers at two depths, exclusion lists, timestamps, and recursive, update, and list modes |
| FC | Physical blank-line runs just below, at, and beyond `/LB` in text and UTF-16LE, combined with `/W`, numbered output, and repeated resync anchors |
| SORT | Case-folded ties and records immediately before and after the selected column, mixed with records near `/REC` and stdin or file input |
| FORFILES | Subsecond date cutoffs with nested masks, spaced paths, metacharacters, and hexadecimal escapes between placeholders |
| DIR | Grouping, mixed sort keys and inherited `DIRCMD` defaults in bare, detailed, and wide listings |

```powershell
py -3 tests/conformance/differential.py run --profile interactions --seed 85 --count 100 --binary target/release/batchnix.exe --output target/interactions-85
```

The `extended` profile covers seven more utilities. Each command cycles through scenario families while the seed varies switches, operands, fixtures, and answers within those families.

| Utility | Interactions exercised |
| --- | --- |
| WHERE | Current directory and repeated PATH entries, PATHEXT precedence, quoted directories, environment and path selectors, recursion, reporting, and quiet hits or misses |
| MOVE | Wildcards, fixed and directory targets, file and directory collisions, case-only destinations, read-only files, COPYCMD overrides, and mixed overwrite responses |
| REN | Wildcard substitution, collisions, extensionless and multi-dot names, directory operands, and case-only or unchanged target names |
| DEL | Multiple and overlapping operands, missing paths, recursion, attribute filters, read-only and hidden files, and confirmation order |
| RD | Empty and populated trees, multiple operands, duplicate paths, blocked and current directories, quiet removal, and confirmation |
| START | Quoted titles, child argv including empty arguments, directory changes, relative executable lookup, initial and live environment, batch and cmd children, child exit codes, and file effects |
| MORE | Paging with controlled keys, line skip and display counts, next-file and line-number actions, form feeds, tabs, starting offsets, blank lines, and redirected file and stdin input |

```powershell
py -3 tests/conformance/differential.py run --profile extended --seed 91 --count 8 --binary target/release/batchnix.exe --output target/extended-91-smoke
py -3 tests/conformance/differential.py run --profile extended --seed 91 --count 100 --binary target/release/batchnix.exe --output target/extended-91
```

The mutation cases compare filenames, file bytes, surviving read-only and hidden flags, and a sibling sentinel. START uses the existing probe executable and keeps launches attached and waited for. Interactive MORE cases send keys after observing each pager prompt. Numeric actions wait for the `Lines:` prompt before entering digits. The runner compares tagged lines, prompts, and exit status through ConPTY. Redirected MORE cases compare both streams directly.

The runner compares exit status, stdout, stderr, and declared artifacts using the normal conformance rules. A mismatch is run a second time on both implementations. Repeatable differences, unstable observations, and timeouts are saved separately by status in individual JSON files. `summary.json` records counts and reference provenance. The command exits 1 when any case needs investigation. The output directory must be new.

Preview generated cases on any platform with `generate` and the same seed, command, count, start, and profile options. Profile, command, seed, and index identify a generated case. The saved scenario contains the inputs needed to replay it after the generator changes.

## Wildcard matrix

Run the same filename masks against multiple commands to identify which rules
they share. The fixtures cover extensionless names, leading and multiple dots,
spaced names, matching directories, and a nonmatching pattern. COPY, REN, and
FC also exercise destination or counterpart templates. The runner queries the
temporary volume for a real 8.3 alias and includes alias cases when it finds one.

```powershell
py -3 tests/conformance/wildcards.py --binary target/release/batchnix.exe --output target/wildcards
py -3 tests/conformance/wildcards.py --binary target/release/batchnix.exe --only wildcard.dir --output target/wildcards-dir
```

Each JSON file records the fixture and both observations, including file effects
for mutation commands. The runner confirms mismatches using fresh workspaces
and writes the reference build, alias, and results to `summary.json`.

## Replay and reduce

```powershell
py -3 tests/conformance/differential.py replay target/differential-72/fc-generated.72.7.json --binary target/release/batchnix.exe
py -3 tests/conformance/differential.py reduce target/differential-72/fc-generated.72.7.json --binary target/release/batchnix.exe --max-trials 120 --output target/fc-reduced.json
py -3 tests/conformance/differential.py export target/fc-reduced.json --output target/fc-regression.json
```

Replay and reduction run stock Windows again. The reducer removes whole switch groups, COPY source segments, fixture entries, input records, and small byte ranges. It accepts a change when two fresh observations per implementation reproduce the same pair of exit statuses and the same set of differing observation fields. The result is the smallest case found within the trial budget. Inspect the final diff to confirm it still exhibits the behavior under investigation.

Export renders the reduced scenario as ordinary conformance case JSON. Give it a durable case ID and add it to the relevant case file before recording its Windows observation with `run.py`. Replay and export trusted finding files generated by the harness.

## ROBOCOPY

Use `--profile robocopy --command robocopy` for seeded directory and file-selection
scenarios. Each invocation runs against stock Windows and Batchnix on separately
prepared trees. The generator bounds retries and uses only fixture-relative
source and destination paths, including for mirror cases.

Use `--profile robocopy-stress --command robocopy` to add deeper trees,
file/directory collisions, case differences, read-only entries, move and mirror
interactions, and several worker counts. The original `robocopy` profile keeps
its existing seed mapping. The runner saves each mismatch with the seed,
case index, arguments, and both observations. Parallel cases compare complete
report records independent of their emission order, retaining duplicate lines
and diagnostic details.
