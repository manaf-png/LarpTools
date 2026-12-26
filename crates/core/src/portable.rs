//! The portable exe carries `bin-tools` as a zip after its own code: `exe | zip | zip length | MAGIC`.
//! `build.ps1` writes it. The first start unpacks it to the app's data folder.

use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::ctx::{Bins, Ctx};
use crate::error::{Error, Result};
use crate::process;

const MAGIC: &[u8; 8] = b"WBPACK01";

pub struct Pack {
    exe: PathBuf,
    start: u64,
    len: u64,
}

impl Pack {
    /// `None` for the normal exe.
    pub fn find(exe: &Path) -> Option<Self> {
        let mut f = File::open(exe).ok()?;
        let end = f.seek(SeekFrom::End(-16)).ok()?;
        let (mut len, mut magic) = ([0; 8], [0; 8]);
        f.read_exact(&mut len).ok()?;
        f.read_exact(&mut magic).ok()?;
        let len = u64::from_le_bytes(len);
        (&magic == MAGIC).then_some(Self { exe: exe.into(), start: end.checked_sub(len)?, len })
    }

    /// One folder per version. The size tells two builds of one version apart.
    pub fn folder(&self, data: &Path) -> PathBuf {
        data.join(format!("components-{}-{}", env!("CARGO_PKG_VERSION"), self.len))
    }

    /// Unpacks next to the target and renames, so a stopped first start is simply done again.
    pub fn unpack(&self, data: &Path) -> Result<PathBuf> {
        let target = self.folder(data);
        if target.is_dir() {
            return Ok(target);
        }
        fs::create_dir_all(data)?;
        if crate::win::free_space(data).is_some_and(|free| free < self.len * 4) {
            return Err(Error::msg(
                "There is not enough disk space for the first start. Free about 1 GB and try again.",
            ));
        }
        let work = data.join(format!("~{}", uuid::Uuid::new_v4().simple()));
        fs::create_dir(&work)?;
        let done = self.unpack_to(&work).and_then(|()| match fs::rename(work.join("bin-tools"), &target) {
            // Another copy of the app may have finished first.
            Err(_) if target.is_dir() => Ok(()),
            other => Ok(other?),
        });
        let _ = fs::remove_dir_all(&work);
        done?;
        for old in fs::read_dir(data)?.flatten().map(|e| e.path()) {
            let ours = old.file_name().is_some_and(|n| n.to_string_lossy().starts_with("components-"));
            if ours && old != target {
                let _ = fs::remove_dir_all(old);
            }
        }
        Ok(target)
    }

    fn unpack_to(&self, work: &Path) -> Result<()> {
        let zip = work.join("pack.zip");
        let mut f = File::open(&self.exe)?;
        f.seek(SeekFrom::Start(self.start))?;
        io::copy(&mut f.take(self.len), &mut File::create(&zip)?)?;
        // Windows 10 and 11 come with a tar that opens zip files.
        let root = std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
        let mut tar = Command::new(root.join("System32").join("tar.exe"));
        tar.arg("-xf").arg(&zip).arg("-C").arg(work);
        let out = process::run(&Ctx::quiet(Bins::in_dir(work)), &mut tar, None)?;
        if out.ok() {
            Ok(())
        } else {
            Err(Error::with("The app file is damaged. Download or copy it again.", out.stderr))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packs_are_found_and_unpacked_once() {
        let dir = std::env::temp_dir().join(format!("wb pack ü {}", uuid::Uuid::new_v4()));
        fs::create_dir_all(dir.join("src/bin-tools/qpdf")).unwrap();
        fs::write(dir.join("src/bin-tools/qpdf/qpdf.exe"), "tool").unwrap();
        let zip = dir.join("p.zip");
        let mut tar = Command::new(r"C:\Windows\System32\tar.exe");
        tar.current_dir(dir.join("src")).args(["-a", "-cf"]).arg(&zip).arg("bin-tools");
        assert!(tar.status().unwrap().success());

        let exe = dir.join("app.exe");
        fs::write(&exe, "just an exe, no pack inside").unwrap();
        assert!(Pack::find(&exe).is_none());
        let zip = fs::read(zip).unwrap();
        let mut all = b"exe code".to_vec();
        all.extend(&zip);
        all.extend((zip.len() as u64).to_le_bytes());
        all.extend(MAGIC);
        fs::write(&exe, all).unwrap();

        let data = dir.join("data");
        fs::create_dir_all(data.join("components-0.1-5")).unwrap();
        let pack = Pack::find(&exe).unwrap();
        let out = pack.unpack(&data).unwrap();
        assert_eq!(fs::read_to_string(Bins::in_dir(&out).qpdf).unwrap(), "tool");
        assert_eq!(pack.unpack(&data).unwrap(), out);
        assert_eq!(fs::read_dir(&data).unwrap().count(), 1, "old versions and work files are gone");
        fs::remove_dir_all(dir).unwrap();
    }
}
