//! Output names, and temp files that only become real on success.

use std::ffi::{OsStr, OsString};
use std::fs::{self, OpenOptions};
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use serde::{Deserialize, Serialize};

use crate::ctx::Ctx;
use crate::error::{Error, Result};
use crate::{APP_NAME, win};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub enum OutputDir {
    /// Downloads\<app>\YYYY-MM-DD
    #[default]
    Dated,
    Fixed(PathBuf),
    NextToOriginal,
}

impl OutputDir {
    /// `input` is `None` for tools that start from text or a link.
    pub fn resolve(&self, input: Option<&Path>) -> Result<PathBuf> {
        let dir = match (self, input.and_then(Path::parent)) {
            (Self::Fixed(dir), _) => dir.clone(),
            (Self::NextToOriginal, Some(parent)) => parent.to_path_buf(),
            _ => win::downloads_dir()
                .ok_or_else(|| {
                    Error::msg("Windows did not say where Downloads is. Pick an output folder in Settings.")
                })?
                .join(APP_NAME)
                .join(win::local_date()),
        };
        fs::create_dir_all(&dir).map_err(|e| {
            Error::with(
                format!("The output folder {} cannot be used. Pick another one in Settings.", dir.display()),
                e,
            )
        })?;
        Ok(dir)
    }
}

/// `name`, then `name (2)`, `name (3)`...
fn candidates(dir: &Path, stem: &OsStr, ext: &str) -> impl Iterator<Item = PathBuf> {
    // Leave room for the number and extension in Windows' 255 character limit.
    let units: Vec<u16> = stem.encode_wide().collect();
    let mut cut = units.len().min(220);
    if cut < units.len() && (0xD800..0xDC00).contains(&units[cut - 1]) {
        cut -= 1; // never split an emoji in half
    }
    let stem = OsString::from_wide(&units[..cut]);
    let (dir, ext) = (dir.to_path_buf(), ext.to_string());
    (1u32..).map(move |n| {
        let mut name = stem.clone();
        if n > 1 {
            name.push(format!(" ({n})"));
        }
        if !ext.is_empty() {
            name.push(".");
            name.push(&ext);
        }
        dir.join(name)
    })
}

/// A file or folder being written under a temp name in the output folder.
/// Dropping it without `commit` deletes it.
pub struct Pending {
    tmp: PathBuf,
    dir: PathBuf,
    stem: OsString,
    ext: String,
    folder: bool,
    done: bool,
}

impl Pending {
    /// `stem` is the final name without extension.
    pub fn new(dir: PathBuf, stem: impl Into<OsString>, ext: &str) -> Self {
        let id = uuid::Uuid::new_v4().simple();
        let tmp = dir.join(format!("~{id}.{ext}"));
        Self { tmp, dir, stem: stem.into(), ext: ext.into(), folder: false, done: false }
    }

    pub fn folder(dir: PathBuf, stem: impl Into<OsString>) -> Result<Self> {
        let mut p = Self::new(dir, stem, "tmp");
        (p.folder, p.ext) = (true, String::new());
        fs::create_dir(&p.tmp)?;
        Ok(p)
    }

    pub fn path(&self) -> &Path {
        &self.tmp
    }

    /// Gives the finished file its real name. Never replaces an existing file.
    pub fn commit(mut self) -> Result<PathBuf> {
        // A folder name is free for a moment between reserving and renaming, so one folder at a time.
        static FOLDERS: Mutex<()> = Mutex::new(());
        let _turn = self.folder.then(|| FOLDERS.lock().unwrap_or_else(PoisonError::into_inner));
        for path in candidates(&self.dir, &self.stem, &self.ext) {
            // Reserve the name first: a plain rename would overwrite on Windows.
            let reserved = if self.folder {
                fs::create_dir(&path)
            } else {
                OpenOptions::new().write(true).create_new(true).open(&path).map(drop)
            };
            match reserved {
                Ok(()) => {}
                // A folder with that name reports "access denied" instead of "exists".
                Err(_) if path.symlink_metadata().is_ok() => continue,
                Err(e) => return Err(e.into()),
            }
            let moved = if self.folder {
                // Windows will not rename onto a folder, even an empty one.
                fs::remove_dir(&path).and_then(|()| rename(&self.tmp, &path))
            } else {
                rename(&self.tmp, &path)
            };
            if let Err(e) = moved {
                let _ = if self.folder { fs::remove_dir(&path) } else { fs::remove_file(&path) };
                return Err(e.into());
            }
            self.done = true;
            return Ok(path);
        }
        Err(Error::msg("No free file name was left in the output folder."))
    }
}

/// Antivirus tools often hold a new file for a moment, so try a few times.
pub(crate) fn rename(from: &Path, to: &Path) -> io::Result<()> {
    for _ in 0..10 {
        match fs::rename(from, to) {
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            other => return other,
        }
    }
    fs::rename(from, to)
}

impl Drop for Pending {
    fn drop(&mut self) {
        if self.done {
            return;
        }
        for _ in 0..10 {
            let gone = if self.folder { fs::remove_dir_all(&self.tmp) } else { fs::remove_file(&self.tmp) };
            match gone {
                Err(e) if e.kind() != io::ErrorKind::NotFound => {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                _ => return,
            }
        }
        tracing::warn!("a temp file could not be deleted");
    }
}

/// The input's name without extension, plus a suffix.
pub fn stem_with(input: &Path, suffix: &str) -> OsString {
    let mut s = input.file_stem().unwrap_or(OsStr::new("output")).to_os_string();
    s.push(suffix);
    s
}

impl Ctx {
    /// A pending output for `input`, named `<input><suffix>.<ext>`.
    pub fn output(&self, input: &Path, suffix: &str, ext: &str) -> Result<Pending> {
        Ok(Pending::new(self.out.resolve(Some(input))?, stem_with(input, suffix), ext))
    }

    pub fn output_folder(&self, input: &Path, suffix: &str) -> Result<Pending> {
        Pending::folder(self.out.resolve(Some(input))?, stem_with(input, suffix))
    }

    /// Fails early when the output drive clearly cannot hold the result.
    pub fn need_space(&self, input: &Path, bytes: u64) -> Result<()> {
        let dir = self.out.resolve(Some(input))?;
        let need = bytes.saturating_add(50 << 20);
        match win::free_space(&dir) {
            Some(free) if free < need => Err(Error::msg(format!(
                "Not enough disk space: this needs about {} and {} is free. Free some space or pick another output folder.",
                crate::tool::format_size(need),
                crate::tool::format_size(free)
            ))),
            _ => Ok(()),
        }
    }

    /// Copies the input unchanged, for "the original is already smaller".
    pub fn copy_original(&self, input: &Path, suffix: &str) -> Result<PathBuf> {
        let ext = input.extension().unwrap_or_default().to_string_lossy().into_owned();
        let out = self.output(input, suffix, &ext)?;
        fs::copy(input, out.path())?;
        out.commit()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_never_collide_and_drop_cleans_up() {
        let dir = std::env::temp_dir().join(format!("wb-out-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        for want in ["a.txt", "a (2).txt", "a (3).txt"] {
            let p = Pending::new(dir.clone(), "a", "txt");
            fs::write(p.path(), want).unwrap();
            assert_eq!(p.commit().unwrap(), dir.join(want));
        }
        assert_eq!(fs::read_to_string(dir.join("a.txt")).unwrap(), "a.txt");
        for want in ["f", "f (2)"] {
            let p = Pending::folder(dir.clone(), "f").unwrap();
            fs::write(p.path().join("x"), "x").unwrap();
            assert_eq!(p.commit().unwrap(), dir.join(want));
        }
        let p = Pending::new(dir.clone(), "gone", "txt");
        fs::write(p.path(), "x").unwrap();
        drop(p);
        let p = Pending::new(dir.clone(), "é😀".repeat(150), "txt");
        fs::write(p.path(), "x").unwrap();
        assert!(p.commit().unwrap().exists());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 6);
        fs::remove_dir_all(&dir).unwrap();
    }
}
