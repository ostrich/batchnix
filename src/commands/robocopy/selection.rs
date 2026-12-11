//! Compare metadata and apply masks, date, size and attribute filters.

use std::{
    io,
    path::{Path, PathBuf},
    time::SystemTime,
};

use chrono::{DateTime, Local};

use super::{
    options::{Mask, Request},
    plan::{Class, Entry, File},
};

pub(super) fn file(
    source: Entry,
    destination: PathBuf,
    previous: Option<Entry>,
    relative: &Path,
    request: &Request,
) -> io::Result<File> {
    let selected = matches(&request.masks, &source.path, relative)
        && !matches(&request.exclude_files, &source.path, relative)
        && !request.min_size.is_some_and(|size| source.len() < size)
        && !request.max_size.is_some_and(|size| source.len() > size)
        && date_in_range(source.metadata.modified(), request.max_age, request.min_age)?
        && date_in_range(
            source.metadata.accessed(),
            request.max_access,
            request.min_access,
        )?;
    #[cfg(windows)]
    let selected = {
        let attributes = crate::platform::metadata::dos_attributes(&source.path, &source.metadata);
        selected
            && (request.include_attributes == 0 || attributes & request.include_attributes != 0)
            && attributes & request.exclude_attributes == 0
    };
    // Classification describes the source and destination pair. Selection
    // controls the action independently, so reporting can retain the class.
    let class = classify(&source, previous.as_ref(), request)?;
    let mut planned = File {
        source,
        destination,
        previous,
        class,
        selected,
        action: None,
        depth_blocked: false,
    };
    planned.select_action(request);
    Ok(planned)
}

fn classify(source: &Entry, destination: Option<&Entry>, request: &Request) -> io::Result<Class> {
    let Some(destination) = destination else {
        return Ok(Class::New);
    };
    if source.metadata.is_dir() != destination.metadata.is_dir()
        || destination.is_link()
        || source.metadata.is_file() != destination.metadata.is_file()
    {
        return Ok(Class::Mismatch);
    }
    let source_time = source.metadata.modified()?;
    let destination_time = destination.metadata.modified()?;
    let difference = source_time
        .duration_since(destination_time)
        .unwrap_or_else(|error| error.duration());
    let same_time = difference.is_zero()
        || (request.flag("/FFT") && difference.as_secs() < 2)
        || (request.flag("/DST") && difference.as_secs() == 3600);
    Ok(if !same_time {
        if source_time > destination_time {
            Class::Newer
        } else {
            Class::Older
        }
    } else if source.len() != destination.len() {
        Class::Changed
    } else if file_attributes(source) != file_attributes(destination) {
        Class::Tweaked
    } else {
        Class::Same
    })
}

#[cfg(windows)]
fn file_attributes(entry: &Entry) -> u32 {
    crate::platform::metadata::dos_attributes(&entry.path, &entry.metadata)
}

#[cfg(unix)]
fn file_attributes(entry: &Entry) -> bool {
    crate::platform::metadata::readonly(&entry.metadata.permissions())
}

fn date_in_range(
    time: io::Result<SystemTime>,
    oldest: Option<chrono::NaiveDate>,
    newest: Option<chrono::NaiveDate>,
) -> io::Result<bool> {
    if oldest.is_none() && newest.is_none() {
        return Ok(true);
    }
    let date = DateTime::<Local>::from(time?).date_naive();
    Ok(oldest.is_none_or(|limit| date >= limit) && newest.is_none_or(|limit| date <= limit))
}

pub(super) fn matches(masks: &[Mask], path: &Path, relative: &Path) -> bool {
    if masks.is_empty() {
        return false;
    }
    let filename = path.file_name().unwrap().to_string_lossy().to_lowercase();
    let relative = relative.to_string_lossy().replace('\\', "/").to_lowercase();
    let absolute = path.to_string_lossy().replace('\\', "/").to_lowercase();
    masks
        .iter()
        .any(|mask| mask.matches(&filename, &relative, &absolute))
}
