# Performance

These benchmarks compare a release build of Batchnix with Windows `cmd.exe` and its companion utilities. The largest differences appear in scripts that repeat built-in commands. A 20,000-iteration arithmetic loop took 26 ms in Batchnix and 2.55 seconds in CMD. Both shells took about half a second to launch and wait for 25 external processes.

The tables show **median elapsed time in milliseconds** over 15 runs per shell. Lower times are better. The last column divides the Windows median by the Batchnix median. A ratio above 1 means Batchnix finished sooner.

## Shell execution

| Workload | Windows (ms) | Batchnix (ms) | Windows / Batchnix |
| --- | ---: | ---: | ---: |
| Start the shell and run `echo ready` | 21.74 | 13.89 | 1.57× |
| `FOR /L` with `SET /A`, 20,000 iterations | 2,554.22 | 25.83 | 98.89× |
| `FOR /F` with `SET /A`, 20,000 input lines | 2,407.92 | 30.21 | 79.71× |
| One `IF` block with 4,000 `SET /A` commands | 510.47 | 18.94 | 26.95× |
| 10,000 `SETLOCAL` and `ENDLOCAL` pairs with 512 extra variables | 6,411.99 | 19.05 | 336.59× |
| `CALL` a script in the last of 16 PATH directories 1,000 times | 2,962.12 | 908.09 | 3.26× |
| Launch and wait for 25 native `cmd.exe` processes | 527.85 | 516.81 | 1.02× |

Both FOR tests increment a counter with `SET /A` on every iteration. The `FOR /F` result includes the arithmetic and loop overhead as well as reading the file.

The `SETLOCAL` workload opens and closes empty scopes. Batchnix [records variables when they change](../src/shell/environment.rs), so these scopes have no values to restore. Scripts that change many variables per scope will do more work.

Both shells launch `cmd.exe /D /C "exit /b 0"` for each external process and wait for it to exit before starting the next one. Most of the elapsed time goes to creating and running the same child processes.

## Pipelines and utilities

| Workload | Windows (ms) | Batchnix (ms) | Windows / Batchnix |
| --- | ---: | ---: | ---: |
| `TYPE` piped to `FIND /C`, 20,000 matching lines | 463.44 | 34.76 | 13.33× |
| `FINDSTR /L`, one match at the end of a 1.64 MB file | 50.22 | 18.84 | 2.67× |
| `SORT /L C`, 50,000 lines in reverse order | 50.29 | 20.44 | 2.46× |
| `FC /B`, two identical 16 MiB files | 92.00 | 23.53 | 3.91× |

These times include shell startup and any child processes. CMD launches the Windows utilities from System32. Batchnix runs its bundled commands in the interpreter. For short workloads, process startup can account for much of the elapsed time.

## ROBOCOPY

Each source tree contains eight directories with eight 64 KiB files apiece, for 4 MiB total. The first two workloads start with no destination. For the other two, the runner creates a matching tree before each invocation. All four use `/E /R:0 /W:0` with the report redirected to `NUL`.

| Workload | Windows (ms) | Batchnix (ms) | Windows / Batchnix |
| --- | ---: | ---: | ---: |
| New destination, default threading | 164.60 | 80.51 | 2.04× |
| New destination, `/MT:4` | 124.89 | 90.26 | 1.38× |
| Unchanged destination, default threading | 56.11 | 22.38 | 2.51× |
| Unchanged destination, `/MT:4` | 53.83 | 22.87 | 2.35× |

With `/MT:4`, Batchnix divides each directory’s eight files among four workers. It reuses the workers across directories and skips worker creation when all files match.

The runner checks ROBOCOPY’s exit code (1 for a fresh copy and 0 for an unchanged tree), relative paths and file contents. Setup and verification are outside the timed interval. These results cover small local files with warm filesystem caches. Large files, network shares and replacements of existing files can have different costs.

## Reproduce the comparison

The [benchmark runner](../tools/benchmark.py) discards one warm-up per shell and workload, reverses the order of the executables on alternate trials, and checks the script’s status, stdout and stderr on every run. Each sample starts a new shell. The reported times include output capture.

Run the following commands from the repository root in Windows PowerShell. Make sure the System32 copies of FIND, FINDSTR, SORT, FC and ROBOCOPY come first on PATH.

```powershell
cargo build --release --locked
py -3 tools/benchmark.py target/release/batchnix.exe --cmd --files --samples 15
```

Use `--only` to select workload names by prefix. For example, append `--only ROBOCOPY` to run all four copy comparisons. Keep `--files` enabled for SORT, FC and ROBOCOPY.

## Comparing local builds

Use `--baseline` to alternate two executables in the same run. Add `--json`
to save the individual samples, medians, 95th percentiles and executable sizes
in a new file. The report includes only workloads that passed the output
checks. Executable sizes exclude shared libraries and companion utilities.

```sh
python3 tools/benchmark.py target/release/batchnix --baseline ./baseline --files --samples 15 --json timings.json
```

Compare builds with the same target, release settings and stripping policy.
Run on an otherwise idle machine. A single slow sample can dominate the 95th
percentile in a short run.
