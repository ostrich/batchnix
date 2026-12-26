# Batchnix architecture

Batchnix is one Rust crate. Its executable calls `run_cli()`, which builds a shell and uses the same executor for interactive input, `/C`, and batch scripts. [CLI](../src/cli/mod.rs) · [Shell](../src/shell/mod.rs)

| Area | Owns |
| --- | --- |
| [`calendar.rs`](../src/calendar.rs) | Local time conversion, shared CMD date and time formats, and file date comparisons across the Windows year range. |
| `cli/` | Startup arguments, prompts, completion, and the interactive loop. Completion can query logical paths and use the CMD word decoder. |
| `syntax/` | Argument views, logical-statement scanning, borrowed prepared statements, IF and FOR grammar, and redirect syntax. |
| `shell/` | Interpreter state, batch frames, scope snapshots, expansion, execution of IF and FOR, descriptor application, dispatch, program lookup, and launch policy. |
| [`debugger/`](../src/debugger/mod.rs) | Session control, logical breakpoints, stepping, terminal commands and editor protocol. |
| `commands/` | The registry and command-specific switches, operands, diagnostics, and status. Aliases share handlers where their behavior agrees. |
| `filesystem/` | Logical drives and path resolution, DOS wildcard rules, directory enumeration, traversal, and attribute matching. |
| `io/` | Standard streams, numbered descriptors, terminal input, and shared byte I/O. |
| `platform/` | Native process flags and raw arguments, interrupt handling, filesystem metadata, and file transfer mechanics across hosts. |

## Execution boundaries

Percent expansion precedes statement preparation. The executor expands FOR variables and delayed values when it reaches an atom, then applies redirections in source order. A skipped branch skips its late expansion and redirects. Prepared loop bodies borrow the statement, while conditions and values are evaluated live. CALL reparses its tail, and grouped pipeline stages restart in an isolated child shell. [Prepared statements](../src/syntax/statement.rs) · [Executor and phase tests](../src/shell/execute.rs)

[Command echo](../src/syntax/echo.rs) formats a statement for the script’s output stream. Execution always uses the original statement. [Tracing](../src/shell/diagnostics.rs) reports decisions from the executor to process stderr, so enabling it leaves script redirections alone. Each batch frame keeps the first line of the current statement separately from the cursor that reads continuations.

Batch frames, redirected stdin, and the interactive prompt share the logical-line scanner. The caller decides how to handle incomplete input. Shell command chains track branch eligibility separately from the two status values. Each SETLOCAL record owns the saved modes and variable journal. ENDLOCAL pops one record, and frame exit unwinds to the frame's entry depth. Plain script chaining replaces the current frame. The execution loop resumes with the new script and the descriptor bindings from the invocation. Pipeline and FORFILES children inherit frame data and start their own loop for new scripts.

The interactive loop starts one [interrupt scope](../src/platform/interrupt.rs) per submitted command. The shell passes a read-only `Cancellation` to child interpreters, pipeline stages, and ROBOCOPY discovery, transfers, retry waits and purge. Only the foreground executor finishes the scope, after all workers join. Polling from one operation leaves the request visible to the others.

Ordinary dispatch, CALL, and START use common filesystem program lookup while each owns its precedence and execution rules. The launcher receives resolved programs and passes raw Windows argument text or decoded Unix arguments to the host. START parses its switches in its command handler before asking the shell to launch. [Dispatch](../src/shell/dispatch.rs) · [Lookup](../src/shell/program_lookup.rs) · [Launch](../src/shell/launch.rs)

The [command registry](../src/commands/registry.rs) recognizes attached switches after expansion and explicit program lookup. Its entries specify whether a command accepts attached switches and how to find help. Keep the list of valid switches in the command parser.

Commands that accept adjacent switches use the [compact switch scanner](../src/commands/compact.rs). It checks the whole word against the [native path rules](../src/commands/options.rs) before splitting at unquoted, unescaped slashes. Once a group starts, every part is a switch. For example, an invalid `/tmp` in `del /q/tmp` must never reach file selection. Keep raw spelling until the command can interpret quotes and values. XCOPY uses its argument parser for grouped help too. This keeps slashes in dates and `/EXCLUDE:` paths intact and lets invalid switches take precedence over help. COPY handles switches on individual operands, and START stops parsing at the child command.

Top-level and nested CMD share startup switch parsing and the transition from running an initial command to reading input under `/K`. START uses the same command boundary when forwarding a CMD invocation to a child process. [CMD switches](../src/syntax/cmd.rs) · [Shell invocation](../src/shell/dispatch.rs)

Redirection expands FOR variables and delayed values in a filename before resolving the destination, including the bare `NUL` device. Descriptor duplication takes a reference to the stream bound at that point in the sequence. Commands write through named stdout and stderr methods. The executor uses checked descriptor access for redirection. [Streams](../src/io/streams.rs) · [Redirection execution](../src/shell/execute.rs)

Pipeline stages and FORFILES copy batch frames and scope journals so they can use the caller's batch context without changing it. Command capture, nested CMD, and START begin with the current environment and independent batch and scope stacks. Capture and grouped pipeline restarts disable delayed expansion in the child. START `/I` selects the startup environment for the process. [Child construction](../src/shell/mod.rs) · [START launch](../src/shell/launch.rs)

## Debugging boundaries

Keep the normal interpreter as the sole executor. [Observations](../src/shell/diagnostics.rs) describe values and decisions that execution has already produced. The trace formatter writes those observations directly. A debugger session also keeps a bounded history. Never repeat expansion to reconstruct an event.

[Source maps](../src/syntax/location.rs) relate prepared slices to decoded physical lines. Continuation scanning records the join boundaries, percent expansion records replacements and pipeline restarts record the parts copied into the new string. The executor keeps the enclosing map alive across calls, then restores it for the next operation. File identity includes the original host path for editors and the logical path for shell output.

The [shell bridge](../src/shell/debug.rs) pauses before an eligible operation. Command-name breakpoints use a second boundary after FOR and delayed expansion, before redirects. A watch compares state after execution. Only the suspended interpreter thread may edit its shell. Evaluation runs in a child with independent descriptors, frames and scope records. Live evaluation applies the resulting differences through the caller's environment journal.

Synchronous child shells share the stepping plan. Each concurrent pipeline or capture worker has its own plan. Workers send stop snapshots and service resume and edit requests while paused. The controller stays outside the pipeline joins and capture drain. Never wait for a stop, command or pipe while holding a breakpoint lock.

The [DAP adapter](../src/debugger/dap/mod.rs) reserves stdio for protocol messages. A separate interpreter uses a private local connection for debugging and inherits either a terminal or captured streams for script I/O. Frame and variable references expire when the owning thread resumes. Only explicit REPL requests can execute batch text.

## Filesystem boundaries

Use [logical paths](../src/filesystem/paths.rs) for drive translation. For masks evaluated during a traversal, [PathPattern](../src/filesystem/pattern.rs) selects the leaf name, traversal-relative path or absolute host path. Compile masks against the shell's drive mappings and retain their original spelling for reports and saved jobs.

Use [metadata](../src/platform/metadata.rs) for host identity and DOS attributes. `same_entry` compares names in resolved parent directories. `same_file` follows links and recognizes hard links. For regular files on Unix, `readonly` checks both the owner write bit and Samba’s DOS flags. The [Unix attribute store](../src/platform/dos_attributes.rs) owns the Samba record layout and the private flags that Samba does not preserve. Use the [attribute filters](../src/filesystem/attributes.rs) for listing and selection, including DIR's distinct handling of dotfiles.

The [transfer module](../src/platform/transfer.rs) owns link replacement, cross-filesystem moves and identity checks before source removal. [StagedFile](../src/platform/transfer/staged.rs) binds temporary output to its destination. Use `install` for ordinary output and `install_with_attributes` when the staged file already carries the intended Windows attributes.

For [cross-volume directory moves](../src/platform/transfer/directory.rs), stage the whole tree before publishing it. Remove only verified entries, children first. For [restartable copies](../src/platform/transfer/restart.rs), the checkpoint holds file data until the complete file can enter ordinary staging. ROBOCOPY owns the policy for [waiting for free space](../src/commands/robocopy/space.rs). The [platform layer](../src/platform/space.rs) reports space available to the current user.

## Adding a command

1. Give each command its own module by default. Keep a family together in a module named after its commands when they share implementation rules, such as CD/PUSHD/POPD, SETLOCAL/ENDLOCAL, or MOVE and REN. Keep parsing, prompts, diagnostics, and status decisions with the command that owns them. Commands that share only a low-level operation have separate handlers. For example, CHOICE and TIMEOUT call the same key reader in `io::terminal`, and FIND and FINDSTR share line input in `io::records` and own their matching and reporting rules. Keep native host calls in `platform` and terminal primitives in `io::terminal`. [FIND](../src/commands/find.rs) · [FINDSTR](../src/commands/findstr.rs)
2. Add a [registry entry](../src/commands/registry.rs) for names, aliases, command kind, argument view and help statuses. Choose `decoded` for a vector of argument values, `raw` for a command-specific grammar such as COPY or CALL, or `words` when both spellings and values matter. Dispatch receives an `ExpandedCommand`. Its [ArgumentTail](../src/syntax/args.rs) retains quotes and carets until the chosen handler or registry adapter decodes them. Put the canonical help in [the help directory](../src/commands/help/) and reference it from the registry. The registry embeds the text and writes it for both `/?` and `HELP command`. Follow the stock synopsis and layout where they fit. Describe supported switches, defaults, and platform restrictions beside the affected option. Use shell status helpers to account for command results and `ERRORLEVEL` independently.
3. Add a case in the relevant [conformance case file](../tests/conformance/cases) and update the independent [interface catalog](../tests/conformance/catalog.json). Prefer assertions that cover operand combinations, output, status, and file effects. Record the expected observation on stock Windows. [Recording instructions](../tests/README.md#add-a-windows-comparison)

## Command file layout

Start with the module's responsibility, child modules, and imports. Group standard library, dependency, and project imports in that order. Put the registry-facing function next, after any constants that define the command's behavior. A single-command module uses `run`. A command family groups its named entry points before shared helpers.

For a substantial command, make the entry point read in the order the invocation runs. Put request types and parsing immediately after it, then the operation and its output helpers. Keep a small command in one function when its flow is already clear. Pair a private type with its implementation. Keep a substantial private engine beside the handler in a child module and put local tests last. [DIR listing stages](../src/commands/dir.rs) · [START launch request](../src/commands/start.rs) · [FINDSTR pattern engine](../src/commands/findstr/pattern.rs)

Parsing may include ordered work such as reading XCOPY exclusion files. Preserve that ordering when extracting helpers. Keep the choice of which errors become command-specific statuses in the command handler. The batch module leads with CALL and SHIFT, the shell control module leads with IF and FOR evaluation, and the registry keeps HELP beside the dispatch entry points. [XCOPY](../src/commands/xcopy.rs) · [Batch](../src/shell/batch.rs) · [Control](../src/shell/control.rs) · [Registry](../src/commands/registry.rs)

## Naming

Name data for its representation and operations for their effects. The shell executes source text, percent-expanded source, or a prepared statement. The syntax helpers split a raw word, decode argument words, or unescape carets while retaining quotes. Use `argument_tail` for raw text after the command word, `arguments` for decoded values, `switch` for syntax such as `/S`, and `operand` for the path or pattern the command acts on.

Keep the interpreter's command status and script-visible `ERRORLEVEL` distinct. Use `complete_with_status` when both should change and `succeed_preserving_errorlevel` when only command status should change. A batch frame retains both its positional arguments and the raw argument tail for `%*`. Use `host_working_dir` for filesystem operations and `display_working_dir` for text the shell shows. [Shell state](../src/shell/mod.rs) · [Batch frames](../src/shell/batch.rs) · [Path state](../src/filesystem/paths.rs)

Use `source` and `destination` for transfers, `left` and `right` for comparisons, and `input` and `output` for I/O. Spell out the role of a local that crosses branches. Use `Request` for a parsed invocation containing operands, `Options` for configuration, and `Plan` for work selected for execution. Use predicate names such as `is_terminal` and action names such as `write_line`. Include units or coordinate conventions where they matter, such as `memory_limit_bytes`, `timeout_seconds`, `byte_offset`, and `line_number`.

Name single-command files after the lowercase canonical name in the registry, including `md.rs` and `rd.rs` for the MKDIR and RMDIR aliases. Use `mod.rs` for top-level area directories and keep a command’s private child modules beside its handler. A Rust keyword takes the `_command` suffix, as in `type_command.rs` and `where_command.rs`. Shared modules name the responsibility they own, such as `program_lookup.rs` or `statement_scan.rs`. In the conformance tools, use `candidate` for Batchnix, `reference` for stock Windows, and `expected` and `observed` for values under comparison. [Rust API naming guidelines](https://rust-lang.github.io/api-guidelines/naming.html) · [PEP 8](https://peps.python.org/pep-0008/#naming-conventions)

## Comments

Add comments wherever a maintainer would otherwise need to reconstruct a decision from another module, a test, or stock Windows behavior. In longer routines, mark the boundaries between phases when their order or shared state matters. Explain caller contracts, compatibility rules, invariants, and deliberate tradeoffs. Give each module a short description when its name leaves the boundary unclear. Leave straightforward code to speak for itself.

Use one to three lines for a local explanation. Give a longer explanation when an algorithm needs an example or proof of an invariant. Use a nearby `SAFETY` comment for every unsafe block and identify what makes its handles, pointers, lifetimes, or other preconditions valid at that call site.

When a Windows behavior is surprising, point to the conformance case or probe that establishes it. Keep build-specific evidence in the test data. In fixtures, explain what the setup isolates. Put commentary beside fingerprinted fixture sources or hooks, outside the hashed text.

## Public documentation

Describe current behavior, limitations and reproducible examples. Keep development history, internal performance targets and details of individual test systems out of the guides. Use example paths and hostnames that readers can replace with their own.

## Test layout

Rust unit and integration tests exercise interpreter invariants and Batchnix-specific behavior. The Python conformance runner owns the stock Windows comparison. The terminal scenarios share a transcript reader and use separate POSIX PTY and Windows ConPTY transports. See the [test maintainer guide](../tests/README.md) for case layout, reference provenance, and CI.
