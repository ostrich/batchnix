# Debugging batch scripts

Run `batchnix --debug build.cmd` to pause at the first executable command.
Arguments after the filename go to the script. Use `batchnix --debug /C "echo one & echo two"`
to step through a command string.

Debugging runs the actual script. File operations, processes and network
requests have their usual effects. Use a disposable working directory when
experimenting with destructive commands. Source text, expanded commands and
the environment can contain secrets.

## A first session

Save this as `build.cmd`.

```bat
@echo off
setlocal enabledelayedexpansion
set name=before
if defined name (
    set name=after
    echo %name% !name!
)
```

At the `(bn)` prompt, enter `break 6`, then `continue`. The debugger shows
the enclosing source lines and marks the next command with `>`.

```text
(bn) expand
Source   echo %name% !name!
Percent  echo before !name!
Live name = "after"
Delayed  pending
(bn) set name=edited
(bn) continue
before edited
```

Batchnix expanded `%name%` when it read the whole block. The assignment on
line 5 changed the live variable. The debugger edit changes it again before
Batchnix expands `!name!`. Inspecting a command never repeats its expansion.

The terminal debugger displays control characters as text. For example,
`expand` shows a screen clear as `\x1b[2J`. Editor logpoints use the same
notation. The script's own output and values read through the editor's
Variables view keep their original characters.

## Execution control

| Command | Action |
| --- | --- |
| `step` or `s` | Enter the next executable operation, including a call or loop body. |
| `next` or `n` | Complete the current operation, including its nested commands. |
| `finish` | Run until the current batch frame returns. At the outermost level this runs to completion. |
| `continue` or `c` | Resume all stopped threads. Use `continue thread` for just the selected thread. |
| `until 42` | Continue with a temporary breakpoint at the requested location. |
| `threads`, `thread 2` | List interpreters or select a stopped one. |
| `quit` or `q` | Cancel the session. The terminal debugger returns 130. |
| `help`, `help break` | List commands or show the syntax of one command. |

Breakpoints interrupt stepping. A source stop happens after percent expansion,
before the operation's FOR and delayed substitutions and its own redirects.
An enclosing group can already have opened its redirects. Branches skipped by
IF, `&&` or `||` have no execution stops. A plain invocation of another batch
file replaces the current frame. Use CALL when the caller should resume.

Each pipeline stage and each FOR /F command capture runs in a separate
debugger thread. A stopped stage can hold up its peers when a pipe fills.
Switch to the stopped thread or use `continue` to resume them together.
Commands in other threads can still have side effects while you inspect a stop.
Native programs and separate processes launched by START run outside the debugger.

## Breakpoints and watches

| Example | Meaning |
| --- | --- |
| `break 8`, `b 8:12` | Break on line 8 or at a specific command column. |
| `break lib.cmd:27` | Match a script when it loads. Use a full path to disambiguate filenames. |
| `break :copy` | Break at the first executable line after the label. |
| `break command del` | Match a command name after expansion and before its redirects. `expand` shows the prepared command under `Ready`. |
| `tbreak 19` | Remove the breakpoint on its first hit. |
| `break 14 if %%i GEQ 3` | Test a loop binding. |
| `condition 1 defined output` | Set a condition on breakpoint 1. Omit the condition to remove it. |
| `ignore 1 5` | Ignore the next five matching hits. |
| `log 14 file={file} index={%%i}` | Print live values and keep running. |
| `watch output`, `unwatch output` | Stop after an operation changes an environment variable, including changes from scope restoration. |
| `failures on`, `failures off` | Stop on nonzero command status. Disabled by default because commands such as ROBOCOPY use nonzero success codes. |
| `info`, `disable 1`, `enable 1` | List breakpoints or change whether one is active. |
| `clear 8`, `delete 1`, `delete all` | Remove a location, a numbered breakpoint or all breakpoints. |

Lines and columns start at one. Columns count UTF-16 code units. Several
operations can share a line. An expansion that introduces a command points
back to the expression that produced it. Command strings use `<command>` as
their source name. A watch compares values at command boundaries and cannot
see a change undone within the same operation.

Conditions accept `defined NAME`, `errorlevel N`, and comparisons with `==`,
`EQU`, `NEQ`, `LSS`, `LEQ`, `GTR` or `GEQ`. Use `/i` for case-insensitive
comparison and `not` for negation. An operand can be a literal, a variable
reference such as `%name%`, a positional argument or a FOR binding. These
expressions read the current state and cannot execute commands.

## Inspection and edits

| Command | Action |
| --- | --- |
| `list [line]` or `l` | Show the source around a line. |
| `where` or `bt`, `frame 0`, `up`, `down` | Show or navigate the batch call stack. Frame 0 is live. |
| `args`, `locals` | Inspect shifted arguments and the original `%*` tail. `locals` also shows active FOR bindings. |
| `print name` or `p name` | Inspect a variable, `%1`, `%*` or `%%i`. |
| `display name`, `undisplay name` | Add or remove an expression printed at every stop. |
| `env [prefix]` | List matching environment entries. |
| `status` | Show command status, ERRORLEVEL, expansion modes, SETLOCAL depth, code page, directories and drive mappings. |
| `expand`, `last`, `history` | Inspect the current expansion, last dispatch or up to 128 recent execution events. |
| `set name=value`, `unset name` | Edit the live environment through the current SETLOCAL scope. |

Caller frames show their own source and arguments. The environment is the
current interpreter's environment. `status` separates the result used by
`&&` and `||` from the ERRORLEVEL visible to the script.

Use `exec dir` to run a batch command with copied interpreter state. Use
`exec! set /a count+=1` to apply environment, directory and status changes on
normal completion. Both commands execute in frame 0 with empty standard input
and capture up to 1 MiB of combined output. Control transfers cannot move the
suspended instruction pointer. **Both forms can change files and start real
processes.** Neither form rolls back external effects.

## Scripted sessions

Interactive debugging uses the controlling terminal, leaving redirected script
input and output available. For unattended runs, put one debugger command per
line in a file. Blank lines and lines starting with `#` are ignored.

```text
break 6
continue
expand
continue
```

Run `batchnix --debug-commands steps.txt build.cmd 2>session.log`. Debugger
output goes to standard error. Reaching the end of the command file while
stopped cancels the session. Use [tracing](usage.md#tracing-a-script) for
unattended diagnostics without stops.

## Editors

### VS Code

Build an installable extension from the repository root with Node.js and npm.

```sh
cd editors/vscode
npx @vscode/vsce package --no-dependencies
```

Use **Extensions → Install from VSIX** and select the resulting file. Put
Batchnix on PATH or set `batchnix.executable` to its absolute path in User
Settings. Open a trusted workspace and press F5 on a saved batch file. Choose
**Batchnix**. A launch configuration can supply arguments and a working directory.

```json
{
  "version": "0.2.0",
  "configurations": [{
    "type": "batchnix",
    "request": "launch",
    "name": "Debug current batch file",
    "program": "${file}",
    "cwd": "${fileDirname}",
    "args": ["release"],
    "stopOnEntry": true,
    "console": "integratedTerminal"
  }]
}
```

### Neovim

Install [nvim-dap](https://github.com/mfussenegger/nvim-dap) and put Batchnix on
PATH. Copy [the configuration](../editors/neovim/batchnix.lua) to
`lua/batchnix.lua` in your Neovim configuration directory. Load it with
`require("batchnix")` after nvim-dap. In a `dosbatch` buffer, use
`:lua require("dap").continue()`. The configuration contains the program,
working directory and argument array.

### Adapter settings

Other Debug Adapter Protocol clients can launch `batchnix --dap` over stdio.
Use a `launch` request with `program` and an optional string array `args`, or
use `command` for a single `/C` command. Supported options include `cwd`, `env`,
`stopOnEntry`, `trace`, `encoding`, `delayedExpansion`, `config`, `noConfig`,
`drives` and `executables`. The last two accept name-to-path mappings on Unix.

The editor examples use `integratedTerminal` for interactive input. This requires
a client with `runInTerminal` support. The adapter defaults to `internalConsole`
with captured UTF-8 output and empty standard input. A launch runs a separate
Batchnix interpreter connected over a private local socket or named pipe.

Use the editor's Variables view to inspect arguments, FOR bindings, state,
expansion and environment. Edit environment values in the live frame. Function
breakpoints accept a command name or `:label`. Hit conditions accept a positive
integer and stop from that matching hit onward. Hover and Watch expressions
only inspect values. The Debug Console also accepts explicit `exec` and `exec!`
commands. Pause requests take effect at interpreter command boundaries.
