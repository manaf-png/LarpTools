//! Fixtures made in code, and a runner that also proves inputs are never changed.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::process::Command;

use workbench_core::ctx::{Bins, Cancel, Ctx};
use workbench_core::output::OutputDir;
use workbench_core::probe::{Probe, probe};
use workbench_core::tool::{Input, Options, Output, Tool, validate};
use workbench_core::tools::dev::{Algorithm, hash_reader};
use workbench_core::{Result, tools};

/// A folder with spaces, an emoji and non-Latin letters, deleted on drop.
pub struct Dir(pub PathBuf);

impl Dir {
    pub fn new() -> Self {
        let id = uuid::Uuid::new_v4().simple().to_string();
        let dir = std::env::temp_dir().join(format!("wb it's ünï 日本 😀 {}", &id[..8]));
        std::fs::create_dir_all(dir.join("out")).unwrap();
        Self(dir)
    }

    pub fn out(&self) -> PathBuf {
        self.0.join("out")
    }

    pub fn ctx(&self) -> Ctx {
        Ctx::new(Bins::locate(), OutputDir::Fixed(self.out()), Cancel::default(), |_, _| {})
    }

    /// Runs ffmpeg with these arguments and returns the new file.
    pub fn ffmpeg(&self, name: &str, args: &[&str]) -> PathBuf {
        let path = self.0.join(name);
        let mut c = Command::new(Bins::locate().ffmpeg);
        c.args(["-hide_banner", "-nostdin", "-loglevel", "error", "-y"]).args(args).arg(&path);
        let out = c.output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        path
    }

    /// A test pattern with a 440 Hz tone.
    pub fn video(&self, name: &str, size: &str, secs: u32) -> PathBuf {
        let v = format!("testsrc2=size={size}:rate=25:duration={secs}");
        let a = format!("sine=frequency=440:sample_rate=44100:duration={secs}");
        self.ffmpeg(
            name,
            &["-f", "lavfi", "-i", &v, "-f", "lavfi", "-i", &a, "-pix_fmt", "yuv420p", "-shortest"],
        )
    }

    pub fn silent_video(&self, name: &str, size: &str, secs: u32) -> PathBuf {
        let v = format!("testsrc2=size={size}:rate=25:duration={secs}");
        self.ffmpeg(name, &["-f", "lavfi", "-i", &v, "-pix_fmt", "yuv420p"])
    }

    pub fn tone(&self, name: &str, secs: u32) -> PathBuf {
        let a = format!("sine=frequency=440:sample_rate=44100:duration={secs}");
        self.ffmpeg(name, &["-f", "lavfi", "-i", &a])
    }

    pub fn probe(&self, path: &Path) -> Probe {
        probe(&self.ctx(), path).unwrap()
    }

    /// A copy of ImageMagick without the app's policy, for making test pictures of any type.
    pub fn free_magick(&self) -> Command {
        let dir = self.0.join("free magick");
        let program = dir.join("magick.exe");
        if !dir.exists() {
            std::fs::create_dir(&dir).unwrap();
            for e in std::fs::read_dir(Bins::locate().magick.parent().unwrap()).unwrap() {
                let e = e.unwrap();
                if e.file_name() != "policy.xml" {
                    std::fs::copy(e.path(), dir.join(e.file_name())).unwrap();
                }
            }
            let rules = Command::new(&program).args(["-list", "policy"]).output().unwrap();
            let rules = String::from_utf8_lossy(&rules.stdout).into_owned();
            assert!(rules.contains("[built-in]") && !rules.contains("Coder"), "{rules}");
        }
        Command::new(program)
    }

    /// Runs a tool with some options changed, and checks the shared promises.
    pub fn run(&self, id: &str, input: Input, set: impl FnOnce(&mut Options)) -> Result<Output> {
        let tool = tools::find(id).unwrap_or_else(|| panic!("no tool {id}"));
        let mut o = defaults(tool);
        set(&mut o);
        if let Err(e) = validate(tool, &input, &o) {
            return Err(workbench_core::Error::msg(e));
        }
        let before: Vec<_> = input.files.iter().map(|f| sha(f)).collect();
        let result = tool.run(&input, &o, &self.ctx());
        let after: Vec<_> = input.files.iter().map(|f| sha(f)).collect();
        assert_eq!(before, after, "{id} changed an input file");
        self.assert_no_temp();
        if let Ok(out) = &result {
            for f in &out.files {
                assert!(f.starts_with(self.out()), "{} is outside the output folder", f.display());
                assert!(f.exists());
            }
        }
        result
    }

    /// Runs with default options on one file and returns the one result.
    pub fn one(&self, id: &str, file: &Path, set: impl FnOnce(&mut Options)) -> PathBuf {
        let out = self.run(id, Input::files([file.to_path_buf()]), set).unwrap();
        assert_eq!(out.files.len(), 1);
        out.files[0].clone()
    }

    pub fn assert_no_temp(&self) {
        for e in std::fs::read_dir(self.out()).unwrap() {
            let name = e.unwrap().file_name();
            assert!(!name.to_string_lossy().starts_with('~'), "temp file left: {name:?}");
        }
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn defaults(tool: &dyn Tool) -> Options {
    Options::load(&tool.options(), None)
}

pub fn sha(path: &Path) -> String {
    hash_reader(Algorithm::Sha256, std::fs::File::open(path).unwrap(), |_| Ok(())).unwrap()
}

/// Average level in dB of a stretch of a file, by ffmpeg's own meter.
pub fn mean_db(path: &Path, start: f64, len: f64) -> f64 {
    let out = Command::new(Bins::locate().ffmpeg)
        .args(["-hide_banner", "-nostdin", "-ss", &start.to_string(), "-t", &len.to_string(), "-i"])
        .arg(path)
        .args(["-vn", "-af", "volumedetect", "-f", "null", "-"])
        .output()
        .unwrap();
    let log = String::from_utf8_lossy(&out.stderr).into_owned();
    let v = log.split("mean_volume: ").nth(1).unwrap_or_else(|| panic!("{log}"));
    v.split(' ').next().unwrap().parse().unwrap()
}

/// Average colour of one frame.
pub fn frame_color(path: &Path, at: f64) -> [u8; 3] {
    let out = Command::new(Bins::locate().ffmpeg)
        .args(["-hide_banner", "-nostdin", "-loglevel", "error", "-ss", &at.to_string(), "-i"])
        .arg(path)
        .args([
            "-frames:v",
            "1",
            "-vf",
            "scale=1:1:flags=area",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgb24",
            "pipe:1",
        ])
        .output()
        .unwrap();
    out.stdout[..3].try_into().unwrap()
}

/// Loudness in LUFS.
pub fn lufs(path: &Path) -> f64 {
    let out = Command::new(Bins::locate().ffmpeg)
        .args(["-hide_banner", "-nostdin", "-i"])
        .arg(path)
        .args(["-vn", "-af", "ebur128", "-f", "null", "-"])
        .output()
        .unwrap();
    let log = String::from_utf8_lossy(&out.stderr).into_owned();
    let v = log.rsplit("I:").next().unwrap().trim();
    v.split(' ').next().unwrap().parse().unwrap()
}

/// The dominant frequency of a clean tone, from zero crossings.
pub fn pitch(d: &Dir, path: &Path, at: f64) -> f64 {
    let mut left = Vec::new();
    workbench_core::preview::pcm(&d.ctx(), path, (at, at + 0.5), None, |s| {
        left.extend(s.iter().step_by(2).copied());
        Ok(())
    })
    .unwrap();
    let ups = left.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count();
    ups as f64 / (left.len() as f64 / 44_100.0)
}

/// A PDF with one line of text per page and a bookmark for each page.
pub fn pdf(d: &Dir, name: &str, pages: u32, word: &str) -> PathBuf {
    use lopdf::{Bookmark, Document, Object, Stream, dictionary};
    let mut doc = Document::with_version("1.5");
    let tree = doc.new_object_id();
    let font =
        doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" });
    let mut kids: Vec<Object> = Vec::new();
    for n in 1..=pages {
        let text = format!("BT /F1 24 Tf 72 700 Td ({word} {n}) Tj ET");
        let body = doc.add_object(Stream::new(dictionary! {}, text.into_bytes()));
        let page = doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => tree, "Contents" => body,
            "Resources" => dictionary! { "Font" => dictionary! { "F1" => font } },
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        });
        kids.push(page.into());
        doc.add_bookmark(Bookmark::new(format!("{word} mark {n}"), [0.0; 3], 0, page), None);
    }
    let count = i64::from(pages);
    doc.objects.insert(
        tree,
        Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => count }),
    );
    let outline = doc.build_outline().unwrap();
    let root = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => tree, "Outlines" => outline });
    doc.trailer.set("Root", root);
    let path = d.0.join(name);
    doc.save(&path).unwrap();
    path
}
