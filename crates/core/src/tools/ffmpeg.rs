//! Shared ffmpeg plumbing for the video and audio tools.

use std::path::Path;
use std::process::Command;

use crate::ctx::Ctx;
use crate::error::{Error, Result};
use crate::probe::Probe;
use crate::process::{self, Finished};
use crate::tools::name;

/// ffmpeg with the switches every run needs. `level` is its log level.
pub fn command(ctx: &Ctx, level: &str) -> Command {
    let mut c = Command::new(&ctx.bins.ffmpeg);
    c.args(["-hide_banner", "-nostdin", "-y", "-loglevel", level]);
    c.args(["-nostats", "-progress", "pipe:1"]);
    c
}

/// Runs ffmpeg and reports progress against `duration` seconds of output,
/// mapped into `span` of the whole job.
pub fn run_span(
    ctx: &Ctx,
    cmd: &mut Command,
    input: &Path,
    duration: f64,
    span: (f32, f32),
) -> Result<Finished> {
    let out = process::run_lines(ctx, cmd, |line| {
        if let Some(us) = line.strip_prefix("out_time_us=").and_then(|v| v.parse::<f64>().ok())
            && duration > 0.0
        {
            let f = (us / 1e6 / duration).clamp(0.0, 1.0) as f32;
            ctx.progress(span.0 + (span.1 - span.0) * f, "");
        }
    })?;
    if out.ok() {
        return Ok(out);
    }
    let details = out.stderr.trim();
    Err(Error::with(
        if details.contains("No space left") {
            "The disk is full. Free some space and try again.".to_string()
        } else {
            format!(
                "{} could not be processed. The file may be damaged or use an unusual format.",
                name(input)
            )
        },
        details,
    ))
}

pub fn run(ctx: &Ctx, cmd: &mut Command, input: &Path, duration: f64) -> Result<Finished> {
    run_span(ctx, cmd, input, duration, (0.0, 1.0))
}

pub fn need_video<'a>(p: &'a Probe, path: &Path) -> Result<&'a crate::probe::Video> {
    p.video.as_ref().ok_or_else(|| {
        Error::msg(format!("{} has no picture. Use one of the audio tools for it.", name(path)))
    })
}

pub fn need_audio<'a>(p: &'a Probe, path: &Path) -> Result<&'a crate::probe::Audio> {
    p.audio
        .as_ref()
        .ok_or_else(|| Error::msg(format!("{} has no sound, so there is nothing to use.", name(path))))
}
