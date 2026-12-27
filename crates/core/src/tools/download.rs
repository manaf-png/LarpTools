//! Downloads through yt-dlp. A link travels through the app as if it were a file path, so the
//! list, the queue, retry and per-item errors are the same as for every other tool.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

use crate::choices;
use crate::ctx::Ctx;
use crate::error::{Error, Result};
use crate::output::Pending;
use crate::preview::Picture;
use crate::probe::num;
use crate::process;
use crate::tool::{
    Category, Input, InputKind, Kind, OptionDef, Options, Output, Tool, ToolInfo, format_size, format_time,
};
use crate::tools::images::{self, tempdir};

choices!(Quality { Best = "Best", P1080 = "1080p", P720 = "720p", Audio = "Audio only (M4A)" });

/// What a link leads to.
#[derive(Debug, Clone, Default)]
pub struct Found {
    pub title: String,
    pub duration: f64,
    pub thumb: Option<Picture>,
    /// Number of videos when the link is a playlist.
    pub playlist: Option<u32>,
}

pub fn is_link(s: &str) -> bool {
    let rest = s.strip_prefix("https://").or_else(|| s.strip_prefix("http://"));
    rest.is_some_and(|r| !r.is_empty()) && !s.contains(char::is_whitespace)
}

/// One link per line, each once.
pub fn parse_links(text: &str) -> std::result::Result<Vec<String>, String> {
    let mut list: Vec<String> = Vec::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if !is_link(line) {
            return Err(format!("\"{line}\" is not a link. Links start with https://"));
        }
        if !list.iter().any(|l| l == line) {
            list.push(line.into());
        }
    }
    if list.is_empty() { Err("Paste a link first.".into()) } else { Ok(list) }
}

/// `temp` must live as long as the command runs.
fn ytdlp(ctx: &Ctx, temp: &Path) -> Result<Command> {
    let plugin = temp.join("plugins/workbench/yt_dlp_plugins/postprocessor");
    std::fs::create_dir_all(&plugin)?;
    std::fs::write(plugin.join("formats.py"), include_str!("ytdlp_formats.py"))?;
    let mut c = Command::new(&ctx.bins.ytdlp);
    // yt-dlp unpacks itself to TEMP and leaves 30 MB there when it is stopped.
    c.env("TEMP", temp).env("TMP", temp);
    // The user's own yt-dlp settings and plugins must not change what happens here.
    c.args(["--ignore-config", "--no-plugin-dirs", "--no-cache-dir", "--no-update", "--encoding", "utf-8"]);
    c.arg("--plugin-dirs").arg(temp.join("plugins")).args(["--use-postprocessor", "OnlyMedia"]);
    let mut deno = std::ffi::OsString::from("deno:");
    deno.push(&ctx.bins.deno);
    c.arg("--js-runtimes").arg(deno).arg("--ffmpeg-location").arg(&ctx.bins.ffmpeg);
    Ok(c)
}

fn explain(log: &str) -> Error {
    let l = log.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| l.contains(w));
    Error::with(
        if has(&["getaddrinfo", "failed to resolve", "timed out", "connection refused", "unreachable"]) {
            "The site could not be reached. Check the internet connection and try again."
        } else if has(&["unsupported url", "not a valid url"]) {
            "No video was found at this link. Open it in a browser and check it."
        } else if has(&["not a bot", "too many requests", "429"]) {
            "The site is limiting downloads from this connection right now. Wait a while and try again."
        } else if has(&["private video", "sign in", "login", "members-only", "log in"]) {
            "This video needs an account, so it cannot be downloaded here."
        } else if has(&["drm"]) {
            "This video is copy protected and cannot be downloaded."
        } else if has(&["not available", "removed", "404", "has been terminated"]) {
            "This video is not available. It may be removed or blocked in your country."
        } else {
            "The download did not work. Update yt-dlp in Settings, because sites change often, and try again."
        },
        log.trim(),
    )
}

pub fn look_up(ctx: &Ctx, link: &str) -> Result<Found> {
    let dir = tempdir()?;
    let mut c = ytdlp(ctx, &dir.0)?;
    c.args(["--dump-single-json", "--flat-playlist", "--no-playlist", "--no-warnings"]);
    c.args(["--no-simulate", "--skip-download", "--write-thumbnail", "--convert-thumbnails", "jpg"]);
    c.arg("-P").arg(&dir.0).args(["-o", "thumb.%(ext)s", "--", link]);
    let out = process::run(ctx, &mut c, None)?;
    let info: Value = serde_json::from_slice(&out.stdout).unwrap_or_default();
    if !info.is_object() {
        return Err(explain(&out.stderr));
    }
    let title = info["title"].as_str().unwrap_or(link).to_string();
    let entries = info["entries"].as_array();
    let playlist = entries.map(|e| (num(&info["playlist_count"]) as u32).max(e.len() as u32));
    let thumb = images::load(ctx, &dir.0.join("thumb.jpg"), (136, 104)).ok().map(|t| t.0);
    Ok(Found { title, duration: num(&info["duration"]), thumb, playlist })
}

pub struct Download;

impl Tool for Download {
    fn info(&self) -> &ToolInfo {
        const I: ToolInfo = ToolInfo::new(
            "download-video",
            "Download Video",
            Category::Download,
            "\u{E896}",
            &[],
            "Save videos or their sound from a link. Works with many sites and playlists.",
            &["youtube", "link", "url", "save", "playlist", "mp3", "audio", "web"],
        )
        .input(InputKind::Links);
        &I
    }

    fn options(&self) -> Vec<OptionDef> {
        vec![
            OptionDef::choice("quality", "Quality", Quality::Best),
            OptionDef::toggle("h264", "Prefer H.264", true)
                .help("Files play everywhere. Off can give a sharper picture in a newer format.")
                .when("quality", &["Best", "P1080", "P720"]),
            // Set by the app when a link turns out to be a playlist. Never shown itself.
            OptionDef::toggle("playlist", "Playlist", false).when("playlist", &["never"]),
            OptionDef::new(
                "items",
                "Videos to take from a playlist",
                Kind::Number { min: 1.0, max: 1000.0, step: 1.0, default: 10.0, unit: "" },
            )
            .help("Counted from the first one.")
            .when("playlist", &["true"]),
        ]
    }

    fn validate(&self, input: &Input, _: &Options) -> std::result::Result<(), String> {
        if input.files.is_empty() { Err("Paste a link and look it up first.".into()) } else { Ok(()) }
    }

    fn run(&self, input: &Input, o: &Options, ctx: &Ctx) -> Result<Output> {
        let link = input.file()?.to_string_lossy().into_owned();
        if !is_link(&link) {
            return Err(Error::msg("This is not a link."));
        }
        let quality: Quality = o.choice("quality");
        let dir = ctx.out.resolve(None)?;
        ctx.need_space(&dir.join("x"), 200 << 20)?;
        let work = Pending::folder(dir.clone(), "Playlist")?;

        let temp = tempdir()?;
        let mut c = ytdlp(ctx, &temp.0)?;
        c.args([
            "--quiet",
            "--progress",
            "--newline",
            "--no-warnings",
            "--no-playlist",
            "--windows-filenames",
        ]);
        c.args(["--playlist-items", &format!("1:{}", o.number("items"))]);
        let codec = if o.on("h264") { "vcodec:h264," } else { "" };
        match quality {
            Quality::Best => c.args(["-S", &format!("{codec}res,acodec:aac")]),
            Quality::P1080 => c.args(["-S", &format!("{codec}res:1080,acodec:aac")]),
            Quality::P720 => c.args(["-S", &format!("{codec}res:720,acodec:aac")]),
            Quality::Audio => c.args(["-f", "ba[ext=m4a]/ba/b", "-x", "--audio-format", "m4a"]),
        };
        c.args(["--merge-output-format", "mp4/mkv"]);
        c.args(["--progress-template", concat!(
            "download:WB|%(progress.downloaded_bytes)s|%(progress.total_bytes,progress.total_bytes_estimate)s",
            "|%(progress.speed)s|%(progress.eta)s|%(info.playlist_autonumber)s|%(info.n_entries)s"
        )]);
        c.arg("-P").arg(work.path()).args([
            "-o",
            "%(playlist_index&{}. |)s%(title).150B.%(ext)s",
            "--",
            &link,
        ]);

        let mut top = 0f32;
        let run = process::run_lines(ctx, &mut c, |line| {
            let Some(rest) = line.strip_prefix("WB|") else { return };
            let f: Vec<f64> = rest.split('|').map(|v| v.parse().unwrap_or(0.0)).collect();
            let [done, total, speed, eta, item, count] = f[..] else { return };
            let part = if total > 0.0 { (done / total).min(1.0) } else { 0.0 };
            // Picture and sound come one after the other; never let the bar jump back.
            let all = if count > 1.0 { ((item - 1.0).max(0.0) + part) / count } else { part * 0.97 };
            top = top.max(all as f32);
            let mut text = format!(
                "{} of {}",
                format_size(done as u64),
                if total > 0.0 { format_size(total as u64) } else { "?".into() }
            );
            if count > 1.0 {
                text = format!("video {item} of {count}  ·  {text}");
            }
            if speed > 0.0 {
                text += &format!("  ·  {}/s", format_size(speed as u64));
            }
            if eta > 0.0 {
                text += &format!("  ·  {} left", format_time(eta));
            }
            ctx.progress(top, &text);
        })?;

        let mut files: Vec<PathBuf> = std::fs::read_dir(work.path())?.flatten().map(|e| e.path()).collect();
        files.retain(|f| f.is_file() && !f.extension().is_some_and(|e| e == "part" || e == "ytdl"));
        files.sort();
        // In a playlist some videos can fail while others are fine.
        let failed = (!run.ok()).then(|| explain(&run.stderr));
        match (files.len(), failed) {
            (0, failed) => Err(failed.unwrap_or_else(|| explain(&run.stderr))),
            (_, Some(e)) if !o.on("playlist") => Err(e),
            (n, failed) => {
                let mut out = Output::default();
                for f in files {
                    out.files.push(adopt(&dir, &f)?);
                }
                Ok(match failed {
                    Some(_) => {
                        out.note(format!("{n} videos saved. Some others in the playlist were not available."))
                    }
                    None => out,
                })
            }
        }
    }
}

/// Moves a finished file out of the work folder without replacing anything.
fn adopt(dir: &Path, file: &Path) -> Result<PathBuf> {
    let ext = file.extension().unwrap_or_default().to_string_lossy().into_owned();
    let p = Pending::new(dir.to_path_buf(), file.file_stem().unwrap_or_default(), &ext);
    std::fs::rename(file, p.path())?;
    p.commit()
}
