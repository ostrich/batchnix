# Debugging batch scripts

Use `--debug` with a script or a `/C` command to pause before execution.
Put script arguments after the filename. You can also [debug in an editor](#editors)
or [trace execution](usage.md#tracing-a-script) without pausing.

**Debugging runs real commands.** Scripts can change files and start
programs. Expanded text and environment values can contain secrets.

## A first session

Save this as `build.cmd`. Running it normally prints `before after`.
Why do the two references to `name` give different values?

```bat
@echo off
setlocal enabledelayedexpansion
set name=before
if defined name (
    set name=after
    echo %name% !name!
)
```

Run `batchnix --debug build.cmd`. At `(bn)`, enter `break 6`, then
`continue`. When `>` points to the `echo` inside the block, try this edit.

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

Batchnix expanded `%name%` to `before` when it read the block on line 4.
Line 5 changed the live variable to `after`. By the time `echo` expanded
`!name!`, your edit had changed it again. `expand` shows the state at the
stop without repeating any expansion.

## Stepping

Try `batchnix --debug /C "echo one & echo two"`. Enter `next` to run
the first command, then `continue` to finish.

| Command | Action |
| --- | --- |
| `step` or `s` | Advance one command, entering calls, branches and loop bodies. |
| `next` or `n` | Step over the current command and its nested commands. |
| `finish` | Run until the current frame returns or the script ends. |
| `continue` or `c` | Resume all threads. |
| `until 42` | Resume with a temporary breakpoint at line 42. |
| `quit` or `q` | Cancel the session with status 130. |
| `help`, `help break` | List commands or show one command's syntax. |

Breakpoints interrupt stepping. `CALL` creates a frame you can return
from. Invoking another batch file directly replaces the current frame.

### Interactive scripts and pipelines

Enter debugger commands at `(bn)`. Resume before answering `CHOICE` or
`SET /P`. The controlling terminal stays available to the debugger even
with redirected script input. The clock keeps running during stops, so
`%TIME%` can advance.

Each pipeline stage and `FOR /F` command capture has its own thread.
Other threads can keep running or block on a pipe. Use `threads` to find
a stopped stage, `thread 2` to select it and `continue thread` to resume
it alone. Native programs and separate `START` processes run outside the debugger.

## Breakpoints and watches

A **source breakpoint** stops after percent expansion, before FOR and
delayed substitutions. For a simple command, a **command breakpoint**
stops after those substitutions. Both precede the command's redirections.
A surrounding group may already have opened its files. Skipped commands
never stop.

| Example | Effect |
| --- | --- |
| `break 8`, `b 8:12` | Stop on line 8, optionally at column 12. |
| `break lib.cmd:27` | Stop in another file. Use a full path for duplicate filenames. |
| `break :copy` | Stop at the first executable line after the label. |
| `break command del` | Match the expanded command name. Inspect `Ready` with `expand`. |
| `break 14 if %%i GEQ 3` | Stop on line 14 when the loop variable reaches 3 or higher. |
| `log 14 file={file} index={%%i}` | Print live values and keep running. |
| `watch output`, `unwatch output` | Stop when a command or scope exit changes `output`. Changes undone within one command go unseen. |
| `failures on`, `failures off` | Stop on nonzero status. Off by default because commands such as ROBOCOPY use nonzero success codes. |

Lines and columns start at one. Columns count UTF-16 code units.
Generated commands point back to the expression that produced them.
`/C` uses the source name `<command>`.

Editors verify breakpoints against the script before expansion. For a
column breakpoint, select the start of the command, such as the `e` in
`@echo off`. A closing parenthesis or an item in a multiline `FOR` list
on its own line has no command to stop on. Expansion can change which
commands exist at runtime.

### Conditions and hit counts

Conditions read live values without executing commands. Use `defined NAME`,
`errorlevel N` (at least N), or compare literals, `%name%`, `%1` and FOR
bindings with `==`, `EQU`, `NEQ`, `LSS`, `LEQ`, `GTR` or `GEQ`. Use `/i`
for case-insensitive comparison and `not` for negation.

| Command | Effect |
| --- | --- |
| `info` | List breakpoint numbers, conditions and hit counts. |
| `condition 1 defined output` | Set a condition on breakpoint 1. Use `condition 1` to remove it. |
| `ignore 1 5` | Skip the next five matching hits. |
| `tbreak 19` | Stop at line 19 once, then remove the breakpoint. |
| `disable 1`, `enable 1` | Suspend or reactivate a breakpoint. |
| `clear 8`, `delete 1`, `delete all` | Remove by location, by number or all at once. |

## Inspection and edits

| Command | What it shows or changes |
| --- | --- |
| `list [line]` or `l` | Source around the current or chosen line. |
| `where` or `bt`, `up`, `down`, `frame 0` | Show the call stack, move to a caller or callee, or select the live frame. |
| `args`, `locals` | Shifted arguments and the original `%*` tail. `locals` also shows active FOR bindings. |
| `print name` or `p name` | A variable, positional argument, `%*` or FOR binding such as `%%i`. |
| `display name`, `undisplay name` | Start or stop printing a value at each stop. |
| `env [prefix]` | Matching environment entries. |
| `status` | Command status, ERRORLEVEL, shell modes, SETLOCAL depth, code page, directories and drives. |
| `expand`, `last`, `history` | Current expansion, last command dispatched or up to 128 recent execution events. |
| `set name=value`, `unset name` | Change the live environment within the current SETLOCAL scope. |

Caller frames show their own arguments and the live environment. Select
`frame 0` to edit it. `status` separates the result used by `&&` and `||`
from ERRORLEVEL.

At a watchpoint, `expand` shows the dispatched command under `Ready` when
available. Its arguments keep the values used before the change. Use
`print` to read the new value.

The terminal debugger and editor logpoints show control characters as
text, such as `\x1b[2J` for a screen clear. Script output and editor
variable values keep the original characters.

### Running commands while stopped

`exec dir` uses a copy of the interpreter state. `exec! set /a count+=1`
applies environment, directory and status changes on normal completion.
**Both forms can modify files and start processes.** They run in frame 0
with empty standard input, show up to 1 MiB of combined output and leave
the suspended script at the same command.

## Scripted sessions

To inspect [the example](#a-first-session) without edits, save this as `steps.txt`.

```text
break 6
continue
expand
continue
```

Run `batchnix --debug-commands steps.txt build.cmd 2>session.log`.
The script prints `before after`. The log captures debugger output and
script diagnostics on standard error. Batchnix skips blank lines and lines
starting with `#`. Running out of commands at a stop cancels the session
with status 130.

## Editors

### VS Code

From the repository root, package the extension with Node.js and npm.

```sh
cd editors/vscode
npx @vscode/vsce package --no-dependencies
```

Choose **Extensions → Install from VSIX**. See the [VS Code quick start](../editors/vscode/README.md)
for F5 and `launch.json` setup.

### Neovim

Install [nvim-dap](https://github.com/mfussenegger/nvim-dap) and put
`batchnix` on PATH. Copy [batchnix.lua](../editors/neovim/batchnix.lua)
to `lua/batchnix.lua` under your Neovim configuration directory.
Load it with `require("batchnix")` after nvim-dap. In a `dosbatch` buffer,
run `:lua require("dap").continue()`.

### Editor controls

Set a function breakpoint on a command name or `:label`. A hit count of
`3` stops on the third match and every match after it. File breakpoints
stay pending until the script loads. If you edit the file, Batchnix checks
the location again on the next load. Pause takes effect at command boundaries.

Hover and Watch only inspect values. Edit variables in the live frame's
Environment scope or use `exec` and `exec!` in the Debug Console.

### Adapter settings

Launch `batchnix --dap` over standard input and output. A Debug Adapter
Protocol `launch` request takes `program` and an optional string array
`args`, or `command` for a `/C` command.

| Setting | Purpose |
| --- | --- |
| `cwd`, `env` | Working directory and environment overrides. `null` removes a variable. |
| `console` | `integratedTerminal` supports input via `runInTerminal`. The adapter default, `internalConsole`, captures UTF-8 output with empty input. |
| `stopOnEntry`, `trace` | Pause on entry or trace execution. Both default to false. |
| `encoding`, `delayedExpansion` | Script encoding and initial delayed expansion mode. |
| `config`, `noConfig` | Select one configuration file or skip configuration. |
| `drives`, `executables` | Drive and executable mappings on Linux and macOS. |

The supplied editor configurations select `integratedTerminal` and stop on entry.
