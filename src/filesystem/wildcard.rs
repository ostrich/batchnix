//! CMD wildcard matching and wildcard destination names.

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum WildcardMode {
    /// DOS filename rules, including optional extensions and question marks.
    Dos,
    /// FORFILES requires literal dots and a character for every question mark.
    RequiredDot,
    /// WHERE requires every question mark to consume a character.
    RequiredQuestion,
}

pub(crate) fn has_wildcards(pattern: &str) -> bool {
    pattern.contains(['*', '?'])
}

pub(crate) struct Wildcard {
    pattern: String,
    mode: WildcardMode,
    #[cfg(windows)]
    native_pattern: Option<String>,
}

impl Wildcard {
    pub(crate) fn new(pattern: &str, mode: WildcardMode) -> Self {
        Self {
            pattern: if mode != WildcardMode::RequiredDot && pattern == "*.*" {
                "*".into()
            } else {
                pattern.to_lowercase()
            },
            mode,
            #[cfg(windows)]
            native_pattern: (mode == WildcardMode::Dos && !pattern.contains(['/', '\\', ':']))
                .then(|| pattern.to_owned()),
        }
    }

    #[cfg(windows)]
    pub(super) fn native_pattern(&self) -> Option<&str> {
        self.native_pattern.as_deref()
    }

    /// Match a filename that the caller has already case-folded.
    pub(crate) fn matches(&self, text: &str) -> bool {
        let optional_extension = self.mode != WildcardMode::RequiredDot;
        let optional_question = self.mode == WildcardMode::Dos;
        if self.mode == WildcardMode::Dos
            && let Some(stem) = self.pattern.strip_suffix('.')
            && text.starts_with('.')
            && !text[1..].contains('.')
        {
            return wildcard(stem, text, optional_question);
        }
        if self.mode == WildcardMode::RequiredQuestion
            && self.pattern.ends_with('.')
            && text.contains('.')
        {
            return false;
        }
        let pattern = if optional_extension && !text.contains('.') {
            self.pattern
                .strip_suffix(".*")
                .or_else(|| self.pattern.strip_suffix('.'))
                .unwrap_or(&self.pattern)
        } else {
            &self.pattern
        };
        wildcard(pattern, text, optional_question)
    }
}

fn wildcard(pattern: &str, text: &str, optional_question: bool) -> bool {
    let mut input = text.chars().peekable();
    let mut pattern = pattern.chars().peekable();
    let mut retry = None;
    loop {
        match (pattern.peek().copied(), input.peek().copied()) {
            (Some('*'), _) => {
                pattern.next();
                // Remember where the pattern resumes after `*`. If the rest
                // doesn't match, let `*` cover one more character and try again.
                retry = Some((pattern.clone(), input.clone()));
            }
            (Some('?'), Some(ch)) if ch != '.' || !optional_question => {
                pattern.next();
                input.next();
            }
            (Some('?'), Some('.') | None) if optional_question => {
                pattern.next();
            }
            (Some(expected), Some(actual)) if expected == actual => {
                pattern.next();
                input.next();
            }
            (None, None) => return true,
            _ => {
                let Some((at, rest)) = retry.as_mut() else {
                    return false;
                };
                if rest.next().is_none() {
                    return false;
                }
                pattern = at.clone();
                input = rest.clone();
            }
        }
    }
}

pub(crate) fn rename_wildcard(original: &str, pattern: &str) -> String {
    if !has_wildcards(pattern) {
        return pattern.into();
    }
    let mut source = original;
    let mut mask = pattern.chars().peekable();
    let mut name = String::with_capacity(original.len().max(pattern.len()));
    while let Some(ch) = mask.next() {
        match ch {
            '*' => {
                while mask.next_if_eq(&'*').is_some() {}
                match mask.next() {
                    None | Some('?') => {
                        name.push_str(source);
                        source = "";
                    }
                    Some(next) => {
                        // Find the last occurrence of the character after `*`.
                        // For example, `*.bak` keeps `a.b.` from `a.b.txt`.
                        if let Some(at) = source.rfind(next) {
                            let end = at + next.len_utf8();
                            name.push_str(&source[..end]);
                            source = &source[end..];
                        } else {
                            name.push_str(source);
                            name.push(next);
                            source = "";
                        }
                    }
                }
            }
            '.' => {
                // A bare dot skips to the first source dot and emits only the separator.
                source = source.split_once('.').map_or("", |(_, rest)| rest);
                name.push('.');
            }
            _ => {
                let consumed = source.chars().next().filter(|&next| next != '.');
                if let Some(next) = consumed {
                    source = &source[next.len_utf8()..];
                }
                if ch == '?' {
                    name.extend(consumed);
                } else {
                    name.push(ch);
                }
            }
        }
    }
    name.truncate(name.trim_end_matches(['.', ' ']).len());
    name
}

// Split the name at its last dot. Match the stem and extension separately.
// In either part, `*` copies everything left in that part of the filename
// and ends processing of that part of the pattern.
pub(crate) fn counterpart_name(filename: &str, mask: &str) -> Option<String> {
    fn substitute(source: &str, mask: &str) -> Option<String> {
        let mut source = source.chars();
        let mut result = String::new();
        for ch in mask.chars() {
            match ch {
                '*' => {
                    result.extend(source);
                    break;
                }
                '?' => result.push(source.next()?),
                _ => {
                    source.next()?;
                    result.push(ch);
                }
            }
        }
        Some(result)
    }

    if !has_wildcards(mask) {
        return Some(mask.to_owned());
    }
    let (stem, extension) = filename.rsplit_once('.').unwrap_or((filename, ""));
    if stem.is_empty() {
        return None;
    }
    let (stem_mask, extension_mask) = mask.rsplit_once('.').unwrap_or((mask, "*"));
    let stem = substitute(stem, stem_mask)?;
    let extension = if has_wildcards(extension_mask) {
        substitute(extension, extension_mask)?
    } else {
        extension_mask.to_owned()
    };
    Some(format!("{stem}.{extension}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_replays_the_suffix_and_stops_at_end_of_input() {
        assert!(Wildcard::new("*ab?z", WildcardMode::Dos).matches("ab1-ab2z"));
        assert!(!Wildcard::new("*ab?z", WildcardMode::Dos).matches("ab1-ab2"));
        assert!(Wildcard::new("a?.txt", WildcardMode::Dos).matches("a.txt"));
        assert!(Wildcard::new("a.*", WildcardMode::Dos).matches("a"));
    }

    #[test]
    fn destination_masks_advance_through_the_original_name() {
        assert_eq!(rename_wildcard("a.txt", "pre.x*.?ar"), "pre.xxt.ar");
        assert_eq!(rename_wildcard("ab.xy.zz.txt", "a.?.*"), "a.x.zz.txt");
        assert_eq!(rename_wildcard("ab.xy.zz.txt", "a*.?.*"), "ab.xy.zz.t");
        assert_eq!(rename_wildcard("ab.xy.zz.txt", "a*x.*"), "ab.xy.zz.tx");
        assert_eq!(rename_wildcard("ab.xy.zz.txt", "?.*"), "a.xy.zz.txt");
        assert_eq!(rename_wildcard("abcdef", "a.?.*"), "a");
    }

    #[test]
    fn explicit_modes_preserve_dot_and_question_mark_rules() {
        assert!(Wildcard::new("*.*", WildcardMode::Dos).matches("readme"));
        assert!(!Wildcard::new("*.*", WildcardMode::RequiredDot).matches("readme"));
        assert!(Wildcard::new("*.*", WildcardMode::RequiredDot).matches("a.txt"));
        assert!(Wildcard::new("a?.txt", WildcardMode::RequiredQuestion).matches("ab.txt"));
        assert!(!Wildcard::new("a?.txt", WildcardMode::RequiredQuestion).matches("a.txt"));
    }
}
