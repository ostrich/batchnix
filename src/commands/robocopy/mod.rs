//! Directory replication and reporting for ROBOCOPY.

mod job;
mod options;
mod plan;
mod report;

use std::fs::{self, File, FileTimes, Metadata, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use self::options::{Move, Request};
use self::plan::{Class, Directory, Entry, check_path};
use self::report::Report;
use crate::io::Streams;
use crate::platform::interrupt::InterruptAccess;
use crate::platform::metadata::same_file;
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
        self.report.directories.total += 1;
        if directory.exists {
            self.report.directories.skipped += 1;
        } else if !directory.create {
            self.report.directories.skipped += 1;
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

        for extra in directory
            .extras
            .iter()
            .filter(|entry| entry.metadata.is_dir())
        {
            self.extra(extra)?;
        }
        for extra in directory
            .extras
            .iter()
            .filter(|entry| !entry.metadata.is_dir())
        {
            self.extra(extra)?;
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
            apply_metadata(
                &directory.destination,
                &directory.source.metadata,
                &self.request.dir_metadata,
            )
        });
        if let Err(error) = result {
            self.failure(&directory.destination, &error)?;
        } else if self.request.moving == Move::Tree
            && let Err(error) = check_path(&directory.source.path)
                .and_then(|()| fs::remove_dir(&directory.source.path))
            && error.kind() != io::ErrorKind::DirectoryNotEmpty
        {
            self.failure(&directory.source.path, &error)?;
        }
        Ok(())
    }

    fn extra(&mut self, entry: &Entry) -> io::Result<()> {
        if self.interrupt.requested() {
            self.status |= FAILED;
            return Ok(());
        }
        self.status |= EXTRA;
        if entry.metadata.is_dir() {
            self.report.directories.extras += 1;
        } else {
            self.report.files.extras += 1;
            self.report.bytes.extras += entry.len();
        }
        if self.request.flag("/XX") {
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
                            self.extra(child)?;
                        }
                    }
                    Err(error) => return self.failure(&entry.path, &error),
                }
            }
        } else {
            self.report.file(self.request, Class::Extra, entry)?;
        }
        if self.request.purge && !self.listing() && !self.interrupt.requested() {
            let result = remove_entry(entry);
            if let Err(error) = result {
                self.failure(&entry.path, &error)?;
            }
        }
        Ok(())
    }

    fn files(&mut self, files: &[plan::File]) -> io::Result<()> {
        let threads = self.request.threads.unwrap_or(1);
        if threads == 1 || self.listing() {
            for file in files {
                if self.interrupt.requested() {
                    self.status |= FAILED;
                    break;
                }
                self.file(file, None)?;
            }
            return Ok(());
        }
        for batch in files.chunks(threads) {
            if self.interrupt.requested() {
                self.status |= FAILED;
                break;
            }
            let request = self.request;
            let interrupt = self.interrupt;
            let results = thread::scope(|scope| {
                let workers: Vec<_> = batch
                    .iter()
                    .map(|file| {
                        file.copy.then(|| {
                            thread::Builder::new()
                                .spawn_scoped(scope, || copy_file(file, request, interrupt))
                        })
                    })
                    .collect();
                workers
                    .into_iter()
                    .map(|worker| match worker {
                        Some(Ok(worker)) => Some(
                            worker
                                .join()
                                .unwrap_or_else(|_| Err(io::Error::other("Copy worker panicked"))),
                        ),
                        Some(Err(error)) => Some(Err(error)),
                        None => None,
                    })
                    .collect::<Vec<_>>()
            });
            for (file, result) in batch.iter().zip(results) {
                self.file(file, result)?;
            }
        }
        Ok(())
    }

    fn file(&mut self, file: &plan::File, mut initial: Option<io::Result<()>>) -> io::Result<()> {
        self.report.files.total += 1;
        self.report.bytes.total += file.source.len();
        if file.selected && file.class == Class::Mismatch {
            self.report.files.mismatch += 1;
            self.report.bytes.mismatch += file.source.len();
            self.status |= MISMATCH;
            return self.report.file(self.request, file.class, &file.source);
        }
        if !file.copy {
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
                    .and_then(|()| set_times(&file.destination, &file.source.metadata));
                if let Err(error) = result {
                    self.failure(&file.destination, &error)?;
                }
            }
            return Ok(());
        }
        let show_progress = !self.listing()
            && self.request.file_metadata.data
            && !self.request.flag("/CREATE")
            && !self.request.flag("/NP");
        if !show_progress {
            self.report.file(self.request, file.class, &file.source)?;
        }
        if !self.listing() {
            let mut retries = 0;
            loop {
                match initial
                    .take()
                    .unwrap_or_else(|| copy_file(file, self.request, self.interrupt))
                {
                    Ok(()) => break,
                    Err(error)
                        if retries < self.request.retries
                            && retryable(&error)
                            && !self.interrupt.requested() =>
                    {
                        self.report.line(&format!("ERROR : {error}"))?;
                        self.report.line(&format!(
                            "Waiting {} seconds... Retrying...",
                            self.request.wait
                        ))?;
                        wait(self.request.wait, self.interrupt);
                        retries += 1;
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
                if self.interrupt.requested() {
                    self.status |= FAILED;
                    return Ok(());
                }
            }
            if self.request.moving != Move::None
                && self.request.file_metadata.data
                && !self.request.flag("/CREATE")
                && !self.interrupt.requested()
                && let Err(error) = remove_entry(&file.source)
            {
                self.failure(&file.source.path, &error)?;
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

fn copy_file(file: &plan::File, request: &Request, interrupt: InterruptAccess) -> io::Result<()> {
    if interrupt.requested() {
        return Err(io::ErrorKind::Interrupted.into());
    }
    let source = &file.source;
    let destination = &file.destination;
    check_path(destination)?;
    if file.previous.is_some() && same_file(&source.path, destination)? {
        return Err(io::Error::other(
            "Source and destination identify the same file",
        ));
    }
    if source.is_link() {
        if !request.flag("/SL") {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Source link requires /SL or exclusion",
            ));
        }
        let parent = destination.parent().unwrap();
        check_path(parent)?;
        return crate::platform::transfer::copy_link(&source.path, destination);
    }
    check_path(&source.path)?;
    if !source.metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Source is not a regular file",
        ));
    }

    if request.flag("/CREATE") {
        if file.previous.is_none() {
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(destination)?;
        }
    } else if request.file_metadata.data {
        // Stage file data beside the destination. A failed transfer must leave
        // the old destination intact and must never delete a moved source.
        let mut staged = tempfile::NamedTempFile::new_in(destination.parent().unwrap())?;
        copy_data(&source.path, staged.as_file_mut(), interrupt)?;
        #[cfg(windows)]
        if !request.file_metadata.skip_streams {
            for (name, _) in crate::platform::metadata::alternate_streams(&source.path)? {
                let mut source_name = source.path.as_os_str().to_os_string();
                source_name.push(&name);
                let mut destination_name = staged.path().as_os_str().to_os_string();
                destination_name.push(&name);
                let mut output = File::create(destination_name)?;
                copy_data(Path::new(&source_name), &mut output, interrupt)?;
            }
        }
        if !request.file_metadata.attributes {
            let preserved = file.previous.as_ref().unwrap_or(source);
            staged
                .as_file()
                .set_permissions(preserved.metadata.permissions())?;
        }
        if !request.file_metadata.times
            && let Some(previous) = &file.previous
        {
            set_times(staged.path(), &previous.metadata)?;
        }
        apply_metadata(staged.path(), &source.metadata, &request.file_metadata)?;
        #[cfg(windows)]
        {
            if request.file_metadata.security {
                crate::platform::windows_fs::copy_dacl(&source.path, staged.path())?;
            } else if file.previous.is_some() {
                crate::platform::windows_fs::copy_dacl(destination, staged.path())?;
            }
            update_attributes(staged.path(), request)?;
        }
        if interrupt.requested() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        check_path(destination)?;
        replace(staged, destination, file.previous.as_ref())?;
        #[cfg(windows)]
        if request.reset_archive {
            crate::platform::metadata::clear_archive(&source.path)?;
        }
        return Ok(());
    }
    if destination.exists() {
        #[cfg(windows)]
        if request.file_metadata.security {
            crate::platform::windows_fs::copy_dacl(&source.path, destination)?;
        }
        apply_metadata(destination, &source.metadata, &request.file_metadata)?;
    }
    Ok(())
}

fn replace(
    staged: tempfile::NamedTempFile,
    destination: &Path,
    previous: Option<&Entry>,
) -> io::Result<()> {
    #[cfg(unix)]
    let _ = previous;
    #[cfg(windows)]
    let readonly = previous.filter(|entry| entry.metadata.permissions().readonly());
    #[cfg(windows)]
    if readonly.is_some() {
        crate::platform::transfer::clear_readonly(destination)?;
    }
    match staged.persist(destination) {
        Ok(_) => Ok(()),
        Err(error) => {
            #[cfg(windows)]
            {
                if let Some(previous) = readonly {
                    fs::set_permissions(destination, previous.metadata.permissions())?;
                }
                crate::platform::transfer::clear_readonly(error.file.path())?;
            }
            Err(error.error)
        }
    }
}

fn copy_data(source: &Path, output: &mut File, interrupt: InterruptAccess) -> io::Result<()> {
    let mut input = File::open(source)?;
    let mut buffer = vec![0; 128 * 1024];
    loop {
        if interrupt.requested() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let count = input.read(&mut buffer)?;
        if count == 0 {
            return Ok(());
        }
        output.write_all(&buffer[..count])?;
    }
}

#[cfg(windows)]
fn update_attributes(path: &Path, request: &Request) -> io::Result<()> {
    use std::os::windows::fs::MetadataExt;
    if request.add_attributes != 0 || request.remove_attributes != 0 {
        let attributes = path.metadata()?.file_attributes();
        let attributes = (attributes | request.add_attributes) & !request.remove_attributes;
        crate::platform::windows_fs::set_attributes(path, attributes)
    } else {
        Ok(())
    }
}

fn set_times(path: &Path, metadata: &Metadata) -> io::Result<()> {
    let times = FileTimes::new()
        .set_modified(metadata.modified()?)
        .set_accessed(metadata.accessed()?);
    let mut open = OpenOptions::new();
    #[cfg(windows)]
    {
        use std::os::windows::fs::{FileTimesExt, OpenOptionsExt};
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_WRITE_ATTRIBUTES,
        };
        open.access_mode(FILE_WRITE_ATTRIBUTES)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS);
        let times = times.set_created(metadata.created()?);
        open.open(path)?.set_times(times)
    }
    #[cfg(unix)]
    {
        open.read(true).open(path)?.set_times(times)
    }
}

fn apply_metadata(path: &Path, data: &Metadata, options: &options::Metadata) -> io::Result<()> {
    if options.times {
        set_times(path, data)?;
    }
    if options.attributes {
        #[cfg(unix)]
        fs::set_permissions(path, data.permissions())?;
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            use windows_sys::Win32::Storage::FileSystem::*;
            const SETTABLE: u32 = FILE_ATTRIBUTE_ARCHIVE
                | FILE_ATTRIBUTE_HIDDEN
                | FILE_ATTRIBUTE_SYSTEM
                | FILE_ATTRIBUTE_NOT_CONTENT_INDEXED
                | FILE_ATTRIBUTE_OFFLINE
                | FILE_ATTRIBUTE_READONLY
                | FILE_ATTRIBUTE_TEMPORARY;
            crate::platform::windows_fs::set_attributes(path, data.file_attributes() & SETTABLE)?;
        }
    }
    Ok(())
}

fn remove_entry(entry: &Entry) -> io::Result<()> {
    let path = &entry.path;
    check_path(path.parent().unwrap())?;
    let actual = fs::symlink_metadata(path)?;
    if actual.is_dir() != entry.metadata.is_dir()
        || actual.is_symlink() != entry.metadata.is_symlink()
    {
        return Err(io::Error::other("Entry type changed during copy"));
    }
    #[cfg(windows)]
    let readonly = !actual.is_symlink() && actual.permissions().readonly();
    #[cfg(windows)]
    if readonly {
        crate::platform::transfer::clear_readonly(path)?;
    }
    let directory = actual.is_dir();
    #[cfg(windows)]
    let directory = {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_DIRECTORY;
        directory || actual.file_attributes() & FILE_ATTRIBUTE_DIRECTORY != 0
    };
    let result = if directory {
        fs::remove_dir(path)
    } else {
        fs::remove_file(path)
    };
    #[cfg(windows)]
    if result.is_err() && readonly {
        fs::set_permissions(path, actual.permissions())?;
    }
    result
}

fn retryable(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted | io::ErrorKind::PermissionDenied
    )
}

fn wait(seconds: u64, interrupt: InterruptAccess) {
    let start = Instant::now();
    while let Some(left) = Duration::from_secs(seconds).checked_sub(start.elapsed()) {
        if interrupt.requested() {
            break;
        }
        thread::sleep(left.min(Duration::from_millis(100)));
    }
}
