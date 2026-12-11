//! Schedule file transfers and replay their outcomes in directory order.

use std::{
    io,
    path::Path,
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
};

use super::{Executor, FAILED, plan, transfer};

impl Executor<'_, '_> {
    pub(super) fn files(&mut self, files: &[plan::File]) -> io::Result<()> {
        let threads = self.request.threads.unwrap_or(1).min(files.len());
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

        enum Event {
            Retry(io::Error),
            Done(usize, io::Result<transfer::Outcome>),
        }

        let request = self.request;
        let interrupt = self.interrupt;
        let log_path = self.report.log_path().map(Path::to_path_buf);
        let next = AtomicUsize::new(0);
        let mut results: Vec<_> = std::iter::repeat_with(|| None).take(files.len()).collect();
        thread::scope(|scope| -> io::Result<()> {
            let (send, receive) = mpsc::channel();
            for _ in 0..threads {
                let send = send.clone();
                let next = &next;
                let log_path = log_path.as_deref();
                thread::Builder::new().spawn_scoped(scope, move || {
                    while !interrupt.requested() {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        let Some(file) = files.get(index) else { break };
                        if let Some(action) = file.action
                            && !file.depth_blocked
                        {
                            let result = transfer::execute(
                                file,
                                action,
                                request,
                                interrupt,
                                log_path,
                                |error| {
                                    send.send(Event::Retry(error))
                                        .map_err(|_| io::ErrorKind::BrokenPipe.into())
                                },
                            );
                            if send.send(Event::Done(index, result)).is_err() {
                                break;
                            }
                        }
                    }
                })?;
            }
            drop(send);
            for event in receive {
                match event {
                    Event::Retry(error) => self.report_retry(&error)?,
                    Event::Done(index, result) => results[index] = Some(result),
                }
            }
            Ok(())
        })?;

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

    pub(super) fn report_retry(&mut self, error: &io::Error) -> io::Result<()> {
        self.report.line(&format!("ERROR : {error}"))?;
        self.report.line(&format!(
            "Waiting {} seconds... Retrying...",
            self.request.wait
        ))
    }
}
