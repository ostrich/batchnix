//! DAP handles are valid only while their owning interpreter is stopped.

use std::io;
use std::sync::Arc;

use serde_json::{Value, json};

use super::{Adapter, Controller, Id, number, string};
use crate::debugger::{Edit, Snapshot};
use crate::syntax::location::Source;

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Handle {
    pub thread: Id,
    frame: usize,
    scope: &'static str,
}

fn source(file: &Arc<Source>, index: usize) -> Value {
    let mut result = json!({"name":file.name,"sourceReference":index+1});
    if let Some(path) = &file.path {
        result["path"] = json!(path);
        result["name"] = json!(path.file_name().unwrap_or_default().to_string_lossy());
        // A real path lets the editor bind the frame to its existing buffer.
        result["sourceReference"] = json!(0);
    }
    result
}

impl Adapter {
    fn handle(&mut self, h: Handle) -> usize {
        if let Some((&id, _)) = self.handles.iter().find(|(_, value)| **value == h) {
            return id;
        }
        let id = self.next;
        self.next += 1;
        self.handles.insert(id, h);
        id
    }

    fn resolve(&self, id: &Value) -> io::Result<Handle> {
        self.handles
            .get(&number(id)?)
            .copied()
            .ok_or_else(|| io::Error::other("Expired frame or variable handle"))
    }

    pub(super) fn inspect(
        &mut self,
        c: &mut Controller,
        command: &str,
        args: &Value,
    ) -> io::Result<Value> {
        let missing = || io::Error::other("No matching suspended frame");
        match command {
            "loadedSources" => Ok(
                json!({"sources":c.files.iter().enumerate().map(|(i,f)|source(f,i)).collect::<Vec<_>>()}),
            ),
            "source" => {
                let id = number(&args["sourceReference"])?;
                let file = c
                    .files
                    .get(id.checked_sub(1).ok_or_else(missing)?)
                    .ok_or_else(missing)?;
                Ok(json!({"content":file.text,"mimeType":"text/plain"}))
            }
            "stackTrace" => {
                let thread = number(&args["threadId"])?;
                let stack = &c.stops.get(&thread).ok_or_else(missing)?.view.stack;
                let start = number(&args["startFrame"]).unwrap_or(0);
                let count = number(&args["levels"])
                    .ok()
                    .filter(|n| *n > 0)
                    .unwrap_or(stack.len());
                let mut frames = Vec::new();
                for (i, frame) in stack.iter().enumerate().skip(start).take(count) {
                    let loc = &frame.location;
                    let index = c
                        .files
                        .iter()
                        .position(|f| {
                            Arc::ptr_eq(f, &loc.file)
                                || (f.path == loc.file.path && f.text == loc.file.text)
                        })
                        .ok_or_else(missing)?;
                    let id = self.handle(Handle {
                        thread,
                        frame: i,
                        scope: "",
                    });
                    frames.push(json!({"id":id,"name":loc.file.name,"source":source(&loc.file,index),"line":loc.line-self.line_offset,"column":loc.column-self.column_offset}));
                }
                Ok(json!({"stackFrames":frames,"totalFrames":stack.len()}))
            }
            "scopes" => {
                let h = self.resolve(&args["frameId"])?;
                let mut scopes = Vec::new();
                for scope in ["Arguments", "FOR", "State", "Expansion", "Environment"] {
                    let id = self.handle(Handle { scope, ..h });
                    scopes.push(json!({"name":scope,"variablesReference":id,"expensive":scope=="Environment"}));
                }
                Ok(json!({"scopes":scopes}))
            }
            "variables" | "setVariable" | "dataBreakpointInfo" => {
                let h = self.resolve(&args["variablesReference"])?;
                let stop = c.stops.get_mut(&h.thread).ok_or_else(missing)?;
                if command == "variables" {
                    return Ok(json!({"variables":variables(&stop.view,h)}));
                }
                let name = string(&args["name"])?;
                let editable = h.scope == "Environment" && h.frame == 0;
                if command == "dataBreakpointInfo" {
                    return Ok(
                        json!({"dataId":editable.then_some(name),"description":name,"accessTypes":["write"],"canPersist":false}),
                    );
                }
                if !editable {
                    return Err(io::Error::other("Only the live environment is writable"));
                }
                let value = string(&args["value"])?;
                stop.edit(Edit::Set(name.into(), value.into()))?;
                Ok(json!({"value":value,"variablesReference":0}))
            }
            "evaluate" => {
                let h = if args["frameId"].is_null() {
                    Handle {
                        thread: *c.stops.keys().next().ok_or_else(missing)?,
                        frame: 0,
                        scope: "",
                    }
                } else {
                    self.resolve(&args["frameId"])?
                };
                let expression = string(&args["expression"])?.trim();
                let stop = c.stops.get_mut(&h.thread).ok_or_else(missing)?;
                let result = if args["context"] == "repl"
                    && h.frame == 0
                    && let Some((verb, text)) = expression.split_once(' ')
                    && matches!(verb, "exec" | "exec!")
                {
                    stop.edit(Edit::Eval(text.into(), verb == "exec!"))?
                } else {
                    stop.view
                        .value(expression, h.frame)
                        .ok_or_else(|| {
                            io::Error::other("Undefined variable or unsupported expression")
                        })?
                        .into()
                };
                Ok(json!({"result":result,"variablesReference":0}))
            }
            _ => Err(io::Error::other(format!(
                "Unsupported debug request: {command}"
            ))),
        }
    }
}

fn variables(view: &Snapshot, h: Handle) -> Vec<Value> {
    let mut result = Vec::new();
    let mut add = |name: &str, value: &str| {
        result.push(json!({"name":name,"value":value,"variablesReference":0}))
    };
    let frame = &view.stack[h.frame];
    match h.scope {
        "Arguments" => {
            for (i, value) in frame.args.iter().enumerate() {
                add(&format!("%{i}"), value);
            }
            add("%*", &frame.tail);
            add("SHIFT", &frame.shifts.to_string());
        }
        "FOR" => {
            for (name, value) in &view.bindings {
                add(&format!("%%{name}"), value);
            }
        }
        "Expansion" => {
            let loc = &frame.location;
            add("Source", loc.file.line(loc.line).unwrap_or(""));
            if h.frame == 0 {
                add("Percent", &view.percent);
                if let Some(ready) = &view.ready {
                    add("Ready", ready);
                }
                if let Some(run) = view.history.iter().rev().find(|e| e.starts_with("run ")) {
                    add("Last", run);
                }
            }
        }
        "Environment" | "State" => {
            for (name, value) in if h.scope == "Environment" {
                &view.env
            } else {
                &view.state
            } {
                add(name, value);
            }
        }
        _ => {}
    }
    result
}
