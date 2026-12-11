//! Long-path limits and destination-only DOS name conversion.

use std::{collections::BTreeSet, io, path::Path};

pub(super) fn check_length(path: &Path, directory: bool) -> io::Result<()> {
    let text = path.to_string_lossy();
    let limit = if directory { 248 } else { 260 };
    if text.encode_utf16().count() >= limit {
        return Err(io::Error::other(format!("Path too long for /256: {text}")));
    }
    Ok(())
}

fn valid(c: char) -> bool {
    c.is_ascii_alphanumeric() || "!#$%&'()-@^_`{}~".contains(c)
}

fn fits(name: &str) -> bool {
    let (stem, ext) = name.rsplit_once('.').unwrap_or((name, ""));
    (1..=8).contains(&stem.len())
        && ext.len() <= 3
        && !name.ends_with('.')
        && stem.chars().chain(ext.chars()).all(valid)
}

#[derive(Default)]
pub(super) struct Aliases(BTreeSet<String>);

impl Aliases {
    // Reserve literal names first. Otherwise "long file.txt" could claim
    // LONGFI~1.TXT before a real file with that name has been visited.
    pub(super) fn reserve<'a>(names: impl Iterator<Item = &'a String>) -> Self {
        Self(names.filter(|n| fits(n)).cloned().collect())
    }

    pub(super) fn convert(&mut self, path: &Path) -> String {
        let name = path.file_name().unwrap().to_string_lossy();
        if fits(&name) {
            return name.into_owned();
        }
        let native = crate::filesystem::short_name(path, &name);
        if fits(&native) && self.0.insert(native.to_ascii_lowercase()) {
            return native;
        }
        let clean = |text: &str| {
            text.chars()
                .filter(|c| !c.is_whitespace() && *c != '.')
                .map(|c| {
                    if valid(c) {
                        c.to_ascii_uppercase()
                    } else {
                        '_'
                    }
                })
                .collect::<String>()
        };
        let trimmed = name.trim_start_matches('.');
        let (stem, ext) = trimmed.rsplit_once('.').unwrap_or((trimmed, ""));
        let mut stem = clean(stem);
        if stem.is_empty() {
            stem.push('_');
        }
        let mut ext = clean(ext);
        ext.truncate(3);
        if !ext.is_empty() {
            ext.insert(0, '.');
        }
        for n in 1.. {
            let suffix = format!("~{n}");
            let prefix = &stem[..stem.len().min(8usize.saturating_sub(suffix.len()))];
            let candidate = format!("{prefix}{suffix}{ext}");
            if self.0.insert(candidate.to_ascii_lowercase()) {
                return candidate;
            }
        }
        unreachable!()
    }
}
