//! File details from ffprobe.

use std::path::Path;
use std::process::Command;

use serde_json::Value;

use crate::ctx::Ctx;
use crate::error::{Error, Result};
use crate::process;
use crate::tools::ffmpeg;

#[derive(Debug, Clone, Default)]
pub struct Video {
    pub codec: String,
    pub pix_fmt: String,
    /// As shown on screen, after rotation.
    pub width: u32,
    pub height: u32,
    /// A fraction such as `30000/1001`.
    pub fps: String,
    pub hdr: Option<&'static str>,
}

#[derive(Debug, Clone, Default)]
pub struct Audio {
    pub codec: String,
    pub channels: u32,
    pub sample_rate: u32,
    /// Bits per second, 0 when unknown.
    pub bit_rate: u64,
}

#[derive(Debug, Clone, Default)]
pub struct Probe {
    pub format: String,
    pub duration: f64,
    pub size: u64,
    pub bit_rate: u64,
    pub video: Option<Video>,
    pub audio: Option<Audio>,
    pub has_cover: bool,
    pub raw: Value,
}

/// ffprobe gives numbers as strings in some fields and as numbers in others.
pub fn num(v: &Value) -> f64 {
    v.as_f64().or_else(|| v.as_str()?.parse().ok()).unwrap_or(0.0)
}

pub fn ratio(s: &str) -> f64 {
    match s.split_once('/') {
        Some((a, b)) => match (a.parse::<f64>(), b.parse::<f64>()) {
            (Ok(a), Ok(b)) if b != 0.0 => a / b,
            _ => 0.0,
        },
        None => s.parse().unwrap_or(0.0),
    }
}

impl Video {
    pub fn fps_value(&self) -> f64 {
        ratio(&self.fps)
    }
}

pub fn probe(ctx: &Ctx, path: &Path) -> Result<Probe> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    std::fs::metadata(path)?;
    let mut c = Command::new(&ctx.bins.ffprobe);
    c.args(["-v", "error", "-show_format", "-show_streams", "-of", "json"]);
    let out = process::run(ctx, ffmpeg::input(&mut c, path), None)?;
    let damaged = || {
        Error::with(
            format!("{name} could not be read. It may be damaged or not a media file."),
            out.stderr.trim(),
        )
    };
    let raw: Value = serde_json::from_slice(&out.stdout).map_err(|_| damaged())?;
    let streams = raw["streams"].as_array().filter(|s| !s.is_empty() && out.ok());
    let streams = streams.ok_or_else(damaged)?;
    let text = |v: &Value| v.as_str().unwrap_or_default().to_string();

    let mut p = Probe {
        format: text(&raw["format"]["format_long_name"]),
        duration: num(&raw["format"]["duration"]),
        size: num(&raw["format"]["size"]) as u64,
        bit_rate: num(&raw["format"]["bit_rate"]) as u64,
        ..Probe::default()
    };
    for s in streams {
        match s["codec_type"].as_str() {
            Some("video") if num(&s["disposition"]["attached_pic"]) == 1.0 => p.has_cover = true,
            Some("video") if p.video.is_none() => {
                let turned = s["side_data_list"]
                    .as_array()
                    .is_some_and(|l| l.iter().any(|d| (num(&d["rotation"]) / 90.0).round() as i64 % 2 != 0));
                let (w, h) = (num(&s["width"]) as u32, num(&s["height"]) as u32);
                let (width, height) = if turned { (h, w) } else { (w, h) };
                let avg = text(&s["avg_frame_rate"]);
                let fps = if ratio(&avg) > 0.0 { avg } else { text(&s["r_frame_rate"]) };
                let hdr = match s["color_transfer"].as_str() {
                    Some("smpte2084") => Some("HDR10 (PQ)"),
                    Some("arib-std-b67") => Some("HLG"),
                    _ => None,
                };
                let (codec, pix_fmt) = (text(&s["codec_name"]), text(&s["pix_fmt"]));
                p.video = Some(Video { codec, pix_fmt, width, height, fps, hdr });
                if p.duration == 0.0 {
                    p.duration = num(&s["duration"]);
                }
            }
            Some("audio") if p.audio.is_none() => {
                p.audio = Some(Audio {
                    codec: text(&s["codec_name"]),
                    channels: num(&s["channels"]) as u32,
                    sample_rate: num(&s["sample_rate"]) as u32,
                    bit_rate: num(&s["bit_rate"]) as u64,
                });
                if p.duration == 0.0 {
                    p.duration = num(&s["duration"]);
                }
            }
            _ => {}
        }
    }
    p.raw = raw;
    Ok(p)
}
