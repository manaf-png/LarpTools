//! Times real jobs through the queue: `cargo run --release --example bench -- <folder> [case words]`.
//! The folder keeps the generated test files, so runs before and after a change compare the same work.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc;
use std::time::Instant;

use workbench_core::ctx::Bins;
use workbench_core::jobs::{Job, JobEvent, JobQueue};
use workbench_core::output::OutputDir;
use workbench_core::tool::{Input, Options, Value};
use workbench_core::tools;

fn make(path: PathBuf, program: &Path, args: &[&str]) -> PathBuf {
    if !path.exists() {
        let ok = Command::new(program).args(args).arg(&path).status().unwrap();
        assert!(ok.success(), "{}", path.display());
    }
    path
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dir = PathBuf::from(args.first().expect("folder for test files"));
    std::fs::create_dir_all(&dir).unwrap();
    let bins = Bins::locate();
    let ff = |name: &str, a: &[&str]| {
        make(dir.join(name), &bins.ffmpeg, &[&["-hide_banner", "-loglevel", "error", "-nostdin"], a].concat())
    };
    let photos: Vec<_> = (0..12)
        .map(|i| {
            let seed = i.to_string();
            let a =
                ["-seed", &seed, "-size", "4000x3000", "plasma:fractal", "-blur", "0x1", "-quality", "93"];
            make(dir.join(format!("photo{i}.jpg")), &bins.magick, &a)
        })
        .collect();
    let songs: Vec<_> = (0..12)
        .map(|i| {
            let tone =
                format!("aevalsrc=0.3*sin(2*PI*t*({}+80*sin(t)))+0.05*random(0):d=180:s=44100", 200 + i * 40);
            ff(&format!("song{i}.wav"), &["-f", "lavfi", "-i", &tone])
        })
        .collect();
    let clip = |name: &str, secs: &str, size: &str| {
        let v = format!("testsrc2=size={size}:rate=30:duration={secs},noise=alls=12:allf=t");
        let a = format!("sine=duration={secs}");
        let x = [
            "-preset",
            "veryfast",
            "-crf",
            "16",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
            "-aac_coder",
            "twoloop",
        ];
        ff(name, &[&["-f", "lavfi", "-i", &v, "-f", "lavfi", "-i", &a], &x[..]].concat())
    };
    let long = clip("long.mp4", "20", "1920x1080");
    let short: Vec<_> = (0..6).map(|i| clip(&format!("clip{i}.mp4"), "5", "1280x720")).collect();
    let run = |id: &str, files: &[PathBuf], o: &[(&str, Value)], out: &Path| {
        let tool = tools::find(id).unwrap();
        let mut options = Options::load(&tool.options(), None);
        for (k, v) in o {
            options.set(k, v.clone());
        }
        let job = Job {
            tool,
            input: Input::files(files.to_vec()),
            options,
            out: OutputDir::Fixed(out.into()),
            bins: bins.clone(),
        };
        let (tx, rx) = mpsc::channel();
        let start = Instant::now();
        JobQueue::new(2).submit(job, move |e| {
            if let JobEvent::FileDone { result, .. } = e {
                tx.send(result.map(|o| o.files).map_err(|e| e.to_string())).unwrap();
            }
        });
        let files: Vec<_> = rx.into_iter().flat_map(|r| r.unwrap()).collect();
        (start.elapsed().as_secs_f64(), files)
    };
    // A 200 page document: 12 photos and text pages, made with the app's own tools.
    let doc = dir.join("doc.pdf");
    if !doc.exists() {
        let pages: Vec<_> = photos.iter().cycle().take(200).cloned().collect();
        let small = run("resize-images", &photos, &[("percent", Value::Number(25.0))], &dir.join("small")).1;
        let pages: Vec<_> = pages.iter().enumerate().map(|(i, _)| small[i % small.len()].clone()).collect();
        std::fs::rename(&run("images-pdf", &pages, &[], &dir).1[0], &doc).unwrap();
    }
    let doc = [doc];
    let choice = |s: &str| Value::Choice(s.into());
    let one = [long];
    #[allow(clippy::type_complexity)]
    let cases: Vec<(&str, &str, &[PathBuf], Vec<(&str, Value)>)> = vec![
        ("convert 12 photos", "convert-images", &photos, vec![("format", choice("Webp"))]),
        ("compress 12 photos", "compress-images", &photos, vec![]),
        ("resize 12 photos", "resize-images", &photos, vec![]),
        ("clean 12 photos", "remove-metadata", &photos, vec![]),
        ("convert 12 songs", "convert-audio", &songs, vec![]),
        ("normalize 12 songs", "normalize-audio", &songs, vec![]),
        ("mute 6 clips", "mute-video", &short, vec![]),
        ("compress 6 clips", "compress-video", &short, vec![]),
        ("compress 1 video", "compress-video", &one, vec![]),
        ("reverse 1 video", "reverse-video", &one, vec![]),
        ("video to gif", "video-gif", &one, vec![]),
        ("split 200 pages", "split-pdf", &doc, vec![]),
        ("pdf to images", "pdf-images", &doc, vec![]),
        ("pdf text", "pdf-text", &doc, vec![]),
        ("compress pdf", "compress-pdf", &doc, vec![]),
        ("page numbers", "page-numbers", &doc, vec![]),
        ("hash 12 songs", "hash", &songs, vec![]),
    ];
    for (name, id, files, o) in cases {
        if args.len() > 1 && !args[1..].iter().any(|w| name.contains(w.as_str())) {
            continue;
        }
        let out = dir.join("out");
        let mut times: Vec<f64> = (0..3)
            .map(|_| {
                let _ = std::fs::remove_dir_all(&out);
                run(id, files, &o, &out).0
            })
            .collect();
        times.sort_by(f64::total_cmp);
        println!("{name:<20} {:>7.2} s   (fastest {:.2}, slowest {:.2})", times[1], times[0], times[2]);
    }
    let _ = std::fs::remove_dir_all(dir.join("out"));
}
