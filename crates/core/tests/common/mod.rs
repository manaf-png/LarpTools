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
