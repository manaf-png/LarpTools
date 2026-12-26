//! Video tools.

use crate::ctx::Ctx;
use crate::error::Result;
use crate::probe::probe;
use crate::tool::{Category, Input, InputKind, OptionDef, Options, Output, Preview, Tool, ToolInfo};
use crate::tools::ffmpeg;

pub const EXT: &[&str] =
    &["mp4", "mov", "mkv", "webm", "avi", "m4v", "wmv", "flv", "mpg", "mpeg", "ts", "3gp"];

pub struct Mute;

impl Tool for Mute {
    fn info(&self) -> &ToolInfo {
        &ToolInfo {
            id: "mute-video",
            name: "Mute Video",
            description: "Take the sound out of a clip. The picture is not touched.",
            category: Category::Video,
            icon: "\u{E74F}",
            keywords: &["silent", "remove audio", "no sound", "strip"],
            extensions: EXT,
            input: InputKind::Each,
            preview: Preview::None,
        }
    }

    fn options(&self) -> Vec<OptionDef> {
        vec![]
    }

    fn run(&self, input: &Input, _: &Options, ctx: &Ctx) -> Result<Output> {
        let src = input.file()?;
        let p = probe(ctx, src)?;
        ffmpeg::need_video(&p, src)?;
        ctx.need_space(src, p.size)?;
        let ext = src.extension().unwrap_or_default().to_string_lossy().to_lowercase();
        let out = ctx.output(src, "-muted", &ext)?;
        let mut c = ffmpeg::command(ctx, "error");
        c.arg("-i").arg(src).args(["-map", "0", "-map", "-0:a", "-map", "-0:d?", "-c", "copy"]);
        c.arg(out.path());
        ffmpeg::run(ctx, &mut c, src, p.duration)?;
        let done = Output::file(out.commit()?);
        Ok(if p.audio.is_none() { done.note("This video had no sound to begin with.") } else { done })
    }
}
