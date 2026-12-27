#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Hostile downloads, PDFs and text. Web tests only talk to 127.0.0.1.
mod common;

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use common::{Dir, defaults, pdf};
use lopdf::{Document, Object, Stream, dictionary};
use workbench_core::ctx::{Bins, Cancel, Ctx};
use workbench_core::output::OutputDir;
use workbench_core::tool::{Input, Tool, Value};
use workbench_core::tools::download::Download;

/// Serves these files on 127.0.0.1 and returns the address. `/hang` never answers.
fn serve(files: Vec<(&'static str, Vec<u8>)>) -> String {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", server.local_addr().unwrap());
    std::thread::spawn(move || {
        for s in server.incoming() {
            let (mut s, files) = (s.unwrap(), files.clone());
            std::thread::spawn(move || {
                let mut lines = BufReader::new(s.try_clone().unwrap()).lines().map_while(Result::ok);
                let first = lines.next().unwrap_or_default();
                lines.take_while(|l| !l.is_empty()).for_each(drop);
                let path = first.split(' ').nth(1).unwrap_or_default().to_string();
                if path == "/hang" {
                    std::thread::sleep(Duration::from_secs(60));
                }
                let (code, body) = match files.iter().find(|f| f.0 == path) {
                    Some(f) => ("200 OK", f.1.as_slice()),
                    None => ("404 Not Found", &b""[..]),
                };
                let head = format!(
                    "HTTP/1.1 {code}\r\nContent-Type: audio/mp4\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = s.write_all(head.as_bytes());
                if !first.starts_with("HEAD") {
                    let _ = s.write_all(body);
                }
            });
        }
    });
    address
}

/// A DASH manifest that points at a file on this PC. It could be a share on a server just as well.
fn manifest(target: &Path) -> Vec<u8> {
    format!(
        r#"<?xml version="1.0"?><MPD xmlns="urn:mpeg:dash:schema:mpd:2011" type="static" mediaPresentationDuration="PT2S" minBufferTime="PT1S" profiles="urn:mpeg:dash:profile:isoff-on-demand:2011"><Period><AdaptationSet mimeType="audio/mp4"><Representation id="1" codecs="mp4a.40.2" bandwidth="1000"><BaseURL>{}</BaseURL></Representation></AdaptationSet></Period></MPD>"#,
        target.display()
    )
    .into_bytes()
}

#[test]
fn a_download_cannot_make_ffmpeg_open_local_files() {
    let d = Dir::new();
    let secret = d.ffmpeg(
        "secret.m4a",
        &["-f", "lavfi", "-i", "sine=duration=2", "-movflags", "frag_keyframe+empty_moov+default_base_moof"],
    );
    let real = std::fs::read(d.tone("real.m4a", 1)).unwrap();
    let web = serve(vec![("/fake.m4a", manifest(&secret)), ("/real.m4a", real)]);
    let audio = |name: &str| {
        let mut o = defaults(&Download);
        o.set("quality", Value::Choice("Audio".into()));
        Download.run(&Input::files([format!("{web}/{name}").into()]), &o, &d.ctx())
    };
    // Without the format limit ffprobe reads the secret file, finds sound and this succeeds.
    let e = audio("fake.m4a").unwrap_err();
    assert!(e.details().contains("audio codec"), "{}", e.details());
    let out = audio("real.m4a").unwrap();
    assert!(d.probe(&out.files[0]).duration > 0.9);
    d.assert_no_temp();
}

#[test]
fn a_stopped_download_leaves_nothing_in_temp() {
    let d = Dir::new();
    let ours = || {
        let all = std::fs::read_dir(std::env::temp_dir()).unwrap().flatten().map(|e| e.path());
        all.filter(|p| p.join("plugins/workbench").exists()).collect::<Vec<PathBuf>>()
    };
    let before = ours();
    let cancel = Cancel::default();
    let ctx = Ctx::new(Bins::locate(), OutputDir::Fixed(d.out()), cancel.clone(), |_, _| {});
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(6));
        cancel.cancel();
    });
    let link = format!("{}/hang", serve(vec![]));
    assert!(Download.run(&Input::files([link.into()]), &defaults(&Download), &ctx).is_err());
    // The other test may be downloading right now, so give its folders time to go.
    let left = || ours().into_iter().filter(|p| !before.contains(p)).collect::<Vec<_>>();
    let end = Instant::now() + Duration::from_secs(40);
    while !left().is_empty() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(200));
    }
    assert!(left().is_empty(), "{:?}", left());
    d.assert_no_temp();
}

/// A one page PDF with these page contents and a 64 x 64 picture that holds `picture`.
fn crafted(d: &Dir, side: i64, content: Vec<u8>, picture: Vec<u8>) -> PathBuf {
    let mut doc = Document::with_version("1.5");
    let tree = doc.new_object_id();
    let mut pic = Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Image", "Width" => 64, "Height" => 64,
            "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8,
        },
        picture,
    );
    pic.compress().unwrap();
    let mut body = Stream::new(dictionary! {}, content);
    body.compress().unwrap();
    let (pic, body) = (doc.add_object(pic), doc.add_object(body));
    let page = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => tree, "Contents" => body,
        "Resources" => dictionary! { "XObject" => dictionary! { "I" => pic } },
        "MediaBox" => vec![0.into(), 0.into(), side.into(), side.into()],
    });
    let pages = dictionary! { "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1 };
    doc.objects.insert(tree, Object::Dictionary(pages));
    let root = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => tree });
    doc.trailer.set("Root", root);
    let path = d.0.join("crafted.pdf");
    doc.save(&path).unwrap();
    path
}

#[test]
fn compress_survives_pdfs_that_unpack_to_a_lot() {
    let d = Dir::new();
    let draw = || b"q 600 0 0 600 0 0 cm /I Do Q".to_vec();
    let plain = || vec![0; 64 * 64 * 3];
    for (content, picture) in [(draw(), vec![0; 40 << 20]), (b"q ".repeat(12 << 20), plain())] {
        let file = crafted(&d, 612, content, picture);
        assert!(d.one("compress-pdf", &file, |_| {}).exists());
    }
    // One spare byte after the pixels is common and used to crash the tool.
    let mut seed = 1u32;
    let mut next = || {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        120 + (seed >> 28) as u8
    };
    let mut noise: Vec<u8> = (0..64 * 64 * 3).map(|_| next()).collect();
    noise.push(b'\n');
    let file = crafted(&d, 612, draw(), noise);
    let small = d.one("compress-pdf", &file, |_| {});
    assert!(std::fs::metadata(small).unwrap().len() < std::fs::metadata(&file).unwrap().len());
}

#[test]
fn a_huge_page_is_not_tiled() {
    let d = Dir::new();
    let tile = |file: PathBuf| {
        d.run("watermark-pdf", Input::files([file]), |o| {
            o.set("layout", Value::Choice("Tiled".into())).set("size", Value::Number(6.0));
        })
    };
    let huge = crafted(&d, 100_000_000, vec![], vec![0; 64 * 64 * 3]);
    assert!(tile(huge).unwrap_err().to_string().contains("too large"));
    assert!(tile(pdf(&d, "a.pdf", 1, "x")).is_ok());
}

#[test]
fn hostile_text_gives_an_error_not_a_crash() {
    let d = Dir::new();
    let run = |id: &str, text: String, decode: bool| {
        d.run(id, Input::text(text), |o| {
            if decode {
                o.set("direction", Value::Choice("Decode".into()));
            }
        })
    };
    assert!(run("json", "[".repeat(5_000_000), false).is_err());
    assert!(run("json", "{\"a\":".repeat(1_000_000), false).is_err());
    assert!(run("qr-code", "x".repeat(20_000_000), false).is_err());
    assert!(run("base64", "=".repeat(5_000_000), true).is_ok());
    assert!(run("base64", "data:,%%%".into(), true).is_err());
    assert!(run("url-code", "%é%".into(), true).is_err());
}
