//! Logical paths, DOS matching, and filesystem traversal.

mod attributes;
mod directory;
mod paths;
mod wildcard;

pub(crate) use attributes::{
    attribute_match, is_hidden, is_offline, modifier_attributes, short_name,
};
pub(crate) use directory::{
    Directory, directory_matches, expand_operand, long_filename, matched_operand_name,
    parent_pattern, walk, walk_filtered,
};
pub(crate) use paths::ShellPaths;
pub(crate) use wildcard::{Wildcard, WildcardMode, has_wildcards, rename_wildcard};
