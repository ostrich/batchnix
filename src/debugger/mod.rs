//! Shared execution control for terminal and editor sessions.
//!
//! Each interpreter owns its shell. At a stop it sends a snapshot to the
//! controller and services requests on its own thread. Never hold a session
//! lock while waiting for the user, running a command or draining a pipe.

mod breakpoints;
pub(crate) mod dap;
mod terminal;

use std::collections::{BTreeMap, VecDeque};
use std::io;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};

use crate::platform::interrupt;
use crate::shell::Shell;
use crate::syntax::location::{Location, Source, SourceMap};
use breakpoints::{Breakpoints, Reason};

pub(crate) use terminal::start;

type Id = usize;

#[derive(Clone, Copy)]
enum Resume {
    Step,
    Next,
    Finish,
    Continue,
}

enum Plan {
    Entry,
    Step,
    Next(usize),
    Finish(usize),
    Running,
}

impl Plan {
    fn stops(&self, depth: usize, frames: usize) -> bool {
        match self {
            Self::Entry | Self::Step => true,
            Self::Next(limit) => depth <= *limit,
            Self::Finish(limit) => frames < *limit,
            Self::Running => false,
        }
    }
}

pub(crate) struct Frame {
    pub location: Location,
    pub args: Vec<String>,
    pub tail: String,
    pub shifts: usize,
}

#[derive(Default)]
pub(crate) struct Snapshot {
    pub stack: Vec<Frame>,
    pub env: BTreeMap<String, String>,
    pub bindings: BTreeMap<String, String>,
    pub state: BTreeMap<String, String>,
    pub history: Vec<String>,
    pub percent: String,
}

impl Snapshot {
    fn value(&self, name: &str, frame: usize) -> Option<&str> {
        let current = self.stack.get(frame)?;
        if name == "%*" {
            return Some(&current.tail);
        }
        if let Some(key) = name.strip_prefix('%') {
            if let Ok(i) = key.parse::<usize>() {
                return current.args.get(i).map(String::as_str);
            }
            if let Some(v) = self.bindings.get(key.trim_start_matches('%')) {
                return Some(v);
            }
        }
        let key = name.trim_matches(['%', '!']);
        self.env
            .iter()
            .chain(self.state.iter())
            .find(|(n, _)| n.eq_ignore_ascii_case(key))
            .map(|(_, v)| v.as_str())
    }
}

enum Edit {
    Set(String, String),
    Eval(String, bool),
}
enum Action {
    Resume(Resume),
    Edit(Edit, mpsc::Sender<(Snapshot, io::Result<String>)>),
}

struct Pause {
    id: Id,
    reason: Reason,
    view: Snapshot,
    send: mpsc::Sender<Action>,
}

impl Pause {
    fn edit(&mut self, change: Edit) -> io::Result<String> {
        let (tx, rx) = mpsc::channel();
        self.send
            .send(Action::Edit(change, tx))
            .map_err(|_| io::Error::other("Worker exited"))?;
        let (snapshot, result) = rx.recv().map_err(|_| io::Error::other("Worker exited"))?;
        self.view = snapshot;
        result
    }
}

enum Event {
    Request(serde_json::Value),
    Start(Id, String),
    Exit(Id),
    Stop(Box<Pause>),
    Log(String),
    Loaded(Arc<Source>),
    Done(io::Result<i32>),
}

struct Session {
    events: mpsc::Sender<Event>,
    points: Mutex<Breakpoints>,
    next: AtomicUsize,
}

struct Worker {
    id: Id,
    session: Arc<Session>,
    plan: Mutex<Plan>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.session.events.send(Event::Exit(self.id));
    }
}

#[derive(Clone)]
pub(crate) struct Debugger {
    worker: Arc<Worker>,
    pub map: Option<Arc<SourceMap>>,
    pub current: Option<Location>,
    pub callers: Vec<Location>,
    depth: usize,
    history: VecDeque<String>,
    watched: BTreeMap<Id, Option<String>>,
}

impl Debugger {
    fn new(session: Arc<Session>, entry: bool) -> Self {
        Self {
            worker: session.worker(
                "main".into(),
                if entry { Plan::Entry } else { Plan::Running },
            ),
            map: None,
            current: None,
            callers: Vec::new(),
            depth: 0,
            history: VecDeque::new(),
            watched: BTreeMap::new(),
        }
    }

    pub fn loaded(&self, file: Arc<Source>) {
        let _ = self.worker.session.events.send(Event::Loaded(file));
    }

    // Synchronous nested shells share a stepping plan. A concurrent stage
    // gets its own plan, so resuming one reader never blocks other readers.
    pub fn fork_worker(&mut self, name: String) {
        let plan = if matches!(*self.worker.plan.lock().unwrap(), Plan::Step) {
            Plan::Step
        } else {
            Plan::Running
        };
        self.worker = self.worker.session.worker(name, plan);
    }

    pub fn record(&mut self, event: impl std::fmt::Display) {
        if self.history.len() == 128 {
            self.history.pop_front();
        }
        self.history.push_back(event.to_string());
    }

    fn snapshot(&self, shell: &Shell, source: &str) -> Snapshot {
        let mut view = shell.debug_snapshot(self);
        view.percent = source.trim().to_string();
        view.history = self.history.iter().cloned().collect();
        view
    }

    pub fn enter(&mut self, shell: &mut Shell, source: &str) {
        if let Some(location) = self.map.as_ref().and_then(|m| m.location(source)) {
            self.current = Some(location);
        }
        self.depth += 1;
        let Some(loc) = &self.current else { return };
        let worker = &self.worker;
        let session = &worker.session;
        let mut reason =
            session
                .points
                .lock()
                .unwrap()
                .before(worker.id, shell, loc, source, &session.events);
        let frames = self.callers.len();
        {
            let plan = worker.plan.lock().unwrap();
            if reason.is_none() && plan.stops(self.depth, frames) {
                reason = Some(if matches!(*plan, Plan::Entry) {
                    Reason::Entry
                } else {
                    Reason::Step
                });
            }
        }
        if let Some(why) = reason {
            self.pause(shell, source, why);
        }
        self.baseline(shell);
    }

    fn baseline(&mut self, shell: &Shell) {
        self.worker
            .session
            .points
            .lock()
            .unwrap()
            .baseline(&mut self.watched, shell);
    }

    pub fn leave(&mut self, shell: &mut Shell, source: &str, completed: bool) {
        if completed && !shell.cancellation().requested() {
            let reason = self
                .worker
                .session
                .points
                .lock()
                .unwrap()
                .after(&mut self.watched, shell);
            if let Some(why) = reason {
                self.pause(shell, source, why);
                self.baseline(shell);
            }
        }
        self.depth -= 1;
    }

    fn pause(&mut self, shell: &mut Shell, source: &str, reason: Reason) {
        let (send, receive) = mpsc::channel();
        let worker = &self.worker;
        let stop = Pause {
            id: worker.id,
            reason,
            view: self.snapshot(shell, source),
            send,
        };
        if worker
            .session
            .events
            .send(Event::Stop(Box::new(stop)))
            .is_err()
        {
            return;
        }
        while !shell.cancellation().requested() {
            match receive.recv_timeout(std::time::Duration::from_millis(100)) {
                Ok(Action::Resume(action)) => {
                    *worker.plan.lock().unwrap() = match action {
                        Resume::Step => Plan::Step,
                        Resume::Next => Plan::Next(self.depth),
                        Resume::Finish => Plan::Finish(self.callers.len()),
                        Resume::Continue => Plan::Running,
                    };
                    return;
                }
                Ok(Action::Edit(edit, reply)) => {
                    let result = match edit {
                        Edit::Set(name, value) => shell.debug_set(name, value),
                        Edit::Eval(text, live) => shell.debug_eval(&text, live),
                    };
                    let _ = reply.send((self.snapshot(shell, source), result));
                }
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(_) => return,
            }
        }
    }
}

impl Session {
    fn worker(self: &Arc<Self>, name: String, plan: Plan) -> Arc<Worker> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let _ = self.events.send(Event::Start(id, name));
        Arc::new(Worker {
            id,
            session: self.clone(),
            plan: Mutex::new(plan),
        })
    }
}

struct Controller {
    session: Arc<Session>,
    rx: mpsc::Receiver<Event>,
    names: BTreeMap<Id, String>,
    stops: BTreeMap<Id, Pause>,
    files: Vec<Arc<Source>>,
}

impl Controller {
    fn resume(&mut self, id: Id, action: Resume, all: bool) {
        self.stops.retain(|&key, stop| {
            if all || key == id {
                let _ = stop.send.send(Action::Resume(if key == id {
                    action
                } else {
                    Resume::Continue
                }));
                false
            } else {
                true
            }
        });
    }

    fn update(&mut self, event: Event) -> Option<io::Result<i32>> {
        match event {
            Event::Start(id, name) => {
                self.names.insert(id, name);
            }
            Event::Exit(id) => {
                self.names.remove(&id);
                self.stops.remove(&id);
            }
            Event::Stop(stop) => {
                self.stops.insert(stop.id, *stop);
            }
            Event::Loaded(file) => {
                if !self
                    .files
                    .iter()
                    .any(|s| s.path == file.path && s.text == file.text)
                {
                    self.files.push(file);
                }
            }
            Event::Log(_) | Event::Request(_) => {}
            Event::Done(status) => return Some(status),
        }
        None
    }
}

fn run(
    mut shell: Shell,
    entry: bool,
    execute: impl FnOnce(&mut Shell) -> io::Result<i32> + Send,
    control: impl FnOnce(&mut Controller) -> io::Result<Option<i32>>,
) -> io::Result<i32> {
    let mut owner = interrupt::install_interrupt_handler()?;
    let command = owner.begin_command();
    let (events, rx) = mpsc::channel();
    let session = Arc::new(Session {
        events,
        points: Mutex::default(),
        next: AtomicUsize::new(1),
    });
    shell.attach(Debugger::new(session.clone(), entry), command.observer());
    let mut controller = Controller {
        session: session.clone(),
        rx,
        names: BTreeMap::new(),
        stops: BTreeMap::new(),
        files: Vec::new(),
    };
    let result = std::thread::scope(|scope| {
        scope.spawn(move || {
            let status = execute(&mut shell);
            drop(shell);
            let _ = session.events.send(Event::Done(status));
        });
        let result = control(&mut controller);
        if !matches!(result, Ok(Some(_))) {
            command.cancel();
        }
        drop(controller);
        result
    });
    let interrupted = command.finish();
    Ok(if interrupted {
        result?;
        130
    } else {
        result?.unwrap_or(130)
    })
}
