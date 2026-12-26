//! Interpreter state, status, and child shell construction.

mod batch;
mod control;
mod debug;
mod diagnostics;
mod dispatch;
mod doskey;
mod environment;
mod execute;
mod expansion;
mod launch;
mod program_lookup;
mod prompt;
mod replace;
#[cfg(test)]
pub(crate) mod trace;

#[cfg(windows)]
pub(crate) use dispatch::ExpandedCommand;
pub(crate) use environment::{Environment, ExpansionModes};
pub(crate) use launch::StartRequest;

use std::collections::BTreeMap;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicU16;

use crate::filesystem::ShellPaths;
use crate::io::Streams;
use crate::platform::interrupt::Cancellation;
use crate::syntax::Body;
use batch::BatchFrame;
use program_lookup::is_batch;

pub(crate) struct Shell {
    cancellation: Cancellation<'static>,
    pub(crate) paths: ShellPaths,
    pub(crate) env: Environment,
    startup_env: Environment,
    status: Status,
    pub(crate) completion: bool,
    pub(crate) verify: bool,
    pub(crate) tracing: bool,
    debug: Option<Box<crate::debugger::Debugger>>,
    // /Q suppresses command display independently of the ECHO setting.
    quiet: bool,
    pub(crate) echo: bool,
    pub(crate) extensions: bool,
    pub(crate) delayed: bool,
    pub(crate) console_code_page: Arc<AtomicU16>,
    pub(crate) doskey: doskey::Doskey,
    directory_stack: Vec<ShellPaths>,
    frames: Vec<BatchFrame>,
    inherited_frames: usize,
    for_variables: BTreeMap<char, String>,
    executable: Option<Arc<PathBuf>>,
    pub(crate) command_line: Option<Arc<str>>,
    #[cfg(unix)]
    pub(crate) executable_mappings: Arc<BTreeMap<String, String>>,
    program_lookup_cache: program_lookup::ProgramLookupCache,
}

// `&&` and `||` test whether the last command succeeded. `%ERRORLEVEL%`
// can still show an earlier failure if that command left it unchanged.
#[derive(Clone, Copy, Default)]
struct Status {
    command: i32,
    errorlevel: i32,
}

pub(crate) enum ControlFlow {
    Continue,
    JumpToLabel(String),
    Chain(Box<Streams>),
    ReturnFromBatch,
    ExitShell,
    Interrupted,
}

pub(crate) type ExecutionResult = io::Result<ControlFlow>;

impl Shell {
    // PUSHD saves a directory, not the set of drives that existed at the time.
    pub(crate) fn substitute(&mut self, id: char, target: Option<&str>) -> io::Result<()> {
        let root = target
            .map(|text| self.paths.resolve_path(text))
            .transpose()?;
        if root.is_none()
            && self
                .directory_stack
                .iter()
                .any(|paths| !paths.can_remove(id))
        {
            return Err(io::Error::other("Drive in use"));
        }
        self.paths.substitute(id, root.as_deref())?;
        for paths in &mut self.directory_stack {
            paths.substitute(id, root.as_deref())?;
        }
        Ok(())
    }

    pub(crate) fn active_page(&self) -> u16 {
        match self
            .console_code_page
            .load(std::sync::atomic::Ordering::Relaxed)
        {
            0 => 437,
            page => page,
        }
    }

    pub(crate) fn new() -> io::Result<Self> {
        let mut env = Environment::from_host();
        let executable = std::env::current_exe().ok().map(Arc::new);
        if let Some(path) = &executable {
            env.insert("COMSPEC".into(), path.to_string_lossy().into_owned());
        }
        if env.get("PATHEXT").is_none() {
            env.insert("PATHEXT".into(), ".COM;.EXE;.BAT;.CMD".into());
        }
        Ok(Self {
            cancellation: Cancellation::disabled(),
            paths: ShellPaths::new()?,
            startup_env: env.fork(),
            env,
            status: Status::default(),
            executable,
            command_line: None,
            #[cfg(unix)]
            executable_mappings: Arc::default(),
            program_lookup_cache: program_lookup::ProgramLookupCache::default(),
            completion: true,
            verify: false,
            tracing: false,
            debug: None,
            quiet: false,
            echo: true,
            extensions: true,
            delayed: false,
            console_code_page: Arc::new(AtomicU16::new(0)),
            doskey: Default::default(),
            directory_stack: Vec::new(),
            frames: Vec::new(),
            inherited_frames: 0,
            for_variables: BTreeMap::new(),
        })
    }

    /// Let && proceed while leaving %ERRORLEVEL% at its previous value.
    pub(crate) fn succeed_preserving_errorlevel(&mut self) -> ExecutionResult {
        self.status.command = 0;
        Ok(ControlFlow::Continue)
    }

    pub(crate) fn complete_with_status(&mut self, code: i32) -> ExecutionResult {
        self.status.errorlevel = code;
        self.status.command = code;
        Ok(ControlFlow::Continue)
    }

    pub(crate) fn cancellation(&self) -> Cancellation<'_> {
        self.cancellation
    }

    pub(crate) fn errorlevel(&self) -> i32 {
        self.status.errorlevel
    }

    pub(crate) fn set_errorlevel(&mut self, code: i32) {
        self.status.errorlevel = code;
    }

    pub(crate) fn command_status(&self) -> i32 {
        self.status.command
    }

    pub(crate) fn set_command_status(&mut self, code: i32) {
        self.status.command = code;
    }

    pub(crate) fn in_batch(&self) -> bool {
        !self.frames.is_empty()
    }

    pub(crate) fn push_directory(&mut self, directory: &str) -> io::Result<()> {
        let previous = self.paths.clone();
        self.paths.change_working_dir(directory, true)?;
        self.directory_stack.push(previous);
        Ok(())
    }

    pub(crate) fn pop_directory(&mut self) {
        if let Some(previous) = self.directory_stack.pop() {
            self.paths = previous;
        }
    }

    pub(crate) fn expand_late(&self, text: &str) -> String {
        self.expand_delayed(&self.expand_for_variables(text))
            .into_owned()
    }

    pub(crate) fn execute_with_for_variables(
        &mut self,
        values: Vec<(char, String)>,
        body: &Body<'_>,
        streams: &mut Streams,
    ) -> ExecutionResult {
        let old: Vec<_> = values
            .into_iter()
            .map(|(key, value)| (key, self.for_variables.insert(key, value)))
            .collect();
        let result = self.execute_loop_body(body, streams);
        for (key, value) in old.into_iter().rev() {
            self.restore_for_binding(key, value);
        }
        result
    }

    pub(crate) fn execute_with_for_variable(
        &mut self,
        key: char,
        value: String,
        body: &Body<'_>,
        streams: &mut Streams,
    ) -> ExecutionResult {
        let prior = self.for_variables.insert(key, value);
        let result = self.execute_loop_body(body, streams);
        self.restore_for_binding(key, prior);
        result
    }

    fn restore_for_binding(&mut self, key: char, previous: Option<String>) {
        if let Some(value) = previous {
            self.for_variables.insert(key, value);
        } else {
            self.for_variables.remove(&key);
        }
    }

    /// Pipeline stages and FORFILES inherit batch arguments and the changes
    /// saved by SETLOCAL. They can update their own variables without
    /// changing the caller's environment.
    pub(crate) fn child_inheriting_batch_context(&self) -> Self {
        self.child(self.env.fork_with_scopes(), self.frames.clone())
    }

    /// Nested CMD inherits variables, including the current FOR values.
    /// It starts with an empty call stack and no active SETLOCAL scopes.
    fn detached_child(&self) -> Self {
        Self {
            quiet: false,
            echo: true,
            ..self.child(self.env.fork(), Vec::new())
        }
    }

    fn child(&self, env: Environment, frames: Vec<BatchFrame>) -> Self {
        Self {
            cancellation: self.cancellation,
            paths: self.paths.clone(),
            env,
            startup_env: self.startup_env.fork(),
            status: self.status,
            completion: self.completion,
            verify: self.verify,
            tracing: self.tracing,
            debug: self.debug.clone(),
            quiet: self.quiet,
            echo: self.echo,
            extensions: self.extensions,
            delayed: self.delayed,
            console_code_page: Arc::clone(&self.console_code_page),
            doskey: self.doskey.clone(),
            directory_stack: self.directory_stack.clone(),
            inherited_frames: frames.len(),
            frames,
            for_variables: self.for_variables.clone(),
            executable: self.executable.clone(),
            command_line: self.command_line.clone(),
            #[cfg(unix)]
            executable_mappings: self.executable_mappings.clone(),
            program_lookup_cache: self.program_lookup_cache.clone(),
        }
    }
}
