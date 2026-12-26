#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::{Dir, defaults};
use workbench_core::Error;
use workbench_core::ctx::{Bins, Cancel, Ctx};
use workbench_core::output::OutputDir;
use workbench_core::tool::{Input, Options, Output, Tool, Value, validate};
use workbench_core::tools::download::{Download, look_up, parse_links};

fn ctx(d: &Dir, cancel: Cancel, seen: Arc<Mutex<Vec<(f32, String)>>>) -> Ctx {
    let bins = Bins { ytdlp: env!("CARGO_BIN_EXE_fake-ytdlp").into(), ..Bins::locate() };
    Ctx::new(bins, OutputDir::Fixed(d.out()), cancel, move |f, t| seen.lock().unwrap().push((f, t.into())))
}

fn run(d: &Dir, link: &str, set: impl FnOnce(&mut Options)) -> workbench_core::Result<Output> {
    let mut o = defaults(&Download);
    set(&mut o);
    let input = Input::files([link.into()]);
    validate(&Download, &input, &o).unwrap();
    let r = Download.run(&input, &o, &ctx(d, Cancel::default(), Arc::default()));
    d.assert_no_temp();
    r
}

#[test]
fn links() {
    assert_eq!(
        parse_links(" https://a.b/c?d=1 \n\nhttps://a.b/c?d=1\nhttp://x").unwrap(),
        ["https://a.b/c?d=1", "http://x"]
    );
    for bad in ["", "--exec calc", "ftp://x", "https://", "https://a b"] {
        assert!(parse_links(bad).is_err(), "{bad}");
    }
}

#[test]
fn looks_up_title_length_and_picture() {
    let d = Dir::new();
    let c = ctx(&d, Cancel::default(), Arc::default());
    let f = look_up(&c, "https://x.test/v").unwrap();
    assert_eq!((f.title.as_str(), f.duration, f.playlist), ("Ünï \"clip\"", 12.5, None));
    assert!(f.thumb.is_some());
    assert_eq!(look_up(&c, "https://x.test/list").unwrap().playlist, Some(57));
    let e = look_up(&c, "https://x.test/offline").unwrap_err();
    assert!(e.to_string().contains("internet connection"));
    let e = look_up(&c, "https://x.test/busy").unwrap_err();
    assert!(e.to_string().contains("limiting"));
}

#[test]
fn downloads_and_never_overwrites() {
    let d = Dir::new();
    let first = run(&d, "https://x.test/v", |_| {}).unwrap();
    let second = run(&d, "https://x.test/v", |_| {}).unwrap();
    assert_eq!(first.files, [d.out().join("Ünï clip.mp4")]);
    assert_eq!(second.files, [d.out().join("Ünï clip (2).mp4")]);
    let audio = run(&d, "https://x.test/v", |o| {
        o.set("quality", Value::Choice("Audio".into()));
    });
    assert_eq!(audio.unwrap().files, [d.out().join("Ünï clip.m4a")]);
}

#[test]
fn playlist_takes_as_many_as_asked() {
    let d = Dir::new();
    let r = run(&d, "https://x.test/list", |o| {
        o.set("playlist", Value::Toggle(true)).set("items", Value::Number(3.0));
    });
    assert_eq!(r.unwrap().files.len(), 3);
}

#[test]
fn progress_errors_and_cancel() {
    let d = Dir::new();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let c = ctx(&d, Cancel::default(), seen.clone());
    Download.run(&Input::files(["https://x.test/v".into()]), &defaults(&Download), &c).unwrap();
    let list = seen.lock().unwrap().clone();
    assert!(
        list[0].1.contains("1.9 MB of 9.5 MB")
            && list[0].1.contains("1.4 MB/s")
            && list[0].1.contains("0:04 left"),
        "{list:?}"
    );
    assert!(list.windows(2).all(|w| w[0].0 <= w[1].0));

    let e = run(&d, "https://x.test/offline", |_| {}).unwrap_err();
    assert!(e.to_string().contains("internet connection") && e.details().contains("getaddrinfo"));

    let cancel = Cancel::default();
    let c = ctx(&d, cancel.clone(), Arc::default());
    let start = Instant::now();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(500));
        cancel.cancel();
    });
    let r = Download.run(&Input::files(["https://x.test/slow".into()]), &defaults(&Download), &c);
    assert!(matches!(r, Err(Error::Cancelled)) && start.elapsed() < Duration::from_secs(5));
    d.assert_no_temp();
}
