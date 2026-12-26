//! ROBOCOPY console output, job logs, and counters.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::options::{ParseError, Recursion, Request};
use super::plan::{Class, Entry};
use crate::calendar::{self, DateTime, FileTime};
use crate::io::Streams;
use crate::shell::Shell;

const BANNER: &str =
    "-------------------------------------------------------------------------------";
const DIVIDER: &str =
    "------------------------------------------------------------------------------";

pub(super) fn parse_error(streams: &mut Streams, error: ParseError) -> io::Result<()> {
    let (index, argument) = match error {
        ParseError::Message(message) => {
            return streams.write_stdout_line(&format!("ERROR : {message}"));
        }
        ParseError::InvalidParameter { index, argument } => (index, argument),
    };
    streams.write_stdout_line("")?;
    streams.write_stdout_line(&format!(
        "ERROR : Invalid Parameter #{index} : \"{argument}\""
    ))?;
    for line in [
        "",
        "       Simple Usage :: ROBOCOPY source destination /MIR",
        "",
        "             source :: Source Directory (drive:\\path or \\\\server\\share\\path).",
        "        destination :: Destination Dir  (drive:\\path or \\\\server\\share\\path).",
        "               /MIR :: Mirror a complete directory tree.",
        "",
        "    For more usage information run ROBOCOPY /?",
        "",
        "                                                          ",
        "****  /MIR can DELETE files as well as copy them !",
    ] {
        streams.write_stdout_line(line)?;
    }
    Ok(())
}

pub(super) struct Report<'a> {
    streams: &'a mut Streams,
    log: Option<LogOutput>,
    console: bool,
    unicode: bool,
    #[cfg(windows)]
    unicode_code_page: Option<u32>,
    unicode_log: bool,
    started: Instant,
    pub(super) directories: Counts,
    pub(super) files: Counts,
    pub(super) bytes: Counts,
}

struct LogOutput {
    file: File,
    path: PathBuf,
    initial_len: u64,
}

#[derive(Default)]
pub(super) struct Counts {
    pub(super) total: u64,
    pub(super) copied: u64,
    pub(super) skipped: u64,
    pub(super) mismatch: u64,
    pub(super) failed: u64,
    pub(super) extras: u64,
}

impl Counts {
    pub(super) fn row(&self) -> String {
        format!(
            "{:>10}{:>10}{:>10}{:>10}{:>10}{:>10}",
            self.total, self.copied, self.skipped, self.mismatch, self.failed, self.extras
        )
    }
}

impl<'a> Report<'a> {
    pub(super) fn new(
        shell: &Shell,
        streams: &'a mut Streams,
        request: &Request,
    ) -> io::Result<Self> {
        let log = request
            .log
            .as_ref()
            .map(|log| {
                let path = shell.paths.resolve_path(&log.path)?;
                streams.write_stdout_line("")?;
                streams.write_stdout_line(&format!(" Log File : {}", path.display()))?;
                let mut file = OpenOptions::new()
                    .create(true)
                    .write(true)
                    .truncate(!log.append)
                    .append(log.append)
                    .open(&path)?;
                // The log itself may appear as a destination-only file. Report
                // its size at startup so writing the log doesn't change the totals.
                let initial_len = file.metadata()?.len();
                if log.unicode && initial_len == 0 {
                    file.write_all(&[0xff, 0xfe])?;
                }
                Ok::<_, io::Error>(LogOutput {
                    file,
                    path: path.canonicalize()?,
                    initial_len,
                })
            })
            .transpose()?;
        let unicode = request.flag("/UNICODE");
        let report = Self {
            streams,
            console: log.is_none() || request.flag("/TEE"),
            unicode,
            #[cfg(windows)]
            unicode_code_page: unicode
                .then(crate::platform::code_page::console_output_code_page)
                .flatten(),
            unicode_log: request.log.as_ref().is_some_and(|log| log.unicode),
            log,
            started: Instant::now(),
            directories: Counts::default(),
            files: Counts::default(),
            bytes: Counts::default(),
        };
        // With /UNICODE, redirected output starts with a byte order mark
        // but the text still uses the active code page. /UNILOG separately
        // controls whether the log file uses UTF-16LE.
        if report.unicode && report.console && !report.streams.stdout().is_terminal() {
            report.streams.stdout_mut().write_all(&[0xff, 0xfe])?;
        }
        Ok(report)
    }

    pub(super) fn log_path(&self) -> Option<&Path> {
        self.log.as_ref().map(|log| log.path.as_path())
    }

    pub(super) fn log_initial_len(&self, entry: &Path) -> Option<u64> {
        self.log.as_ref().and_then(|log| {
            (entry.canonicalize().ok().as_ref() == Some(&log.path)).then_some(log.initial_len)
        })
    }

    pub(super) fn line(&mut self, line: &str) -> io::Result<()> {
        if let Some(log) = &mut self.log {
            write_line(
                &mut log.file,
                line,
                self.unicode_log,
                self.streams.code_page,
            )?;
        }
        if self.console {
            self.console_line(line)?;
        }
        Ok(())
    }

    fn console_line(&mut self, line: &str) -> io::Result<()> {
        if self.streams.stdout().is_terminal() {
            return self.streams.write_stdout_line(line);
        }
        let page = self.streams.code_page;
        let stream = self.streams.stdout_mut();
        #[cfg(windows)]
        if let Some(page) = self.unicode_code_page {
            let encoded = crate::platform::code_page::encode_lossy(line, page)?;
            stream.write_all(&encoded)?;
            return stream.write_all(b"\n");
        }
        let encoded = crate::io::encoding::encode(page, line);
        stream.write_all(&encoded)?;
        if self.unicode {
            stream.write_all(b"\n")
        } else if line.ends_with('\r') {
            // Stock diagnostics retain the CR from the system message before the record ending.
            stream.write_all(b"\r\n")
        } else {
            stream.write_line_ending()
        }
    }

    pub(super) fn header(
        &mut self,
        request: &Request,
        source: &Path,
        destination: &Path,
    ) -> io::Result<()> {
        self.line("")?;
        if request.flag("/NJH") && !request.flag("/QUIT") {
            return Ok(());
        }
        self.line(BANNER)?;
        self.line(
            "   ROBOCOPY     ::     Robust File Copy for Windows                              ",
        )?;
        self.line(BANNER)?;
        self.line("")?;
        self.line(&format!("  Started : {}", date(calendar::now())))?;
        let separator = if request.flag("/QUIT") { '-' } else { ':' };
        self.line(&format!("   Source {separator} {}", path(source, true)))?;
        self.line(&format!(
            "     Dest {separator} {}",
            path(destination, true)
        ))?;
        self.line("")?;
        for (index, mask) in request.masks.iter().enumerate() {
            let label = if index == 0 { "    Files : " } else { "\t    " };
            self.line(&format!("{label}{}", mask.text()))?;
        }
        self.line("\t    ")?;
        self.masks("Exc Dirs", &request.exclude_dirs)?;
        self.masks("Exc Files", &request.exclude_files)?;
        self.line(&format!("  Options : {} ", option_line(request)))?;
        self.line("")?;
        self.line(DIVIDER)?;
        self.line("")
    }

    fn masks(&mut self, label: &str, masks: &[crate::filesystem::PathPattern]) -> io::Result<()> {
        for (index, mask) in masks.iter().enumerate() {
            if index == 0 {
                self.line(&format!("{label:>9} : {}", mask.text()))?;
            } else {
                self.line(&format!("\t    {}", mask.text()))?;
            }
        }
        if !masks.is_empty() {
            self.line("\t    ")?;
        }
        Ok(())
    }

    pub(super) fn directory(
        &mut self,
        request: &Request,
        entry: &Path,
        exists: bool,
        count: usize,
    ) -> io::Result<()> {
        if request.flag("/NDL") || request.threads.is_some() {
            return Ok(());
        }
        let prefix = if request.flag("/NC") {
            ""
        } else if exists {
            "            "
        } else {
            "  New Dir   "
        };
        let count = if request.flag("/NS") {
            String::new()
        } else {
            format!("{count:>8}")
        };
        self.line(&format!("\t{prefix}{count}\t{}", path(entry, true)))
    }

    pub(super) fn file(
        &mut self,
        request: &Request,
        class: Class,
        entry: &Entry,
    ) -> io::Result<()> {
        self.file_row(request, class, entry, "")
    }

    pub(super) fn file_progress(
        &mut self,
        request: &Request,
        class: Class,
        entry: &Entry,
    ) -> io::Result<()> {
        let progress = if request.threads.is_some() {
            "\r  0%  \r100%  "
        } else {
            "\r100%  "
        };
        self.file_row(request, class, entry, progress)
    }

    fn file_row(
        &mut self,
        request: &Request,
        class: Class,
        entry: &Entry,
        progress: &str,
    ) -> io::Result<()> {
        if request.flag("/NFL") && !(request.purge && class == Class::Extra) {
            return Ok(());
        }
        let label = if request.flag("/NC") {
            "  ".to_owned()
        } else if class == Class::Extra {
            "  *EXTRA File ".to_owned()
        } else {
            format!("{:>12}  ", class.label())
        };
        let size = if request.flag("/NS") {
            String::new()
        } else {
            let size = if class == Class::Extra {
                self.log_initial_len(&entry.path)
                    .unwrap_or_else(|| entry.len())
            } else {
                entry.len()
            };
            format!("{size:>8}")
        };
        let full = request.flag("/FP")
            || request.flag("/NDL")
            || request.threads.is_some()
            || class == Class::Extra;
        let name = if full {
            path(&entry.path, false)
        } else {
            entry
                .path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        };
        let timestamp = if request.flag("/TS") {
            let modified = calendar::local(entry.metadata.modified()?)?;
            format!(" {}\t", modified.timestamp())
        } else {
            String::new()
        };
        self.line(&format!("\t{label}\t\t{size}\t{timestamp}{name}{progress}"))
    }

    pub(super) fn mismatch(&mut self, entry: &Entry) -> io::Result<()> {
        if entry.metadata.is_dir() {
            self.line(&format!(
                "\t*MISMATCH         -1\t{}",
                path(&entry.path, true)
            ))
        } else {
            self.line(&format!(
                "\t  *MISMATCH   \t\t{:>8}\t{}",
                entry.len(),
                path(&entry.path, false)
            ))
        }
    }

    pub(super) fn directory_blocker(&mut self, operation: &str, entry: &Path) -> io::Result<()> {
        self.blocker_error(
            operation,
            entry,
            true,
            267,
            "The directory name is invalid.",
        )
    }

    pub(super) fn file_blocker(&mut self, entry: &Path) -> io::Result<()> {
        self.blocker_error("Copying File", entry, false, 5, "Access is denied.")
    }

    pub(super) fn log_delete_blocked(&mut self, entry: &Path) -> io::Result<()> {
        self.blocker_error(
            "Deleting Extra File",
            entry,
            false,
            32,
            "The process cannot access the file because it is being used by another process.",
        )
    }

    fn blocker_error(
        &mut self,
        operation: &str,
        entry: &Path,
        directory: bool,
        code: u32,
        message: &str,
    ) -> io::Result<()> {
        let now = FileTime::from(calendar::now()).timestamp();
        self.line(&format!(
            "{now} ERROR {code} (0x{code:08X}) {operation} {}",
            path(entry, directory)
        ))?;
        self.line(&format!("{message}\r"))?;
        self.line("")
    }

    pub(super) fn extra_directory(&mut self, entry: &Path) -> io::Result<()> {
        self.line(&format!("\t*EXTRA Dir        -1\t{}", path(entry, true)))
    }

    pub(super) fn excluded_extra_directory(
        &mut self,
        request: &Request,
        entry: &Path,
    ) -> io::Result<()> {
        let label = if request.flag("/NC") {
            ""
        } else {
            "  *named dir"
        };
        let size = if request.flag("/NS") { "" } else { "      -1" };
        self.line(&format!("\t{label}{size}\t{}", path(entry, true)))
    }

    pub(super) fn summary(&mut self, request: &Request) -> io::Result<()> {
        if request.flag("/NJS") {
            return Ok(());
        }
        let elapsed = self.started.elapsed();
        self.line("")?;
        self.line(DIVIDER)?;
        self.line("")?;
        self.line("               Total    Copied   Skipped  Mismatch    FAILED    Extras")?;
        self.line(&format!("    Dirs :{}", self.directories.row()))?;
        self.line(&format!("   Files :{}", self.files.row()))?;
        self.line(&format!("   Bytes :{}", self.bytes.row()))?;
        self.line(&format!(
            "   Times :{:>10}{:>10}                      {:>9}{:>10}",
            duration(elapsed),
            duration(elapsed),
            duration(Duration::ZERO),
            duration(Duration::ZERO)
        ))?;
        if self.bytes.copied != 0 && !request.flag("/L") && !request.flag("/CREATE") {
            let bytes_per_second = self.bytes.copied as f64 / elapsed.as_secs_f64().max(0.001);
            self.line("")?;
            self.line("")?;
            self.line(&format!("   Speed : {:>19.0} Bytes/sec.", bytes_per_second))?;
            self.line(&format!(
                "   Speed : {:>19.3} MegaBytes/min.",
                bytes_per_second * 60.0 / 1_048_576.0
            ))?;
        }
        self.line(&format!("   Ended : {}", date(calendar::now())))?;
        self.line("")
    }
}

fn option_line(request: &Request) -> String {
    let mut values = Vec::new();
    if request.masks.len() == 1 && request.masks[0].text() == "*.*" {
        values.push("*.*".to_owned());
    }
    for flag in [
        "/X", "/V", "/TS", "/FP", "/BYTES", "/NS", "/NC", "/NDL", "/NFL", "/NJH", "/NJS", "/L",
        "/256", "/FAT",
    ] {
        if request.flag(flag) {
            values.push(flag.into());
        }
    }
    match request.recursion {
        Recursion::Root => {}
        Recursion::NonEmpty => values.push("/S".into()),
        Recursion::All => values.extend(["/S".into(), "/E".into()]),
    }
    values.push(format!("/DCOPY:{}", metadata_flags(&request.dir_metadata)));
    values.push(format!("/COPY:{}", metadata_flags(&request.file_metadata)));
    if request.flag("/Z") {
        values.push("/Z".into());
    }
    if request.floor.is_some() {
        values.push("/LFSM".into());
    }
    if let Some(hours) = &request.hours {
        values.push(hours.option());
    }
    if request.flag("/PF") {
        values.push("/PF".into());
    }
    if let Some(gap) = request.gap_ms {
        values.push(format!("/IPG:{gap}"));
    }
    if request.flag("/NP") {
        values.push("/NP".into());
    }
    values.push(format!("/R:{}", request.retries));
    values.push(format!("/W:{}", request.wait));
    values.join(" ")
}

fn metadata_flags(metadata: &super::options::Metadata) -> String {
    [
        (metadata.data, 'D'),
        (metadata.attributes, 'A'),
        (metadata.times, 'T'),
        (metadata.extended, 'E'),
        (metadata.skip_streams, 'X'),
        (metadata.security, 'S'),
    ]
    .into_iter()
    .filter_map(|(enabled, letter)| enabled.then_some(letter))
    .collect()
}

fn write_line(output: &mut impl Write, line: &str, unicode: bool, page: u16) -> io::Result<()> {
    if unicode {
        for character in line.encode_utf16().chain([13, 10]) {
            output.write_all(&character.to_le_bytes())?;
        }
    } else {
        let encoded = crate::io::encoding::encode(page, line);
        output.write_all(&encoded)?;
        output.write_all(b"\r\n")?;
    }
    Ok(())
}

fn path(path: &Path, directory: bool) -> String {
    let mut text = path.to_string_lossy().into_owned();
    if directory && !text.is_empty() && !text.ends_with(std::path::MAIN_SEPARATOR) {
        text.push(std::path::MAIN_SEPARATOR);
    }
    text
}

fn date(time: DateTime) -> String {
    time.strftime("%A, %B %-d, %Y %-I:%M:%S %p").to_string()
}

fn duration(value: Duration) -> String {
    let seconds = value.as_secs();
    format!(
        "{}:{:02}:{:02}",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    )
}
