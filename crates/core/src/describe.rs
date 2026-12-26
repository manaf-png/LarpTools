//! What the file list shows about a file.

use std::path::Path;

use crate::ctx::Ctx;
use crate::error::{Error, Result};
use crate::preview::{self, Picture};
use crate::probe::probe;
use crate::tool::{format_size, format_time};
use crate::tools::{audio_ext, image_ext, images, pdf, pdf_ext, video_ext};

#[derive(Debug, Clone, Default)]
pub struct FileInfo {
    pub size: u64,
    /// Shown instead of the file name, for links.
    pub title: Option<String>,
    /// Such as "0:12 · 1920 x 1080".
    pub detail: String,
    pub thumb: Option<Picture>,
    pub duration: f64,
    pub width: u32,
    pub height: u32,
    pub pages: u32,
    /// A PDF that needs a password.
    pub locked: bool,
}

const THUMB: (u32, u32) = (136, 104);

pub fn describe(ctx: &Ctx, path: &Path, password: Option<&str>) -> Result<FileInfo> {
    let size = std::fs::metadata(path)?.len();
    let mut info = FileInfo { size, ..FileInfo::default() };
    let mut parts = vec![format_size(size)];
    if video_ext(path) || audio_ext(path) {
        let p = probe(ctx, path)?;
        info.duration = p.duration;
        parts.push(format_time(p.duration));
        if let Some(v) = &p.video {
            (info.width, info.height) = (v.width, v.height);
            parts.push(format!("{} x {}", v.width, v.height));
            let at = (p.duration * 0.1).min(3.0);
            info.thumb =
                preview::frame(ctx, path, at, preview::fit(v.width, v.height, THUMB.0, THUMB.1)).ok();
        }
    }
    if image_ext(path) {
        let (thumb, size) = images::load(ctx, path, THUMB)?;
        (info.width, info.height) = size;
        info.thumb = Some(thumb);
        parts.push(format!("{} x {}", info.width, info.height));
    }
    if pdf_ext(path) {
        info.locked = password.is_some();
        match pdf::describe(ctx, path, password, THUMB) {
            Ok((pages, thumb)) => {
                info.pages = pages;
                info.thumb = Some(thumb);
                parts.push(if pages == 1 { "1 page".into() } else { format!("{pages} pages") });
            }
            Err(Error::PasswordNeeded) => {
                info.locked = true;
                parts.push("needs a password".into());
            }
            Err(Error::WrongPassword) => parts.push("the password is not right yet".into()),
            Err(e) => return Err(e),
        }
    }
    info.detail = parts.join("  ·  ");
    Ok(info)
}
