# Using Batchnix

[Build Batchnix](../README.md#quick-start) with Rust 1.95 or newer and a native linker. The examples below use the executable from the release build.

## Run a script or command

Save this as `hello.cmd`.

```bat
@echo off
echo Hello %~1
```

### Linux and macOS

```sh
./target/release/batchnix hello.cmd "Ada Lovelace"
./target/release/batchnix /C 'echo ready | findstr /L ready'
./target/release/batchnix /K 'echo ready'
```

### Windows PowerShell

```powershell
.\target\release\batchnix.exe hello.cmd 'Ada Lovelace'
.\target\release\batchnix.exe /C 'echo ready | findstr /L ready'
.\target\release\batchnix.exe /K 'echo ready'
```

`/C` runs a command and exits. `/K` runs a command and then accepts more input. Quote the command string as one argument so the launching shell leaves Batchnix metacharacters such as `|` and `&` intact. When using Command Prompt to launch Batchnix, use double quotes around the command string.

Run Batchnix without a script or command to open its prompt. The prompt supports line editing, history, and filename completion with Tab. Use `EXIT` to leave. Use `HELP` to list commands and `HELP COPY` or `COPY /?` to view command help.

## Startup options

Put startup options before the script name, `/C`, or `/K`.

| Option | Effect |
| --- | --- |
| `-h`, `--help`, `/?` | Print startup help. |
| `-v`, `--version` | Print the Batchnix version. |
| `-d`, `--drive C=/path` | Map a Windows drive letter to an existing absolute directory on Linux or macOS. Repeat for multiple drives. |
| `-e`, `--encoding LABEL` | Set the encoding used to read batch scripts. |
| `-x`, `--exe NAME.exe=PROGRAM` | Set a native fallback on Linux or macOS. Repeat for multiple programs. |
| `-c`, `--config FILE` | Read only this configuration file. |
| `--debug` | [Debug a script or /C command](debugger.md) in the terminal. |
| `--debug-commands FILE` | Read debugger commands from a file. Implies `--debug`. |
| `--dap` | Serve an editor session over the Debug Adapter Protocol on stdio. |
| `--trace` | Write script locations, expansions, branches and status to standard error. |
| `-n`, `--no-config` | Skip all configuration files. Explicit `-x` mappings still apply. |
| `/E:ON`, `/E:OFF` | Enable or disable command extensions. They default to on. |
| `/V:ON`, `/V:OFF` | Enable or disable delayed expansion. It defaults to off. |
| `/F:ON`, `/F:OFF` | Enable or disable Tab completion at the interactive prompt. It defaults to on. |
| `/T:bf` | Set the background and foreground colors with hexadecimal digits, as in `/T:1F`. |
| `/Q` | Suppress batch command echoing even after `ECHO ON`. The state reported by `ECHO` is unchanged. |
| `/A` | Write redirected shell text using the active code page, initially 437. |
| `/U` | Write redirected shell text as UTF-16LE. |
| `/S` | Strip outer quotes from the `/C` or `/K` command. |
| `/D` | Skip [interactive startup scripts](#interactive-startup) while keeping executable mappings. |

## Interactive startup

To set up your prompt, add the following section to your user configuration file.

| Platform | User configuration |
| --- | --- |
| Linux and macOS | `$XDG_CONFIG_HOME/batchnix/batchnix.toml`, normally `~/.config/batchnix/batchnix.toml` |
| Windows | `%APPDATA%\batchnix\batchnix.toml` |

```toml
[interactive]
startup = "autoexec.cmd"
```

Create `autoexec.cmd` beside the TOML file. For example, this script increases the history limit and defines a macro that accepts arguments.

```bat
@echo off
doskey /listsize=500
doskey ll=dir /a $*
```

Start Batchnix and type `ll` to try the macro. The script runs in the current shell before the first prompt or the initial `/K` command. Environment changes and macros persist, and startup commands stay out of the prompt history. Use `exit /b` to return from the script. A plain `exit` closes the shell.

Startup is opt-in. Relative script paths resolve from the configuration file's directory. The shell keeps its launch directory unless the script changes it. On Linux and macOS, a script configured in `/etc/batchnix.toml` runs first, followed by the user script. Set `startup = false` in your user file to skip the system script.

Both standard input and output must be terminals. Script launches, `/C` commands and nested CMD invocations skip startup. Use `/D` to bypass startup for one launch or `-n` to skip configuration entirely. If a startup script cannot be read, Batchnix reports the error and continues.

## Tracing a script

Run `batchnix --trace build.cmd 2>trace.log` to see source text, percent
expansion, commands after FOR and delayed expansion, IF decisions and
conditional execution. Each statement uses its first physical line, including
multiline blocks. The command status controls `&&` and `||`. A command can
succeed while leaving `%ERRORLEVEL%` unchanged.

Trace output goes to the process’s standard error even when a script redirects
its own diagnostics. Pipeline stages can report in any order. Treat trace files
as sensitive because expanded commands can contain secrets.

## Script encodings

Batchnix reads scripts as UTF-8 by default and accepts LF or CRLF line endings. Choose an explicit encoding for a legacy script.

```sh
./target/release/batchnix --encoding windows-1252 legacy.cmd
```

```powershell
.\target\release\batchnix.exe --encoding windows-1252 legacy.cmd
```

`--encoding` sets script decoding. See [compatibility](compatibility.md#encoding-and-console) for console encoding and utility behavior.

## Drive mapping and external programs

On Linux and macOS, map a drive letter when a script expects a path such as `C:\input.txt`.

```sh
./target/release/batchnix --drive "C=$PWD" /C 'C: & dir /b C:\'
```

Mapped paths work with built-ins, redirections, and program lookup. Native programs run with the resolved host working directory and receive their original argument values. Pass a host path when a native program needs to open a file.

Shell built-ins take precedence over program lookup. For bundled utilities such as FINDSTR, an unqualified name checks the current directory, then the bundled utility, then PATH. Use an explicit executable path to select a particular program. Windows-only tools require an installed Windows executable and a host that can run it.

## Native executable mappings

On Linux and macOS, a script can use a native program when an executable such as `curl.exe` is missing. To try a mapping for a single invocation, run

```sh
./target/release/batchnix -x curl.exe=curl -x tar.exe=bsdtar /C 'where curl.exe tar.exe'
```

Batchnix loads `/etc/batchnix.toml` first, then `$XDG_CONFIG_HOME/batchnix/batchnix.toml` (normally `~/.config/batchnix/batchnix.toml`). Missing default files are optional. Each user entry overrides the corresponding system entry. Use `false` to disable a mapping.

```toml
[executables]
"curl.exe" = "/usr/bin/curl"
"tar.exe" = "bsdtar"
"git.exe" = false
```

The Arch package installs [batchnix.toml](../batchnix.toml) at `/etc/batchnix.toml`. Install the native tools you need separately. The file enables these fallbacks and includes commented examples you can copy into your own `[executables]` table.

| Windows names | Native programs | Arch packages |
| --- | --- | --- |
| `curl.exe`, `wget.exe`, `yt-dlp.exe` | `curl`, `wget`, `yt-dlp` | `curl`, `wget`, `yt-dlp` |
| `tar.exe`, `7z.exe` | `bsdtar`, `7z` | `libarchive`, `7zip` |
| `git.exe`, `jq.exe` | `git`, `jq` | `git`, `jq` |
| `ffmpeg.exe`, `ffprobe.exe` | `ffmpeg`, `ffprobe` | `ffmpeg` |
| `ssh.exe`, `scp.exe`, `sftp.exe` | `ssh`, `scp`, `sftp` | `openssh` |

The `tar.exe` mapping uses bsdtar because it can extract ZIP and 7z archives. A Cargo build has no built-in mappings. To use the supplied file directly, run

```sh
./target/release/batchnix --config batchnix.toml script.cmd
```

Batchnix never searches the working directory for a configuration file. Use either `--config` or `--no-config`. Command-line mappings take precedence over file entries, and the last `-x` for a name wins.

Normal command lookup runs first. Only bare names ending in `.exe` qualify for fallback. Mapping keys ignore ASCII case. Use a native program name on the current `PATH` or an absolute executable path as the value. Batchnix passes arguments through unchanged and does not expand another mapping or try `PATHEXT` on the target.

Direct commands, `CALL`, and `START` share these mappings. An exact `WHERE curl.exe` search returns the native path if it finds no matching file. Explicit paths, wildcard searches, recursive searches, and directory or environment selectors keep their usual filesystem behavior.
