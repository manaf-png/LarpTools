//! Every tool, in the order the app shows them.

pub mod audio;
pub mod dev;
pub mod download;
pub mod ffmpeg;
pub mod images;
pub mod pdf;
pub mod video;

use std::path::Path;

use crate::tool::Tool;

pub static TOOLS: &[&dyn Tool] = &[
    &video::Compress,
    &video::Convert,
    &video::Trim,
    &video::Resize,
    &video::Mute,
    &video::ToGif,
    &video::ExtractAudio,
    &video::Speed,
    &video::Merge,
    &video::Rotate,
    &video::Crop,
    &video::ExtractFrames,
    &video::Reverse,
    &video::MediaInfo,
    &audio::Convert,
    &audio::Trim,
    &audio::Normalize,
    &audio::Volume,
    &audio::Speed,
    &audio::CleanUp,
    &audio::Merge,
    &images::Compress,
    &images::Convert,
    &images::Resize,
    &images::Rotate,
    &images::Crop,
    &images::RemoveMetadata,
    &images::ToGif,
    &images::Ocr,
    &pdf::Merge,
    &pdf::Split,
    &pdf::Compress,
    &pdf::Rotate,
    &pdf::RemovePages,
    &pdf::AddPassword,
    &pdf::RemovePassword,
    &pdf::Watermark,
    &pdf::PageNumbers,
    &pdf::FromImages,
    &pdf::ToImages,
    &pdf::ExtractText,
    &download::Download,
    &dev::Qr,
    &dev::Json,
    &dev::Base64,
    &dev::HashFiles,
    &dev::Uuids,
    &dev::UrlCode,
];

pub fn find(id: &str) -> Option<&'static dyn Tool> {
    TOOLS.iter().copied().find(|t| t.info().id == id)
}

/// Tools whose name, description or keywords hold every word typed. Name matches come first.
pub fn search(query: &str) -> Vec<&'static dyn Tool> {
    let mut hits: Vec<_> = TOOLS.iter().copied().filter(|t| t.info().matches(query)).collect();
    let q = query.trim().to_lowercase();
    hits.sort_by_key(|t| !t.info().name.to_lowercase().contains(&q));
    hits
}

pub fn accepting(path: &Path) -> Vec<&'static dyn Tool> {
    TOOLS.iter().copied().filter(|t| t.info().accepts(path)).collect()
}

/// Plain name of a path for messages.
pub(crate) fn name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

fn has_ext(path: &Path, list: &[&str]) -> bool {
    path.extension().is_some_and(|e| list.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

pub fn video_ext(path: &Path) -> bool {
    has_ext(path, video::EXT)
}

pub fn pdf_ext(path: &Path) -> bool {
    has_ext(path, pdf::EXT)
}

pub fn image_ext(path: &Path) -> bool {
    has_ext(path, images::EXT)
}

pub fn audio_ext(path: &Path) -> bool {
    has_ext(path, AUDIO_EXT)
}

pub const AUDIO_EXT: &[&str] = &["mp3", "m4a", "aac", "wav", "flac", "ogg", "opus", "wma", "aiff"];
