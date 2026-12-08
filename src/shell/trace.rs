//! Test-only phase observations. Ranges are local to the statement being prepared.

use std::cell::RefCell;
use std::ops::Range;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Event {
    Percent,
    Prepared(Range<usize>),
    Branch(bool),
    ForVariables,
    Delayed,
    Redirect(usize),
    CallReparse,
    PipelineRestart(usize),
}

thread_local! {
    static EVENTS: RefCell<Option<Vec<Event>>> = const { RefCell::new(None) };
}

pub(crate) fn record(event: Event) {
    EVENTS.with_borrow_mut(|events| {
        if let Some(events) = events {
            events.push(event);
        }
    });
}

pub(crate) fn part(source: &str, part: &str) {
    let start = part.as_ptr() as usize - source.as_ptr() as usize;
    record(Event::Prepared(start..start + part.len()));
}

pub(crate) fn capture(run: impl FnOnce()) -> Vec<Event> {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            EVENTS.with_borrow_mut(|events| *events = None);
        }
    }
    EVENTS.with_borrow_mut(|events| {
        assert!(events.is_none());
        *events = Some(Vec::new());
    });
    let _reset = Reset;
    run();
    EVENTS.with_borrow_mut(|events| events.take().unwrap())
}
