//! Shared ffmpeg plumbing for the video and audio tools.

use std::path::Path;
use std::process::Command;

use crate::ctx::Ctx;
use crate::error::{Error, Result};
use crate::probe::{Probe, Video};
use crate::process::{self, Finished};
use crate::tool::{Options, format_time};
use crate::tools::name;

/// ffmpeg with the switches every run needs. `level` is its log level.
pub fn command(ctx: &Ctx, level: &str) -> Command {
    let mut c = Command::new(&ctx.bins.ffmpeg);
    c.args(["-hide_banner", "-nostdin", "-y", "-loglevel", level]);
    c.args(["-nostats", "-progress", "pipe:1"]);
    c
}

/// The media containers behind the accepted extensions, and GIF, by ffmpeg's names.
const CONTAINERS: &str =
    "aac,aiff,asf,avi,flac,flv,gif,loas,m4v,matroska,mov,mp3,mpeg,mpegts,mpegvideo,ogg,w64,wav";

/// Adds a file from the user. A playlist or script renamed to .mp4 could make ffmpeg open other
/// files or contact other computers, so only `CONTAINERS` are read.
pub fn input<'a>(c: &'a mut Command, path: &Path) -> &'a mut Command {
    c.args(["-format_whitelist", CONTAINERS, "-i"]).arg(path)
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

pub fn need_video<'a>(p: &'a Probe, path: &Path) -> Result<&'a Video> {
    p.video.as_ref().ok_or_else(|| {
        Error::msg(format!("{} has no picture. Use one of the audio tools for it.", name(path)))
    })
}

pub fn need_audio<'a>(p: &'a Probe, path: &Path) -> Result<&'a crate::probe::Audio> {
    p.audio
        .as_ref()
        .ok_or_else(|| Error::msg(format!("{} has no sound, so there is nothing to use.", name(path))))
}

/// ffmpeg 9.1's default AAC method ("nmr") can loop forever on mono sound after silence.
pub const AAC: [&str; 4] = ["-c:a", "aac", "-aac_coder", "twoloop"];

/// H.264 that plays everywhere, with the sound as AAC.
pub fn h264(c: &mut Command, crf: u32) {
    c.args(["-c:v", "libx264", "-preset", "medium", "-crf", &crf.to_string(), "-pix_fmt", "yuv420p"]);
    c.args(AAC).args(["-b:a", "192k", "-movflags", "+faststart"]);
}

/// Joins filters, first turning HDR into normal colours so the result is not washed out.
pub fn video_filter(v: &Video, filters: &[&str]) -> String {
    const TONEMAP: &str = "zscale=t=linear:npl=100,format=gbrpf32le,zscale=p=bt709,\
        tonemap=hable:desat=0,zscale=t=bt709:m=bt709:r=tv,format=yuv420p";
    let hdr = v.hdr.map(|_| TONEMAP);
    let all: Vec<&str> = hdr.into_iter().chain(filters.iter().copied()).filter(|f| !f.is_empty()).collect();
    if all.is_empty() { "null".into() } else { all.join(",") }
}

/// H.264 needs even sizes.
pub const EVEN: &str = "scale=trunc(iw/2)*2:trunc(ih/2)*2,setsar=1";

/// Start and end in seconds from the "start" and "end" options.
pub fn range(o: &Options, duration: f64) -> Result<(f64, f64)> {
    let start = o.time("start").map_err(Error::msg)?.unwrap_or(0.0);
    let end = o.time("end").map_err(Error::msg)?.unwrap_or(duration).min(duration);
    if start >= duration {
        let length = format_time(duration);
        return Err(Error::msg(format!("The start is after the end of the file, which is {length} long.")));
    }
    if end - start < 0.01 {
        return Err(Error::msg("The end must be after the start."));
    }
    Ok((start, end))
}

/// The part of `range` that can be checked without opening the file.
pub fn check_range(o: &Options) -> std::result::Result<(), String> {
    let (start, end) = (o.time("start")?.unwrap_or(0.0), o.time("end")?);
    match end {
        Some(end) if end <= start => Err("The end must be after the start.".into()),
        _ => Ok(()),
    }
}

/// Tempo change without pitch change. Each step stays in the range where the filter sounds best.
pub fn tempo(mut factor: f64) -> String {
    let mut steps = Vec::new();
    while factor > 2.0 {
        steps.push("atempo=2.0".to_string());
        factor /= 2.0;
    }
    while factor < 0.5 {
        steps.push("atempo=0.5".to_string());
        factor /= 0.5;
    }
    steps.push(format!("atempo={factor:.6}"));
    steps.join(",")
}
