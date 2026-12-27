//! The line debugger owns a separate console, never the script's descriptors.

use std::collections::BTreeSet;
use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};

use rustyline::{Editor, history::DefaultHistory};

use super::breakpoints::Target;
use super::{Controller, Edit, Event, Id, Location, Resume, Shell, Snapshot, console_text};

// Format an entire diagnostic before escaping it. File names, arguments and
// even errors can contain script text. Only the debugger supplies line breaks.
macro_rules! diagnostic {
    ($out:expr, $($args:tt)*) => {
        writeln!($out, "{}", console_text(&format!($($args)*)))
    };
}

const HELP: &[(&str, &str)] = &[
    ("step", "s   Enter the next command or call"),
    ("next", "n   Step over the current operation"),
    ("finish", "Return from this batch frame"),
    (
        "continue",
        "c   Resume all stopped threads, or use continue thread",
    ),
    (
        "until",
        "[file:]line[:column]   Run to a temporary breakpoint",
    ),
    ("quit", "q   Terminate the session"),
    (
        "break",
        "b   [file:]line[:column], :label or command NAME [if TEST]",
    ),
    ("tbreak", "Like break, removed on first hit"),
    (
        "log",
        "LOCATION MESSAGE   Substitute {name} without stopping",
    ),
    ("clear", "LOCATION   Remove matching breakpoints"),
    ("delete", "ID or all"),
    ("enable", "ID"),
    ("disable", "ID"),
    ("ignore", "ID COUNT   Skip the next COUNT hits"),
    (
        "condition",
        "ID [TEST]   DEFINED var, ERRORLEVEL n, or comparison",
    ),
    ("watch", "NAME   Stop on a change"),
    ("unwatch", "NAME"),
    ("failures", "on or off   Stop on nonzero status"),
    ("display", "NAME   Print at each stop"),
    ("undisplay", "NAME"),
    ("list", "l   [line]   Show source"),
    ("where", "bt  Show call stack"),
    ("frame", "NUMBER   Select a frame"),
    ("up", "Caller"),
    ("down", "Callee"),
    ("print", "p   NAME, %1, %*, %%i or status"),
    ("env", "[prefix]   Inspect environment"),
    ("args", "Positional arguments and SHIFT count"),
    ("locals", "FOR bindings and arguments"),
    ("status", "Interpreter state and directories"),
    ("expand", "Current source and percent expansion"),
    ("last", "Last dispatched command and its status"),
    ("history", "Recent execution events"),
    ("set", "NAME=value   Edit a variable"),
    ("unset", "NAME   Remove a variable"),
    (
        "exec",
        "COMMAND   Copied state, real file and process effects",
    ),
    (
        "exec!",
        "COMMAND   Also apply environment, directory and status changes",
    ),
    ("threads", "List execution threads"),
    ("thread", "ID   Select a stopped thread"),
    ("info", "List breakpoints and hit counts"),
    ("help", "[command]"),
];

struct Helper;
impl rustyline::Helper for Helper {}
impl rustyline::validate::Validator for Helper {}
impl rustyline::highlight::Highlighter for Helper {}
impl rustyline::hint::Hinter for Helper {
    type Hint = String;
}
impl rustyline::completion::Completer for Helper {
    type Candidate = String;
    fn complete(
        &self,
        line: &str,
        pos: usize,
        _: &rustyline::Context<'_>,
    ) -> rustyline::Result<(usize, Vec<String>)> {
        Ok((
            0,
            HELP.iter()
                .filter(|(name, _)| name.starts_with(&line[..pos]))
                .map(|(name, _)| name.to_string())
                .collect(),
        ))
    }
}

enum Input {
    File(BufReader<File>),
    Basic(BufReader<File>),
    Console(Box<Editor<Helper, DefaultHistory>>),
}

struct Terminal {
    input: Input,
    out: Box<dyn Write>,
    color: bool,
    selected: Id,
    frame: usize,
    displays: BTreeSet<String>,
}

pub(crate) fn start(
    shell: Shell,
    commands: Option<&str>,
    execute: impl FnOnce(&mut Shell) -> io::Result<i32> + Send,
) -> io::Result<i32> {
    let (input, out, color): (Input, Box<dyn Write>, bool) = if let Some(path) = commands {
        (
            Input::File(BufReader::new(File::open(path)?)),
            Box::new(io::stderr()),
            false,
        )
    } else {
        let (input, output) = if cfg!(windows) {
            ("CONIN$", "CONOUT$")
        } else {
            ("/dev/tty", "/dev/tty")
        };
        let error = |_| {
            io::Error::other("--debug requires a controlling terminal or --debug-commands FILE")
        };
        let device = File::open(input).map_err(error)?;
        let out = OpenOptions::new().write(true).open(output).map_err(error)?;
        // Rustyline falls back to process stdin on basic terminals, which
        // would take bytes intended for SET /P or a child process.
        if std::env::var("TERM")
            .is_ok_and(|s| matches!(s.to_ascii_lowercase().as_str(), "dumb" | "cons25" | "emacs"))
        {
            (Input::Basic(BufReader::new(device)), Box::new(out), false)
        } else {
            let config = rustyline::Config::builder()
                .behavior(rustyline::config::Behavior::PreferTerm)
                .build();
            let mut editor = Editor::with_config(config).map_err(io::Error::other)?;
            editor.set_helper(Some(Helper));
            (
                Input::Console(Box::new(editor)),
                Box::new(out),
                std::env::var_os("NO_COLOR").is_none()
                    && std::env::var("TERM").is_ok_and(|s| s != "dumb"),
            )
        }
    };
    let mut terminal = Terminal {
        input,
        out,
        color,
        selected: 0,
        frame: 0,
        displays: BTreeSet::new(),
    };
    super::run(shell, true, execute, |controller| terminal.run(controller))
}

impl Terminal {
    fn line(&mut self) -> io::Result<Option<String>> {
        // Serialize console input with concurrent batch readers. Scripted
        // sessions always use their own file and need no console ownership.
        let _input = (!matches!(self.input, Input::File(_))).then(|| io::stdin().lock());
        if matches!(self.input, Input::Basic(_)) {
            write!(self.out, "(bn) ")?;
        }
        self.out.flush()?;
        loop {
            match &mut self.input {
                Input::File(file) | Input::Basic(file) => {
                    let mut line = String::new();
                    if file.read_line(&mut line)? == 0 {
                        return Ok(None);
                    }
                    if !line.trim().is_empty() && !line.trim_start().starts_with('#') {
                        return Ok(Some(line));
                    }
                }
                Input::Console(editor) => match editor.readline("(bn) ") {
                    Ok(line) => {
                        let _ = editor.add_history_entry(&line);
                        return Ok(Some(line));
                    }
                    Err(rustyline::error::ReadlineError::Interrupted) => continue,
                    Err(rustyline::error::ReadlineError::Eof) => return Ok(None),
                    Err(e) => return Err(io::Error::other(e)),
                },
            }
        }
    }

    fn run(&mut self, c: &mut Controller) -> io::Result<Option<i32>> {
        loop {
            // Drain notifications between commands, including concurrent
            // stops that arrived while the user was at the prompt.
            while let Ok(event) = if c.stops.is_empty() {
                c.rx.recv().map_err(|_| ())
            } else {
                c.rx.try_recv().map_err(|_| ())
            } {
                match &event {
                    Event::Log(text) => diagnostic!(self.out, "{text}")?,
                    Event::Stop(p) if c.stops.contains_key(&self.selected) => diagnostic!(
                        self.out,
                        "Thread {} stopped at {}",
                        p.id,
                        p.view.stack[0].location
                    )?,
                    _ => {}
                }
                if let Some(status) = c.update(event) {
                    return status.map(Some);
                }
            }
            if !c.stops.contains_key(&self.selected) {
                let Some(&id) = c.stops.keys().next() else {
                    continue;
                };
                self.select(c, id)?;
            }
            let Some(line) = self.line()? else {
                return Ok(None);
            };
            match self.command(c, line.trim()) {
                Ok(true) => return Ok(None),
                Err(err) => diagnostic!(self.out, "Error: {err}")?,
                _ => {}
            }
        }
    }

    fn select(&mut self, c: &Controller, id: Id) -> io::Result<()> {
        let stop = c
            .stops
            .get(&id)
            .ok_or_else(|| io::Error::other("Thread is not stopped"))?;
        self.selected = id;
        self.frame = 0;
        let loc = &stop.view.stack[0].location;
        diagnostic!(self.out, "{} in {loc} [thread {id}]", stop.reason)?;
        self.list(loc, loc.line, 2)?;
        for key in &self.displays {
            diagnostic!(
                self.out,
                "{key} = {}",
                stop.view.value(key, 0).unwrap_or("<undefined>")
            )?;
        }
        Ok(())
    }

    fn list(&mut self, loc: &Location, line: usize, radius: usize) -> io::Result<()> {
        for i in line.saturating_sub(radius).max(1)..=line.saturating_add(radius) {
            if let Some(text) = loc.file.line(i) {
                let marker = if i != loc.line {
                    " "
                } else if self.color {
                    "\x1b[1;32m>\x1b[0m"
                } else {
                    ">"
                };
                // The color around the marker belongs to the debugger.
                writeln!(self.out, "{i:5} {marker} {}", console_text(text))?;
            }
        }
        Ok(())
    }

    fn command(&mut self, c: &mut Controller, line: &str) -> io::Result<bool> {
        let (name, arg) = words(line);
        let id = self.selected;
        let stop = c.stops.get_mut(&id).unwrap();
        let view = &stop.view;
        let loc = &view.stack[self.frame].location;
        let invalid = || io::Error::other("Invalid argument or breakpoint number. Try help.");
        let target = |s: &str| Target::parse(s, &loc.file.name).ok_or_else(invalid);
        match name {
            "" => {}
            "q" | "quit" => return Ok(true),
            "s" | "step" | "n" | "next" | "finish" | "c" | "continue" | "until" => {
                let action = match name {
                    "s" | "step" => Resume::Step,
                    "n" | "next" => Resume::Next,
                    "finish" => Resume::Finish,
                    "until" => {
                        c.session
                            .points
                            .lock()
                            .unwrap()
                            .add(target(arg)?)
                            .1
                            .temporary = true;
                        Resume::Continue
                    }
                    _ => Resume::Continue,
                };
                c.resume(
                    id,
                    action,
                    matches!(action, Resume::Continue) && arg != "thread",
                );
                self.selected = 0;
            }
            "b" | "break" | "tbreak" | "watch" | "log" => {
                let (spec, condition) = arg.split_once(" if ").unwrap_or((arg, ""));
                let (spec, log) = if name == "log" {
                    let (spec, msg) = words(spec);
                    (spec, Some(msg.into()))
                } else {
                    (spec, None)
                };
                if spec.is_empty() {
                    return Err(invalid());
                }
                let point = if name == "watch" {
                    Target::Watch(spec.into())
                } else {
                    target(spec)?
                };
                let mut points = c.session.points.lock().unwrap();
                let (id, p) = points.add(point);
                p.condition = condition.into();
                p.temporary = name == "tbreak";
                p.log = log;
                diagnostic!(
                    self.out,
                    "{} {id} at {spec}",
                    if name == "watch" {
                        "Watchpoint"
                    } else {
                        "Breakpoint"
                    }
                )?;
            }
            "clear" | "unwatch" => {
                let point = if name == "unwatch" {
                    Target::Watch(arg.into())
                } else {
                    target(arg)?
                };
                c.session
                    .points
                    .lock()
                    .unwrap()
                    .items
                    .retain(|_, p| !p.target.same_location(&point));
            }
            "delete" | "enable" | "disable" | "ignore" | "condition" => {
                let mut points = c.session.points.lock().unwrap();
                if name == "delete" && arg == "all" {
                    points.items.clear();
                    return Ok(false);
                }
                let (number, tail) = words(arg);
                let id = number.parse().map_err(|_| invalid())?;
                let p = points.items.get_mut(&id).ok_or_else(invalid)?;
                match name {
                    "delete" => {
                        points.items.remove(&id);
                    }
                    "ignore" => {
                        p.ignore = p.hits.saturating_add(tail.parse().map_err(|_| invalid())?)
                    }
                    "condition" => p.condition = tail.into(),
                    _ => p.enabled = name == "enable",
                }
            }
            "failures" => {
                c.session.points.lock().unwrap().failures = match arg {
                    "on" => true,
                    "off" => false,
                    _ => return Err(invalid()),
                }
            }
            "info" => {
                for (id, p) in &c.session.points.lock().unwrap().items {
                    diagnostic!(
                        self.out,
                        "{id} {} {:?} hits={} {}",
                        if p.enabled { "enabled" } else { "disabled" },
                        p.target,
                        p.hits,
                        p.condition
                    )?;
                }
            }
            "display" => {
                self.displays.insert(arg.into());
            }
            "undisplay" => {
                self.displays.remove(arg);
            }
            "list" | "l" => self.list(
                loc,
                if arg.is_empty() {
                    loc.line
                } else {
                    arg.parse().map_err(|_| invalid())?
                },
                5,
            )?,
            "bt" | "where" => {
                for (i, f) in view.stack.iter().enumerate() {
                    diagnostic!(self.out, "#{i} {}  {}", f.location, f.tail)?;
                }
            }
            "frame" | "up" | "down" => {
                let frame = match name {
                    "up" => self.frame + 1,
                    "down" => self.frame.checked_sub(1).ok_or_else(invalid)?,
                    _ => arg.parse().map_err(|_| invalid())?,
                };
                let loc = &view.stack.get(frame).ok_or_else(invalid)?.location;
                self.frame = frame;
                self.list(loc, loc.line, 2)?;
            }
            "threads" => {
                for (key, info) in &c.threads {
                    let name = &info.name;
                    diagnostic!(
                        self.out,
                        "{} {key} {name}  {}",
                        if *key == id { "*" } else { " " },
                        if c.stops.contains_key(key) {
                            "stopped"
                        } else {
                            "running"
                        }
                    )?;
                }
            }
            "thread" => self.select(c, arg.parse().map_err(|_| invalid())?)?,
            "help" | "h" | "?" => {
                for (key, help) in HELP {
                    if arg.is_empty() || arg == *key {
                        diagnostic!(self.out, "{key:12} {help}")?;
                    }
                }
            }
            "set" | "unset" | "exec" | "exec!" => {
                if self.frame != 0 {
                    return Err(io::Error::other("Select frame 0 to edit live state"));
                }
                let edit = match name {
                    "set" => {
                        let (k, v) = arg.split_once('=').ok_or_else(invalid)?;
                        Edit::Set(k.into(), v.into())
                    }
                    "unset" => Edit::Set(arg.into(), String::new()),
                    _ => Edit::Eval(arg.into(), name == "exec!"),
                };
                let output = stop.edit(edit)?;
                for line in output.lines() {
                    diagnostic!(self.out, "{line}")?;
                }
            }
            _ => inspect(&mut self.out, view, self.frame, name, arg)?,
        }
        Ok(false)
    }
}

fn words(line: &str) -> (&str, &str) {
    line.split_once(char::is_whitespace)
        .map(|(key, tail)| (key, tail.trim_start()))
        .unwrap_or((line, ""))
}

fn inspect(
    out: &mut impl Write,
    v: &Snapshot,
    index: usize,
    command: &str,
    arg: &str,
) -> io::Result<()> {
    let frame = &v.stack[index];
    match command {
        "p" | "print" => diagnostic!(
            out,
            "{arg} = {}",
            v.value(arg, index).unwrap_or("<undefined>")
        )?,
        "env" | "status" => {
            for (k, val) in if command == "env" { &v.env } else { &v.state } {
                if k.to_uppercase().starts_with(&arg.to_uppercase()) {
                    diagnostic!(out, "{k}={val}")?;
                }
            }
        }
        "locals" | "args" => {
            diagnostic!(out, "SHIFT={}  %*={}", frame.shifts, frame.tail)?;
            for (i, val) in frame.args.iter().enumerate() {
                diagnostic!(out, "%{i}={val}")?;
            }
            if command == "locals" {
                for (key, val) in &v.bindings {
                    diagnostic!(out, "%%{key}={val}")?;
                }
            }
        }
        "history" => {
            for line in &v.history {
                diagnostic!(out, "{line}")?;
            }
        }
        "expand" => {
            let loc = &frame.location;
            diagnostic!(
                out,
                "Source   {}",
                loc.file.line(loc.line).unwrap_or("").trim()
            )?;
            if index == 0 {
                diagnostic!(out, "Percent  {}", v.percent)?;
                if let Some(ready) = &v.ready {
                    diagnostic!(out, "Ready    {ready}")?;
                } else if v.state["delayed"] == "true" {
                    for name in v.percent.split('!').skip(1).step_by(2) {
                        if let Some(value) = v.value(name, index) {
                            diagnostic!(out, "Live {name} = {value:?}")?;
                        }
                    }
                    diagnostic!(out, "Delayed  pending")?;
                }
            }
        }
        "last" => {
            if let Some(i) = v.history.iter().rposition(|e| e.starts_with("run ")) {
                diagnostic!(out, "{}", v.history[i])?;
                if let Some(status) = v.history[i..].iter().find(|e| e.starts_with("status=")) {
                    diagnostic!(out, "{status}")?;
                }
            } else {
                diagnostic!(out, "No command dispatched")?;
            }
        }
        _ => return Err(io::Error::other("Unknown debugger command. Try help.")),
    }
    Ok(())
}
