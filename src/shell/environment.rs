//! Look up environment variables and track changes for ENDLOCAL.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::Arc;

use super::{ExecutionResult, Shell};

#[derive(Clone)]
struct Variable {
    name: String,
    value: String,
}

pub(crate) struct Environment {
    values: Arc<BTreeMap<String, Variable>>,
    scopes: Vec<LocalScope>,
}

pub(super) fn fold_name(name: &str) -> Cow<'_, str> {
    if name
        .bytes()
        .all(|byte| byte.is_ascii() && !byte.is_ascii_lowercase())
    {
        Cow::Borrowed(name)
    } else {
        Cow::Owned(name.to_uppercase())
    }
}

impl Environment {
    pub(super) fn from_host() -> Self {
        let mut values = BTreeMap::<String, Variable>::new();
        for (name, value) in std::env::vars_os() {
            let (Ok(name), Ok(value)) = (name.into_string(), value.into_string()) else {
                continue;
            };
            if value.is_empty() {
                continue;
            }
            let key = fold_name(&name).into_owned();
            // Unix can supply both PATH and Path. CMD sees one variable.
            // Prefer the uppercase name, then break ties alphabetically.
            if values
                .get(&key)
                .is_none_or(|old| name == key || (old.name != key && name < old.name))
            {
                values.insert(key, Variable { name, value });
            }
        }
        Self {
            values: Arc::new(values),
            scopes: Vec::new(),
        }
    }

    pub(super) fn fork(&self) -> Self {
        Self {
            values: Arc::clone(&self.values),
            scopes: Vec::new(),
        }
    }

    pub(super) fn fork_with_scopes(&self) -> Self {
        Self {
            values: Arc::clone(&self.values),
            scopes: self.scopes.clone(),
        }
    }

    pub(crate) fn get(&self, key: &str) -> Option<&String> {
        self.get_folded(&fold_name(key))
    }

    pub(super) fn get_folded(&self, key: &str) -> Option<&String> {
        self.values.get(key).map(|variable| &variable.value)
    }

    pub(crate) fn prefixed<'a>(
        &'a self,
        prefix: &str,
    ) -> impl Iterator<Item = (&'a String, &'a String)> {
        use std::ops::Bound::{Included, Unbounded};
        let prefix = fold_name(prefix);
        self.values
            .range::<str, _>((Included(prefix.as_ref()), Unbounded))
            .take_while(move |(key, _)| key.starts_with(prefix.as_ref()))
            .map(|(_, variable)| (&variable.name, &variable.value))
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = (&String, &String)> {
        self.values
            .values()
            .map(|variable| (&variable.name, &variable.value))
    }

    pub(crate) fn insert(&mut self, name: String, value: String) {
        let key = fold_name(&name);
        self.record(&key);
        let values = Arc::make_mut(&mut self.values);
        if let Some(variable) = values.get_mut(key.as_ref()) {
            // SET retains the original spelling until the variable is removed.
            variable.value = value;
        } else {
            values.insert(key.into_owned(), Variable { name, value });
        }
    }

    pub(crate) fn remove(&mut self, key: &str) {
        let key = fold_name(key);
        if self.values.contains_key(key.as_ref()) {
            self.record(&key);
            Arc::make_mut(&mut self.values).remove(key.as_ref());
        }
    }

    fn record(&mut self, key: &str) {
        // Save the value ENDLOCAL must restore. Later writes in the same
        // scope must leave that saved value alone.
        if let Some(changes) = self.scopes.last_mut().map(|scope| &mut scope.changes)
            && !changes.contains_key(key)
        {
            changes.insert(key.to_owned(), self.values.get(key).cloned());
        }
    }

    pub(super) fn scope_depth(&self) -> usize {
        self.scopes.len()
    }

    fn begin_scope(&mut self, modes: ExpansionModes) {
        self.scopes.push(LocalScope {
            modes,
            changes: BTreeMap::new(),
        });
    }

    fn end_scope(&mut self) -> Option<ExpansionModes> {
        let LocalScope { modes, changes } = self.scopes.pop()?;
        if !changes.is_empty() {
            let values = Arc::make_mut(&mut self.values);
            for (key, value) in changes {
                if let Some(value) = value {
                    values.insert(key, value);
                } else {
                    values.remove(&key);
                }
            }
        }
        Some(modes)
    }
}

#[derive(Clone)]
struct LocalScope {
    modes: ExpansionModes,
    changes: BTreeMap<String, Option<Variable>>,
}

#[derive(Clone)]
pub(crate) struct ExpansionModes {
    pub(crate) extensions: bool,
    pub(crate) delayed: bool,
}

impl Shell {
    pub(crate) fn begin_scope(&mut self, options: ExpansionModes) -> ExecutionResult {
        self.env.begin_scope(ExpansionModes {
            extensions: self.extensions,
            delayed: self.delayed,
        });
        self.extensions = options.extensions;
        self.delayed = options.delayed;
        self.complete_with_status(0)
    }

    pub(crate) fn restore(&mut self) -> ExecutionResult {
        if self
            .frames
            .last()
            .is_some_and(|frame| self.env.scope_depth() > frame.scope_depth_at_entry)
        {
            self.restore_scope();
        }
        self.succeed_preserving_errorlevel()
    }

    // ENDLOCAL restores one saved environment. When a script returns,
    // repeat this for every SETLOCAL it left open.
    pub(super) fn restore_scope(&mut self) {
        if let Some(modes) = self.env.end_scope() {
            self.extensions = modes.extensions;
            self.delayed = modes.delayed;
        }
    }

    pub(super) fn unwind_scopes(&mut self, depth: usize) {
        while self.env.scope_depth() > depth {
            self.restore_scope();
        }
    }
}
