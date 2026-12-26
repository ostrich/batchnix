# Batchnix

Batchnix runs Windows batch scripts (`.bat` and `.cmd`) on Linux, macOS, and Windows. It includes an interactive command prompt and utilities such as FINDSTR, SORT, FC, XCOPY, and ROBOCOPY.

## Quick start

Build with Rust 1.95 or newer and a native linker.

```sh
cargo build --release --locked
```

### Linux and macOS

```sh
./target/release/batchnix
./target/release/batchnix script.cmd "argument with spaces"
./target/release/batchnix /C 'echo ready | findstr /L ready'
```

For scripts that call `curl.exe`, `tar.exe`, or `git.exe`, try the supplied [native executable mappings](docs/usage.md#native-executable-mappings) with `./target/release/batchnix -c batchnix.toml script.cmd`. The Arch package installs these mappings in `/etc/batchnix.toml`.

### Windows PowerShell

```powershell
.\target\release\batchnix.exe
.\target\release\batchnix.exe script.cmd 'argument with spaces'
.\target\release\batchnix.exe /C 'echo ready | findstr /L ready'
```

At the Batchnix prompt, enter `HELP` to list commands or `FINDSTR /?` for command help.

Run `batchnix --debug build.cmd` to step through a script, set breakpoints and inspect variable expansion. The [debugger guide](docs/debugger.md) also covers VS Code and Neovim.

To follow a script as it runs, use [`--trace`](docs/usage.md#tracing-a-script) before the script name. The trace includes expanded values, which can contain secrets.

## Install on Arch Linux

From the repository root, build and install `batchnix-git`.

```sh
cd packaging/arch
makepkg -si
```

## Documentation

The Arch package includes `man batchnix`. On Linux and macOS, preview the [manual page](docs/batchnix.1) with `man -l docs/batchnix.1` from the repository root. To install it for your user account, run

```sh
mkdir -p "$HOME/.local/share/man/man1"
install -m 644 docs/batchnix.1 "$HOME/.local/share/man/man1/batchnix.1"
```

If your manual search path omits that directory, use `man -M "$HOME/.local/share/man" batchnix`.

- [User guide](docs/usage.md)
- [Batch debugger and editor integration](docs/debugger.md)
- [Windows compatibility](docs/compatibility.md)
- [Performance on stock Windows and Batchnix](docs/performance.md)

Batchnix is [MIT-licensed](LICENSE).
