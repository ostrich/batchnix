//! Percent, FOR-variable, and delayed expansion.

use std::borrow::Cow;

use super::Shell;
use crate::calendar;
use crate::filesystem::ShellPaths;
use crate::syntax::QuoteState;

enum EmptySearch<'a> {
    Defined(usize),
    Undefined(&'a str),
}

impl Shell {
    pub(crate) fn lookup_variable(&self, key: &str) -> Option<Cow<'_, str>> {
        let name = super::environment::fold_name(key);
        if let Some(value) = self.env.get_folded(&name) {
            return Some(Cow::Borrowed(value));
        }
        if !self.extensions {
            return None;
        }
        match name.as_ref() {
            "ERRORLEVEL" => Some(self.errorlevel().to_string().into()),
            "CD" => Some(self.paths.display_working_dir().into()),
            "CMDEXTVERSION" => Some("2".into()),
            "DATE" => Some(calendar::cmd_date(calendar::now()).into()),
            "TIME" => Some(calendar::cmd_time(calendar::now()).into()),
            "CMDCMDLINE" => self.command_line.as_deref().map(Cow::Borrowed),
            "RANDOM" => {
                let nanos = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .ok()?
                    .subsec_nanos();
                Some((nanos % 32768).to_string().into())
            }
            _ => None,
        }
    }

    fn expansion(&self, name: &str) -> Option<Cow<'_, str>> {
        if !self.extensions {
            return self.lookup_variable(name);
        }
        let Some((variable, edit)) = name.split_once(':') else {
            return self.lookup_variable(name);
        };
        let value = self.lookup_variable(variable)?;
        if let Some(range) = edit.strip_prefix('~') {
            let (start, length) = range
                .split_once(',')
                .map_or((range, None), |(s, l)| (s, l.parse::<i64>().ok()));
            let start: i64 = start.parse().ok()?;
            let units: Vec<_> = value.encode_utf16().collect();
            let size = units.len() as i64;
            let begin = if start < 0 { size + start } else { start }.clamp(0, size);
            let end = match length {
                Some(n) if n < 0 => size + n,
                Some(n) => begin.saturating_add(n),
                None => size,
            }
            .clamp(begin, size);
            return Some(String::from_utf16_lossy(&units[begin as usize..end as usize]).into());
        }
        let (old, new) = edit.split_once('=')?;
        let (old, prefix) = old.strip_prefix('*').map_or((old, false), |s| (s, true));
        if old.is_empty() {
            return None;
        }
        Some(super::replace::substitute(value, old, new, prefix))
    }

    fn empty_search<'a>(&self, key: &'a str) -> Option<EmptySearch<'a>> {
        if !self.extensions {
            return None;
        }
        let (name, edit) = key.split_once(':')?;
        let search = edit.strip_prefix('*').unwrap_or(edit);
        search.starts_with('=').then(|| {
            if self.lookup_variable(name).is_some() {
                EmptySearch::Defined(name.len() + 1 + edit.len() - search.len())
            } else {
                EmptySearch::Undefined(edit)
            }
        })
    }

    pub(super) fn expand_percent<'a>(&self, text: &'a str) -> Result<Cow<'a, str>, &'a str> {
        self.expand_recording(text, |_, _, _, _| {})
    }

    pub(super) fn expand_recording<'a>(
        &self,
        text: &'a str,
        mut record: impl FnMut(usize, usize, usize, usize),
    ) -> Result<Cow<'a, str>, &'a str> {
        if !text.contains('%') {
            return Ok(Cow::Borrowed(text));
        }
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some((before, after)) = rest.split_once('%') {
            out.push_str(before);
            let start = text.len() - after.len() - 1;
            let output = out.len();
            rest = after;
            'substitution: {
                if let Some(frame) = self.frames.last() {
                    if let Some(tail) = rest.strip_prefix('%') {
                        out.push('%');
                        rest = tail;
                        break 'substitution;
                    }
                    if let Some(tail) = rest.strip_prefix('*') {
                        out.push_str(&frame.raw_argument_tail);
                        rest = tail;
                        break 'substitution;
                    }
                    if let Some(digit) = rest.as_bytes().first().filter(|d| d.is_ascii_digit()) {
                        if let Some(arg) = frame.arguments.get((digit - b'0') as usize) {
                            out.push_str(arg);
                        }
                        rest = &rest[1..];
                        break 'substitution;
                    }
                    if let Some((count, modifiers, key)) =
                        Self::modifier(rest, |ch| ch.is_ascii_digit())
                    {
                        if let Some(arg) = frame.arguments.get(key.to_digit(10).unwrap() as usize) {
                            // %0 shows the name used to start the script, which may omit
                            // the directory or extension. %~f0 uses the path we opened.
                            out.push_str(&self.modified(
                                if modifiers.is_empty() {
                                    arg
                                } else if key == '0' {
                                    &frame.script.path
                                } else {
                                    arg
                                },
                                modifiers,
                            ));
                        }
                        rest = &rest[count..];
                        break 'substitution;
                    }
                }
                if let Some((key, tail)) = rest.split_once('%') {
                    if let Some(value) = self.expansion(key) {
                        out.push_str(&value);
                        rest = tail;
                        break 'substitution;
                    }
                    if let Some(empty) = self.empty_search(key) {
                        match empty {
                            EmptySearch::Defined(equals) => return Err(&rest[equals..]),
                            EmptySearch::Undefined(edit) => out.push_str(edit),
                        }
                        rest = tail;
                        break 'substitution;
                    }
                    if self.in_batch() {
                        rest = tail;
                        break 'substitution;
                    }
                }
                if !self.in_batch() {
                    out.push('%');
                }
            }
            record(start, text.len() - rest.len(), output, out.len());
        }
        out.push_str(rest);
        Ok(Cow::Owned(out))
    }

    fn modifier(rest: &str, accepts: impl Fn(char) -> bool) -> Option<(usize, &str, char)> {
        let tail = rest.strip_prefix('~')?;
        // In `%~fI`, f might itself be a FOR variable. Remember it as a
        // fallback, then try reading f as the full-path modifier for I.
        let mut candidate = None;
        for (index, ch) in tail.char_indices() {
            if ch == '$' {
                let (name, key) = tail[index + 1..].split_once(':')?;
                let key = key.chars().next().filter(|&key| accepts(key))?;
                if name.is_empty() {
                    return None;
                }
                let modifier_end = index + name.len() + 2;
                return Some((
                    modifier_end + key.len_utf8() + 1,
                    &tail[..modifier_end],
                    key,
                ));
            }
            if accepts(ch) {
                candidate = Some((index + 2, &tail[..index], ch));
            }
            if !"fdpnxsatz".contains(ch.to_ascii_lowercase()) {
                break;
            }
        }
        candidate
    }

    fn modified(&self, value: &str, modifiers: &str) -> String {
        let value = value.trim_matches('"');
        if modifiers.is_empty() || value.is_empty() {
            return value.into();
        }
        let (path, modifiers) = if let Some((modifiers, search)) = modifiers.split_once('$') {
            let Some(value_list) = search.strip_suffix(':').and_then(|name| self.env.get(name))
            else {
                return String::new();
            };
            let Some(path) = self
                .search_dirs(value_list)
                .filter_map(|directory| self.paths.lookup_candidate(directory.join(value)).ok())
                .find(|path| path.is_file())
            else {
                return String::new();
            };
            (path, modifiers)
        } else {
            let Ok(path) = self.paths.resolve_path(value) else {
                return String::new();
            };
            (path, modifiers)
        };
        if modifiers.is_empty() || modifiers.eq_ignore_ascii_case("f") {
            return self.paths.display_path(&path);
        }
        let modifiers = modifiers.to_ascii_lowercase();
        let metadata = modifiers
            .contains(['a', 't', 'z'])
            .then(|| path.symlink_metadata().ok())
            .flatten();
        let mut fields = Vec::new();
        if let Some(info) = &metadata {
            if modifiers.contains('a') {
                fields.push(crate::filesystem::modifier_attributes(&path, info));
            }
            if modifiers.contains('t')
                && let Ok(modified) = info.modified().and_then(calendar::local)
            {
                fields.push(modified.listing(" "));
            }
            if modifiers.contains('z') {
                fields.push(if info.is_dir() { 0 } else { info.len() }.to_string());
            }
        }
        #[cfg(windows)]
        let path = if modifiers.contains('s') {
            crate::platform::windows_fs::short_path(&path).unwrap_or(path)
        } else {
            path
        };
        let logical = self.paths.display_path(&path);
        let mut components = String::new();
        if modifiers.contains('f')
            || (!modifiers.contains(['d', 'p', 'n', 'x']) && modifiers.contains('s'))
        {
            fields.push(logical);
        } else {
            let drive = ShellPaths::drive_prefix(&logical).map_or("", |_| &logical[..2]);
            let parent = logical.rfind(['/', '\\']).map_or("", |i| &logical[..=i]);
            if modifiers.contains('d') {
                components.push_str(drive);
            }
            if modifiers.contains('p') {
                components.push_str(parent.strip_prefix(drive).unwrap_or(parent));
            }
            if modifiers.contains('n') {
                components.push_str(&path.file_stem().unwrap_or_default().to_string_lossy());
            }
            if modifiers.contains('x')
                && let Some(ext) = path.extension()
            {
                components.push('.');
                components.push_str(&ext.to_string_lossy());
            }
            if !components.is_empty() {
                fields.push(components);
            }
        }
        fields.join(" ")
    }

    pub(super) fn expand_for_variables<'a>(&self, text: &'a str) -> Cow<'a, str> {
        if self.for_variables.is_empty() || !text.contains('%') {
            return Cow::Borrowed(text);
        }
        let mut output = String::with_capacity(text.len());
        let mut rest = text;
        while let Some((before, after)) = rest.split_once('%') {
            output.push_str(before);
            rest = after;
            if let Some((count, modifiers, key)) =
                Self::modifier(rest, |key| self.for_variables.contains_key(&key))
            {
                output.push_str(&self.modified(&self.for_variables[&key], modifiers));
                rest = &rest[count..];
            } else if let Some((key, value)) = rest
                .chars()
                .next()
                .and_then(|k| self.for_variables.get(&k).map(|v| (k, v)))
            {
                output.push_str(value);
                rest = &rest[key.len_utf8()..];
            } else {
                output.push('%');
            }
        }
        output.push_str(rest);
        Cow::Owned(output)
    }

    pub(super) fn expand_delayed<'a>(&self, text: &'a str) -> Cow<'a, str> {
        self.expand_delayed_impl(text, false)
    }

    pub(super) fn expand_delayed_for_dispatch<'a>(
        &self,
        text: &'a str,
        pipe: bool,
    ) -> Cow<'a, str> {
        if !self.delayed || !text.contains('!') {
            return Cow::Borrowed(text);
        }
        // The initial parse consumes unquoted escapes. The delayed pass
        // sees the surviving carets even inside quotes. A pipe then parses
        // the result again, including carets from expanded variables.
        let parsed = crate::syntax::unescape_carets(text);
        Cow::Owned(self.expand_delayed_impl(&parsed, !pipe).into_owned())
    }

    fn expand_delayed_impl<'a>(&self, text: &'a str, protect_carets: bool) -> Cow<'a, str> {
        if !self.delayed || !text.contains('!') {
            return Cow::Borrowed(text);
        }
        let mut output = String::with_capacity(text.len());
        let mut chars = text.chars();
        let mut quotes = QuoteState::default();
        while let Some(ch) = chars.next() {
            match ch {
                '^' => {
                    if let Some(next) = chars.next() {
                        if next == '^' && protect_carets && quotes.is_unquoted() {
                            output.push('^');
                        }
                        output.push(next);
                    }
                }
                '!' => {
                    // Treat several opening `!` characters as one. If there is no
                    // closing `!`, drop the opening marks and keep reading the text.
                    let tail = chars.as_str().trim_start_matches('!');
                    let Some((key, rest)) = tail.split_once('!') else {
                        chars = tail.chars();
                        continue;
                    };
                    chars = rest.chars();
                    if let Some(value) = self.expansion(key) {
                        if protect_carets {
                            // A `^` inserted by !name! is literal. Double it outside
                            // quotes so the argument parser won't treat it as an escape.
                            for ch in value.chars() {
                                if ch == '"' {
                                    quotes.toggle();
                                } else if ch == '^' && quotes.is_unquoted() {
                                    output.push('^');
                                }
                                output.push(ch);
                            }
                        } else {
                            output.push_str(&value);
                        }
                    } else if let Some(empty) = self.empty_search(key) {
                        output.push_str(match empty {
                            EmptySearch::Defined(_) => key,
                            EmptySearch::Undefined(edit) => edit,
                        });
                    }
                }
                '"' => {
                    quotes.toggle();
                    output.push(ch);
                }
                _ => output.push(ch),
            }
        }
        Cow::Owned(output)
    }
}
