//! Video tools.

use std::path::{Path, PathBuf};

use crate::choices;
use crate::ctx::Ctx;
use crate::error::{Error, Result};
use crate::probe::{Probe, Video, num, probe};
use crate::process;
use crate::tool::{
    Category, Hint, Input, InputKind, Kind, OptionDef, Options, Output, Preview, Tool, ToolInfo, format_size,
    format_time,
};
use crate::tools::audio::{Bitrate, Format, encode_args};
use crate::tools::ffmpeg::{self, EVEN, check_range, h264, need_audio, need_video, video_filter};
use crate::tools::{AUDIO_EXT, name};

pub const EXT: &[&str] =
    &["mp4", "mov", "mkv", "webm", "avi", "m4v", "wmv", "flv", "mpg", "mpeg", "ts", "3gp"];

const fn info(
    id: &'static str,
    name: &'static str,
    icon: &'static str,
    description: &'static str,
    keywords: &'static [&'static str],
) -> ToolInfo {
    ToolInfo::new(id, name, Category::Video, icon, EXT, description, keywords)
}

fn ext_of(path: &Path) -> String {
    path.extension().unwrap_or_default().to_string_lossy().to_lowercase()
}

fn even(v: f64) -> u32 {
    (((v / 2.0).round() as u32) * 2).max(2)
}

/// Size whose short side is `short`, so "720p" also makes sense for upright clips.
fn sized(v: &Video, short: u32) -> (u32, u32) {
    let k = f64::from(short) / f64::from(v.width.min(v.height).max(1));
    (even(f64::from(v.width) * k), even(f64::from(v.height) * k))
}

fn time_options() -> [OptionDef; 2] {
    [
        OptionDef::new("start", "Start", Kind::Time).help("Minutes:seconds, such as 1:30"),
        OptionDef::new("end", "End", Kind::Time),
    ]
}

/// One input re-encoded to MP4 through one filter chain.
fn reencode(ctx: &Ctx, src: &Path, p: &Probe, suffix: &str, crf: u32, filter: &str) -> Result<PathBuf> {
    ctx.need_space(src, p.size)?;
    let out = ctx.output(src, suffix, "mp4")?;
    let mut c = ffmpeg::command(ctx, "error");
    ffmpeg::input(&mut c, src).args(["-map", "0:V:0", "-map", "0:a:0?", "-vf", filter]);
    h264(&mut c, crf);
    ffmpeg::run(ctx, c.arg(out.path()), src, p.duration)?;
    out.commit()
}

// ---- Compress ----

choices!(Quality { High = "High", Balanced = "Balanced", Small = "Small" });
choices!(Cap { Original = "Original size", P1080 = "1080p", P720 = "720p", P480 = "480p" });

pub struct Compress;

impl Tool for Compress {
    fn info(&self) -> &ToolInfo {
        const I: ToolInfo = info(
            "compress-video",
            "Compress Video",
            "\u{E73F}",
            "Make a video file smaller while it still looks good.",
            &["shrink", "reduce", "smaller", "size", "mp4", "h264", "email"],
        );
        &I
    }

    fn options(&self) -> Vec<OptionDef> {
        vec![
            OptionDef::choice("quality", "Quality", Quality::Balanced),
            OptionDef::choice("cap", "Largest size", Cap::Original)
                .help("Smaller videos are never enlarged."),
        ]
    }

    fn run(&self, input: &Input, o: &Options, ctx: &Ctx) -> Result<Output> {
        let src = input.file()?;
        let p = probe(ctx, src)?;
        let v = need_video(&p, src)?;
        let cap = match o.choice("cap") {
            Cap::Original => u32::MAX,
            Cap::P1080 => 1080,
            Cap::P720 => 720,
            Cap::P480 => 480,
        };
        let scale = if v.width.min(v.height) > cap {
            let (w, h) = sized(v, cap);
            format!("scale={w}:{h}:flags=lanczos,setsar=1")
        } else {
            EVEN.into()
        };
        let crf = match o.choice("quality") {
            Quality::High => 20,
            Quality::Balanced => 25,
            Quality::Small => 30,
        };
        ctx.need_space(src, p.size)?;
        let out = ctx.output(src, "-compressed", "mp4")?;
        let mut c = ffmpeg::command(ctx, "error");
        ffmpeg::input(&mut c, src).args([
            "-map",
            "0:V:0",
            "-map",
            "0:a:0?",
            "-vf",
            &video_filter(v, &[&scale]),
        ]);
        h264(&mut c, crf);
        c.args(["-b:a", "128k"]);
        ffmpeg::run(ctx, c.arg(out.path()), src, p.duration)?;
        if std::fs::metadata(out.path())?.len() >= std::fs::metadata(src)?.len() {
            drop(out);
            return Ok(Output::file(ctx.copy_original(src, "-compressed")?)
                .note("Already well compressed, so this is a copy of the original."));
        }
        Ok(Output::file(out.commit()?))
    }
}

// ---- Convert ----

choices!(Container { Mp4 = "MP4", Mov = "MOV", Mkv = "MKV", Webm = "WebM", Avi = "AVI" });

impl Container {
    fn ext(self) -> &'static str {
        match self {
            Self::Mp4 => "mp4",
            Self::Mov => "mov",
            Self::Mkv => "mkv",
            Self::Webm => "webm",
            Self::Avi => "avi",
        }
    }

    fn holds_video(self, codec: &str) -> bool {
        let list: &[&str] = match self {
            Self::Mp4 => &["h264", "hevc", "av1", "mpeg4"],
            Self::Mov => &["h264", "hevc", "mpeg4", "prores", "mjpeg"],
            Self::Mkv => &[
                "h264",
                "hevc",
                "av1",
                "vp8",
                "vp9",
                "mpeg4",
                "mpeg2video",
                "mpeg1video",
                "prores",
                "mjpeg",
                "theora",
                "wmv3",
                "vc1",
                "flv1",
                "msmpeg4v3",
                "h263",
            ],
            Self::Webm => &["vp8", "vp9", "av1"],
            Self::Avi => &["mpeg4", "msmpeg4v3", "mjpeg"],
        };
        list.contains(&codec)
    }

    fn holds_audio(self, codec: &str) -> bool {
        let list: &[&str] = match self {
            Self::Mp4 => &["aac", "mp3", "ac3", "eac3", "alac"],
            Self::Mov => &["aac", "mp3", "ac3", "alac", "pcm_s16le", "pcm_s24le"],
            Self::Mkv => &[
                "aac",
                "mp3",
                "mp2",
                "ac3",
                "eac3",
                "dts",
                "opus",
                "vorbis",
                "flac",
                "alac",
                "truehd",
                "pcm_s16le",
                "pcm_s24le",
                "wmav2",
            ],
            Self::Webm => &["opus", "vorbis"],
            Self::Avi => &["mp3", "ac3", "pcm_s16le"],
        };
        list.contains(&codec)
    }
}

pub struct Convert;

impl Tool for Convert {
    fn info(&self) -> &ToolInfo {
        const I: ToolInfo = info(
            "convert-video",
            "Convert Video",
            "\u{E8AB}",
            "Change a video to MP4, MOV, MKV, WebM or AVI.",
            &["format", "change", "mp4", "mov", "mkv", "webm", "avi", "transcode"],
        );
        &I
    }

    fn options(&self) -> Vec<OptionDef> {
        vec![
            OptionDef::choice("format", "Convert to", Container::Mp4),
            OptionDef::toggle("copy", "Copy streams when possible", true)
                .help("Fast and without quality loss. Only what the new format cannot hold is converted."),
        ]
    }

    fn run(&self, input: &Input, o: &Options, ctx: &Ctx) -> Result<Output> {
        let src = input.file()?;
        let p = probe(ctx, src)?;
        let v = need_video(&p, src)?;
        let to: Container = o.choice("format");
        ctx.need_space(src, p.size)?;
        let copy_v = o.on("copy") && to.holds_video(&v.codec);
        let copy_a = o.on("copy") && p.audio.as_ref().is_some_and(|a| to.holds_audio(&a.codec));
        let out = ctx.output(src, "", to.ext())?;
        let mut c = ffmpeg::command(ctx, "error");
        ffmpeg::input(c.args(["-fflags", "+genpts"]), src).args(["-map", "0:V:0", "-map", "0:a?"]);
        if copy_v {
            c.args(["-c:v", "copy"]);
            if v.codec == "hevc" && matches!(to, Container::Mp4 | Container::Mov) {
                c.args(["-tag:v", "hvc1"]); // Apple players need this name
            }
        } else {
            c.args(["-vf", &video_filter(v, &[EVEN])]);
            match to {
                Container::Webm => c.args([
                    "-c:v",
                    "libvpx-vp9",
                    "-crf",
                    "31",
                    "-b:v",
                    "0",
                    "-row-mt",
                    "1",
                    "-deadline",
                    "good",
                    "-cpu-used",
                    "4",
                    "-pix_fmt",
                    "yuv420p",
                ]),
                Container::Avi => {
                    c.args(["-c:v", "mpeg4", "-vtag", "xvid", "-q:v", "3", "-pix_fmt", "yuv420p"])
                }
                _ => c.args(["-c:v", "libx264", "-preset", "medium", "-crf", "20", "-pix_fmt", "yuv420p"]),
            };
        }
        match to {
            _ if copy_a => c.args(["-c:a", "copy"]),
            // Opus knows only a few layouts, so fold everything to stereo.
            Container::Webm => c.args(["-c:a", "libopus", "-b:a", "160k", "-ac", "2"]),
            Container::Avi => c.args(["-c:a", "libmp3lame", "-b:a", "192k", "-ac", "2"]),
            _ => c.args(ffmpeg::AAC).args(["-b:a", "192k"]),
        };
        if matches!(to, Container::Mp4 | Container::Mov) {
            c.args(["-movflags", "+faststart"]);
        }
        ffmpeg::run(ctx, c.arg(out.path()), src, p.duration)?;
        let done = Output::file(out.commit()?);
        Ok(if copy_v { done.note("The picture was copied without quality loss.") } else { done })
    }
}

// ---- Trim ----

choices!(Cut { Exact = "Exact", Fast = "Fast" });

pub struct Trim;

impl Tool for Trim {
    fn info(&self) -> &ToolInfo {
        const I: ToolInfo = info(
            "trim-video",
            "Trim Video",
            "\u{E8C6}",
            "Keep only the part you want. Set the start and end with a preview.",
            &["cut", "shorten", "clip", "split"],
        )
        .input(InputKind::One)
        .preview(Preview::TrimVideo);
        &I
    }

    fn options(&self) -> Vec<OptionDef> {
        let mut o = time_options().to_vec();
        o.push(OptionDef::choice("cut", "Cut", Cut::Exact).help(
            "Exact starts on the frame you pick. Fast keeps full quality but can start a few seconds early, at the nearest keyframe.",
        ));
        o
    }

    fn validate(&self, _: &Input, o: &Options) -> std::result::Result<(), String> {
        check_range(o)
    }

    fn run(&self, input: &Input, o: &Options, ctx: &Ctx) -> Result<Output> {
        let src = input.file()?;
        let p = probe(ctx, src)?;
        let v = need_video(&p, src)?;
        let (start, end) = ffmpeg::range(o, p.duration)?;
        ctx.need_space(src, p.size)?;
        let fast = o.choice::<Cut>("cut") == Cut::Fast;
        let ext = if fast { ext_of(src) } else { "mp4".into() };
        let out = ctx.output(src, "-trimmed", &ext)?;
        let mut c = ffmpeg::command(ctx, "error");
        ffmpeg::input(c.args(["-ss", &format!("{start:.3}")]), src);
        c.args(["-t", &format!("{:.3}", end - start)]);
        if fast {
            c.args(["-map", "0:V:0", "-map", "0:a?", "-c", "copy", "-avoid_negative_ts", "make_zero"]);
        } else {
            c.args(["-map", "0:V:0", "-map", "0:a:0?", "-vf", &video_filter(v, &[EVEN])]);
            h264(&mut c, 18);
        }
        ffmpeg::run(ctx, c.arg(out.path()), src, end - start)?;
        Ok(Output::file(out.commit()?))
    }
}

// ---- Resize ----

choices!(Size { P2160 = "4K", P1080 = "1080p", P720 = "720p", P480 = "480p", Custom = "Custom width" });

pub struct Resize;

impl Tool for Resize {
    fn info(&self) -> &ToolInfo {
        const I: ToolInfo = info(
            "resize-video",
            "Resize Video",
            "\u{E740}",
            "Change the picture size to 4K, 1080p, 720p, 480p or your own width.",
            &["scale", "resolution", "dimensions", "4k", "1080p", "720p", "smaller"],
        );
        &I
    }

    fn options(&self) -> Vec<OptionDef> {
        vec![
            OptionDef::choice("size", "Size", Size::P720)
                .help("The shape of the picture always stays the same."),
            OptionDef::number("width", "Width", (16.0, 7680.0, 2.0), 1280.0, "px").when("size", &["Custom"]),
        ]
    }

    fn run(&self, input: &Input, o: &Options, ctx: &Ctx) -> Result<Output> {
        let src = input.file()?;
        let p = probe(ctx, src)?;
        let v = need_video(&p, src)?;
        let (w, h) = match o.choice("size") {
            Size::P2160 => sized(v, 2160),
            Size::P1080 => sized(v, 1080),
            Size::P720 => sized(v, 720),
            Size::P480 => sized(v, 480),
            Size::Custom => {
                let w = o.number("width");
                (even(w), even(w * f64::from(v.height) / f64::from(v.width.max(1))))
            }
        };
        let f = video_filter(v, &[&format!("scale={w}:{h}:flags=lanczos,setsar=1")]);
        let done = Output::file(reencode(ctx, src, &p, &format!("-{w}x{h}"), 20, &f)?);
        Ok(if w > v.width { done.note("Enlarged. This adds pixels, not detail.") } else { done })
    }
}

// ---- Mute ----

pub struct Mute;

impl Tool for Mute {
    fn info(&self) -> &ToolInfo {
        const I: ToolInfo = info(
            "mute-video",
            "Mute Video",
            "\u{E74F}",
            "Take the sound out of a clip. The picture is not touched.",
            &["silent", "remove audio", "no sound", "strip"],
        );
        &I
    }

    fn options(&self) -> Vec<OptionDef> {
        vec![]
    }

    fn run(&self, input: &Input, _: &Options, ctx: &Ctx) -> Result<Output> {
        let src = input.file()?;
        let p = probe(ctx, src)?;
        need_video(&p, src)?;
        ctx.need_space(src, p.size)?;
        let out = ctx.output(src, "-muted", &ext_of(src))?;
        let mut c = ffmpeg::command(ctx, "error");
        ffmpeg::input(&mut c, src).args(["-map", "0", "-map", "-0:a", "-map", "-0:d?", "-c", "copy"]);
        ffmpeg::run(ctx, c.arg(out.path()), src, p.duration)?;
        let done = Output::file(out.commit()?);
        Ok(if p.audio.is_none() { done.note("This video had no sound to begin with.") } else { done })
    }
}

// ---- GIF ----

choices!(GifFps { F10 = "10 fps", F15 = "15 fps", F24 = "24 fps" });
choices!(GifWidth { W320 = "320 px", W480 = "480 px", W640 = "640 px", Original = "Original" });

pub struct ToGif;

impl ToGif {
    fn filter(o: &Options, v: &Video) -> String {
        let fps = match o.choice("fps") {
            GifFps::F10 => 10,
            GifFps::F15 => 15,
            GifFps::F24 => 24,
        };
        let width = match o.choice("width") {
            GifWidth::W320 => 320,
            GifWidth::W480 => 480,
            GifWidth::W640 => 640,
            GifWidth::Original => v.width,
        };
        let width = width.min(v.width);
        video_filter(v, &[&format!("fps={fps},scale={width}:-1:flags=lanczos,setsar=1")])
    }
}

const PALETTE: &str = "palettegen=stats_mode=diff";
const USE_PALETTE: &str = "paletteuse=dither=bayer:bayer_scale=3:diff_mode=rectangle";

impl Tool for ToGif {
    fn info(&self) -> &ToolInfo {
        const I: ToolInfo = info(
            "video-gif",
            "Video to GIF",
            "\u{F4A9}",
            "Turn part of a video into a looping GIF.",
            &["animation", "animated", "meme", "convert"],
        )
        .input(InputKind::One)
        .preview(Preview::TrimVideo);
        &I
    }

    fn options(&self) -> Vec<OptionDef> {
        let mut o = time_options().to_vec();
        o.push(OptionDef::choice("fps", "Frame rate", GifFps::F15));
        o.push(OptionDef::choice("width", "Width", GifWidth::W480));
        o.push(OptionDef::toggle("loop", "Loop forever", true));
        o
    }

    fn validate(&self, _: &Input, o: &Options) -> std::result::Result<(), String> {
        check_range(o)
    }

    /// Makes one second from the middle and scales its size up.
    fn hint(&self, input: &Input, o: &Options, ctx: &Ctx) -> Option<Hint> {
        let src = input.file().ok()?;
        let p = probe(ctx, src).ok()?;
        let (start, end) = ffmpeg::range(o, p.duration).ok()?;
        let len = end - start;
        let sample = len.min(1.0);
        let f = Self::filter(o, p.video.as_ref()?);
        let mut c = ffmpeg::command(ctx, "error");
        c.args(["-ss", &format!("{:.3}", start + (len - sample) / 2.0), "-t", &format!("{sample:.3}")]);
        ffmpeg::input(&mut c, src).args(["-an", "-filter_complex"]);
        c.arg(format!("[0:V:0]{f},split[a][b];[a]{PALETTE}[p];[b][p]{USE_PALETTE}"));
        // Progress would land in the same pipe as the picture.
        c.args(["-progress", "pipe:2", "-f", "gif", "pipe:1"]);
        let bytes = process::run(ctx, &mut c, None).ok()?.stdout.len();
        let size = (bytes as f64 * len / sample) as u64;
        Some(Hint { text: format!("Estimated size: about {}", format_size(size)), confirm: false })
    }

    fn run(&self, input: &Input, o: &Options, ctx: &Ctx) -> Result<Output> {
        let src = input.file()?;
        let p = probe(ctx, src)?;
        let f = Self::filter(o, need_video(&p, src)?);
        let (start, end) = ffmpeg::range(o, p.duration)?;
        let (ss, t) = (format!("{start:.3}"), format!("{:.3}", end - start));
        ctx.need_space(src, 0)?;
        // Two passes, so long clips are not held in memory.
        let palette = ctx.output(src, "", "png")?;
        let mut c = ffmpeg::command(ctx, "error");
        ffmpeg::input(c.args(["-ss", &ss, "-t", &t]), src).args(["-an", "-map", "0:V:0"]);
        c.args(["-vf", &format!("{f},{PALETTE}"), "-frames:v", "1", "-update", "1"]).arg(palette.path());
        ffmpeg::run_span(ctx, &mut c, src, end - start, (0.0, 0.4))?;
        ctx.progress(0.4, "");
        let out = ctx.output(src, "", "gif")?;
        let mut c = ffmpeg::command(ctx, "error");
        ffmpeg::input(c.args(["-ss", &ss, "-t", &t]), src).arg("-i").arg(palette.path());
        c.args(["-an", "-filter_complex", &format!("[0:V:0]{f}[x];[x][1:v]{USE_PALETTE}")]);
        c.args(["-loop", if o.on("loop") { "0" } else { "-1" }]).arg(out.path());
        ffmpeg::run_span(ctx, &mut c, src, end - start, (0.4, 1.0))?;
        Ok(Output::file(out.commit()?))
    }
}

// ---- Extract audio ----

choices!(ExtractFormat { Mp3 = "MP3", M4a = "M4A", Wav = "WAV", Flac = "FLAC" });

pub struct ExtractAudio;

impl Tool for ExtractAudio {
    fn info(&self) -> &ToolInfo {
        const I: ToolInfo = info(
            "extract-audio",
            "Extract Audio",
            "\u{E8D6}",
            "Save the sound of a video as MP3, M4A, WAV or FLAC.",
            &["mp3", "sound", "music", "rip", "video to mp3", "m4a", "wav"],
        );
        &I
    }

    fn options(&self) -> Vec<OptionDef> {
        vec![
            OptionDef::choice("format", "Format", ExtractFormat::Mp3),
            OptionDef::choice("bitrate", "Bitrate", Bitrate::K192)
                .when("format", &["Mp3", "M4a"])
                .help("Not used when the sound already has the right format: it is copied as it is."),
        ]
    }

    fn run(&self, input: &Input, o: &Options, ctx: &Ctx) -> Result<Output> {
        let src = input.file()?;
        let p = probe(ctx, src)?;
        let a = need_audio(&p, src)?;
        let format = match o.choice("format") {
            ExtractFormat::Mp3 => Format::Mp3,
            ExtractFormat::M4a => Format::M4a,
            ExtractFormat::Wav => Format::Wav,
            ExtractFormat::Flac => Format::Flac,
        };
        let same = matches!(
            (format, a.codec.as_str()),
            (Format::Mp3, "mp3") | (Format::M4a, "aac") | (Format::Flac, "flac") | (Format::Wav, "pcm_s16le")
        );
        let out = ctx.output(src, "", format.ext())?;
        let mut c = ffmpeg::command(ctx, "error");
        ffmpeg::input(&mut c, src).args(["-map", "0:a:0", "-vn"]);
        if same {
            c.args(["-c:a", "copy"]);
        } else {
            encode_args(&mut c, format, o.choice::<Bitrate>("bitrate").kbps());
        }
        ffmpeg::run(ctx, c.arg(out.path()), src, p.duration)?;
        let done = Output::file(out.commit()?);
        Ok(if same { done.note("The sound was copied without quality loss.") } else { done })
    }
}

// ---- Speed ----

pub struct Speed;

impl Tool for Speed {
    fn info(&self) -> &ToolInfo {
        const I: ToolInfo = info(
            "speed-video",
            "Change Video Speed",
            "\u{EC4A}",
            "Play a video faster or slower, with the sound in sync.",
            &["fast", "slow motion", "timelapse", "speed up", "slow down", "tempo"],
        );
        &I
    }

    fn options(&self) -> Vec<OptionDef> {
        vec![
            OptionDef::number("speed", "Speed", (0.25, 4.0, 0.05), 1.5, "x"),
            OptionDef::toggle("pitch", "Keep pitch", true)
                .help("Off makes voices higher or deeper with the speed."),
        ]
    }

    fn run(&self, input: &Input, o: &Options, ctx: &Ctx) -> Result<Output> {
        let src = input.file()?;
        let p = probe(ctx, src)?;
        let v = need_video(&p, src)?;
        let speed = o.number("speed");
        ctx.need_space(src, (p.size as f64 / speed) as u64)?;
        let out = ctx.output(src, &format!("-{speed}x"), "mp4")?;
        let fps = if v.fps_value() > 0.0 { format!("fps={}", v.fps) } else { String::new() };
        let mut c = ffmpeg::command(ctx, "error");
        ffmpeg::input(&mut c, src).args(["-map", "0:V:0", "-map", "0:a:0?"]);
        c.args(["-vf", &video_filter(v, &[&format!("setpts=PTS/{speed}"), &fps, EVEN])]);
        if let Some(a) = &p.audio {
            c.args(["-af", &speed_filter(speed, o.on("pitch"), a.sample_rate)]);
        }
        h264(&mut c, 20);
        ffmpeg::run(ctx, c.arg(out.path()), src, p.duration / speed)?;
        Ok(Output::file(out.commit()?))
    }
}

fn speed_filter(speed: f64, keep_pitch: bool, rate: u32) -> String {
    if keep_pitch {
        ffmpeg::tempo(speed)
    } else {
        format!("asetrate={:.0},aresample={rate}", f64::from(rate) * speed)
    }
}

// ---- Merge ----

pub struct Merge;

impl Tool for Merge {
    fn info(&self) -> &ToolInfo {
        const I: ToolInfo = info(
            "merge-videos",
            "Merge Videos",
            "\u{E71B}",
            "Join clips into one MP4, in the order you choose.",
            &["combine", "join", "concatenate", "append", "together"],
        )
        .input(InputKind::Combine { min: 2 });
        &I
    }

    fn options(&self) -> Vec<OptionDef> {
        vec![]
    }

    fn run(&self, input: &Input, _: &Options, ctx: &Ctx) -> Result<Output> {
        let first = input.file()?;
        let probes = input.files.iter().map(|f| probe(ctx, f)).collect::<Result<Vec<_>>>()?;
        let v = need_video(&probes[0], first)?;
        let (w, h) = (even(f64::from(v.width)), even(f64::from(v.height)));
        let fps = if v.fps_value() > 0.0 { v.fps.as_str() } else { "30" };
        let lead = probes[0].audio.as_ref().or_else(|| probes.iter().find_map(|p| p.audio.as_ref()));
        let rate = lead.map(|a| a.sample_rate.clamp(8000, 96_000));
        let layout = if lead.is_some_and(|a| a.channels == 1) { "mono" } else { "stereo" };

        let mut c = ffmpeg::command(ctx, "error");
        let (mut graph, mut pads) = (String::new(), String::new());
        for (i, (file, p)) in input.files.iter().zip(&probes).enumerate() {
            ffmpeg::input(&mut c, file);
            let fit = format!(
                "scale={w}:{h}:force_original_aspect_ratio=decrease:flags=lanczos,pad={w}:{h}:-1:-1,setsar=1,fps={fps},format=yuv420p"
            );
            graph += &format!("[{i}:V:0]{}[v{i}];", video_filter(need_video(p, file)?, &[&fit]));
            pads += &format!("[v{i}]");
            if let Some(rate) = rate {
                let shape = format!("aformat=sample_rates={rate}:channel_layouts={layout}");
                graph += &match p.audio {
                    Some(_) => format!("[{i}:a:0]aresample={rate},{shape}[a{i}];"),
                    None => format!("anullsrc=r={rate}:cl={layout}:d={:.3},{shape}[a{i}];", p.duration),
                };
                pads += &format!("[a{i}]");
            }
        }
        let sound = rate.is_some();
        graph += &format!("{pads}concat=n={}:v=1:a={}[v]", probes.len(), u8::from(sound));
        graph += if sound { "[a]" } else { "" };
        c.args(["-filter_complex", &graph, "-map", "[v]"]);
        if sound {
            c.args(["-map", "[a]"]);
        }
        h264(&mut c, 20);
        ctx.need_space(first, probes.iter().map(|p| p.size).sum())?;
        let out = ctx.output(first, "-merged", "mp4")?;
        ffmpeg::run(ctx, c.arg(out.path()), first, probes.iter().map(|p| p.duration).sum())?;
        Ok(Output::file(out.commit()?))
    }
}

// ---- Rotate ----

choices!(Turn {
    Right = "90° right",
    Left = "90° left",
    Half = "180°",
    FlipH = "Flip horizontal",
    FlipV = "Flip vertical",
});

pub struct Rotate;

impl Tool for Rotate {
    fn info(&self) -> &ToolInfo {
        const I: ToolInfo = info(
            "rotate-video",
            "Rotate Video",
            "\u{E7AD}",
            "Turn a sideways clip upright, or mirror it.",
            &["turn", "flip", "mirror", "sideways", "upside down", "orientation"],
        );
        &I
    }

    fn options(&self) -> Vec<OptionDef> {
        vec![OptionDef::choice("turn", "Rotate", Turn::Right)]
    }

    fn run(&self, input: &Input, o: &Options, ctx: &Ctx) -> Result<Output> {
        let src = input.file()?;
        let p = probe(ctx, src)?;
        let turn = match o.choice("turn") {
            Turn::Right => "transpose=clock",
            Turn::Left => "transpose=cclock",
            Turn::Half => "hflip,vflip",
            Turn::FlipH => "hflip",
            Turn::FlipV => "vflip",
        };
        let f = video_filter(need_video(&p, src)?, &[turn, EVEN]);
        Ok(Output::file(reencode(ctx, src, &p, "-rotated", 18, &f)?))
    }
}

// ---- Crop ----

choices!(CropRatio { Square = "1:1", Tall = "9:16", Wide = "16:9", Portrait = "4:5" });

pub struct Crop;

impl Tool for Crop {
    fn info(&self) -> &ToolInfo {
        const I: ToolInfo = info(
            "crop-video",
            "Crop Video",
            "\u{E7A8}",
            "Cut the picture to a square, upright or wide shape from the centre.",
            &["square", "vertical", "portrait", "instagram", "tiktok", "shorts", "aspect"],
        )
        .preview(Preview::CropVideo);
        &I
    }

    fn options(&self) -> Vec<OptionDef> {
        vec![OptionDef::choice("ratio", "Shape", CropRatio::Square)]
    }

    fn run(&self, input: &Input, o: &Options, ctx: &Ctx) -> Result<Output> {
        let src = input.file()?;
        let p = probe(ctx, src)?;
        let v = need_video(&p, src)?;
        let ratio = match o.choice("ratio") {
            CropRatio::Square => 1.0,
            CropRatio::Tall => 9.0 / 16.0,
            CropRatio::Wide => 16.0 / 9.0,
            CropRatio::Portrait => 0.8,
        };
        let (w, h) = (f64::from(v.width), f64::from(v.height));
        let (cw, ch) = if w / h > ratio { (h * ratio, h) } else { (w, w / ratio) };
        let down = |v: f64| ((v / 2.0).round() as u32 * 2).max(2);
        let (cw, ch) = (down(cw).min(v.width / 2 * 2), down(ch).min(v.height / 2 * 2));
        let f = video_filter(v, &[&format!("crop={cw}:{ch}"), "setsar=1"]);
        Ok(Output::file(reencode(ctx, src, &p, "-cropped", 18, &f)?))
    }
}

// ---- Extract frames ----

choices!(Pick {
    Every = "Every few seconds",
    Spread = "A number, spread evenly",
    At = "One frame at a time",
    All = "Every frame",
});
choices!(StillFormat { Jpg = "JPG", Png = "PNG" });

pub struct ExtractFrames;

impl ExtractFrames {
    fn count(o: &Options, p: &Probe) -> u64 {
        let fps = p.video.as_ref().map_or(0.0, Video::fps_value);
        let all = (p.duration * fps).round().max(1.0) as u64;
        match o.choice("pick") {
            Pick::Every => (((p.duration - 0.001) / o.number("seconds")).floor() as u64 + 1).min(all),
            Pick::Spread => (o.number("count") as u64).min(all),
            Pick::At => 1,
            Pick::All => all,
        }
    }
}

impl Tool for ExtractFrames {
    fn info(&self) -> &ToolInfo {
        const I: ToolInfo = info(
            "extract-frames",
            "Extract Frames",
            "\u{E722}",
            "Save pictures from a video: every few seconds, a set number, one moment or all.",
            &["screenshot", "still", "thumbnail", "images", "jpg", "png", "snapshot"],
        );
        &I
    }

    fn options(&self) -> Vec<OptionDef> {
        vec![
            OptionDef::choice("pick", "Which frames", Pick::Every),
            OptionDef::number("seconds", "Seconds between pictures", (0.1, 3600.0, 0.1), 1.0, "s")
                .when("pick", &["Every"]),
            OptionDef::number("count", "How many", (1.0, 10_000.0, 1.0), 10.0, "").when("pick", &["Spread"]),
            OptionDef::new("time", "Time", Kind::Time).when("pick", &["At"]),
            OptionDef::choice("format", "Format", StillFormat::Jpg),
        ]
    }

    fn validate(&self, _: &Input, o: &Options) -> std::result::Result<(), String> {
        o.time("time").map(drop)
    }

    fn hint(&self, input: &Input, o: &Options, ctx: &Ctx) -> Option<Hint> {
        let mut n = 0;
        for f in &input.files {
            n += Self::count(o, &probe(ctx, f).ok()?);
        }
        let text = match n {
            1 => "This makes 1 picture.".into(),
            n => format!("This makes about {n} pictures."),
        };
        Some(Hint { text, confirm: n > 1000 })
    }

    fn run(&self, input: &Input, o: &Options, ctx: &Ctx) -> Result<Output> {
        let src = input.file()?;
        let p = probe(ctx, src)?;
        let v = need_video(&p, src)?;
        let count = Self::count(o, &p);
        let png = o.choice::<StillFormat>("format") == StillFormat::Png;
        let ext = if png { "png" } else { "jpg" };
        let pixels = u64::from(v.width) * u64::from(v.height);
        ctx.need_space(src, count * if png { pixels * 3 / 2 } else { pixels / 4 })?;
        let mut c = ffmpeg::command(ctx, "error");
        if o.choice::<Pick>("pick") == Pick::At {
            let at = o.time("time").map_err(Error::msg)?.unwrap_or(0.0);
            if at >= p.duration {
                let length = format_time(p.duration);
                return Err(Error::msg(format!(
                    "{} is only {length} long. Pick an earlier time.",
                    name(src)
                )));
            }
            let out = ctx.output(src, "-frame", ext)?;
            ffmpeg::input(c.args(["-ss", &format!("{at:.3}")]), src).args([
                "-map",
                "0:V:0",
                "-frames:v",
                "1",
            ]);
            c.args(["-vf", &video_filter(v, &["setsar=1"]), "-q:v", "2", "-update", "1"]).arg(out.path());
            ffmpeg::run(ctx, &mut c, src, 0.0)?;
            return Ok(Output::file(out.commit()?));
        }
        let select = match o.choice("pick") {
            Pick::Every => format!(
                "select=isnan(prev_selected_t)+gte(t-prev_selected_t\\,{}-0.001)",
                o.number("seconds")
            ),
            Pick::Spread => format!("select=gte(t-start_t\\,selected_n*{}-0.001)", p.duration / count as f64),
            _ => String::new(),
        };
        let out = ctx.output_folder(src, "-frames")?;
        ffmpeg::input(&mut c, src).args([
            "-map",
            "0:V:0",
            "-an",
            "-vf",
            &video_filter(v, &[&select, "setsar=1"]),
        ]);
        c.args(["-fps_mode", "passthrough", "-q:v", "2", "-frames:v", &count.max(1).to_string()]);
        // The name is a pattern for ffmpeg, so a % in the folder must be doubled.
        let mut pattern = std::ffi::OsString::new();
        for (i, part) in out.path().as_os_str().to_string_lossy().split('%').enumerate() {
            pattern.push(if i > 0 { "%%" } else { "" });
            pattern.push(part);
        }
        pattern.push(format!("\\frame-%05d.{ext}"));
        ffmpeg::run(ctx, c.arg(pattern), src, p.duration)?;
        let made = std::fs::read_dir(out.path())?.count();
        Ok(Output::file(out.commit()?).note(format!("{made} pictures")))
    }
}

// ---- Reverse ----

pub struct Reverse;

/// Seconds per piece, so that one piece of raw frames stays near 400 MB.
fn piece_length(v: &Video) -> f64 {
    let per_second = f64::from(v.width) * f64::from(v.height) * 1.5 * v.fps_value().max(1.0);
    (400e6 / per_second).clamp(0.5, 10.0)
}

impl Tool for Reverse {
    fn info(&self) -> &ToolInfo {
        const I: ToolInfo = info(
            "reverse-video",
            "Reverse Video",
            "\u{E7A7}",
            "Play a clip backwards, picture and sound.",
            &["backwards", "rewind", "boomerang"],
        );
        &I
    }

    fn options(&self) -> Vec<OptionDef> {
        vec![]
    }

    fn hint(&self, input: &Input, _: &Options, ctx: &Ctx) -> Option<Hint> {
        let long = input.files.iter().filter_map(|f| probe(ctx, f).ok()).any(|p| p.duration > 60.0);
        long.then(|| Hint {
            text: "Longer than a minute. This is slow and needs memory, so it is done piece by piece.".into(),
            confirm: false,
        })
    }

    fn run(&self, input: &Input, _: &Options, ctx: &Ctx) -> Result<Output> {
        let src = input.file()?;
        let p = probe(ctx, src)?;
        let v = need_video(&p, src)?;
        ctx.need_space(src, p.size * 3)?;
        let work = ctx.output_folder(src, "")?;
        let pieces = (p.duration / piece_length(v)).ceil().max(1.0) as usize;
        let len = p.duration / pieces as f64;
        let mut list = String::from("ffconcat version 1.0\n");
        for i in 0..pieces {
            // The last piece of the clip comes first.
            let start = len * (pieces - 1 - i) as f64;
            let mut c = ffmpeg::command(ctx, "error");
            ffmpeg::input(c.args(["-ss", &format!("{start:.6}"), "-t", &format!("{len:.6}")]), src);
            c.args(["-map", "0:V:0", "-map", "0:a:0?"]);
            c.args(["-vf", &video_filter(v, &["reverse", EVEN]), "-af", "areverse"]);
            c.args(["-c:v", "libx264", "-preset", "medium", "-crf", "19", "-pix_fmt", "yuv420p", "-bf", "0"]);
            c.args(["-c:a", "pcm_s16le"]).arg(work.path().join(format!("{i}.mkv")));
            let at = |n: usize| 0.95 * n as f32 / pieces as f32;
            ffmpeg::run_span(ctx, &mut c, src, len, (at(i), at(i + 1)))?;
            list += &format!("file {i}.mkv\n");
        }
        let list_file = work.path().join("list.txt");
        std::fs::write(&list_file, list)?;
        let out = ctx.output(src, "-reversed", "mp4")?;
        let mut c = ffmpeg::command(ctx, "error");
        c.args(["-f", "concat", "-i"]).arg(&list_file).args(["-map", "0:v", "-map", "0:a?", "-c:v", "copy"]);
        c.args(ffmpeg::AAC).args(["-b:a", "192k", "-movflags", "+faststart"]).arg(out.path());
        ffmpeg::run_span(ctx, &mut c, src, p.duration, (0.95, 1.0))?;
        Ok(Output::file(out.commit()?))
    }
}

// ---- Media info ----

choices!(InfoFormat { Text = "Text", Json = "JSON" });

pub struct MediaInfo;

const fn joined<const N: usize>() -> [&'static str; N] {
    let mut all = [""; N];
    let mut i = 0;
    while i < N {
        all[i] = if i < EXT.len() { EXT[i] } else { AUDIO_EXT[i - EXT.len()] };
        i += 1;
    }
    all
}

pub static MEDIA_EXT: [&str; EXT.len() + AUDIO_EXT.len()] = joined();

impl Tool for MediaInfo {
    fn info(&self) -> &ToolInfo {
        static I: ToolInfo = ToolInfo::new(
            "media-info",
            "Media Info",
            Category::Video,
            "\u{E946}",
            &MEDIA_EXT,
            "See the codec, size, bitrate, frame rate and tracks of a video or audio file.",
            &["codec", "details", "properties", "resolution", "bitrate", "metadata", "ffprobe", "mp3"],
        );
        &I
    }

    fn options(&self) -> Vec<OptionDef> {
        vec![OptionDef::choice("format", "Show as", InfoFormat::Text)]
    }

    fn run(&self, input: &Input, o: &Options, ctx: &Ctx) -> Result<Output> {
        let src = input.file()?;
        let p = probe(ctx, src)?;
        if o.choice::<InfoFormat>("format") == InfoFormat::Json {
            let json = serde_json::to_string_pretty(&p.raw);
            return Ok(Output::text(json.map_err(|e| Error::with("The details could not be shown.", e))?));
        }
        let kbps = |b: u64| if b > 0 { format!("{} kbps", b / 1000) } else { "unknown".into() };
        let mut rows = vec![
            ("File", name(src)),
            ("Container", p.format.clone()),
            ("Duration", format_time(p.duration)),
            ("Size", format_size(p.size)),
            ("Bitrate", kbps(p.bit_rate)),
        ];
        if let Some(v) = &p.video {
            rows.push(("Video codec", v.codec.clone()));
            rows.push(("Resolution", format!("{} x {}", v.width, v.height)));
            rows.push(("Frame rate", format!("{:.3} fps", v.fps_value())));
            rows.push(("HDR", v.hdr.unwrap_or("No").into()));
        }
        if let Some(a) = &p.audio {
            rows.push(("Audio codec", a.codec.clone()));
            rows.push(("Channels", a.channels.to_string()));
            rows.push(("Sample rate", format!("{} Hz", a.sample_rate)));
            rows.push(("Audio bitrate", kbps(a.bit_rate)));
        }
        let mut text: Vec<_> = rows.into_iter().map(|(k, v)| format!("{k:<14}{v}")).collect();
        text.push(String::new());
        text.push("Tracks".into());
        for s in p.raw["streams"].as_array().into_iter().flatten() {
            let word = |k: &str| s[k].as_str().unwrap_or_default().to_string();
            let lang = s["tags"]["language"].as_str().filter(|l| *l != "und").map(|l| format!(", {l}"));
            let title = s["tags"]["title"].as_str().map(|t| format!(", \"{t}\""));
            text.push(format!(
                "  {}: {}, {}{}{}",
                num(&s["index"]),
                word("codec_type"),
                word("codec_name"),
                lang.unwrap_or_default(),
                title.unwrap_or_default()
            ));
        }
        Ok(Output::text(text.join("\r\n")))
    }
}
