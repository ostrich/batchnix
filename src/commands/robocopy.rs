//! Directory replication and reporting for ROBOCOPY.

mod job;
mod options;
mod plan;
mod report;
mod transfer;

use std::fs;
use std::io;
use std::path::Path;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    mpsc,
};
use std::thread;

use self::options::{Move, Recursion, Request};
use self::plan::{Class, Directory, Entry, check_path};
use self::report::Report;
use crate::io::Streams;
use crate::platform::interrupt::InterruptAccess;
use crate::platform::metadata::copy_times;
use crate::shell::{ExecutionResult, Shell};
use crate::syntax::decode_argument_words;

const COPIED: i32 = 1;
const EXTRA: i32 = 2;
const MISMATCH: i32 = 4;
const FAILED: i32 = 8;
const INVALID: i32 = 16;

pub(super) fn run(
    shell: &mut Shell,
    argument_tail: &str,
    streams: &mut Streams,
) -> ExecutionResult {
    let parsed = job::expand(shell, decode_argument_words(argument_tail))
        .map_err(|error| error.to_string())
        .and_then(|(arguments, jobs)| Request::parse(arguments).map(|request| (request, jobs)));
    let (request, jobs) = match parsed {
        Ok(request) => request,
        Err(message) => {
            streams.write_stdout_line(&format!("ERROR : {message}"))?;
            return shell.complete_with_status(INVALID);
        }
    };
    let result = (|| -> io::Result<i32> {
        for path in jobs {
            streams.write_stdout_line("")?;
            streams.write_stdout_line(&format!(" Job File : {}", path.display()))?;
        }
        let resolve = |path: &str| {
            (!path.is_empty())
                .then(|| shell.paths.resolve_path(path))
                .transpose()
        };
        let source = resolve(&request.source)?;
        let destination = resolve(&request.destination)?;
        // Save the resolved request before discovery so /SAVE with /QUIT can write
        // a job without running directory discovery.
        if let Some(name) = &request.save {
            job::save(
                shell,
                &request,
                name,
                source.as_deref(),
                destination.as_deref(),
            )?;
        }
        let source = source.as_deref().unwrap_or(Path::new(""));
        let destination = destination.as_deref().unwrap_or(Path::new(""));
        let mut report = Report::new(shell, streams, &request)?;
        report.header(&request, source, destination)?;
        if request.flag("/QUIT") {
            report.line(" Quitting : /QUIT Specified on Command Line.")?;
            return Ok(0);
        }
        let tree = match Directory::discover(source, destination, &request) {
            Ok(tree) => tree,
            Err(error) => {
                report.line(&format!("ERROR : {error}"))?;
                return Ok(INVALID);
            }
        };
        let mut executor = Executor {
            request: &request,
            report,
            interrupt: shell.interrupt_access(),
            status: 0,
        };
        executor.directory(&tree)?;
        executor.report.summary(&request)?;
        Ok(executor.status)
    })();
    match result {
        Ok(status) => shell.complete_with_status(status),
        Err(error) => {
            streams.write_stderr_line(&format!("ERROR : {error}"))?;
            shell.complete_with_status(FAILED)
        }
    }
}

struct Executor<'a, 'streams> {
    request: &'a Request,
    report: Report<'streams>,
    interrupt: InterruptAccess,
    status: i32,
}

impl Executor<'_, '_> {
    fn listing(&self) -> bool {
        self.request.flag("/L")
    }

    fn directory(&mut self, directory: &Directory) -> io::Result<()> {
        if self.interrupt.requested() {
            self.status |= FAILED;
            return Ok(());
        }
        for failure in &directory.branch_failures {
            self.report.directories.failed += 1;
            self.failure(&failure.path, &failure.error)?;
        }
        if directory.blocked && !self.listing() && directory.create {
            return self.blocked_directory(directory);
        }
        self.report.directories.total += 1;
        if directory.exists {
            self.report.directories.skipped += 1;
        } else if !directory.create {
            self.report.directories.skipped += 1;
            if self.request.moving == Move::Tree && !self.listing() {
                for child in &directory.children {
                    self.directory(child)?;
                }
                self.remove_source_directory(directory)?;
            }
            return Ok(());
        } else {
            if !self.listing() {
                let result = check_path(&directory.destination)
                    .and_then(|()| fs::create_dir_all(&directory.destination));
                if let Err(error) = result {
                    self.report.directories.failed += 1;
                    return self.failure(&directory.destination, &error);
                }
            }
            self.report.directories.copied += 1;
        }
        self.report.directory(
            self.request,
            &directory.source.path,
            directory.exists,
            directory.files.len(),
        )?;

        if !directory.excluded_extra_dirs.is_empty() {
            self.status |= EXTRA;
            self.report.directories.extras += directory.excluded_extra_dirs.len() as u64;
            if self.request.flag("/V") && !self.request.flag("/NDL") {
                for entry in &directory.excluded_extra_dirs {
                    self.report
                        .excluded_extra_directory(self.request, &entry.path)?;
                }
            }
        }
        for extra in directory
            .extras
            .iter()
            .filter(|entry| entry.metadata.is_dir())
        {
            self.extra(extra, false)?;
        }
        for extra in directory
            .extras
            .iter()
            .filter(|entry| !entry.metadata.is_dir())
        {
            self.extra(extra, false)?;
        }
        for conflict in &directory.conflicts {
            if !self.resolve_conflict(conflict)? {
                return Ok(());
            }
        }
        self.files(&directory.files)?;
        for child in &directory.children {
            self.directory(child)?;
        }
        if self.listing() || self.interrupt.requested() {
            return Ok(());
        }
        let result = check_path(&directory.destination).and_then(|()| {
            #[cfg(windows)]
            if self.request.file_metadata.security && (!directory.exists || self.request.mirror) {
                crate::platform::windows_fs::copy_dacl(
                    &directory.source.path,
                    &directory.destination,
                )?;
            }
            transfer::apply_directory_metadata(
                &directory.destination,
                &directory.source.metadata,
                &self.request.dir_metadata,
            )
        });
        if let Err(error) = result {
            self.failure(&directory.destination, &error)?;
        } else if self.request.moving == Move::Tree {
            self.remove_source_directory(directory)?;
        }
        Ok(())
    }

    fn remove_source_directory(&mut self, directory: &Directory) -> io::Result<()> {
        if !self.interrupt.requested()
            && let Err(error) = check_path(&directory.source.path)
                .and_then(|()| fs::remove_dir(&directory.source.path))
            && error.kind() != io::ErrorKind::DirectoryNotEmpty
        {
            self.failure(&directory.source.path, &error)?;
        }
        Ok(())
    }

    fn resolve_conflict(&mut self, conflict: &plan::Conflict) -> io::Result<bool> {
        self.report.mismatch(&conflict.source)?;
        if !self.listing()
            && transfer::contains_log(&conflict.destination.path, self.report.log_path())
        {
            self.failure(
                &conflict.destination.path,
                &io::Error::other("Directory contains the active ROBOCOPY log"),
            )?;
            return Ok(false);
        }
        if conflict.destination.metadata.is_dir() {
            let entries = check_path(&conflict.destination.path)
                .and_then(|()| plan::entries(&conflict.destination.path));
            match entries {
                Ok(entries) => {
                    for child in entries.values() {
                        self.extra(child, true)?;
                    }
                }
                Err(error) => {
                    self.failure(&conflict.destination.path, &error)?;
                    return Ok(false);
                }
            }
            self.status |= EXTRA;
            if !self.listing()
                && !self.interrupt.requested()
                && let Err(error) = transfer::remove_entry(&conflict.destination)
            {
                self.failure(&conflict.destination.path, &error)?;
                return Ok(false);
            }
        } else {
            self.extra(&conflict.destination, true)?;
        }
        Ok(!self.interrupt.requested()
            && (self.listing()
                || fs::symlink_metadata(&conflict.destination.path)
                    .is_err_and(|error| error.kind() == io::ErrorKind::NotFound)))
    }

    fn blocked_directory(&mut self, directory: &Directory) -> io::Result<()> {
        self.report
            .directory_blocker("Creating Destination Directory", &directory.destination)?;
        if self.request.threads.is_some() {
            self.report
                .directory_blocker("Copying Directory", &directory.source.path)?;
            self.report.line("ERROR: RETRY LIMIT EXCEEDED.")?;
            self.report.line("")?;
            self.status |= FAILED;
        } else {
            self.report
                .directory_blocker("Creating Destination Directory", &directory.destination)?;
            if self.request.recursion == Recursion::NonEmpty {
                self.status |= FAILED;
            }
        }
        Ok(())
    }

    fn extra(&mut self, entry: &Entry, replacing: bool) -> io::Result<()> {
        if self.interrupt.requested() {
            self.status |= FAILED;
            return Ok(());
        }
        self.status |= EXTRA;
        let log_len = self.report.log_initial_len(&entry.path);
        if entry.metadata.is_dir() {
            self.report.directories.extras += 1;
        } else {
            self.report.files.extras += 1;
            self.report.bytes.extras += log_len.unwrap_or_else(|| entry.len());
        }
        if self.request.flag("/XX") && !replacing {
            return Ok(());
        }
        if entry.metadata.is_dir() {
            if self.request.purge || !self.request.flag("/NDL") {
                self.report.extra_directory(&entry.path)?;
            }
            if self.request.purge && !entry.is_link() {
                // Never use recursive deletion here. Recheck each directory, and
                // remove it only after its children have been handled.
                let entries = check_path(&entry.path).and_then(|()| plan::entries(&entry.path));
                match entries {
                    Ok(entries) => {
                        for child in entries.values() {
                            self.extra(child, replacing)?;
                        }
                    }
                    Err(error) => return self.failure(&entry.path, &error),
                }
            }
        } else {
            self.report.file(self.request, Class::Extra, entry)?;
        }
        if self.request.purge && !self.listing() && !self.interrupt.requested() {
            if log_len.is_some() {
                // Stock reports a sharing violation for its own log without setting the failure bit.
                self.report.log_delete_blocked(&entry.path)?;
            } else if !transfer::contains_log(&entry.path, self.report.log_path())
                && let Err(error) = transfer::remove_entry(entry)
            {
                self.failure(&entry.path, &error)?;
            }
        }
        Ok(())
    }

    fn files(&mut self, files: &[plan::File]) -> io::Result<()> {
        let threads = self.request.threads.unwrap_or(1).min(files.len());
        if threads <= 1 || self.listing() {
            for file in files {
                if self.interrupt.requested() {
                    self.status |= FAILED;
                    break;
                }
                self.file(file, None)?;
            }
            return Ok(());
        }

        enum Event {
            Retry(io::Error),
            Done(usize, io::Result<transfer::Outcome>),
        }

        let request = self.request;
        let interrupt = self.interrupt;
        let log_path = self.report.log_path().map(Path::to_path_buf);
        let next = AtomicUsize::new(0);
        let mut results: Vec<_> = std::iter::repeat_with(|| None).take(files.len()).collect();
        thread::scope(|scope| -> io::Result<()> {
            let (send, receive) = mpsc::channel();
            for _ in 0..threads {
                let send = send.clone();
                let next = &next;
                let log_path = log_path.as_deref();
                thread::Builder::new().spawn_scoped(scope, move || {
                    while !interrupt.requested() {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        let Some(file) = files.get(index) else { break };
                        if let Some(action) = file.action
                            && !file.depth_blocked
                        {
                            let result = transfer::execute(
                                file,
                                action,
                                request,
                                interrupt,
                                log_path,
                                |error| {
                                    send.send(Event::Retry(error))
                                        .map_err(|_| io::ErrorKind::BrokenPipe.into())
                                },
                            );
                            if send.send(Event::Done(index, result)).is_err() {
                                break;
                            }
                        }
                    }
                })?;
            }
            drop(send);
            for event in receive {
                match event {
                    Event::Retry(error) => self.report_retry(&error)?,
                    Event::Done(index, result) => results[index] = Some(result),
                }
            }
            Ok(())
        })?;

        // Preserve directory order in file rows. Retry notices are emitted live.
        for (file, result) in files.iter().zip(results) {
            if self.interrupt.requested() && result.is_none() {
                self.status |= FAILED;
                continue;
            }
            self.file(file, result)?;
        }
        Ok(())
    }

    fn report_retry(&mut self, error: &io::Error) -> io::Result<()> {
        self.report.line(&format!("ERROR : {error}"))?;
        self.report.line(&format!(
            "Waiting {} seconds... Retrying...",
            self.request.wait
        ))
    }

    fn file(
        &mut self,
        file: &plan::File,
        outcome: Option<io::Result<transfer::Outcome>>,
    ) -> io::Result<()> {
        if file.source.metadata.is_dir() && file.class == Class::Mismatch {
            if file.selected {
                self.report.directories.total += 1;
                self.report.directories.mismatch += 1;
                self.status |= MISMATCH;
                if !self.request.flag("/NDL") {
                    self.report.mismatch(&file.source)?;
                }
            }
            return Ok(());
        }
        self.report.files.total += 1;
        self.report.bytes.total += file.source.len();
        if file.selected && file.class == Class::Mismatch {
            self.report.files.mismatch += 1;
            self.report.bytes.mismatch += file.source.len();
            self.status |= MISMATCH;
            return self.report.file(self.request, file.class, &file.source);
        }
        let Some(action) = file.action else {
            self.report.files.skipped += 1;
            self.report.bytes.skipped += file.source.len();
            if self.request.flag("/V") {
                self.report.file(self.request, file.class, &file.source)?;
            }
            #[cfg(windows)]
            if self.request.flag("/SECFIX")
                && file.selected
                && !self.listing()
                && file.previous.is_some()
            {
                let result = check_path(&file.destination).and_then(|()| {
                    crate::platform::windows_fs::copy_dacl(&file.source.path, &file.destination)
                });
                if let Err(error) = result {
                    self.failure(&file.destination, &error)?;
                }
            }
            if self.request.flag("/TIMFIX")
                && file.selected
                && !self.listing()
                && file.previous.is_some()
            {
                let result = check_path(&file.destination)
                    .and_then(|()| copy_times(&file.destination, &file.source.metadata));
                if let Err(error) = result {
                    self.failure(&file.destination, &error)?;
                }
            }
            return Ok(());
        };
        if file.depth_blocked && !self.listing() {
            self.report.files.failed += 1;
            self.report.bytes.failed += file.source.len();
            self.status |= FAILED;
            return self.report.file_blocker(&file.source.path);
        }
        let show_progress =
            !self.listing() && action == plan::FileAction::Data && !self.request.flag("/NP");
        if !show_progress {
            self.report.file(self.request, file.class, &file.source)?;
        }
        if !self.listing() {
            let result = match outcome {
                Some(outcome) => outcome,
                None => {
                    let log_path = self.report.log_path().map(Path::to_path_buf);
                    transfer::execute(
                        file,
                        action,
                        self.request,
                        self.interrupt,
                        log_path.as_deref(),
                        |error| self.report_retry(&error),
                    )
                }
            };
            match result {
                Ok(outcome) => {
                    if let Some(error) = outcome.removal_error {
                        self.failure(&file.source.path, &error)?;
                    }
                }
                Err(error) => {
                    if show_progress {
                        self.report.file(self.request, file.class, &file.source)?;
                    }
                    self.report.files.failed += 1;
                    self.report.bytes.failed += file.source.len();
                    return self.failure(&file.destination, &error);
                }
            }
        }
        if show_progress {
            self.report
                .file_progress(self.request, file.class, &file.source)?;
        }
        self.report.files.copied += 1;
        self.report.bytes.copied += file.source.len();
        self.status |= COPIED;
        Ok(())
    }

    fn failure(&mut self, path: &Path, error: &io::Error) -> io::Result<()> {
        self.status |= FAILED;
        self.report
            .line(&format!("ERROR : {error} {}", path.display()))
    }
}
