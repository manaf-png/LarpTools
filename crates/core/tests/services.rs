#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;

use std::sync::mpsc;
use std::time::{Duration, Instant};

use common::{Dir, defaults};
use workbench_core::ctx::{Bins, Cancel, Ctx};
use workbench_core::jobs::{Job, JobEvent, JobQueue};
use workbench_core::output::OutputDir;
use workbench_core::tool::{Input, Value};
use workbench_core::{Error, preview, process, tools, win};

#[test]
fn mute_keeps_picture_and_drops_sound() {
    let d = Dir::new();
    let src = d.video("clip one.mp4", "320x240", 2);
    let p = d.probe(&d.one("mute-video", &src, |_| {}));
    assert!(p.audio.is_none());
    let v = p.video.unwrap();
    assert_eq!((v.codec.as_str(), v.width, v.height), ("h264", 320, 240));
    assert!((p.duration - 2.0).abs() < 0.1);
}

#[test]
fn hash_files_and_text() {
    let d = Dir::new();
    let f = d.0.join("abc.txt");
    std::fs::write(&f, "abc").unwrap();
    let sha = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    let out = d
        .run("hash", Input::files([f]), |o| {
            o.set("expected", Value::Text(format!("SHA256: {}", sha.to_uppercase())));
        })
        .unwrap();
    assert_eq!(out.text.unwrap(), format!("{sha}  abc.txt"));
    assert!(out.note.unwrap().starts_with("Match"));
    for (alg, want) in
        [("Md5", "900150983cd24fb0d6963f7d28e17f72"), ("Sha1", "a9993e364706816aba3e25717850c26c9cd0d89d")]
    {
        let out = d.run("hash", Input::text("abc"), |o| {
            o.set("algorithm", Value::Choice(alg.into())).set("expected", Value::Text("00".into()));
        });
        let out = out.unwrap();
        assert_eq!(out.text.unwrap(), want);
        assert!(out.note.unwrap().starts_with("No match"));
    }
}

#[test]
fn long_paths_work() {
    let d = Dir::new();
    let mut deep = d.0.clone();
    while deep.as_os_str().len() < 330 {
        deep.push("a folder with a fairly long name for this test");
    }
    std::fs::create_dir_all(&deep).unwrap();
    let src = d.video("a.mp4", "160x120", 1);
    let long = deep.join("clip.mp4");
    std::fs::rename(src, &long).unwrap();
    let ctx = Ctx::new(Bins::locate(), OutputDir::NextToOriginal, Cancel::default(), |_, _| {});
    let tool = tools::find("mute-video").unwrap();
    let out = tool.run(&Input::files([long]), &defaults(tool), &ctx).unwrap();
    assert!(out.files[0].as_os_str().len() > 300);
    assert!(d.probe(&out.files[0]).audio.is_none());
}

#[test]
fn batch_survives_a_damaged_file() {
    let d = Dir::new();
    let bad = d.0.join("broken.mp4");
    std::fs::write(&bad, "this is not a video").unwrap();
    let good = d.video("good.mp4", "160x120", 1);
    let (tx, rx) = mpsc::channel();
    let tool = tools::find("mute-video").unwrap();
    let job = Job {
        tool,
        input: Input::files([bad, good]),
        options: defaults(tool),
        out: OutputDir::Fixed(d.out()),
        bins: Bins::locate(),
    };
    JobQueue::new(1).submit(job, move |e| tx.send(e).unwrap());
    let mut results = Vec::new();
    for e in rx {
        match e {
            JobEvent::FileDone { result, .. } => results.push(result),
            JobEvent::Finished { cancelled } => assert!(!cancelled),
            _ => {}
        }
    }
    let Err(Error::Failed { message, details }) = &results[0] else { panic!("should fail") };
    assert!(message.contains("broken.mp4") && !details.is_empty());
    assert!(results[1].is_ok());
    d.assert_no_temp();
}

#[test]
fn cancel_kills_the_program_fast_and_leaves_nothing() {
    let d = Dir::new();
    let cancel = Cancel::default();
    let ctx = Ctx::new(Bins::locate(), OutputDir::Fixed(d.out()), cancel.clone(), |_, _| {});
    let out = ctx.output(&d.0.join("x.mp4"), "", "mp4").unwrap();
    let mut c = tools::ffmpeg::command(&ctx, "error");
    c.args(["-re", "-f", "lavfi", "-i", "testsrc2=duration=60"]).arg(out.path());
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(700));
        cancel.cancel();
    });
    let start = Instant::now();
    assert!(matches!(process::run(&ctx, &mut c, None), Err(Error::Cancelled)));
    assert!(start.elapsed() < Duration::from_secs(5));
    assert!(out.path().exists(), "ffmpeg should have been writing");
    drop(out);
    assert_eq!(std::fs::read_dir(d.out()).unwrap().count(), 0);
}

/// Spike: ffmpeg decodes scaled raw frames to a pipe.
#[test]
fn frames_waveform_and_pcm_arrive_over_the_pipe() {
    let d = Dir::new();
    let src = d.video("v.mkv", "640x360", 2);
    let size = preview::fit(640, 360, 320, 320);
    assert_eq!(size, (320, 180));
    let pic = preview::frame(&d.ctx(), &src, 1.0, size).unwrap();
    assert_eq!(pic.rgba.len(), 320 * 180 * 4);
    assert!(pic.rgba.chunks(4).any(|p| p[0] > 200) && pic.rgba.chunks(4).all(|p| p[3] == 255));
    let mut times = Vec::new();
    preview::play_frames(&d.ctx(), &src, (0.5, 1.0), size, |t, _| times.push(t)).unwrap();
    assert!((12..=13).contains(&times.len()), "{}", times.len());
    let bars = preview::waveform(&d.ctx(), &src, 2.0, 50).unwrap();
    assert!(bars.iter().filter(|b| **b > 0.05).count() > 45);
    let mut n = 0;
    preview::pcm(&d.ctx(), &src, (0.0, 1.0), None, |s| {
        n += s.len();
        Ok(())
    })
    .unwrap();
    assert!((n as i64 - 88_200).abs() < 5000, "{n}");
}

/// Spike: Windows OCR from a program that is not packaged.
#[test]
fn windows_ocr_reads_a_picture() {
    let d = Dir::new();
    assert!(!win::ocr_languages().is_empty(), "no OCR language is installed on this PC");
    let png = d.0.join("t.png");
    let ok = std::process::Command::new(Bins::locate().magick)
        .args(["-size", "700x120", "-background", "white", "-fill", "black", "-font", "Arial"])
        .args(["-pointsize", "54", "label:Hello workbench 42"])
        .arg(&png)
        .status()
        .unwrap();
    assert!(ok.success());
    let text = win::ocr_png(&std::fs::read(&png).unwrap(), "").unwrap();
    assert!(text.to_lowercase().contains("hello workbench 42"), "{text}");
}

#[test]
fn shell_objects_for_dragging_files_out() {
    let d = Dir::new();
    let f = d.0.join("drag me 😀.txt");
    std::fs::write(&f, "x").unwrap();
    win::init_ole().unwrap();
    win::file_data_object(&[f]).unwrap();
    assert!(win::free_space(&d.0).unwrap() > 0);
    assert!(win::downloads_dir().unwrap().is_absolute());
    assert_eq!(win::local_date().len(), 10);
}

#[test]
fn the_queue_keeps_its_limit() {
    let d = Dir::new();
    let src = d.video("a.mp4", "160x120", 1);
    let tool = tools::find("rotate-video").unwrap();
    let queue = JobQueue::new(2);
    let (tx, rx) = mpsc::channel();
    for _ in 0..5 {
        let tx = tx.clone();
        let job = Job {
            tool,
            input: Input::files([src.clone()]),
            options: defaults(tool),
            out: OutputDir::Fixed(d.out()),
            bins: Bins::locate(),
        };
        queue.submit(job, move |e| match e {
            JobEvent::Started => tx.send(1).unwrap(),
            JobEvent::FileDone { result, .. } => assert!(result.is_ok()),
            JobEvent::Finished { .. } => tx.send(-1).unwrap(),
            JobEvent::Progress { .. } => {}
        });
    }
    drop(tx);
    let (mut now, mut top, mut done) = (0, 0, 0);
    for change in rx {
        now += change;
        top = top.max(now);
        done += i32::from(change < 0);
    }
    assert_eq!((done, now), (5, 0));
    // The slot is given back a moment before "finished" is sent, so one extra start can overlap.
    assert!((2..=3).contains(&top), "{top}");
    assert_eq!(std::fs::read_dir(d.out()).unwrap().count(), 5);
}
