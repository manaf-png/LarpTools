//! Audio tools.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use base64::Engine as _;
use serde_json::Value;

use crate::choices;
use crate::ctx::Ctx;
use crate::error::{Error, Result};
use crate::probe::{Probe, num, probe};
use crate::process;
use crate::tool::{Category, Input, InputKind, Kind, OptionDef, Options, Output, Preview, Tool, ToolInfo};
use crate::tools::ffmpeg::{self, check_range, need_audio};
use crate::tools::{AUDIO_EXT, name};

const fn info(
    id: &'static str,
    name: &'static str,
    icon: &'static str,
    description: &'static str,
    keywords: &'static [&'static str],
) -> ToolInfo {
    ToolInfo::new(id, name, Category::Audio, icon, AUDIO_EXT, description, keywords)
}

choices!(Bitrate { K128 = "128 kbps", K192 = "192 kbps", K256 = "256 kbps", K320 = "320 kbps" });
choices!(Format { Mp3 = "MP3", M4a = "M4A", Wav = "WAV", Flac = "FLAC", Ogg = "OGG" });

impl Bitrate {
    pub fn kbps(self) -> u32 {
        match self {
            Self::K128 => 128,
            Self::K192 => 192,
            Self::K256 => 256,
            Self::K320 => 320,
        }
    }
}

impl Format {
    pub fn ext(self) -> &'static str {
        match self {
            Self::Mp3 => "mp3",
            Self::M4a => "m4a",
            Self::Wav => "wav",
            Self::Flac => "flac",
            Self::Ogg => "ogg",
        }
    }
}

pub fn encode_args(c: &mut Command, format: Format, kbps: u32) {
    let rate = format!("{kbps}k");
    match format {
        Format::Mp3 => c.args(["-c:a", "libmp3lame", "-b:a", &rate, "-id3v2_version", "3"]),
        Format::M4a => c.args(ffmpeg::AAC).args(["-b:a", &rate, "-movflags", "+faststart"]),
        Format::Wav => c.args(["-c:a", "pcm_s16le"]),
        Format::Flac => c.args(["-c:a", "flac"]),
        // Vorbis refuses high fixed rates for mono, so use its quality scale.
        Format::Ogg => {
            let q = match kbps {
                0..=128 => "4",
                129..=192 => "6",
                193..=256 => "8",
                _ => "9",
            };
            c.args(["-c:a", "libvorbis", "-q:a", q])
        }
    };
}

/// Settings that keep a file in the format it came in.
fn same_format(c: &mut Command, src: &Path, p: &Probe) {
    let codec = p.audio.as_ref().map(|a| a.codec.as_str()).unwrap_or_default();
    let known = p.audio.as_ref().map_or(0, |a| a.bit_rate / 1000) as u32;
    let kbps = if known == 0 { 192 } else { known.clamp(96, 320) };
    let rate = format!("{kbps}k");
    match src.extension().unwrap_or_default().to_string_lossy().to_lowercase().as_str() {
        "mp3" => encode_args(c, Format::Mp3, kbps),
        "m4a" if codec == "alac" => drop(c.args(["-c:a", "alac"])),
        "m4a" => encode_args(c, Format::M4a, kbps),
        "aac" => drop(c.args(ffmpeg::AAC).args(["-b:a", &rate])),
        "flac" => encode_args(c, Format::Flac, kbps),
        "ogg" if codec != "opus" => encode_args(c, Format::Ogg, kbps),
        "ogg" | "opus" => drop(c.args(["-c:a", "libopus", "-b:a", &rate])),
        "wma" => drop(c.args(["-c:a", "wmav2", "-b:a", &rate])),
        "wav" | "aiff" if codec.starts_with("pcm_") && codec != "pcm_u8" => drop(c.args(["-c:a", codec])),
        "aiff" => drop(c.args(["-c:a", "pcm_s16be"])),
        _ => encode_args(c, Format::Wav, kbps),
    }
}

/// Copies tags, and the cover where the new format has a place for it. Call right after the inputs.
/// Returns a tag file that must live until ffmpeg is done.
fn keep_tags(
    ctx: &Ctx,
    c: &mut Command,
    src: &Path,
    p: &Probe,
    ext: &str,
) -> Result<Option<crate::output::Pending>> {
    let from_stream =
        ["ogg", "opus"].iter().any(|e| src.extension().is_some_and(|x| x.eq_ignore_ascii_case(e)));
    // Ogg keeps tags on the track, the others on the file.
    let tags = if from_stream { "0:s:a:0" } else { "0" };
    if !p.has_cover {
        c.args(["-map", "0:a:0", "-map_metadata", tags]);
        return Ok(None);
    }
    match ext {
        "mp3" | "m4a" | "flac" => {
            c.args(["-map", "0:a:0", "-map", "0:v:0", "-c:v", "copy", "-disposition:v", "attached_pic"]);
            c.args(["-map_metadata", tags]);
            Ok(None)
        }
        "ogg" | "opus" => {
            let file = ctx.output(src, "", "txt")?;
            let block = picture_block(&cover(ctx, src)?);
            let text = base64::engine::general_purpose::STANDARD.encode(block).replace('=', "\\=");
            let mut f = std::fs::File::create(file.path())?;
            write!(f, ";FFMETADATA1\nMETADATA_BLOCK_PICTURE={text}\n")?;
            c.args(["-f", "ffmetadata", "-i"]).arg(file.path());
            c.args(["-map", "0:a:0", "-map_metadata", tags, "-map_metadata:s:a:0", "1"]);
            Ok(Some(file))
        }
        _ => {
            c.args(["-map", "0:a:0", "-map_metadata", tags]);
            Ok(None)
        }
    }
}

fn cover(ctx: &Ctx, src: &Path) -> Result<Vec<u8>> {
    let mut c = Command::new(&ctx.bins.ffmpeg);
    c.args(["-hide_banner", "-nostdin", "-loglevel", "error"]);
    ffmpeg::input(&mut c, src);
    c.args(["-map", "0:v:0", "-c", "copy", "-frames:v", "1", "-f", "image2pipe", "pipe:1"]);
    Ok(process::run(ctx, &mut c, None)?.stdout)
}

/// A FLAC picture block, which is how Ogg files carry a cover.
fn picture_block(image: &[u8]) -> Vec<u8> {
    let mime: &[u8] = if image.starts_with(b"\x89PNG") { b"image/png" } else { b"image/jpeg" };
    let mut b = Vec::with_capacity(image.len() + 64);
    let int = |b: &mut Vec<u8>, v: usize| b.extend_from_slice(&(v as u32).to_be_bytes());
    int(&mut b, 3); // front cover
    int(&mut b, mime.len());
    b.extend_from_slice(mime);
    for _ in 0..5 {
        int(&mut b, 0); // no description, size and depth unknown
    }
    int(&mut b, image.len());
    b.extend_from_slice(image);
    b
}

/// Runs one filter over a file and keeps its format, tags and cover.
fn filtered(
    ctx: &Ctx,
    src: &Path,
    p: &Probe,
    suffix: &str,
    filter: &str,
    duration: f64,
    span: (f32, f32),
) -> Result<(PathBuf, String)> {
    let a = need_audio(p, src)?;
    ctx.need_space(src, p.size * 2)?;
    let ext = src.extension().unwrap_or_default().to_string_lossy().to_lowercase();
    let out = ctx.output(src, suffix, &ext)?;
    let mut c = ffmpeg::command(ctx, "info");
    ffmpeg::input(&mut c, src);
    let _tags = keep_tags(ctx, &mut c, src, p, &ext)?;
    c.args(["-af", filter]);
    same_format(&mut c, src, p);
    // Some filters work at another rate inside; Opus itself is always 48 kHz.
    let rate = if a.codec == "opus" { 48_000 } else { a.sample_rate };
    c.args(["-ar", &rate.to_string()]);
    let done = ffmpeg::run_span(ctx, c.arg(out.path()), src, duration, span)?;
    Ok((out.commit()?, done.stderr))
}

// ---- Loudness ----

struct Loudness {
    i: f64,
    tp: f64,
    lra: f64,
    thresh: f64,
    offset: f64,
}

/// loudnorm prints its numbers as JSON at the end of its log.
fn loudness_json(log: &str) -> Option<Value> {
    let start = log.rfind('{')?;
    let end = start + log[start..].find('}')?;
    serde_json::from_str(&log[start..=end]).ok()
}

const TARGET: &str = "I=-16:TP=-1.5:LRA=11:print_format=json";

/// First pass: how loud is it, after `before` filters?
fn measure(ctx: &Ctx, src: &Path, p: &Probe, before: &str, span: (f32, f32)) -> Result<Loudness> {
    let mut c = ffmpeg::command(ctx, "info");
    ffmpeg::input(&mut c, src).args(["-map", "0:a:0", "-af", &format!("{before}loudnorm={TARGET}")]);
    c.args(["-f", "null", "-"]);
    let log = ffmpeg::run_span(ctx, &mut c, src, p.duration, span)?.stderr;
    let v = loudness_json(&log).ok_or_else(|| Error::with("The loudness could not be measured.", &log))?;
    let l = Loudness {
        i: num(&v["input_i"]),
        tp: num(&v["input_tp"]),
        lra: num(&v["input_lra"]),
        thresh: num(&v["input_thresh"]),
        offset: num(&v["target_offset"]),
    };
    if !l.i.is_finite() || l.i < -69.0 {
        return Err(Error::msg(format!("{} is silent, so there is nothing to make louder.", name(src))));
    }
    Ok(l)
}

/// Both passes. Returns the file and a "before and after" line.
fn to_target(ctx: &Ctx, src: &Path, suffix: &str, before: &str) -> Result<Output> {
    let p = probe(ctx, src)?;
    need_audio(&p, src)?;
    let l = measure(ctx, src, &p, before, (0.0, 0.45))?;
    let filter = format!(
        "{before}loudnorm={TARGET}:measured_I={}:measured_TP={}:measured_LRA={}:measured_thresh={}:offset={}:linear=true",
        l.i, l.tp, l.lra, l.thresh, l.offset
    );
    let (path, log) = filtered(ctx, src, &p, suffix, &filter, p.duration, (0.45, 1.0))?;
    let after = loudness_json(&log).map_or(-16.0, |v| num(&v["output_i"]));
    Ok(Output::file(path).note(format!("Loudness: {:.1} LUFS before, {after:.1} LUFS after", l.i)))
}

// ---- Convert ----

choices!(SampleRate { Original = "Original", R44 = "44.1 kHz", R48 = "48 kHz" });

pub struct Convert;

impl Tool for Convert {
    fn info(&self) -> &ToolInfo {
        const I: ToolInfo = info(
            "convert-audio",
            "Convert Audio",
            "\u{E8AB}",
            "Change audio to MP3, M4A, WAV, FLAC or OGG. Tags and cover are kept.",
            &["mp3", "m4a", "wav", "flac", "ogg", "format", "change", "music"],
        );
        &I
    }

    fn options(&self) -> Vec<OptionDef> {
        vec![
            OptionDef::choice("format", "Convert to", Format::Mp3),
            OptionDef::choice("bitrate", "Bitrate", Bitrate::K192).when("format", &["Mp3", "M4a", "Ogg"]),
            OptionDef::choice("rate", "Sample rate", SampleRate::Original),
        ]
    }

    fn run(&self, input: &Input, o: &Options, ctx: &Ctx) -> Result<Output> {
        let src = input.file()?;
        let p = probe(ctx, src)?;
        let a = need_audio(&p, src)?;
        let format: Format = o.choice("format");
        let kbps = o.choice::<Bitrate>("bitrate").kbps();
        // WAV is about 10 MB a minute.
        ctx.need_space(src, (p.duration * 200_000.0) as u64)?;
        let out = ctx.output(src, "", format.ext())?;
        let mut c = ffmpeg::command(ctx, "error");
        ffmpeg::input(&mut c, src);
        let _tags = keep_tags(ctx, &mut c, src, &p, format.ext())?;
        encode_args(&mut c, format, kbps);
        let rate = match o.choice("rate") {
            SampleRate::R44 => Some(44_100),
            SampleRate::R48 => Some(48_000),
            // MP3 has nothing above 48 kHz.
            SampleRate::Original => (format == Format::Mp3 && a.sample_rate > 48_000).then_some(48_000),
        };
        if let Some(r) = rate {
            c.args(["-ar", &r.to_string()]);
        }
        ffmpeg::run(ctx, c.arg(out.path()), src, p.duration)?;
        Ok(Output::file(out.commit()?))
    }
}

// ---- Trim ----

pub struct Trim;

impl Tool for Trim {
    fn info(&self) -> &ToolInfo {
        const I: ToolInfo = info(
            "trim-audio",
            "Trim Audio",
            "\u{E8C6}",
            "Keep only the part you want, with an optional fade in and out.",
            &["cut", "shorten", "ringtone", "clip", "fade", "mp3"],
        )
        .input(InputKind::One)
        .preview(Preview::TrimAudio);
        &I
    }

    fn options(&self) -> Vec<OptionDef> {
        let secs = (0.5, 10.0, 0.5);
        vec![
            OptionDef::new("start", "Start", Kind::Time).help("Minutes:seconds, such as 1:30"),
            OptionDef::new("end", "End", Kind::Time),
            OptionDef::toggle("fade_in", "Fade in", false),
            OptionDef::number("in_secs", "Fade in length", secs, 2.0, "s").when("fade_in", &["true"]),
            OptionDef::toggle("fade_out", "Fade out", false),
            OptionDef::number("out_secs", "Fade out length", secs, 2.0, "s").when("fade_out", &["true"]),
        ]
    }

    fn validate(&self, _: &Input, o: &Options) -> std::result::Result<(), String> {
        check_range(o)
    }

    fn run(&self, input: &Input, o: &Options, ctx: &Ctx) -> Result<Output> {
        let src = input.file()?;
        let p = probe(ctx, src)?;
        need_audio(&p, src)?;
        let (start, end) = ffmpeg::range(o, p.duration)?;
        let len = end - start;
        let mut f = format!("atrim={start:.4}:{end:.4},asetpts=PTS-STARTPTS");
        if o.on("fade_in") {
            f += &format!(",afade=t=in:d={}", o.number("in_secs").min(len));
        }
        if o.on("fade_out") {
            let d = o.number("out_secs").min(len);
            f += &format!(",afade=t=out:st={:.4}:d={d}", len - d);
        }
        Ok(Output::file(filtered(ctx, src, &p, "-trimmed", &f, len, (0.0, 1.0))?.0))
    }
}

// ---- Normalize ----

pub struct Normalize;

impl Tool for Normalize {
    fn info(&self) -> &ToolInfo {
        const I: ToolInfo = info(
            "normalize-audio",
            "Normalize Volume",
            "\u{E9E9}",
            "Bring recordings to the same comfortable loudness (-16 LUFS).",
            &["loudness", "level", "lufs", "even", "podcast", "volume"],
        );
        &I
    }

    fn options(&self) -> Vec<OptionDef> {
        vec![]
    }

    fn run(&self, input: &Input, _: &Options, ctx: &Ctx) -> Result<Output> {
        to_target(ctx, input.file()?, "-normalized", "")
    }
}

// ---- Volume ----

pub struct Volume;

impl Tool for Volume {
    fn info(&self) -> &ToolInfo {
        const I: ToolInfo = info(
            "change-volume",
            "Change Volume",
            "\u{E767}",
            "Make audio louder or quieter by a set amount.",
            &["louder", "quieter", "boost", "gain", "decibel", "db"],
        );
        &I
    }

    fn options(&self) -> Vec<OptionDef> {
        vec![
            OptionDef::number("gain", "Change", (-30.0, 30.0, 0.5), 6.0, "dB"),
            OptionDef::toggle("limit", "Prevent clipping", true).help("Softens peaks that would distort."),
        ]
    }

    fn run(&self, input: &Input, o: &Options, ctx: &Ctx) -> Result<Output> {
        let src = input.file()?;
        let p = probe(ctx, src)?;
        let mut f = format!("volume={}dB", o.number("gain"));
        if o.on("limit") {
            f += ",alimiter=limit=0.97:level=false:latency=true";
        }
        let suffix = if o.number("gain") < 0.0 { "-quieter" } else { "-louder" };
        Ok(Output::file(filtered(ctx, src, &p, suffix, &f, p.duration, (0.0, 1.0))?.0))
    }
}

// ---- Speed ----

pub struct Speed;

impl Tool for Speed {
    fn info(&self) -> &ToolInfo {
        const I: ToolInfo = info(
            "speed-audio",
            "Change Audio Speed",
            "\u{EC4A}",
            "Play audio faster or slower without changing the pitch.",
            &["fast", "slow", "tempo", "podcast", "audiobook", "speed up", "slow down"],
        );
        &I
    }

    fn options(&self) -> Vec<OptionDef> {
        vec![OptionDef::number("speed", "Speed", (0.25, 4.0, 0.05), 1.5, "x")]
    }

    fn run(&self, input: &Input, o: &Options, ctx: &Ctx) -> Result<Output> {
        let src = input.file()?;
        let p = probe(ctx, src)?;
        let speed = o.number("speed");
        let f = ffmpeg::tempo(speed);
        let (path, _) = filtered(ctx, src, &p, &format!("-{speed}x"), &f, p.duration / speed, (0.0, 1.0))?;
        Ok(Output::file(path))
    }
}

// ---- Clean up ----

choices!(Strength { Light = "Light", Medium = "Medium", Strong = "Strong" });

pub struct CleanUp;

/// Noise reduction, then a cut below speech.
pub fn clean_filter(s: Strength) -> &'static str {
    match s {
        Strength::Light => "afftdn=nr=8:nf=-45,highpass=f=70",
        Strength::Medium => "afftdn=nr=15:nf=-38,highpass=f=80",
        Strength::Strong => "afftdn=nr=28:nf=-30,highpass=f=100",
    }
}

impl Tool for CleanUp {
    fn info(&self) -> &ToolInfo {
        const I: ToolInfo = info(
            "clean-audio",
            "Clean Up Audio",
            "\u{EA99}",
            "Reduce hiss and rumble, and set a good loudness.",
            &["noise", "denoise", "hiss", "hum", "voice", "podcast", "remove background"],
        )
        .preview(Preview::AudioCompare);
        &I
    }

    fn options(&self) -> Vec<OptionDef> {
        vec![OptionDef::choice("strength", "Noise reduction", Strength::Medium)]
    }

    fn run(&self, input: &Input, o: &Options, ctx: &Ctx) -> Result<Output> {
        to_target(ctx, input.file()?, "-clean", &format!("{},", clean_filter(o.choice("strength"))))
    }
}

// ---- Merge ----

choices!(MergeFormat { Mp3 = "MP3", M4a = "M4A", Wav = "WAV", Flac = "FLAC" });

pub struct Merge;

impl Tool for Merge {
    fn info(&self) -> &ToolInfo {
        const I: ToolInfo = info(
            "merge-audio",
            "Merge Audio",
            "\u{E71B}",
            "Join audio files into one, in the order you choose.",
            &["combine", "join", "concatenate", "append", "mp3", "together"],
        )
        .input(InputKind::Combine { min: 2 });
        &I
    }

    fn options(&self) -> Vec<OptionDef> {
        vec![
            OptionDef::choice("format", "Save as", MergeFormat::Mp3),
            OptionDef::number("gap", "Silence between files", (0.0, 10.0, 0.5), 0.0, "s"),
        ]
    }

    fn run(&self, input: &Input, o: &Options, ctx: &Ctx) -> Result<Output> {
        let first = input.file()?;
        let probes = input.files.iter().map(|f| probe(ctx, f)).collect::<Result<Vec<_>>>()?;
        let rate = need_audio(&probes[0], first)?.sample_rate.clamp(8000, 48_000);
        let gap = o.number("gap");
        let mut c = ffmpeg::command(ctx, "error");
        let (mut graph, mut pads) = (String::new(), String::new());
        for (i, (file, p)) in input.files.iter().zip(&probes).enumerate() {
            need_audio(p, file)?;
            ffmpeg::input(&mut c, file);
            let pad = if gap > 0.0 && i + 1 < probes.len() {
                format!(",apad=pad_dur={gap}")
            } else {
                String::new()
            };
            graph += &format!(
                "[{i}:a:0]aresample={rate},aformat=sample_fmts=fltp:sample_rates={rate}:channel_layouts=stereo{pad}[a{i}];"
            );
            pads += &format!("[a{i}]");
        }
        graph += &format!("{pads}concat=n={}:v=0:a=1[a]", probes.len());
        c.args(["-filter_complex", &graph, "-map", "[a]"]);
        let format = match o.choice("format") {
            MergeFormat::Mp3 => Format::Mp3,
            MergeFormat::M4a => Format::M4a,
            MergeFormat::Wav => Format::Wav,
            MergeFormat::Flac => Format::Flac,
        };
        encode_args(&mut c, format, 192);
        let total = probes.iter().map(|p| p.duration).sum::<f64>() + gap * (probes.len() - 1) as f64;
        ctx.need_space(first, (total * 200_000.0) as u64)?;
        let out = ctx.output(first, "-merged", format.ext())?;
        ffmpeg::run(ctx, c.arg(out.path()), first, total)?;
        Ok(Output::file(out.commit()?))
    }
}
