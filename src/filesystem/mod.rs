//! Logical paths, DOS matching, and filesystem traversal.

mod attributes;
mod directory;
mod paths;
mod pattern;
pub(crate) use pattern::{PathPattern, matches_path};
mod wildcard;

pub(crate) use attributes::{
    attribute_match, is_hidden, is_offline, listing_attribute_match, modifier_attributes,
    short_name,
};
pub(crate) use directory::{
    Directory, directory_matches, expand_operand, long_filename, matched_operand_name,
    parent_pattern, walk, walk_filtered, walk_until,
};
pub(crate) use paths::{ScriptPath, ShellPaths, resolved};
pub(crate) use wildcard::{
    Wildcard, WildcardMode, counterpart_name, has_wildcards, rename_wildcard,
};
