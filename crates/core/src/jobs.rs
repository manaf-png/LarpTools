//! The job queue: a few jobs at once, a few files of each at once, one bad file never stops the rest.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::ctx::{Bins, Cancel, Ctx};
use crate::error::{Error, Result};
use crate::output::OutputDir;
use crate::tool::{Category, Input, InputKind, Options, Output, Tool};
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

/// Files of one batch worked on together. ffmpeg already uses the whole processor for one video,
/// and sites do not like many downloads at once.
fn workers(category: Category) -> usize {
    match category {
        Category::Video | Category::Download => 1,
        // shortcut: six photos of 12 megapixels need about 1.5 GB, go by free memory if that is too much.
        _ => std::thread::available_parallelism().map_or(1, usize::from).div_ceil(2).min(6),
    }
}

/// Runs `f` for 0..count on up to `workers` threads, starting in order.
pub fn parallel(count: usize, workers: usize, f: impl Fn(usize) + Sync) {
    let next = AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..workers.clamp(1, count.max(1)) {
            s.spawn(|| {
                while let i = next.fetch_add(1, Ordering::Relaxed)
                    && i < count
                {
                    f(i);
                }
            });
        }
    });
}

/// `parallel` for the parts of one file: reports progress within `span` and stops at the first error.
pub fn parts(
    ctx: &Ctx,
    count: usize,
    span: (f32, f32),
    f: impl Fn(usize) -> Result<()> + Sync,
) -> Result<()> {
    let (failed, done) = (Mutex::new(None), AtomicUsize::new(0));
    // Four, because several files of a batch can be doing this at once.
    parallel(count, 4, |i| {
        let failed_now = || failed.lock().unwrap_or_else(PoisonError::into_inner);
        if failed_now().is_some() {
            return;
        }
        match ctx.check().and_then(|()| f(i)) {
            Ok(()) => {
                let n = done.fetch_add(1, Ordering::Relaxed) + 1;
                ctx.progress(span.0 + (span.1 - span.0) * n as f32 / count as f32, "");
            }
            Err(e) => drop(failed_now().get_or_insert(e)),
        }
    });
    failed.into_inner().unwrap_or_else(PoisonError::into_inner).map_or(Ok(()), Err)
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
    let start = Instant::now();
    // How far each file is, and when the last update went out.
    let shared = Arc::new(Mutex::new((vec![0f32; runs.len()], None::<Instant>)));
    // Results wait here for the files before them, so text and lists stay in order.
    let waiting = Mutex::new((0, BTreeMap::new()));
    parallel(runs.len(), workers(tool.info().category), |file| {
        if cancel.is_cancelled() {
            return;
        }
        let (sink, state) = (on_event.clone(), shared.clone());
        let ctx = Ctx::new(bins.clone(), out.clone(), cancel.clone(), move |fraction, detail| {
            let mut state = state.lock().unwrap_or_else(PoisonError::into_inner);
            state.0[file] = fraction;
            // At most 10 updates a second.
            if state.1.is_some_and(|t| t.elapsed() < Duration::from_millis(100)) {
                return;
            }
            state.1 = Some(Instant::now());
            let overall = state.0.iter().sum::<f32>() / state.0.len() as f32;
            let spent = start.elapsed().as_secs_f32();
            let left = (overall > 0.02 && spent > 1.5)
                .then(|| Duration::from_secs_f32(spent * (1.0 - overall) / overall));
            sink(JobEvent::Progress { file, fraction, overall, left, detail: detail.into() });
        });
        tracing::info!(tool = tool.info().id, "run");
        // A crash in one file's decoder must not take the batch down.
        let result =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| tool.run(&runs[file], &options, &ctx)))
                .unwrap_or_else(|_| {
                    Err(Error::msg(
                        "Something went wrong inside the app. The log folder in Settings has details.",
                    ))
                });
        if let Err(e) = &result
            && !matches!(e, Error::Cancelled)
        {
            tracing::warn!(tool = tool.info().id, error = %e, "file failed");
        }
        ctx.progress(1.0, "");
        let mut waiting = waiting.lock().unwrap_or_else(PoisonError::into_inner);
        waiting.1.insert(file, result);
        loop {
            let next = waiting.0;
            let Some(result) = waiting.1.remove(&next) else { break };
            waiting.0 += 1;
            if !matches!(result, Err(Error::Cancelled)) {
                on_event(JobEvent::FileDone { file: next, result });
            }
        }
    });
}
