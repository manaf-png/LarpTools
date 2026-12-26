//! Plays a stretch of a file for the previews.

use std::num::{NonZeroU16, NonZeroU32};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rodio::buffer::SamplesBuffer;
use workbench_core::ctx::{Bins, Cancel, Ctx};
use workbench_core::output::OutputDir;
use workbench_core::preview::{self, PCM_RATE, Picture};
use workbench_core::{Error, Result};

fn ctx(bins: &Bins, cancel: &Cancel) -> Ctx {
    Ctx::new(bins.clone(), OutputDir::Dated, cancel.clone(), |_, _| {})
}

fn sound(ctx: &Ctx, path: &Path, range: (f64, f64), filter: Option<&str>) -> Result<()> {
    let no_device = |e: String| Error::with("No sound device is ready.", e);
    let sink = rodio::DeviceSinkBuilder::open_default_sink().map_err(|e| no_device(e.to_string()))?;
    let player = rodio::Player::connect_new(sink.mixer());
    let (Some(ch), Some(rate)) = (NonZeroU16::new(2), NonZeroU32::new(PCM_RATE)) else { return Ok(()) };
    preview::pcm(ctx, path, range, filter, |samples| {
        while player.len() > 6 {
            std::thread::sleep(Duration::from_millis(15));
            ctx.check()?;
        }
        player.append(SamplesBuffer::new(ch, rate, samples));
        Ok(())
    })?;
    while !player.empty() {
        std::thread::sleep(Duration::from_millis(20));
        ctx.check()?;
    }
    Ok(())
}

/// Starts playing in the background. `on_tick` gets the position, and a picture for videos.
/// `on_end` runs once when it stops by itself. Cancel the token to stop early.
pub fn play(
    bins: Bins,
    path: PathBuf,
    range: (f64, f64),
    video: Option<(u32, u32)>,
    filter: Option<String>,
    on_tick: impl Fn(f64, Option<Picture>) + Send + 'static,
    on_end: impl FnOnce() + Send + 'static,
) -> Cancel {
    let cancel = Cancel::default();
    let token = cancel.clone();
    std::thread::spawn(move || {
        let audio = {
            let (ctx, path) = (ctx(&bins, &token), path.clone());
            std::thread::spawn(move || {
                if let Err(e) = sound(&ctx, &path, range, filter.as_deref())
                    && !matches!(e, Error::Cancelled)
                {
                    tracing::info!(%e, "no preview sound");
                }
            })
        };
        let ctx = ctx(&bins, &token);
        if let Some(size) = video {
            let _ = preview::play_frames(&ctx, &path, range, size, |t, p| on_tick(t, Some(p)));
        } else {
            let start = Instant::now();
            while ctx.check().is_ok() && !audio.is_finished() {
                on_tick((range.0 + start.elapsed().as_secs_f64()).min(range.1), None);
                std::thread::sleep(Duration::from_millis(60));
            }
        }
        let _ = audio.join();
        if !token.is_cancelled() {
            on_end();
        }
    });
    cancel
}
