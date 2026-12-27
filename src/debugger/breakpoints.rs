//! Logical breakpoints survive script loads and repeated visits to a command.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::mpsc;

use super::{Boundary, Event, Id, Location, Shell};
use crate::filesystem::ScriptPath;
use crate::syntax;

pub(super) enum Reason {
    Entry,
    Step,
    Pause,
    Break(Id),
    Change(Id, String),
    Failure(i32),
}
impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Entry => write!(f, "Entry"),
            Self::Step => write!(f, "Step"),
            Self::Pause => write!(f, "Paused"),
            Self::Break(id) => write!(f, "Breakpoint {id}"),
            Self::Change(id, diff) => write!(f, "Watchpoint {id}  {diff}"),
            Self::Failure(code) => write!(f, "Command status {code}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Target {
    Line(ScriptPath, usize, Option<usize>),
    Label(String),
    Command(String),
    Watch(String),
}

pub(super) fn same_file(target: &ScriptPath, file: &syntax::location::Source) -> bool {
    target.matches_name(file.name.as_ref())
        || file.path.as_ref().is_some_and(|path| {
            target.matches(path)
                || path
                    .as_path()
                    .file_name()
                    .is_some_and(|n| target.matches_name(n))
        })
}

impl Target {
    pub fn parse(spec: &str, current: &str) -> Option<Self> {
        if let Some(name) = spec.strip_prefix(':') {
            return Some(Self::Label(name.to_owned()));
        }
        if let Some(name) = spec.strip_prefix("command ") {
            return Some(Self::Command(name.to_owned()));
        }
        let mut parts = spec.rsplitn(3, ':');
        let last = parts.next()?.parse::<usize>().ok().filter(|n| *n > 0)?;
        let (file, line, column) = match parts.next() {
            None => (current, last, None),
            Some(part) => match part.parse::<usize>() {
                Ok(line) => (parts.next().unwrap_or(current), line, Some(last)),
                Err(_) => (spec.rsplit_once(':')?.0, last, None),
            },
        };
        (line > 0).then(|| Self::Line(ScriptPath::new(file.trim_matches('"')), line, column))
    }

    pub fn same_location(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Line(a, line, col), Self::Line(b, other_line, other_col)) => {
                line == other_line && col == other_col && a.matches(b)
            }
            _ => self == other,
        }
    }

    fn matches(&self, loc: &Location, text: &str) -> bool {
        match self {
            Self::Line(file, line, column) => {
                *line == loc.line
                    && column.is_none_or(|c| c == loc.column)
                    && same_file(file, &loc.file)
            }
            Self::Label(name) => loc.file.label_target(name, loc.line),
            Self::Command(name) => {
                let command = syntax::decode_command_name(syntax::split_first_raw_word(text).0);
                name.eq_ignore_ascii_case(&command)
                    || crate::commands::attached_command(&command)
                        .is_some_and(|word| word.eq_ignore_ascii_case(name))
            }
            Self::Watch(_) => false,
        }
    }
}

pub(super) struct Point {
    pub target: Target,
    pub enabled: bool,
    pub temporary: bool,
    pub condition: String,
    pub ignore: usize,
    pub hits: usize,
    pub log: Option<String>,
}

#[derive(Default)]
pub(super) struct Breakpoints {
    pub items: BTreeMap<Id, Point>,
    pub pause: BTreeSet<Id>,
    pub failures: bool,
    next: usize,
}

impl Breakpoints {
    pub fn add(&mut self, target: Target) -> (Id, &mut Point) {
        self.next += 1;
        let point = self.items.entry(self.next).or_insert(Point {
            target,
            enabled: true,
            temporary: false,
            condition: String::new(),
            ignore: 0,
            hits: 0,
            log: None,
        });
        (self.next, point)
    }
    pub fn before(
        &mut self,
        thread: Id,
        shell: &Shell,
        loc: &Location,
        text: &str,
        boundary: Boundary,
        events: &mpsc::Sender<Event>,
    ) -> Option<Reason> {
        let mut stop = self.pause.remove(&thread).then_some(Reason::Pause);
        if boundary == Boundary::Pipeline {
            return stop;
        }
        self.items.retain(|&id, p| {
            let relevant = match p.target {
                Target::Watch(_) => false,
                Target::Command(_) => matches!(boundary, Boundary::Control | Boundary::Dispatch),
                _ => boundary != Boundary::Dispatch,
            };
            if !relevant {
                return true;
            }
            if !p.enabled || !p.target.matches(loc, text) {
                return true;
            }
            if !p.condition.is_empty() {
                match shell.debug_condition(&p.condition) {
                    Ok(false) => return true,
                    Err(err) => {
                        let _ = events.send(Event::Log(format!("Breakpoint {id}: {err}")));
                        stop = Some(Reason::Break(id));
                        return true;
                    }
                    Ok(true) => {}
                }
            }
            p.hits += 1;
            if p.hits <= p.ignore {
                return true;
            }
            if let Some(message) = &p.log {
                let _ = events.send(Event::Log(format!(
                    "{loc}  {}",
                    shell.debug_message(message)
                )));
            } else {
                stop.get_or_insert(Reason::Break(id));
            }
            !p.temporary
        });
        stop
    }

    pub fn baseline(&self, values: &mut BTreeMap<Id, Option<String>>, shell: &Shell) {
        values.clear();
        for (&id, p) in &self.items {
            if p.enabled
                && let Target::Watch(name) = &p.target
            {
                values.insert(id, shell.env.get(name).cloned());
            }
        }
    }

    pub fn after(
        &mut self,
        values: &mut BTreeMap<Id, Option<String>>,
        shell: &Shell,
    ) -> Option<Reason> {
        for (&id, value) in values.iter_mut() {
            let Some(p) = self.items.get_mut(&id) else {
                continue;
            };
            let Target::Watch(name) = &p.target else {
                continue;
            };
            let now = shell.env.get(name);
            if p.enabled && now != value.as_ref() {
                if !p.condition.is_empty()
                    && matches!(shell.debug_condition(&p.condition), Ok(false))
                {
                    continue;
                }
                p.hits += 1;
                if p.hits <= p.ignore {
                    continue;
                }
                let show = |v: Option<&String>| {
                    v.map_or_else(|| "<undefined>".into(), |s| format!("{s:?}"))
                };
                return Some(Reason::Change(
                    id,
                    format!("{name} = {} -> {}", show(value.as_ref()), show(now)),
                ));
            }
        }
        (self.failures && shell.command_status() != 0)
            .then(|| Reason::Failure(shell.command_status()))
    }
}
