# Using Batchnix

The examples use `batchnix` on PATH. After a [source build](../README.md#quick-start),
substitute `./target/release/batchnix` on Linux or macOS, or
`.\target\release\batchnix.exe` in Windows PowerShell.

## Run a script or command

Save this as `hello.cmd`.

```bat
@echo off
echo Hello %~1
```

`batchnix hello.cmd "Ada Lovelace"` passes one argument and prints
`Hello Ada Lovelace`. Everything after the filename goes to the script.

Quote the entire command string so Batchnix handles pipes and redirections.
Use single quotes in a Unix shell or PowerShell and double quotes in
Windows Command Prompt.

```sh
batchnix /C 'echo ready | findstr /L ready'
batchnix /K 'echo ready'
```

`/C` exits after the command. `/K` leaves the prompt open. Run `batchnix`
alone to open a prompt. Use the arrow keys for history, Tab for filename
completion and `EXIT` to leave. `HELP` lists commands. `HELP COPY` and
`COPY /?` show the switches for COPY.

## Tracing a script

`batchnix --trace hello.cmd "Ada Lovelace" 2>trace.log` runs the script
without pausing. Here is the trace for line 2 with the path shortened.

```text
[trace] hello.cmd:2 source "echo Hello %~1"
[trace] hello.cmd:2 expanded "echo Hello Ada Lovelace"
[trace] hello.cmd:2 run "echo Hello Ada Lovelace"
[trace] hello.cmd:2 status=0 errorlevel=0
```

`expanded` appears when percent expansion changes the text. `run` includes
FOR substitutions and delayed expansion. The trace also shows IF decisions
and skipped commands. `status` controls `&&` and `||`. A successful command
can leave `ERRORLEVEL` unchanged.

A trace identifies a block by its first line. To pause inside the block
while recording a trace, combine [`--debug`](debugger.md) with `--trace`.

Trace output goes to standard error even when the script redirects its
own diagnostics. Pipeline stages can report in any order. Expanded values
can contain secrets.

## Startup options

Put options before the filename, `/C` or `/K`. Use `--dap` on its own.

| Option | Effect |
| --- | --- |
| `-h`, `--help`, `/?` | Show startup help. |
| `-v`, `--version` | Print the version. |
| `-c`, `--config FILE` | Read only this [configuration file](#configuration-files). |
| `-n`, `--no-config` | Skip configuration files. Explicit mappings still apply. |
| `-d`, `--drive C=/path` | [Map a drive](#drive-mapping-and-external-programs) on Linux or macOS. Repeatable. |
| `-x`, `--exe NAME.exe=PROGRAM` | Set a [native fallback](#native-executable-mappings) on Linux or macOS. Repeatable. |
| `-e`, `--encoding LABEL` | Choose the [script encoding](#script-encodings). |
| `--trace` | Write an [execution trace](#tracing-a-script) to standard error. |
| `--debug` | [Step through a script or a `/C` command](debugger.md). |
| `--debug-commands FILE` | Read [debugger commands](debugger.md#scripted-sessions) from a file. Implies `--debug`. |
| `--dap` | Start the [editor adapter](debugger.md#editors) on standard input and output. |
| `/E:ON`, `/E:OFF` | Command extensions. Default on. |
| `/V:ON`, `/V:OFF` | Delayed expansion. Default off. |
| `/F:ON`, `/F:OFF` | Tab completion at the prompt. Default on. |
| `/T:bf` | Set background and foreground colors in hexadecimal, as in `/T:1F`. |
| `/Q` | Suppress command echoing even after `ECHO ON`. The state reported by `ECHO` is unchanged. |
| `/A`, `/U` | Write redirected shell text in the active code page (`/A`) or UTF-16LE (`/U`). |
| `/S` | Strip outer quotes from the `/C` or `/K` command. |
| `/D` | Skip [interactive startup scripts](#interactive-startup) while keeping executable mappings. |

## Configuration files

| Platform | Files in load order |
| --- | --- |
| Linux and macOS | `/etc/batchnix.toml`, then `$XDG_CONFIG_HOME/batchnix/batchnix.toml` (normally `~/.config/batchnix/batchnix.toml`) |
| Windows | `%APPDATA%\batchnix\batchnix.toml` |

Batchnix skips missing defaults and never searches the working directory.
Use `-c batchnix.toml` to select the [supplied file](../batchnix.toml) from
the repository root. An explicit file must exist. `-c` and `-n` are mutually
exclusive.

## Interactive startup

To customize the prompt, add this section to your user configuration.

```toml
[interactive]
startup = "autoexec.cmd"
```

Create `autoexec.cmd` beside the TOML file.

```bat
@echo off
doskey /listsize=500
doskey ll=dir /a $*
```

Start Batchnix and type `ll` to try the macro. Startup runs before the
first prompt or initial `/K` command. Macros and environment changes
persist. Startup commands stay out of history. `EXIT /B` returns from
the script. A plain `EXIT` closes the shell.

Relative paths resolve from the configuration file's directory. The shell
keeps its launch directory unless the script changes it. The system script
runs first. Set `startup = false` in the user file to skip it. An unreadable
script produces a diagnostic and startup continues.

Startup requires a terminal on both standard input and output. Script
launches, `/C` and nested CMD invocations skip it. Use `/D` to bypass
startup for one session.

## Script encodings

Batchnix reads UTF-8 scripts with LF or CRLF line endings by default.
For a legacy script, try `batchnix --encoding windows-1252 legacy.cmd`.
The `-e` option overrides `BATCHNIX_ENCODING`. The [console code page](compatibility.md#encoding-and-console)
is independent of script decoding.

## Drive mapping and external programs

On Linux and macOS, map a letter to an existing absolute directory when
a script expects a path such as `C:\input.txt`.

```sh
batchnix --drive "C=$PWD" /C 'C: & dir /b C:\'
```

Built-ins, redirections and program lookup understand mapped paths.
[Drive mappings](compatibility.md#files-and-utilities) provide no isolation.
Native programs run in the resolved host working directory and receive
their original argument values. Pass a host path for files they open.

Shell built-ins take precedence over program lookup. For an unqualified
utility name such as FINDSTR, Batchnix checks the current directory, then
the bundled utility, then PATH. Use an explicit path to select a particular
executable. Windows-only programs need a host that can run them.

## Native executable mappings

On Linux and macOS, a missing `.exe` can fall back to a native program.
Try a mapping for one launch with `-x`.

```sh
batchnix -x curl.exe=curl -x tar.exe=bsdtar /C 'where curl.exe tar.exe'
```

For persistent mappings, use `[executables]` in your
[configuration file](#configuration-files). User entries override system
entries. Use `false` to disable a mapping. Command-line entries take
precedence, and the last `-x` for a name wins.

```toml
[executables]
"curl.exe" = "/usr/bin/curl"
"tar.exe" = "bsdtar"
"git.exe" = false
```

A standalone binary has no built-in mappings. The Arch package installs
these defaults. Install the native tools separately. The `tar.exe` mapping
uses bsdtar for ZIP and 7z support.

| Windows names | Native programs | Arch packages |
| --- | --- | --- |
| `curl.exe`, `wget.exe`, `yt-dlp.exe` | `curl`, `wget`, `yt-dlp` | `curl`, `wget`, `yt-dlp` |
| `tar.exe`, `7z.exe` | `bsdtar`, `7z` | `libarchive`, `7zip` |
| `git.exe`, `jq.exe` | `git`, `jq` | `git`, `jq` |
| `ffmpeg.exe`, `ffprobe.exe` | `ffmpeg`, `ffprobe` | `ffmpeg` |
| `ssh.exe`, `scp.exe`, `sftp.exe` | `ssh`, `scp`, `sftp` | `openssh` |

Normal lookup runs first. Only bare names ending in `.exe` qualify.
Keys ignore ASCII case. Targets can be program names on PATH or absolute
executable paths. Batchnix passes arguments through unchanged, without
chaining mappings or trying `PATHEXT` on the target.

Direct commands, `CALL` and `START` share these mappings. An exact
`WHERE curl.exe` search returns the native path if no matching file exists.
Explicit paths, wildcards, recursive searches and directory or environment
selectors keep their usual filesystem behavior.

## Manual page

The Arch package includes [batchnix(1)](batchnix.1). To preview it from
the repository root, run `man -l docs/batchnix.1`. To install it for
your account, run

```sh
mkdir -p "$HOME/.local/share/man/man1"
install -m 644 docs/batchnix.1 "$HOME/.local/share/man/man1/batchnix.1"
```

If your manual search path omits that directory, use
`man -M "$HOME/.local/share/man" batchnix`.
