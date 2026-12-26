# Windows compatibility

Batchnix runs Windows CMD scripts on Linux, macOS, and Windows. Use `HELP` to list commands and `command /?` for switches and platform restrictions. [Microsoft CMD reference](https://learn.microsoft.com/en-us/windows-server/administration/windows-commands/cmd)

## Built-in commands

| Commands | Purpose |
| --- | --- |
| `CALL`, `EXIT`, `FOR`, `GOTO`, `IF`, `REM`, `SHIFT` | Control execution and process batch arguments. |
| `PATH`, `SET`, `SETLOCAL`, `ENDLOCAL` | Read, change, and scope environment variables and interpreter modes. |
| `CD` (`CHDIR`), `PUSHD`, `POPD` | Change directories and manage the directory stack. |
| `COPY`, `DEL` (`ERASE`), `DIR`, `MD` (`MKDIR`), `MKLINK`, `MOVE`, `RD` (`RMDIR`), `REN` (`RENAME`), `TYPE` | List, display, and manage files and directories. |
| `CLS`, `COLOR`, `TITLE`, `ECHO`, `HELP`, `PAUSE`, `PROMPT`, `VER` | Display output, configure the prompt, and interact with the console. |
| `DATE`, `TIME` | Display the local date and time with `/T` or prompt for input. Batchnix never changes the system clock. |
| `VERIFY`, `BREAK` | VERIFY enables byte verification for binary COPY. BREAK accepts legacy DOS syntax and leaves Ctrl+C handling unchanged. |
| `START` | Launch a program, command, or batch file. |

## Bundled companion commands

| Commands | Purpose |
| --- | --- |
| `DOSKEY` | Define prompt macros and inspect interactive history. |
| `SUBST`, `REPLACE` | Associate a drive with a directory or replace files by name. |
| `CHCP`, `CHOICE`, `TIMEOUT` | Manage console code-page state, select an option, or wait. |
| `COMP`, `FC`, `FIND`, `FINDSTR`, `MORE`, `SORT` | Compare, search, page, and sort text or files. |
| `ATTRIB` | Display and change DOS file attributes. |
| `FORFILES`, `ROBOCOPY`, `TREE`, `WHERE`, `XCOPY` | Select files, replicate trees, display directories, locate commands, and copy files or trees. |

Other programs, such as `REG`, must be installed on the host and available through native program lookup. Linux and macOS also support [configured executable fallbacks](usage.md#native-executable-mappings) for names such as `curl.exe`.

## Compact switches

A switch can follow a command name directly, as in `dir/w`, `set/a n=12/3`, and `findstr/i "word" file.txt`. A second slash depends on the command. For example, `dir/b/a-d/o:n` and `xcopy/l/y` accept adjacent switches. Use separate switches for commands such as `find /i /n` and `robocopy /l /njh /njs`. Keep the space after `IF` and `FOR`.

On Unix, an existing program or batch file at a relative path such as `dir/w` takes precedence. Use `dir /w` to request the built-in command, or `./dir/w` to request the program. Keep spaces between switches and filenames. For example, `del /q/tmp` does not name `/tmp`. Once a switch group starts, a slash introduces the next switch.

Relative paths such as `src/a` stay intact. For absolute Unix paths, Batchnix checks the first component so that `/tmp/new/file` can be a destination even before `new` exists. If a group such as `/s/q` could name a path under an existing `/s` directory, use `/s /q` to request both switches. A bare letter such as `/q` still denotes a switch. Use `/./q` for a file named `q` in the root directory. The same `/./` prefix disambiguates paths whose first component does not exist.

**ROBOCOPY** requires a space between switches. Use `/L /R:0` for a dry run. Batchnix rejects `/L/R:0` with exit code 16 before copying, moving, or deleting files, even after `/XF` or `/XD`. Windows can treat the joined text as an exclusion and proceed with a live operation. Use `/./l/` for a Unix directory that would conflict with `/L/`. Slashes in a value such as `/LOG:/tmp/copy.log` belong to the path.

**COPY** uses the first letter of a run such as `/BZZ`, which selects binary mode. Use `/B/Z` to request both switches. Give `/Y` and `/-Y` their own slash and keep them separate from following letters. Batchnix rejects unknown letters in a group such as `/Y/nope` before writing. Windows can still copy files in this case. On Unix, `/N` keeps the original filename and `/D` copies ordinary file contents. Neither option creates a short alias or decrypts Windows EFS data.

**XCOPY** accepts groups of single-letter switches. For example, `/LQY` means `/L /Q /Y`. A typo can select valid options, including `/P` (prompt) in `/nope`. In `/l/foo`, the second `o` triggers `Invalid switch - /o`. Multiple errors in a group can produce `Invalid number of parameters`. Both errors return exit code 4 before copying. Use a space after an exclusion filename, as in `/EXCLUDE:/tmp/skip.txt /L`. Batchnix treats every slash in the value as part of the path.

With a directory destination, `XCOPY /S` and `XCOPY /E` look for a literal source filename in the source directory and its subdirectories. The file must exist at the top level. A destination such as `dst\renamed.txt*` renames each match within its own subdirectory. When the destination is an existing file without a trailing `*`, Batchnix copies only the top-level file. Windows can overwrite that file repeatedly with nested matches.

**MOVE** accepts one leading `/Y` or `/-Y` switch. A second switch or one after the source causes a syntax error before any files move. A switch on the command line overrides the default from `COPYCMD`.

## Batch language

Batchnix implements parenthesized blocks, caret continuations, command chains, pipes, and ordered shell redirection for descriptors 0–9. It supports percent and delayed expansion, replacement and slicing, batch arguments, and `FOR /D`, `/R`, `/L`, and `/F`. [Microsoft FOR reference](https://learn.microsoft.com/en-us/windows-server/administration/windows-commands/for)

| Area | Behavior to account for |
| --- | --- |
| Command echo | Batchnix formats command chains, nested blocks, IF branches and redirections. FOR echoes the body again with each iteration’s values. Whitespace and unusual escaping can still differ from CMD. Use `@ECHO OFF` to compare script output alone. |
| Redirection | Native child processes receive descriptors 0–2. Extra descriptors such as `3>log.txt` work for shell redirections and descriptor duplication such as `2>&3`. |
| Startup | `/D` skips [interactive startup scripts](usage.md#interactive-startup). Batchnix does not run Windows registry AutoRun commands. Pass a single command argument to `/C` or `/K`. `/S` strips outer quotes from that command. Without `/S`, a quoted executable name containing spaces can keep its quotes. The CLI also accepts a quoted explicit program path followed by quoted arguments. `/T:bf` sets terminal colors and `/F:ON` or `/F:OFF` controls Tab completion. |
| Dynamic variables | With command extensions enabled, Batchnix provides `CD`, `CMDCMDLINE`, `CMDEXTVERSION`, `DATE`, `ERRORLEVEL`, `RANDOM`, and `TIME`. An environment variable of the same name takes precedence. `DATE` uses English weekday names and month/day/year order. `CMDCMDLINE` reconstructs the invocation from arguments on Linux and macOS. |
| File modifiers | `%~a` uses Windows attributes on Windows and Unix file metadata and stored DOS flags on Linux and macOS. `%~t` reports local last-write time in month/day/year and 12-hour format. `%~s` uses filesystem-provided Windows short names, falling back to long names. Linux and macOS use long names. |

Batchnix supports 64 simultaneous batch frames, including the initial script. Calling a subroutine or another script with `CALL` creates a frame. Starting another script without `CALL` replaces the current frame and keeps its redirections.

Plain `FOR` splits unquoted lists at whitespace, commas, semicolons and equals signs. It preserves quotes around literal values. Use `%%~I` to remove the quotes. `FOR /R` reads each directory when traversal reaches it. Its root uses percent expansion, so a literal `!root!` in that position does not select the delayed variable. A missing root produces no iterations.

Environment variable names are case-insensitive. SET preserves an existing spelling until the variable is deleted. If the host supplies multiple spellings, Batchnix prefers uppercase and otherwise uses the first spelling in lexical order.

## Files and utilities

- Windows DOS-style searches can match filesystem-provided 8.3 names. Linux and macOS use a portable wildcard matcher. Map Windows drive letters to local absolute directories with [`--drive`](usage.md#drive-mapping-and-external-programs). UNC paths require Windows. `PUSHD` does not allocate temporary drive letters for UNC shares.
- `DIR /W` fills rows across the terminal. `DIR /D` fills columns from top to bottom. Both use the longest name in the listing to size every column. Redirected and piped listings use an 80-character line width.
- `DIR /R` lists alternate data streams on Windows. `DIR /X` displays short names on Windows. Bare listings (`/B`) accept `/X` on either host and omit the short-name column. XCOPY archive selection (`/A`, `/M`) uses the same flags as ATTRIB. Security copying (`/O`, `/X`) requires Windows. COPY `/D` and XCOPY `/G` for decrypted copies, `/Z` for restartable transfers, and XCOPY `/COMPRESS` depend on Windows and filesystem support.
- FINDSTR uses the Windows byte-pattern dialect. Case folding with `/I` and character-class ranges use OEM code page 437, even after a script changes its active console code page.
- SORT defaults to Windows en-US ordering for OEM code page 437. Use `/L C` for byte ordering. An explicit `/M` can return insufficient memory before writing output. With `/M` omitted, SORT can merge sorted runs using temporary disk space.

SUBST creates shell-local drives. A mapping survives POPD. Remove it with `SUBST Q: /D` after leaving the drive and unwinding any saved locations on it. Native programs and separate Windows processes cannot see these mappings. REPLACE searches the destination tree with `/S`. It skips links at the destination and stages replacements beside each target. Use `/A` to add missing files only.

Mapped drive components use case-insensitive lookup. An exact spelling wins when two host entries differ only by case. An ambiguous spelling produces a resolution error. Ordinary Unix paths follow host rules, although individual commands can use DOS wildcard and case matching. Parent components stop at the mapped root. Mappings provide path translation only. Host absolute paths, links and native programs can access locations outside the mapping.

`COPY /B first+second first` stages the combined data before replacing `first`. Batchnix rejects concatenation when the destination is a different hard link or symbolic link to an input, or when the same symbolic link names both input and output.

`MOVE` uses a native rename when possible. Across filesystems it stages files, links and directory trees beside the destination before removing verified source entries. A directory requires a new destination name. Links are copied without following them, and hard links within the tree are preserved. Special files and nested volumes stop the copy. Unix permissions, stored DOS flags and modification times are copied for ordinary files and directories. Extended attributes and other filesystem-specific metadata may be lost. If source cleanup fails, both entries may remain.

### COMP

COMP compares bytes and reports up to ten differences per pair. With `/M`, it finishes without prompting for another comparison. It returns 0 for equal files, 1 for differences, and 2 for invalid arguments or an incomplete comparison. It supports DOS wildcard pairing and directory operands. `/N=number` compares a prefix measured in carriage returns, like stock COMP. `/A` uses the active console output code page on Windows and the system ANSI page for redirected character diagnostics. On Unix it uses OEM 437 and redirects these diagnostics as Windows-1252. [Microsoft COMP reference](https://learn.microsoft.com/en-us/windows-server/administration/windows-commands/comp)

### ATTRIB

On Windows, ATTRIB uses native file attributes. On Linux and macOS, Batchnix shares read-only, hidden, system and archive flags with Samba through the `user.DOSATTRIB` extended attribute. This works on files accessed locally and shared by a Samba server with [`store dos attributes`](https://www.samba.org/samba/docs/current/man-html/smb.conf.5.html#STOREDOSATTRIBUTES) enabled. An SMB client mount may not expose the server’s extended attributes.

| Attribute | Unix behavior |
| --- | --- |
| File `R` | Batchnix treats a file as read-only if Samba’s flag is set or the owner write bit is clear. `+R` also removes owner write permission and `-R` restores it. Group and other permissions are preserved. |
| Directory `R` | Stored in Samba’s record. Directory permissions and child access stay unchanged. |
| `H` | ATTRIB treats a leading dot as hidden by default. `+H` and `-H` change visibility without renaming the file. DIR uses the stored hidden flag. Samba’s own dotfile settings can affect what SMB clients see. |
| `A`, `S` | Stored in Samba’s record. COPY, XCOPY, REPLACE and shell output redirection can set the archive flag. Other Unix programs may leave it unchanged. Use `ATTRIB +A` to mark existing inputs. |
| `O`, `I`, `X`, `P`, `U` | Stored locally in `user.batchnix.extra`, along with the temporary flag and explicit visibility of dotfiles. Offline and pinning flags do not move file data. |

Clearing `R` over SMB cannot guarantee that the Unix owner can write the file. If the server denies the change or the owner write bit remains clear, run `ATTRIB -R` locally as the owner.

Batchnix creates Samba version 5 records and updates versions 4 and 5 without replacing stored timestamps. It refuses to rewrite unknown or malformed records. Filesystems without writable extended attributes cannot store these flags, though file read-only permissions can still work.

`/L` selects the link itself. Linux generally rejects user extended attributes on symbolic links, and Unix cannot change symlink permissions. Integrity (`V`) and SMR blob (`B`) changes are unavailable. [Microsoft ATTRIB reference](https://learn.microsoft.com/en-us/windows-server/administration/windows-commands/attrib) · [WSL file permissions](https://learn.microsoft.com/en-us/windows/wsl/file-permissions)

### MKLINK

MKLINK creates file and directory symbolic links and hard links. Relative symbolic targets are resolved from the link's containing directory. `/J` resolves the target from CMD's current directory and creates a native directory junction on Windows. On Linux and macOS it creates an absolute symbolic link. Unix uses the same symlink type for files and directories. A hard link requires an existing file on the same filesystem. Windows can require Developer Mode or the symbolic-link privilege for ordinary symbolic links. [Microsoft MKLINK reference](https://learn.microsoft.com/en-us/windows-server/administration/windows-commands/mklink) · [Microsoft mount-point data format](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-fscc/ca069dad-ed16-42aa-b057-b6b207f447cc)

## Encoding and console

Scripts default to UTF-8 and accept LF or CRLF. Use [`--encoding`](usage.md#script-encodings) to read scripts in another encoding. By default, `FOR /F` reads UTF-8 files and falls back to OEM 437 for invalid UTF-8 lines. After CHCP selects a page, file input uses that page.

Shell-generated pipe and file lines use CRLF. Inherited output normally uses the host line ending. After an explicit CHCP selection, redirected shell text uses that page and CRLF unless overridden by `/U`. `/A` writes redirected shell text and diagnostics using the active page, initially 437. `/U` writes them as UTF-16LE without a byte-order mark. These switches leave terminal output in the host encoding. With `/U`, TYPE decodes byte files using the active page and recognizes UTF-16LE files with a byte-order mark. Pipeline stages, nested CMD, and companion commands use their own output settings.

On Windows, CHCP queries and changes the native console code page. On Linux and macOS, CHCP selects an encoding for shell conversions, COMP character output, FINDSTR command patterns and ROBOCOPY reports. See `CHCP /?` for the supported pages. The terminal retains its host encoding. `PROMPT $V` displays the Batchnix version. `PROMPT $M` does not display a remote-drive name. An interactive interrupt returns Batchnix to its prompt with status 130.

DOSKEY expands the first word at an interactive prompt once. It leaves batch scripts and redirected command input alone. A leading space bypasses expansion. For example, `doskey show=type $1$Techo done` defines two commands. `doskey show=` removes the macro. Macros and history belong to the interpreter. Only the CMD macro table is supported.

## START

START can launch native programs, Batchnix commands, and batch files. `/D` sets the child’s working directory, `/I` uses the startup environment, and `/WAIT` sets `ERRORLEVEL` to the child's exit status. A successful asynchronous launch preserves `ERRORLEVEL`.

On Windows, START can open a new console and set the child’s process priority class. On Linux and macOS, START reuses the terminal or redirected streams and host scheduling defaults. START uses the default window title and presentation. Processor affinity, processor selection, and document, directory, and URL associations are unavailable. For a persistent child shell, use `START "" cmd /K command`. When a child from `START /B /WAIT` stays open after running a batch file, use `EXIT` to return a status or send EOF to return 0.

## ROBOCOPY

Bare `ROBOCOPY` and `ROBOCOPY.EXE` use the bundled command under the normal companion lookup rules. On Windows, use an explicit path such as `"%SystemRoot%\System32\robocopy.exe"` to select the stock utility.

| Area | Supported behavior and limits |
| --- | --- |
| Directory copying | Top-level, recursive, empty-directory, depth-limited, incremental, create-only, and list-only transfers. Selection includes file masks, exclusions, size and date filters, and selected source/destination classes. |
| Mirror and move | `/MIR`, `/PURGE`, `/MOV`, and `/MOVE` use file identity and path checks. A directory can be copied or moved into its immediate parent if no output would write back into the source. Batchnix rejects this layout with `/MIR` or `/PURGE` because the source itself would be a deletion candidate. Other overlapping roots are rejected. Purge can remove destination-only links without following them. Type conflicts normally leave the blocker in place. With `/MIR` or `/PURGE`, a selected blocker is reported and removed before a replacement is copied. `/L` skips replication, metadata updates, source removal, and purge. Explicit log and job outputs can still write inside either tree. `/SL` copies symbolic links as links. `/XJ`, `/XJD`, and `/XJF` filter source links. Following links and replicating junctions are limited. |
| Metadata | Data, modification and access times, and host attributes. Windows additionally copies creation time and file alternate data streams, and accepts `/COPY:DATX` to omit those streams. Archive and attribute filters and updates use the host DOS flags or their Unix equivalents. `/SEC` and `/COPY:S` request discretionary ACLs. `/DCOPY:E` copies directory extended attributes on a best-effort basis. On Unix it copies `user.*` except `user.DOSATTRIB` and `user.batchnix.extra`. Use `/DCOPY:A` for DOS attributes. NTFS owner and audit data and Windows change-time classification are unavailable. |
| Reporting | Header, file classes, totals and exit bits, plain and Unicode logs, append and tee. Sizes already appear in bytes by default, and `/BYTES` keeps that format. Redirected console text uses code page 437 by default. `/UNICODE` adds an `FF FE` marker and uses LF line endings. It uses the active console output code page on Windows and the shell page on Unix. Use `/UNILOG` for UTF-16LE logs. Detailed progress and ETA, localized formatting, and some diagnostic and size formatting differ from stock. |
| Retry and parallel copy | `/R` and `/W` govern retries for transient failures. `/MT` bounds concurrent transfers within a directory. Each worker retries its own file. Errors and cancellation preserve the source of an incomplete move. |
| Jobs | `/JOB` and `/SAVE` read and write `.RCJ` files for supported options, and `/QUIT` processes arguments without running the copy. Command-line operands override job defaults. Legacy job text uses the native console code page on Windows and the shell page on Unix, with 1252 used for legacy jobs under UTF-8. |
| Names | `/FAT` uses short names supplied by Windows where available. Otherwise Batchnix generates deterministic 8.3 aliases per directory. These may differ from NTFS and can change when colliding names are added or removed. Preview with `/L` before moving or mirroring. `/256` checks resolved host paths against legacy limits of 248 UTF-16 units for directories and 260 for files, including the terminator. |
| Scheduling | `/RH:hhmm-hhmm` waits for a local time window before scanning. The window can cross midnight. `/PF` repeats the check before each file attempt. `/L` and `/QUIT` skip waiting. `/IPG:n` waits n milliseconds between 64 KiB chunks and is incompatible with `/MT`. Host buffering and network packet sizes can change actual throughput. |
| Restartable copying | `/Z` saves incomplete file data in a private `.batchnix-z-*` directory beside the destination. Run the same command with `/Z` to resume. Batchnix rereads and compares the saved prefix before appending, restarting if it differs. The old destination remains available until the completed copy is installed. Windows ROBOCOPY and Batchnix cannot resume each other’s partial files. Checking the prefix reads it again from the source, including over a network. To abandon a transfer, stop all writers before removing its checkpoint directory. |
| Low free space | `/LFSM` reserves 10% of the destination volume. `/LFSM:n` accepts bytes, K/M/G (powers of 1024) or a percentage. Before each data copy Batchnix waits until the new file fits above the floor. The previous destination still occupies space. In a batch file double the percent sign, as in `/LFSM:15%%`. An unattainable floor waits until interrupted. `/L` never waits. It cannot be combined with `/MT` or `/Z`. |
| Advanced modes | Backup mode, EFS raw mode, explicit sparse or block-cloning controls, SMB offload and compression, monitoring, registry defaults, and bandwidth targets are unavailable. An unsupported switch fails before file replication begins. |

When ROBOCOPY scans a directory present in both trees, a destination-only subdirectory excluded by `/XD` can still count as an extra. It is preserved during purge, and verbose output labels it `*named dir`.

**Purge scope matters.** In a directory present on both sides, `/XF` protects matching destination-only files even with `/X`. They can still count as extras. Once `/MIR` or `/PURGE` selects an entire destination-only directory, it removes the subtree, including descendants matching `/XF` or `/XD`. Exclude the destination-only directory itself with `/XD` to preserve it. Preview with `/L` before purging.

**Move can remove data without copying it.** `/MOV /NOCOPY` and `/MOV /COPY:X` can delete a selected source file even when the existing destination has different contents. Use a data copy mask such as `/COPY:DAT` for a normal move.

During a direct copy to a new file on Windows, the name can appear in a directory listing before the data is ready. Both Batchnix and stock ROBOCOPY return a sharing violation (Windows error 32) if a reader tries to open the file while it is being written. Batchnix uses delete-on-close to discard incomplete direct copies. For replacements, it writes a temporary file first so the old contents survive a failed transfer.

An interactive Ctrl+C stops scheduling new transfers, interrupts retry waits and cancels remaining purge work. Workers finish unwinding before the prompt returns with status 130. Previously completed transfers and removals remain in effect.

`/MOV` and `/MOVE` remove selected source files after the requested operation succeeds, including metadata-only updates and `/CREATE`, as on stock Windows. Windows removes the verified source by handle. Unix checks the identity immediately before unlinking the pathname, so concurrent pathname changes can still race that check.

The unsupported stock option families include `/B`, `/ZB`, `/J`, `/EFSRAW`, `/COPYALL`, `/COPY:O`, `/COPY:U`, `/IM`, `/SJ`, `/NOOFFLOAD`, `/COMPRESS`, `/SPARSE`, `/NOCLONE`, `/IO*:`, `/THRESHOLD:`, `/MON:`, `/MOT:`, `/REG`, `/TBD`, and `/ETA`.

See the [ROBOCOPY test instructions](../tests/README.md#robocopy) for candidate and reference runs.
