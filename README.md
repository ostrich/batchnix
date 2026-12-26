# Batchnix

Batchnix runs and debugs Windows batch files (`.bat` and `.cmd`) on Linux, macOS, and Windows. It includes an interactive command prompt and utilities such as FINDSTR, SORT, FC, XCOPY, and ROBOCOPY.

## Quick start

Build with Rust 1.95 or newer and a native linker.

```sh
cargo build --release --locked
```

Run `./target/release/batchnix` on Linux or macOS, or `.\target\release\batchnix.exe` in Windows PowerShell. Enter `HELP` to list commands, `FINDSTR /?` for command help, or `EXIT` to leave.

From your usual shell, substitute that path for `batchnix` below.

| Task | Command |
| --- | --- |
| Run a script with an argument | `batchnix build.cmd "release files"` |
| Run a command and exit | `batchnix /C "echo ready"` |
| [Trace execution](docs/usage.md#tracing-a-script) without pausing | `batchnix --trace build.cmd 2>trace.log` |
| [Step through a script](docs/debugger.md) and inspect variables | `batchnix --debug build.cmd` |

On Linux and macOS, try `batchnix -c batchnix.toml build.cmd` for scripts that call `curl.exe`, `tar.exe` or `git.exe`. The supplied [executable mappings](docs/usage.md#native-executable-mappings) use native tools installed on your system.

## Install on Arch Linux

Build and install `batchnix-git` from the repository root.

```sh
cd packaging/arch
makepkg -si
```

The package includes `man batchnix` and installs the mappings in `/etc/batchnix.toml`.

## Documentation

- [User guide](docs/usage.md) and [manual page](docs/usage.md#manual-page)
- [Debugger commands](docs/debugger.md#stepping) and [editor setup](docs/debugger.md#editors) for VS Code and Neovim
- [Windows compatibility](docs/compatibility.md) and [performance comparisons](docs/performance.md)
- [Architecture](docs/architecture.md) and [testing](tests/README.md)

Batchnix is [MIT-licensed](LICENSE).
