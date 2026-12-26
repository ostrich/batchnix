#[path = "integration/console.rs"]
mod console;
#[path = "integration/dispatch.rs"]
mod dispatch;
#[path = "integration/filesystem.rs"]
mod filesystem;
#[path = "integration/help.rs"]
mod help;
#[path = "integration/language.rs"]
mod language;
#[path = "integration/support.rs"]
mod support;
#[path = "integration/text.rs"]
mod text;

#[path = "integration/robocopy.rs"]
mod robocopy;

#[path = "integration/links_and_attributes.rs"]
mod links_and_attributes;

#[path = "integration/reliability.rs"]
mod reliability;

#[cfg(unix)]
#[path = "integration/mappings.rs"]
mod mappings;

#[path = "integration/debugger.rs"]
mod debugger;
