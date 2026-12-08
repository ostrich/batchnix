# ROBOCOPY compatibility

Batchnix implements ROBOCOPY as a companion command. Its primary reference is Windows 11 build 26300.9974, en-US, with code page 437 and System32 ROBOCOPY file version 10.0.26100.1.

| Area | Supported behavior and limits |
| --- | --- |
| Directory copying | Top-level, recursive, empty-directory, depth-limited, incremental, create-only, and list-only transfers. Selection includes file masks, exclusions, size and date filters, and selected source/destination classes. |
| Mirror and move | `/MIR`, `/PURGE`, `/MOV`, and `/MOVE` use file identity and path checks. Overlapping roots are rejected. Destination links are never traversed for deletion. Symbolic links can be copied as links with `/SL` or excluded with `/XJ`, `/XJD`, or `/XJF`. Following links and replicating junctions are limited. |
| Metadata | Data, modification and access times, and host attributes. Windows additionally copies creation time and file alternate data streams, accepts `/COPY:DATX` to omit those streams, and implements archive and attribute filters and updates. `/SEC` and `/COPY:S` request discretionary ACLs. Unix permissions stand in for basic attributes. Directory extended attributes, NTFS owner and audit data, and Windows change-time classification are unavailable. |
| Reporting | Header, file classes, totals and exit bits, plain and Unicode logs, append and tee. Redirected console output uses code page 437. On the reference build, `/UNICODE` writes a marker and LF line endings to the redirected stream. Use `/UNILOG` for UTF-16LE. Detailed progress and ETA, localized formatting, and some diagnostic and size formatting differ from stock. |
| Retry and parallel copy | `/R` and `/W` govern retries for transient failures. `/MT` bounds concurrent transfers within a directory. Errors and cancellation preserve the source of an incomplete move. |
| Jobs | `/JOB` and `/SAVE` read and write `.RCJ` files for supported options, and `/QUIT` processes arguments without running the copy. Saved files use a minimal layout and may differ in comments and option order. |
| Advanced modes | Backup mode, restartable copies, EFS raw mode, explicit sparse or block-cloning controls, SMB offload and compression, monitoring, run hours, registry defaults, free-space mode, and throttling are unavailable. An unsupported switch fails before file replication begins. |

For a local candidate run, use `python3 tools/test_runner.py candidate --suite robocopy --output target/test-results/robocopy`. On Windows, use `py -3 tools/test_runner.py reference --suite robocopy --output target/test-results/robocopy-reference` to verify the saved stock observations. Windows-only alternate-stream and archive cases run on NTFS. Portable replay also checks directory effects, exact log bytes, and batch exit codes. File-system effects are checked separately from report text.


The unsupported stock option families include `/Z`, `/B`, `/ZB`, `/J`, `/EFSRAW`, `/COPYALL`, `/COPY:O`, `/COPY:U`, `/DCOPY:E`, `/IM`, `/FAT`, `/256`, `/SJ`, `/NOOFFLOAD`, `/COMPRESS`, `/SPARSE`, `/NOCLONE`, `/IO*:`, `/THRESHOLD:`, `/MON:`, `/MOT:`, `/RH:`, `/PF`, `/IPG:`, `/REG`, `/TBD`, `/LFSM`, and `/ETA`.
