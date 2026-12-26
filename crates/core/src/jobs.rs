//! The job queue: a few jobs at once, one thread each, one bad file never stops the rest.

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::ctx::{Bins, Cancel, Ctx};
use crate::error::{Error, Result};
use crate::output::OutputDir;
use crate::tool::{Input, InputKind, Options, Output, Tool};
use crate::win::KeepAwake;

pub enum JobEvent {
    Started,
    /// `file` indexes the input list. Combined tools always report file 0.
    Progress {
        file: usize,
        fraction: f32,
        overall: f32,
        left: Option<Duration>,
        detail: String,
    },
    FileDone {
        file: usize,
        result: Result<Output>,
    },
    Finished {
        cancelled: bool,
    },
}

pub struct Job {
    pub tool: &'static dyn Tool,
    pub input: Input,
    pub options: Options,
    pub out: OutputDir,
    pub bins: Bins,
}

struct Slots {
    limit: usize,
    used: usize,
}

#[derive(Clone)]
pub struct JobQueue(Arc<(Mutex<Slots>, Condvar)>);

struct Slot(JobQueue);

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.lock().used -= 1;
        self.0.0.1.notify_all();
    }
}

impl JobQueue {
    pub fn new(limit: usize) -> Self {
        Self(Arc::new((Mutex::new(Slots { limit, used: 0 }), Condvar::new())))
    }

    fn lock(&self) -> MutexGuard<'_, Slots> {
        self.0.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn set_limit(&self, limit: usize) {
        self.lock().limit = limit.clamp(1, 4);
        self.0.1.notify_all();
    }

    fn take_slot(&self, cancel: &Cancel) -> Option<Slot> {
        let mut slots = self.lock();
        while slots.used >= slots.limit {
            if cancel.is_cancelled() {
                return None;
            }
            slots = self
                .0
                .1
                .wait_timeout(slots, Duration::from_millis(100))
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        slots.used += 1;
        Some(Slot(self.clone()))
    }

    /// Starts now or when a slot is free. Events arrive on the job's own thread.
    pub fn submit(&self, job: Job, on_event: impl Fn(JobEvent) + Send + Sync + 'static) -> Cancel {
        let cancel = Cancel::default();
        let (queue, token) = (self.clone(), cancel.clone());
        std::thread::spawn(move || {
            let on_event = Arc::new(on_event);
            if let Some(_slot) = queue.take_slot(&token) {
                let _awake = KeepAwake::new();
                on_event(JobEvent::Started);
                run_job(job, &token, &on_event);
            }
            on_event(JobEvent::Finished { cancelled: token.is_cancelled() });
        });
        cancel
    }
}

fn run_job<F: Fn(JobEvent) + Send + Sync + 'static>(job: Job, cancel: &Cancel, on_event: &Arc<F>) {
    let Job { tool, input, options, out, bins } = job;
    let each = matches!(tool.info().input, InputKind::Each | InputKind::Text { .. } | InputKind::Links)
        && !input.files.is_empty();
    let runs: Vec<Input> = if each {
        let one = |f: &std::path::PathBuf| Input { files: vec![f.clone()], ..input.clone() };
        input.files.iter().map(one).collect()
    } else {
        vec![input]
    };
    let total = runs.len() as f32;
    let start = Instant::now();
    for (file, run) in runs.into_iter().enumerate() {
        if cancel.is_cancelled() {
            return;
        }
        let last = Mutex::new(None::<Instant>);
        let sink = on_event.clone();
        let ctx = Ctx::new(bins.clone(), out.clone(), cancel.clone(), move |fraction, detail| {
            // At most 10 updates a second.
            let mut last = last.lock().unwrap_or_else(PoisonError::into_inner);
            if last.is_some_and(|t| t.elapsed() < Duration::from_millis(100)) {
                return;
            }
            *last = Some(Instant::now());
            let overall = (file as f32 + fraction) / total;
            let spent = start.elapsed().as_secs_f32();
            let left = (overall > 0.02 && spent > 1.5)
                .then(|| Duration::from_secs_f32(spent * (1.0 - overall) / overall));
            sink(JobEvent::Progress { file, fraction, overall, left, detail: detail.into() });
        });
        tracing::info!(tool = tool.info().id, "run");
        // A crash in one file's decoder must not take the batch down.
        let result =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| tool.run(&run, &options, &ctx)))
                .unwrap_or_else(|_| {
                    Err(Error::msg(
                        "Something went wrong inside the app. The log folder in Settings has details.",
                    ))
                });
        if matches!(result, Err(Error::Cancelled)) {
            return;
        }
        if let Err(e) = &result {
            tracing::warn!(tool = tool.info().id, error = %e, "file failed");
        }
        on_event(JobEvent::FileDone { file, result });
    }
}
