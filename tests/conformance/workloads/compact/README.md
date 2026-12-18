# Compact switch comparisons

Run from the repository root with Python 3.12 or later. The harness generates batch lines for DIR, COPY, XCOPY, DEL, ERASE, RD, RMDIR, MOVE, ATTRIB and ROBOCOPY. **These commands can delete files. Never paste a generated line into a normal shell.** A temporary working directory or a mapped drive alone cannot contain a misinterpreted path.

## Check the Linux sandbox

Use a non-root account with system Python under `/usr`, glibc, Bubblewrap with `--disable-userns`, unprivileged user namespaces and a systemd user manager with CPU, memory and task controllers. The runner stops if isolation fails. There is no unconfined execution mode.

```sh
cargo build --release --locked
python3 tests/conformance/compact_switches.py probe --binary target/release/batchnix
python3 tests/conformance/compact_switches.py baseline --binary target/release/batchnix
python3 tests/conformance/compact_switches.py smoke --binary target/release/batchnix --seed 1729 --profile quick
```

Every Linux job runs the probe. It checks for a hidden host sentinel, read-only runtime files, a bounded writable scratch filesystem, extended attribute support and failed writes through parent traversal and a symbolic link. `baseline` checks output, exit codes and file trees against the saved XCOPY switch cases. `smoke` exercises the candidate alone. An ordinary command failure is a valid observation because the generator includes malformed switches.

Each execution starts in a new Bubblewrap sandbox with a private network and PID namespace, no capabilities, no host home, no checkout mount, no inherited environment and no Batchnix configuration. The binary, Python runtime, driver and required libraries are mounted read-only. The only writable filesystem is a 16 MiB tmpfs. A systemd scope limits each execution to 16 tasks, 192 MiB of memory and one CPU's worth of time. The worker limits command time to five seconds and each output stream to less than 64 KiB. The host writes reports from pipe data and never recreates paths from a result. This setup protects against accidental file operations. Use a separate disposable VM for untrusted binaries.

## Record stock Windows behavior

Use a **disposable Windows VirtualBox guest** with Guest Additions. Remove all shared folders, mapped drives and host storage passthrough. Disable clipboard and drag-and-drop integration. Take a snapshot first. Keep host storage disconnected throughout the run. The recorder requires a zero-share VBoxControl report, no mapped drives or SMB mappings and a local fixed temporary volume. These checks cannot verify the entire hypervisor configuration.

By default the recorder requires a non-elevated session with no active network adapters. When controlling a disposable VM over SSH, add `--allow-network` to keep networking available. If the SSH session runs as administrator, `--allow-elevated` permits generated commands to run with those privileges. That increases the potential damage inside the guest. Neither flag bypasses the storage checks.

```powershell
py -3 tests/conformance/compact_switches.py record --disposable-vm --seed 1729 --profile quick --output compact-1729.jsonl
```

Transfer only the completed JSONL recording back to Linux after the run. Output paths must be new. Keep recordings and reports outside the repository or under `target/`.

## Compare and reproduce

```sh
python3 tests/conformance/compact_switches.py compare --binary target/release/batchnix --reference compact-1729.jsonl --output target/differences.jsonl
python3 tests/conformance/compact_switches.py compare --binary target/release/batchnix --reference compact-1729.jsonl --only 42 --output target/case-42.jsonl
```

The runner regenerates commands from the seed and zero-based index. It rejects mismatched command text and never executes text supplied by the recording. It compares exit status, stdout, stderr, file bytes, directory shape and read-only, hidden, system and archive attributes. Text comparisons normalize line endings and workspace paths. ROBOCOPY uses the existing report normalizer. Differences return exit code 1 and include the two observations. A harness error invalidates the run, including any partial output.

The grammar varies placement, case and separators for one to three switch tokens. Operands stay fixed, including both ROBOCOPY roots. Each recording includes shorter nonempty switch subsequences. On a mismatch the runner tries those in order of increasing token count and reports the first that preserves both exit codes and the set of differing fields. This reduces the switch sequence only.

| Profile | Cases |
| --- | ---: |
| quick (default) | 500 |
| standard | 10,000 |
| extended | 100,000 |
| exhaustive | 133,200 |

Use `--start 500 --count 100` on `record` or `smoke` for a smaller range. Exhaustive covers the finite grammar, including combinations that produce identical lines. Large recordings can use hundreds of megabytes. Start with a small range to check the guest configuration and output locale.
