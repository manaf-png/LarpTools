//! Pictures and sound for the previews, decoded by ffmpeg into memory.

use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use crate::ctx::Ctx;
use crate::error::{Error, Result};
use crate::process;
use crate::tools::ffmpeg;

/// Raw RGBA pixels.
#[derive(Debug, Clone, Default)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Biggest even size inside the box with the same shape. Never enlarges.
pub fn fit(w: u32, h: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    let (w, h) = (w.max(1) as f64, h.max(1) as f64);
    let k = (max_w as f64 / w).min(max_h as f64 / h).min(1.0);
    let even = |v: f64| (((v * k / 2.0).round() as u32) * 2).max(2);
    (even(w), even(h))
}

fn base(ctx: &Ctx, path: &Path, at: f64) -> Command {
    let mut c = Command::new(&ctx.bins.ffmpeg);
    c.args(["-hide_banner", "-nostdin", "-loglevel", "error", "-ss", &format!("{at:.3}")]);
    ffmpeg::input(&mut c, path);
    c
}

/// One frame at `at` seconds, `size` pixels.
pub fn frame(ctx: &Ctx, path: &Path, at: f64, (w, h): (u32, u32)) -> Result<Picture> {
    let mut c = base(ctx, path, at);
    c.args(["-frames:v", "1", "-an", "-vf", &format!("scale={w}:{h},setsar=1")]);
    c.args(["-f", "rawvideo", "-pix_fmt", "rgba", "pipe:1"]);
    let out = process::run(ctx, &mut c, None)?;
    if out.stdout.len() != (w * h * 4) as usize {
        return Err(Error::with("No picture at this time.", out.stderr));
    }
    Ok(Picture { width: w, height: h, rgba: out.stdout })
}

/// Plays frames in real time from `at` to `end` until the end or cancel.
pub fn play_frames(
    ctx: &Ctx,
    path: &Path,
    (at, end): (f64, f64),
    (w, h): (u32, u32),
    mut on_frame: impl FnMut(f64, Picture),
) -> Result<()> {
    const FPS: f64 = 25.0;
    let size = (w * h * 4) as usize;
    let mut c = base(ctx, path, at);
    c.args(["-t", &format!("{:.3}", (end - at).max(0.04)), "-an"]);
    c.args(["-vf", &format!("fps={FPS},scale={w}:{h},setsar=1")]);
    c.args(["-f", "rawvideo", "-pix_fmt", "rgba", "pipe:1"]);
    let mut buf = Vec::with_capacity(size * 2);
    let (mut start, mut n) = (None::<Instant>, 0u32);
    process::run_chunks(ctx, &mut c, None, |chunk| {
        buf.extend_from_slice(chunk);
        while buf.len() >= size {
            let rest = buf.split_off(size);
            let rgba = std::mem::replace(&mut buf, rest);
            let t = f64::from(n) / FPS;
            let due = *start.get_or_insert_with(Instant::now) + Duration::from_secs_f64(t);
            std::thread::sleep(due.saturating_duration_since(Instant::now()));
            ctx.check()?;
            on_frame(at + t, Picture { width: w, height: h, rgba });
            n += 1;
        }
        Ok(false)
    })?;
    Ok(())
}

pub const PCM_RATE: u32 = 44_100;

/// Streams interleaved stereo samples at `PCM_RATE`. `on_samples` may block to slow it down.
pub fn pcm(
    ctx: &Ctx,
    path: &Path,
    (at, end): (f64, f64),
    filter: Option<&str>,
    mut on_samples: impl FnMut(Vec<f32>) -> Result<()>,
) -> Result<()> {
    let mut c = base(ctx, path, at);
    c.args(["-t", &format!("{:.3}", (end - at).max(0.0)), "-vn", "-ac", "2"]);
    if let Some(f) = filter {
        c.args(["-af", f]);
    }
    c.args(["-ar", &PCM_RATE.to_string(), "-f", "f32le", "pipe:1"]);
    let mut buf = Vec::new();
    process::run_chunks(ctx, &mut c, None, |chunk| {
        buf.extend_from_slice(chunk);
        let whole = buf.len() / 8 * 8;
        let samples = buf[..whole].as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b));
        on_samples(samples.collect())?;
        buf.drain(..whole);
        Ok(false)
    })?;
    Ok(())
}

/// Loudest sample (0 to 1) in each of `bars` equal slices of the file.
pub fn waveform(ctx: &Ctx, path: &Path, duration: f64, bars: usize) -> Result<Vec<f32>> {
    const RATE: usize = 8000;
    let mut c = base(ctx, path, 0.0);
    c.args(["-vn", "-ac", "1", "-ar", &RATE.to_string(), "-f", "s16le", "pipe:1"]);
    let per_bar = ((duration * RATE as f64) as usize / bars).max(1);
    let (mut peaks, mut i, mut odd) = (vec![0f32; bars], 0usize, Vec::new());
    process::run_chunks(ctx, &mut c, None, |chunk| {
        odd.extend_from_slice(chunk);
        let whole = odd.len() / 2 * 2;
        for b in odd[..whole].as_chunks::<2>().0 {
            let v = f32::from(i16::from_le_bytes(*b)).abs() / 32768.0;
            let bar = (i / per_bar).min(bars - 1);
            peaks[bar] = peaks[bar].max(v);
            i += 1;
        }
        odd.drain(..whole);
        Ok(false)
    })?;
    Ok(peaks)
}

/// Bars on a transparent background, in a grey that reads on dark and light.
pub fn draw_wave(peaks: &[f32]) -> Picture {
    let (width, height) = (peaks.len() as u32, 120u32);
    let mut rgba = vec![0; (width * height * 4) as usize];
    for (x, p) in peaks.iter().enumerate() {
        let half = ((p * 58.0) as u32).max(1);
        for y in (60 - half)..(60 + half) {
            let i = ((y * width) as usize + x) * 4;
            rgba[i..i + 4].copy_from_slice(&[128, 140, 155, 255]);
        }
    }
    Picture { width, height, rgba }
}
