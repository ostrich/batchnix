//! One DAP launch per session. The terminal and DAP both control paused
//! interpreters through the same typed requests and immutable snapshots.

mod transport;
mod variables;

use std::collections::BTreeMap;
use std::io::{self, BufReader};
use std::sync::{Arc, mpsc};

use interprocess::local_socket::Stream;
use serde_json::{Value, json};

use super::breakpoints::{Reason, Target, same_file};
use super::{Controller, Event, Id, Resume, Shell, console_text};
use variables::Handle;

pub(crate) use transport::{serve, worker};

fn capabilities() -> Value {
    json!({
        "supportsConfigurationDoneRequest":true,
        "supportsConditionalBreakpoints":true,"supportsHitConditionalBreakpoints":true,
        "supportsFunctionBreakpoints":true,"supportsLogPoints":true,
        "supportsDataBreakpoints":true,"supportsSetVariable":true,
        "supportsEvaluateForHovers":true,"supportsLoadedSourcesRequest":true,
        "supportsSingleThreadExecutionRequests":true,"supportsTerminateRequest":true,
        "exceptionBreakpointFilters":[{"filter":"failure","label":"Nonzero command status","default":false}]
    })
}

fn response(request: &Value, result: io::Result<Value>) -> Value {
    let mut msg = json!({"type":"response","request_seq":request["seq"],"command":request["command"],"success":result.is_ok()});
    match result {
        Ok(body) => msg["body"] = body,
        Err(e) => msg["message"] = json!(e.to_string()),
    }
    msg
}

fn event(name: &str, body: Value) -> Value {
    json!({"type":"event","event":name,"body":body})
}

fn number(value: &Value) -> io::Result<usize> {
    value
        .as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .ok_or_else(|| io::Error::other("Expected a nonnegative number"))
}

fn string(value: &Value) -> io::Result<&str> {
    value
        .as_str()
        .ok_or_else(|| io::Error::other("Expected a string"))
}

pub(crate) struct Adapter {
    socket: Arc<Stream>,
    launch: Value,
    line_offset: usize,
    column_offset: usize,
    handles: BTreeMap<usize, Handle>,
    next: usize,
}

impl Adapter {
    fn new(socket: Arc<Stream>, init: &Value, launch: &Value) -> Self {
        Self {
            socket,
            launch: launch.clone(),
            line_offset: usize::from(init["linesStartAt1"] == false),
            column_offset: usize::from(init["columnsStartAt1"] == false),
            handles: BTreeMap::new(),
            next: 1,
        }
    }

    fn send(&self, msg: Value) -> io::Result<()> {
        transport::write(&*self.socket, &msg)
    }

    fn launch(self) -> io::Result<i32> {
        let opts = &self.launch["arguments"];
        let mut args = Vec::new();
        if opts["trace"] == true {
            args.push("--trace".into());
        }
        if opts["noConfig"] == true {
            args.push("--no-config".into());
        }
        for (key, flag) in [("encoding", "--encoding"), ("config", "--config")] {
            if let Some(s) = opts[key].as_str() {
                args.extend([flag.into(), s.into()]);
            }
        }
        for (key, flag) in [("drives", "--drive"), ("executables", "--exe")] {
            if let Some(entries) = opts[key].as_object() {
                for (name, value) in entries {
                    args.extend([flag.into(), format!("{name}={}", string(value)?)]);
                }
            }
        }
        if opts["delayedExpansion"] == true {
            args.push("/v:on".into());
        }
        if let Some(command) = opts["command"].as_str() {
            args.extend(["/c".into(), command.into()]);
        } else {
            let program = std::path::Path::new(string(&opts["program"])?);
            if !program.is_file() {
                return Err(io::Error::other("Batch program not found"));
            }
            args.push(std::path::absolute(program)?.to_string_lossy().into_owned());
            if !opts["args"].is_null() {
                for arg in opts["args"]
                    .as_array()
                    .ok_or_else(|| io::Error::other("args must be an array"))?
                {
                    args.push(string(arg)?.into());
                }
            }
        }
        crate::cli::run_with_arguments(args, Some(self))
    }

    pub(crate) fn start(
        mut self,
        mut shell: Shell,
        execute: impl FnOnce(&mut Shell) -> io::Result<i32> + Send,
    ) -> io::Result<i32> {
        shell.env.remove("BATCHNIX_DAP_SESSION");
        if let Some(env) = self.launch["arguments"]["env"].as_object() {
            for (key, value) in env {
                shell.debug_set(
                    key.clone(),
                    if value.is_null() {
                        String::new()
                    } else {
                        string(value)?.into()
                    },
                )?;
            }
        }
        shell.debug_startup_environment();
        let entry = self.launch["arguments"]["stopOnEntry"] == true;
        let (start, gate) = mpsc::channel();
        super::run(
            shell,
            entry,
            move |shell| {
                if gate.recv().is_err() {
                    return Ok(130);
                }
                execute(shell)
            },
            move |controller| self.control(controller, start),
        )
    }

    fn control(&mut self, c: &mut Controller, start: mpsc::Sender<()>) -> io::Result<Option<i32>> {
        let mut start = Some(start);
        let socket = self.socket.clone();
        let tx = c.session.events.clone();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(&*socket);
            while let Ok(request) = transport::read(&mut reader) {
                if tx.send(Event::Request(request)).is_err() {
                    return;
                }
            }
            let _ = tx.send(Event::Request(json!({"command":"disconnect"})));
        });
        self.send(event("initialized", json!({})))?;
        while let Ok(item) = c.rx.recv() {
            match &item {
                Event::Request(request) => {
                    let command = request["command"].as_str().unwrap_or("");
                    let args = &request["arguments"];
                    let result = self.request(c, command, args);
                    let ok = result.is_ok();
                    self.send(response(request, result))?;
                    if !ok {
                        continue;
                    }
                    match command {
                        "configurationDone" => {
                            if let Some(gate) = start.take() {
                                self.send(response(&self.launch, Ok(json!({}))))?;
                                let _ = gate.send(());
                            }
                        }
                        "continue" | "stepIn" | "next" | "stepOut" => {
                            self.send(event("continued",json!({"threadId":args["threadId"],"allThreadsContinued":args["singleThread"]!=true})))?;
                        }
                        "disconnect" | "terminate" => {
                            self.send(event("exited", json!({"exitCode":130})))?;
                            return Ok(None);
                        }
                        _ => {}
                    }
                    continue;
                }
                Event::Start(id, _) => {
                    self.send(event("thread", json!({"reason":"started","threadId":id})))?
                }
                Event::Exit(id) => {
                    self.handles.retain(|_, h| h.thread != *id);
                    self.send(event("thread", json!({"reason":"exited","threadId":id})))?;
                }
                Event::Log(line) => self.output(line)?,
                Event::Stop(p) => {
                    let reason = match p.reason {
                        Reason::Entry => "entry",
                        Reason::Step => "step",
                        Reason::Pause => "pause",
                        Reason::Change(..) => "data breakpoint",
                        Reason::Failure(_) => "exception",
                        Reason::Break(_) => "breakpoint",
                    };
                    let mut info = json!({"reason":reason,"description":p.reason.to_string(),"threadId":p.id,"allThreadsStopped":false});
                    if let Reason::Break(id) | Reason::Change(id, _) = p.reason {
                        info["hitBreakpointIds"] = json!([id]);
                    }
                    self.send(event("stopped", info))?;
                }
                Event::Loaded(file) => {
                    for (&id, point) in &c.session.points.lock().unwrap().items {
                        if let Target::Line(name, line, column) = &point.target
                            && same_file(name, file)
                        {
                            self.send(event("breakpoint",json!({"reason":"changed","breakpoint":self.verified(id,*line,*column,file)})))?;
                        }
                    }
                }
                Event::Done(_) => {}
            }
            if let Some(result) = c.update(item) {
                let code = match result {
                    Ok(code) => code,
                    Err(e) => {
                        self.output(&e.to_string())?;
                        1
                    }
                };
                self.send(event("exited", json!({"exitCode":code})))?;
                return Ok(Some(code));
            }
        }
        Ok(None)
    }

    fn output(&self, line: &str) -> io::Result<()> {
        self.send(event(
            "output",
            json!({"category":"console","output":format!("{}\n",console_text(line))}),
        ))
    }

    fn request(&mut self, c: &mut Controller, command: &str, args: &Value) -> io::Result<Value> {
        match command {
            "configurationDone" | "disconnect" | "terminate" => {}
            "threads" => {
                return Ok(
                    json!({"threads":c.threads.iter().map(|(id,info)|json!({"id":id,"name":info.name})).collect::<Vec<_>>()}),
                );
            }
            "setBreakpoints" | "setFunctionBreakpoints" | "setDataBreakpoints" => {
                return self.breakpoints(c, command, args);
            }
            "setExceptionBreakpoints" => {
                c.session.points.lock().unwrap().failures = args["filters"]
                    .as_array()
                    .is_some_and(|a| a.iter().any(|f| f == "failure"))
            }
            "pause" => {
                let thread = number(&args["threadId"])?;
                if !c.threads.contains_key(&thread) {
                    return Err(io::Error::other("Unknown thread"));
                }
                if !c.stops.contains_key(&thread) {
                    c.session.points.lock().unwrap().pause.insert(thread);
                }
            }
            "continue" | "stepIn" | "next" | "stepOut" => {
                let thread = number(&args["threadId"])?;
                if !c.stops.contains_key(&thread) {
                    return Err(io::Error::other("Thread is not stopped"));
                }
                let all = args["singleThread"] != true;
                let action = match command {
                    "stepIn" => Resume::Step,
                    "next" => Resume::Next,
                    "stepOut" => Resume::Finish,
                    _ => Resume::Continue,
                };
                self.handles.retain(|_, h| !all && h.thread != thread);
                c.resume(thread, action, all);
                if command == "continue" {
                    return Ok(json!({"allThreadsContinued":all}));
                }
            }
            _ => return self.inspect(c, command, args),
        }
        Ok(json!({}))
    }

    fn verified(
        &self,
        id: Id,
        line: usize,
        column: Option<usize>,
        file: &crate::syntax::location::Source,
    ) -> Value {
        let valid = file.line(line).is_some_and(|s| {
            let text = s.trim_start();
            !text.is_empty()
                && !text.starts_with(':')
                && !crate::syntax::split_first_raw_word(text)
                    .0
                    .eq_ignore_ascii_case("rem")
                && column.is_none_or(|n| n <= s.encode_utf16().count())
        });
        let mut result = json!({"id":id,"line":line-self.line_offset,"verified":valid});
        if let Some(col) = column {
            result["column"] = json!(col - self.column_offset);
        }
        result
    }

    fn breakpoints(&self, c: &Controller, command: &str, args: &Value) -> io::Result<Value> {
        let path = args["source"]["path"]
            .as_str()
            .or_else(|| args["source"]["name"].as_str())
            .unwrap_or("");
        let mut points = c.session.points.lock().unwrap();
        // DAP replaces one file's list, or the entire data/function list.
        points.items.retain(|_, p| match &p.target {
            Target::Line(name, ..) => command != "setBreakpoints" || name != path,
            Target::Watch(_) => command != "setDataBreakpoints",
            _ => command != "setFunctionBreakpoints",
        });
        let mut results = Vec::new();
        for entry in args["breakpoints"].as_array().into_iter().flatten() {
            let target = match command {
                "setFunctionBreakpoints" => {
                    let name = string(&entry["name"])?;
                    if let Some(label) = name.strip_prefix(':') {
                        Target::Label(label.into())
                    } else {
                        Target::Command(name.into())
                    }
                }
                "setDataBreakpoints" => Target::Watch(string(&entry["dataId"])?.into()),
                _ => {
                    let line = number(&entry["line"])?.saturating_add(self.line_offset);
                    let column = if entry["column"].is_null() {
                        None
                    } else {
                        Some(number(&entry["column"])?.saturating_add(self.column_offset))
                    };
                    Target::Line(path.into(), line, column)
                }
            };
            let ignore = if let Some(hit) = entry["hitCondition"].as_str().filter(|s| !s.is_empty())
            {
                let Some(n) = hit.parse::<usize>().ok().filter(|&n| n > 0) else {
                    results.push(json!({"verified":false,"message":"Expected positive hit count"}));
                    continue;
                };
                n - 1
            } else {
                0
            };
            let (id, p) = points.add(target);
            p.ignore = ignore;
            p.condition = entry["condition"].as_str().unwrap_or_default().into();
            p.log = entry["logMessage"].as_str().map(String::from);
            let answer = if let Target::Line(_, line, column) = p.target {
                c.files
                    .iter()
                    .rev()
                    .find(|f| same_file(path, f))
                    .map_or_else(
                        || json!({"id":id,"verified":false,"message":"Pending script load"}),
                        |f| self.verified(id, line, column, f),
                    )
            } else {
                json!({"id":id,"verified":true})
            };
            results.push(answer);
        }
        Ok(json!({"breakpoints":results}))
    }
}
