//! What a running tool can use: progress, cancellation, bundled programs, output paths.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::error::{Error, Result};
use crate::output::OutputDir;

/// Where the bundled programs are.
#[derive(Debug, Clone)]
pub struct Bins {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
    pub ytdlp: PathBuf,
    pub deno: PathBuf,
    pub qpdf: PathBuf,
    pub magick: PathBuf,
    pub pdfium: PathBuf,
}

impl Bins {
    pub fn in_dir(dir: &Path) -> Self {
        Self {
            ffmpeg: dir.join("ffmpeg/ffmpeg.exe"),
            ffprobe: dir.join("ffmpeg/ffprobe.exe"),
            ytdlp: dir.join("yt-dlp/yt-dlp.exe"),
            deno: dir.join("deno/deno.exe"),
            qpdf: dir.join("qpdf/qpdf.exe"),
            magick: dir.join("imagemagick/magick.exe"),
            pdfium: dir.join("pdfium/pdfium.dll"),
        }
    }

    /// `bin-tools` next to the exe, or in the source tree for debug builds.
    pub fn locate() -> Self {
        let installed = std::env::current_exe()
            .ok()
            .and_then(|e| e.parent().map(|d| d.join("bin-tools")))
            .filter(|d| d.is_dir());
        #[cfg(debug_assertions)]
        let installed = installed
            .or_else(|| Some(Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..").join("bin-tools")));
        Self::in_dir(&installed.unwrap_or_else(|| PathBuf::from("bin-tools")))
    }
}

#[derive(Debug, Clone, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

type ProgressFn = Box<dyn Fn(f32, &str) + Send + Sync>;

pub struct Ctx {
    pub bins: Bins,
    pub out: OutputDir,
    pub cancel: Cancel,
    progress: ProgressFn,
}

impl Ctx {
    pub fn new(
        bins: Bins,
        out: OutputDir,
        cancel: Cancel,
        progress: impl Fn(f32, &str) + Send + Sync + 'static,
    ) -> Self {
        Self { bins, out, cancel, progress: Box::new(progress) }
    }

    /// For quick work that shows no progress, such as reading file details.
    pub fn quiet(bins: Bins) -> Self {
        Self::new(bins, OutputDir::Dated, Cancel::default(), |_, _| {})
    }

    /// `fraction` is 0 to 1 for the current file. `detail` can be empty.
    pub fn progress(&self, fraction: f32, detail: &str) {
        (self.progress)(fraction.clamp(0.0, 1.0), detail);
    }

    pub fn check(&self) -> Result<()> {
        if self.cancel.is_cancelled() { Err(Error::Cancelled) } else { Ok(()) }
    }
}
