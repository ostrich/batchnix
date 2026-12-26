//! Schedule file transfers and replay their outcomes in directory order.

use std::{
    io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
};

use super::{Executor, FAILED, options::Request, plan, transfer};
use crate::platform::interrupt::Cancellation;

enum Event {
    Notice(transfer::Notice),
    Done(usize, io::Result<transfer::Outcome>),
}

struct Batch<'a> {
    files: &'a [plan::File],
    next: Arc<AtomicUsize>,
    events: mpsc::Sender<Event>,
}

// Workers borrow the plan for one command. Each gets a channel so idle
// workers can sleep between directories without locking the work queue.
pub(super) struct Pool<'scope, 'env> {
    scope: &'scope thread::Scope<'scope, 'env>,
    request: &'scope Request,
    interrupt: Cancellation<'scope>,
    log_path: Option<PathBuf>,
    workers: Vec<mpsc::Sender<Batch<'scope>>>,
}

impl<'scope, 'env> Pool<'scope, 'env> {
    pub(super) fn new(
        scope: &'scope thread::Scope<'scope, 'env>,
        request: &'scope Request,
        interrupt: Cancellation<'scope>,
        log_path: Option<&Path>,
    ) -> Self {
        Self {
            scope,
            request,
            interrupt,
            log_path: log_path.map(Path::to_owned),
            workers: Vec::new(),
        }
    }

    fn dispatch(
        &mut self,
        files: &'scope [plan::File],
        threads: usize,
    ) -> io::Result<mpsc::Receiver<Event>> {
        while self.workers.len() < threads {
            let (send, receive) = mpsc::channel::<Batch<'scope>>();
            let request = self.request;
            let interrupt = self.interrupt;
            let log_path = self.log_path.clone();
            thread::Builder::new().spawn_scoped(self.scope, move || {
                for batch in receive {
                    batch.run(request, interrupt, log_path.as_deref());
                }
            })?;
            self.workers.push(send);
        }

        // The last worker drops its event sender when it finishes this
        // directory. The caller drains that channel before visiting children.
        let (events, receive) = mpsc::channel();
        let next = Arc::new(AtomicUsize::new(0));
        for worker in &self.workers[..threads] {
            worker
                .send(Batch {
                    files,
                    next: next.clone(),
                    events: events.clone(),
                })
                .map_err(|_| io::ErrorKind::BrokenPipe)?;
        }
        Ok(receive)
    }
}

impl Batch<'_> {
    fn run(self, request: &Request, interrupt: Cancellation<'_>, log_path: Option<&Path>) {
        while !interrupt.requested() {
            let index = self.next.fetch_add(1, Ordering::Relaxed);
            let Some(file) = self.files.get(index) else {
                break;
            };
            if let Some(action) = file.action
                && !file.depth_blocked
            {
                let result =
                    transfer::execute(file, action, request, interrupt, log_path, |notice| {
                        self.events
                            .send(Event::Notice(notice))
                            .map_err(|_| io::ErrorKind::BrokenPipe.into())
                    });
                if self.events.send(Event::Done(index, result)).is_err() {
                    break;
                }
            }
        }
    }
}

impl Executor<'_, '_> {
    pub(super) fn files<'scope>(
        &mut self,
        files: &'scope [plan::File],
        pool: &mut Pool<'scope, '_>,
    ) -> io::Result<()> {
        // A scan of an up-to-date tree can visit thousands of directories
        // without a single transfer. Only start workers for runnable files.
        let threads = self.request.threads.map_or(1, |limit| {
            files
                .iter()
                .filter(|file| file.action.is_some() && !file.depth_blocked)
                .take(limit)
                .count()
        });
        if threads <= 1 || self.listing() {
            for file in files {
                if self.interrupt.requested() {
                    self.status |= FAILED;
                    break;
                }
                self.file(file, None)?;
            }
            return Ok(());
        }

        let mut results: Vec<_> = std::iter::repeat_with(|| None).take(files.len()).collect();
        for event in pool.dispatch(files, threads)? {
            match event {
                Event::Notice(notice) => self.report_notice(notice)?,
                Event::Done(index, result) => results[index] = Some(result),
            }
        }

        // Workers may finish out of order. Print file results in directory
        // order, but show retries as they happen.
        for (file, result) in files.iter().zip(results) {
            if self.interrupt.requested() {
                self.status |= FAILED;
                break;
            }
            self.file(file, result)?;
        }
        Ok(())
    }

    pub(super) fn report_notice(&mut self, event: transfer::Notice) -> io::Result<()> {
        let error = match event {
            transfer::Notice::LowSpace => {
                return self
                    .report
                    .line("Low free space. Waiting for space on the destination...");
            }
            transfer::Notice::Resumed => {
                return self.report.line("Free space available. Resuming copy.");
            }
            transfer::Notice::Retry(error) => error,
        };
        self.report.line(&format!("ERROR : {error}"))?;
        self.report.line(&format!(
            "Waiting {} seconds... Retrying...",
            self.request.wait
        ))
    }
}
