#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;

use std::path::{Path, PathBuf};
use std::process::Command;

use common::{Dir, sha};
use image::{GenericImageView, Rgb, RgbImage};
use workbench_core::ctx::Bins;
use workbench_core::describe::describe;
use workbench_core::tool::{Input, Value};

fn choice(s: &str) -> Value {
    Value::Choice(s.into())
}

fn num(v: f64) -> Value {
    Value::Number(v)
}

/// Red top left, green top right, blue bottom left, white bottom right.
fn quads(w: u32, h: u32) -> RgbImage {
    RgbImage::from_fn(w, h, |x, y| match (x < w / 2, y < h / 2) {
        (true, true) => Rgb([255, 0, 0]),
        (false, true) => Rgb([0, 255, 0]),
        (true, false) => Rgb([0, 0, 255]),
        _ => Rgb([255, 255, 255]),
    })
}

fn picture(d: &Dir, name: &str, w: u32, h: u32) -> PathBuf {
    let path = d.0.join(name);
    quads(w, h).save(&path).unwrap();
    path
}

/// Smooth colours with grain, so there is something to compress.
fn photo(d: &Dir, name: &str, w: u32, h: u32) -> PathBuf {
    let path = d.0.join(name);
    let mut seed = 7u32;
    let img = RgbImage::from_fn(w, h, |x, y| {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
        let n = (seed >> 16) as u8 % 24;
        Rgb([(x * 200 / w) as u8 + n, (y * 200 / h) as u8 + n, 90 + n])
    });
    match path.extension().unwrap().to_str() {
        Some("jpg") => {
            let f = std::fs::File::create(&path).unwrap();
            image::codecs::jpeg::JpegEncoder::new_with_quality(f, 97).encode_image(&img).unwrap();
        }
        _ => img.save(&path).unwrap(),
    }
    path
}

fn magick(args: &[&str], out: &Path) {
    let r = Command::new(Bins::locate().magick).args(args).arg(out).output().unwrap();
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
}

fn ask(path: &Path, format: &str) -> String {
    let r =
        Command::new(Bins::locate().magick).arg(path).args(["-format", format, "info:-"]).output().unwrap();
    String::from_utf8(r.stdout).unwrap()
}

fn corner(path: &Path, right: bool, bottom: bool) -> char {
    let img = image::open(path).unwrap();
    let (w, h) = img.dimensions();
    let p = img.get_pixel(if right { w * 3 / 4 } else { w / 4 }, if bottom { h * 3 / 4 } else { h / 4 });
    match (p[0] > 128, p[1] > 128, p[2] > 128) {
        (true, false, false) => 'r',
        (false, true, false) => 'g',
        (false, false, true) => 'b',
        (true, true, true) => 'w',
        _ => '?',
    }
}

fn corners(path: &Path) -> String {
    [(false, false), (true, false), (false, true), (true, true)]
        .map(|(r, b)| corner(path, r, b))
        .iter()
        .collect()
}

/// A JPG as a phone writes it: sideways with an orientation tag, camera, date and GPS.
fn phone_photo(d: &Dir) -> PathBuf {
    let plain = photo_quads(d);
    let mut t = b"II*\0\x08\0\0\0".to_vec();
    let entry = |t: &mut Vec<u8>, tag: u16, kind: u16, n: u32, v: u32| {
        t.extend(tag.to_le_bytes());
        t.extend(kind.to_le_bytes());
        t.extend(n.to_le_bytes());
        t.extend(v.to_le_bytes());
    };
    let (make, date, gps) = (62u32, 72u32, 92u32);
    t.extend(4u16.to_le_bytes());
    entry(&mut t, 0x010F, 2, 10, make);
    entry(&mut t, 0x0112, 3, 1, 6);
    entry(&mut t, 0x0132, 2, 20, date);
    entry(&mut t, 0x8825, 4, 1, gps);
    t.extend([0; 4]);
    t.extend(b"SecretCam\0");
    t.extend(b"2024:05:06 07:08:09\0");
    t.extend(1u16.to_le_bytes());
    entry(&mut t, 0x0001, 2, 2, u32::from(b'N'));
    t.extend([0; 4]);
    let mut jpg = std::fs::read(plain).unwrap();
    let mut app1 = vec![0xFF, 0xE1];
    app1.extend(((t.len() + 8) as u16).to_be_bytes());
    app1.extend(b"Exif\0\0");
    app1.extend(t);
    jpg.splice(2..2, app1);
    let path = d.0.join("phone 📷.jpg");
    std::fs::write(&path, jpg).unwrap();
    path
}

fn photo_quads(d: &Dir) -> PathBuf {
    let path = d.0.join("plain.jpg");
    let icc = Bins::locate().magick.with_file_name("sRGB.icc");
    let png = picture(d, "q.png", 80, 60);
    magick(&[png.to_str().unwrap(), "-profile", icc.to_str().unwrap(), "-quality", "92"], &path);
    path
}

#[test]
fn compress_levels_and_target() {
    let d = Dir::new();
    for file in ["p.jpg", "p.png", "p.webp"] {
        let src = photo(&d, file, 500, 400);
        let before = std::fs::metadata(&src).unwrap().len();
        let mut last = u64::MAX;
        for level in ["High", "Medium", "Low"] {
            let out = d.one("compress-images", &src, |o| {
                o.set("level", choice(level));
            });
            let size = std::fs::metadata(&out).unwrap().len();
            assert!(size <= before && size <= last, "{file} {level}: {size} of {before}, last {last}");
            assert_eq!(image::image_dimensions(&out).unwrap(), (500, 400));
            assert_eq!(out.extension(), src.extension());
            last = size;
        }
        assert!(last < before / 2, "{file}: {last} of {before}");
        let out = d.one("compress-images", &src, |o| {
            o.set("level", choice("Target")).set("kb", num(9.0));
        });
        assert!(std::fs::metadata(&out).unwrap().len() <= 9 * 1024, "{file}");
    }
    let small = picture(&d, "small.png", 40, 30);
    let r = d.run("compress-images", Input::files([small.clone()]), |o| {
        o.set("level", choice("Target"));
    });
    let r = r.unwrap();
    assert!(r.note.unwrap().contains("copy of the original"));
    assert_eq!(sha(&r.files[0]), sha(&small));
}

#[test]
fn convert_formats_transparency_and_odd_names() {
    let d = Dir::new();
    let src = picture(&d, "100%d [1] it's.png", 80, 60);
    for (id, ext, format) in [
        ("Jpg", "jpg", "JPEG"),
        ("Png", "png", "PNG"),
        ("Webp", "webp", "WEBP"),
        ("Bmp", "bmp", "BMP"),
        ("Tiff", "tiff", "TIFF"),
    ] {
        let out = d.one("convert-images", &src, |o| {
            o.set("format", choice(id));
        });
        assert_eq!(out.file_name().unwrap().to_str().unwrap(), format!("100%d [1] it's.{ext}"));
        assert!(
            format!(
                "{:?}",
                image::ImageReader::open(&out).unwrap().with_guessed_format().unwrap().format().unwrap()
            )
            .eq_ignore_ascii_case(&format.replace("WEBP", "WebP"))
        );
        assert_eq!(corners(&out), "rgbw", "{id}");
    }
    let clear = d.0.join("clear.png");
    image::RgbaImage::new(20, 20).save(&clear).unwrap();
    let out = d.one("convert-images", &clear, |o| {
        o.set("background", Value::Text("00ff00".into()));
    });
    assert_eq!(corners(&out), "gggg");
    assert_eq!(corners(&d.one("convert-images", &clear, |_| {})), "wwww");
    assert!(
        d.run("convert-images", Input::files([clear]), |o| {
            o.set("background", Value::Text("green".into()));
        })
        .is_err()
    );
}

#[test]
fn avif_opens_and_heic_type_is_accepted() {
    let d = Dir::new();
    let png = picture(&d, "q.png", 80, 60);
    let avif = d.0.join("plain.avif");
    magick(&[png.to_str().unwrap(), "-quality", "90"], &avif);
    let odd = d.0.join("日本 100%.avif");
    std::fs::rename(avif, &odd).unwrap();
    assert_eq!(corners(&d.one("convert-images", &odd, |_| {})), "rgbw");
    let info = describe(&d.ctx(), &odd, None).unwrap();
    assert_eq!((info.width, info.height), (80, 60));
    assert!(info.thumb.is_some());
    assert!(workbench_core::tools::accepting(Path::new("IMG_1.HEIC")).len() >= 7);
}

#[test]
fn resize_modes() {
    let d = Dir::new();
    let src = picture(&d, "a.png", 400, 300);
    let run = |by: &str, id: &'static str, v: f64, enlarge: bool| {
        let r = d.run("resize-images", Input::files([src.clone()]), |o| {
            o.set("by", choice(by)).set(id, num(v)).set("enlarge", Value::Toggle(enlarge));
        });
        r.map(|r| image::image_dimensions(&r.files[0]).unwrap())
    };
    assert_eq!(run("Percent", "percent", 50.0, false).unwrap(), (200, 150));
    assert_eq!(run("Width", "width", 100.0, false).unwrap(), (100, 75));
    assert_eq!(run("Longest", "longest", 200.0, false).unwrap(), (200, 150));
    assert_eq!(run("Width", "width", 800.0, false).unwrap(), (400, 300));
    assert_eq!(run("Width", "width", 800.0, true).unwrap(), (800, 600));
    assert!(run("Percent", "percent", 200.0, false).is_err());
}

#[test]
fn rotation_tag_is_applied_first() {
    let d = Dir::new();
    let src = picture(&d, "a.png", 80, 60);
    for (id, want, size) in [
        ("Right", "brwg", (60, 80)),
        ("Left", "gwrb", (60, 80)),
        ("Half", "wbgr", (80, 60)),
        ("FlipH", "grwb", (80, 60)),
        ("FlipV", "bwrg", (80, 60)),
    ] {
        let out = d.one("rotate-images", &src, |o| {
            o.set("turn", choice(id));
        });
        assert_eq!((corners(&out).as_str(), image::image_dimensions(&out).unwrap()), (want, size), "{id}");
    }
    // Shown upright this photo is already turned right once.
    let phone = phone_photo(&d);
    let out = d.one("rotate-images", &phone, |_| {});
    assert_eq!((corners(&out).as_str(), image::image_dimensions(&out).unwrap()), ("wbgr", (80, 60)));
    assert!(ask(&out, "%[orientation]").contains("TopLeft"), "{}", ask(&out, "%[orientation]"));
    let info = describe(&d.ctx(), &phone, None).unwrap();
    assert_eq!((info.width, info.height), (60, 80));
}

#[test]
fn crop_uses_the_same_share_in_a_batch() {
    let d = Dir::new();
    let (a, b) = (picture(&d, "a.png", 80, 60), picture(&d, "b.png", 800, 600));
    let crop = |first: &PathBuf, f: &PathBuf| {
        let input = Input { first: Some(first.clone()), ..Input::files([f.clone()]) };
        let r = d.run("crop-images", input, |o| {
            o.set("x", num(40.0)).set("y", num(30.0)).set("width", num(20.0)).set("height", num(15.0));
        });
        r.unwrap().files[0].clone()
    };
    for (f, size) in [(&a, (20, 15)), (&b, (200, 150))] {
        let out = crop(&a, f);
        assert_eq!((image::image_dimensions(&out).unwrap(), corners(&out).as_str()), (size, "wwww"));
    }
    let e = d.run("crop-images", Input::files([a]), |o| {
        o.set("x", num(500.0));
    });
    assert!(e.unwrap_err().to_string().contains("outside the picture"));
}

#[test]
fn metadata_is_gone_but_the_picture_is_the_same() {
    let d = Dir::new();
    let src = phone_photo(&d);
    let raw = std::fs::read(&src).unwrap();
    assert!(raw.windows(9).any(|w| w == b"SecretCam"));
    let r = d.run("remove-metadata", Input::files([src]), |_| {}).unwrap();
    let note = r.note.unwrap();
    for want in ["GPS location", "camera", "date taken"] {
        assert!(note.contains(want), "{note}");
    }
    let out = &r.files[0];
    let clean = std::fs::read(out).unwrap();
    assert!(!clean.windows(9).any(|w| w == b"SecretCam") && !clean.windows(4).any(|w| w == b"Exif"));
    assert_eq!((image::image_dimensions(out).unwrap(), corners(out).as_str()), ((60, 80), "brwg"));
    assert!(!ask(out, "%[profile:icc]").trim().is_empty(), "the colour profile must stay");

    // PNG: text goes, profile stays.
    let icc = Bins::locate().magick.with_file_name("sRGB.icc");
    let q = picture(&d, "q2.png", 40, 40);
    let png = d.0.join("t.png");
    magick(
        &[
            q.to_str().unwrap(),
            "-profile",
            icc.to_str().unwrap(),
            "-define",
            "png:preserve-iCCP=true",
            "-set",
            "comment",
            "SecretNote",
        ],
        &png,
    );
    let r = d.run("remove-metadata", Input::files([png.clone()]), |_| {}).unwrap();
    assert!(r.note.as_ref().unwrap().contains("comment"));
    let bytes = std::fs::read(&r.files[0]).unwrap();
    let has = |s: &[u8]| bytes.windows(s.len()).any(|w| w == s);
    for (chunk, want) in [("SecretNote", false), ("tEXt", false), ("tIME", false), ("iCCP", true)] {
        assert_eq!(has(chunk.as_bytes()), want, "{chunk}");
    }
    assert_eq!(image::open(&r.files[0]).unwrap(), image::open(&png).unwrap());

    // An upright JPG is not re-encoded, and other types work too.
    let plain = photo_quads(&d);
    let out = d.one("remove-metadata", &plain, |_| {});
    assert_eq!(image::open(&out).unwrap(), image::open(&plain).unwrap());
    let webp = d.0.join("w.webp");
    magick(&[plain.to_str().unwrap()], &webp);
    let out = d.one("remove-metadata", &webp, |_| {});
    assert!(!ask(&out, "%[profile:icc]").trim().is_empty());
}

#[test]
fn animated_gif_stays_animated() {
    let d = Dir::new();
    let files = [picture(&d, "1.png", 80, 60), picture(&d, "2.jpg", 60, 90), picture(&d, "3.bmp", 200, 50)];
    let r = d.run("images-gif", Input::files(files), |o| {
        o.set("width", num(120.0)).set("seconds", num(0.3));
    });
    let gif = r.unwrap().files[0].clone();
    assert_eq!(ask(&gif, "%n ").split(' ').next().unwrap(), "3");
    assert_eq!(image::image_dimensions(&gif).unwrap(), (120, 90));
    assert_eq!(ask(&gif, "%T ").split(' ').next().unwrap(), "30");
    assert!(std::fs::read(&gif).unwrap().windows(11).any(|w| w == b"NETSCAPE2.0"));
    let half = d.one("resize-images", &gif, |_| {});
    assert_eq!(ask(&half, "%n ").split(' ').next().unwrap(), "3");
    assert_eq!(image::image_dimensions(&half).unwrap(), (60, 45));
}

#[test]
fn ocr() {
    let d = Dir::new();
    let img = d.0.join("text.png");
    magick(
        &[
            "-background",
            "white",
            "-fill",
            "black",
            "-font",
            "Arial",
            "-pointsize",
            "48",
            "label:Meeting at noon\nRoom 204",
        ],
        &img,
    );
    let r = d.run("image-text", Input::files([img]), |o| {
        o.set("save", Value::Toggle(true));
    });
    let r = r.unwrap();
    let text = r.text.unwrap();
    assert!(text.contains("Meeting at noon") && text.contains("204"), "{text}");
    assert_eq!(std::fs::read_to_string(&r.files[0]).unwrap(), text);
    let blank = picture(&d, "blank.png", 50, 50);
    let r = d.run("image-text", Input::files([blank]), |_| {}).unwrap();
    assert!(r.note.unwrap().contains("No text"));
}

#[test]
fn damaged_picture_is_explained() {
    let d = Dir::new();
    let bad = d.0.join("bad.jpg");
    std::fs::write(&bad, b"\xFF\xD8\xFFnot really").unwrap();
    for id in ["compress-images", "convert-images", "rotate-images", "remove-metadata"] {
        let e = d.run(id, Input::files([bad.clone()]), |_| {}).unwrap_err();
        assert!(e.to_string().contains("bad.jpg") && !e.details().is_empty(), "{id}: {e}");
    }
}
