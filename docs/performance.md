# Performance

The comparison uses Batchnix 0.1.0 and stock `cmd.exe` on the same Windows 11 26H2 x64 virtual machine, build 26300.9974, code page 437. Values are median elapsed milliseconds over 15 runs per shell after warm-up. The runner alternates shell order and checks output and exit status before accepting a timing. Results apply to these workloads on this host.

| Workload | Stock Windows | Batchnix |
| --- | ---: | ---: |
| FOR /L and SET /A, 20,000 iterations | 8,918 ms | 87 ms |
| FOR /F, 20,000 lines | 8,177 ms | 79 ms |
| TYPE piped to FIND /C, 20,000 lines | 1,067 ms | 109 ms |

Run from the repository root in Windows PowerShell. Ensure `FIND.EXE` resolves to the copy in Windows System32.

```powershell
cargo build --release --locked
py -3 tools/benchmark.py target/release/batchnix.exe --cmd --samples 15 --only 'FOR /L' --only 'FOR /F' --only Pipeline
```
