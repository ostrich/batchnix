//! Literal case-insensitive substitution for percent and delayed expansion.

mod case;

use std::borrow::Cow;

use memchr::memmem;

pub(super) fn substitute<'a>(
    value: Cow<'a, str>,
    search: &str,
    replacement: &str,
    replace_prefix: bool,
) -> Cow<'a, str> {
    debug_assert!(!search.is_empty());
    let folded_search = fold(search);
    let folded_value = fold(&value);
    let mut matches = memmem::find_iter(folded_value.as_bytes(), folded_search.as_bytes());
    let Some(first) = matches.next() else {
        return value;
    };

    // We search a case-insensitive copy but splice the original text.
    // Each character still has one counterpart, yet its UTF-8 byte length
    // can change. Pair up the character positions to translate match offsets.
    // ASCII offsets already line up.
    let ascii = value.is_ascii();
    let mut boundaries = folded_value
        .char_indices()
        .zip(value.char_indices())
        .map(|((folded, _), (original, _))| (folded, original))
        .peekable();
    let mut original_offset = |offset| {
        if ascii {
            return offset;
        }
        while boundaries.next_if(|&(folded, _)| folded < offset).is_some() {}
        boundaries
            .peek()
            .map_or(value.len(), |&(_, original)| original)
    };

    let mut output = String::with_capacity(value.len());
    if replace_prefix {
        output.push_str(replacement);
        let end = original_offset(first + folded_search.len());
        output.push_str(&value[end..]);
        return output.into();
    }

    let mut previous_end = 0;
    for offset in std::iter::once(first).chain(matches) {
        let start = original_offset(offset);
        let end = original_offset(offset + folded_search.len());
        output.push_str(&value[previous_end..start]);
        output.push_str(replacement);
        previous_end = end;
    }
    output.push_str(&value[previous_end..]);
    output.into()
}

fn fold(text: &str) -> Cow<'_, str> {
    if text.is_ascii() {
        if text.bytes().any(|b| b.is_ascii_lowercase()) {
            Cow::Owned(text.to_ascii_uppercase())
        } else {
            Cow::Borrowed(text)
        }
    } else {
        Cow::Owned(text.chars().map(case::fold).collect())
    }
}
