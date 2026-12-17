//! Directory replication and reporting for ROBOCOPY.

mod job;
mod names;
mod options;
pub(super) use options::switch;
mod plan;
mod purge;
mod report;
mod selection;
mod transfer;
mod workers;

use std::{fs, io, path::Path};

use self::options::{Move, Recursion, Request};
use self::plan::{Class, Directory, check_path};
use self::report::Report;
use crate::io::Streams;
use crate::platform::interrupt::Cancellation;
use crate::platform::metadata::copy_times;
use crate::shell::{ExecutionResult, Shell};

const COPIED: i32 = 1;
const EXTRA: i32 = 2;
const MISMATCH: i32 = 4;
const FAILED: i32 = 8;
const INVALID: i32 = 16;

pub(super) fn run(
    shell: &mut Shell,
    arguments: Vec<String>,
    streams: &mut Streams,
) -> ExecutionResult {
    let parsed = job::expand(shell, arguments)
        .map_err(|error| error.to_string())
        .and_then(|(arguments, jobs)| {
            Request::parse(&shell.paths, arguments).map(|request| (request, jobs))
        });
    let (request, jobs) = match parsed {
        Ok(request) => request,
        Err(message) => {
            streams.write_stdout_line(&format!("ERROR : {message}"))?;
            return shell.complete_with_status(INVALID);
        }
    };
    let interrupt = shell.cancellation();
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
        // `/SAVE /QUIT` writes a job without scanning either directory.
        // Save the paths before we start walking the tree.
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
        if !request.flag("/L") {
            request.wait_for_hours(interrupt)?;
        }
        let tree = match Directory::discover(source, destination, &request, interrupt) {
            Ok(tree) => tree,
            Err(error) => {
                report.line(&format!("ERROR : {error}"))?;
                return Ok(INVALID);
            }
        };
        let mut executor = Executor {
            request: &request,
            report,
            interrupt,
            status: 0,
        };
        std::thread::scope(|scope| {
            let mut pool =
                workers::Pool::new(scope, &request, interrupt, executor.report.log_path());
            executor.directory(&tree, &mut pool)
        })?;
        executor.report.summary(&request)?;
        Ok(executor.status)
    })();
    if interrupt.requested() {
        return shell.interrupt_execution();
    }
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
    interrupt: Cancellation<'a>,
    status: i32,
}

impl Executor<'_, '_> {
    fn listing(&self) -> bool {
        self.request.flag("/L")
    }

    fn directory<'scope>(
        &mut self,
        directory: &'scope Directory,
        pool: &mut workers::Pool<'scope, '_>,
    ) -> io::Result<()> {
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
                    self.directory(child, pool)?;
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

        for entry in &directory.excluded_extra_files {
            self.status |= EXTRA;
            self.report.files.extras += 1;
            self.report.bytes.extras += entry.len();
        }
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
        self.files(&directory.files, pool)?;
        for child in &directory.children {
            self.directory(child, pool)?;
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
                &directory.source.path,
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
