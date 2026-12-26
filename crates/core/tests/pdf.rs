#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![allow(dropping_references)] // short one-line option closures
mod common;

use std::path::{Path, PathBuf};
use std::process::Command;

use common::{Dir, pdf, sha};
use image::{Rgb, RgbImage};
use workbench_core::Error;
use workbench_core::ctx::Bins;
use workbench_core::describe::describe;
use workbench_core::tool::{Input, Value};
use workbench_core::tools::{self, pdf as lib};

fn choice(s: &str) -> Value {
    Value::Choice(s.into())
}

fn text(s: &str) -> Value {
    Value::Text(s.into())
}

fn num(v: f64) -> Value {
    Value::Number(v)
}

/// The text of each page, read by our own Extract Text tool.
fn words(d: &Dir, path: &Path) -> Vec<String> {
    let r = d.run("pdf-text", Input::files([path.to_path_buf()]), |o| {
        o.set("save", Value::Toggle(false));
    });
    let t = r.unwrap().text.unwrap();
    t.split("\r\n\r\n").filter(|s| !s.is_empty()).map(str::to_string).collect()
}

fn qpdf_ok(path: &Path) {
    let out = Command::new(Bins::locate().qpdf).arg("--check").arg(path).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
}

fn pages(d: &Dir, path: &Path) -> u32 {
    describe(&d.ctx(), path, None).unwrap().pages
}

#[test]
fn range_parser() {
    let ok = |s: &str| lib::parse_ranges(s, 10).unwrap();
    assert_eq!(ok("1-3, 4-8, 9-"), [(1, 3), (4, 8), (9, 10)]);
    assert_eq!(ok(" 5 ;7 - 7,"), [(5, 5), (7, 7)]);
    assert_eq!(ok("10-"), [(10, 10)]);
    for (bad, why) in [
        ("", "Type the pages"),
        ("0", "not a page range"),
        ("a-3", "not a page range"),
        ("-3", "not a page range"),
        ("5-2", "backwards"),
        ("4-11", "10 pages"),
        ("12-", "10 pages"),
        ("1-2-3", "not a page range"),
        ("99999999999", "not a page range"),
    ] {
        let e = lib::parse_ranges(bad, 10).unwrap_err();
        assert!(e.contains(why), "{bad}: {e}");
    }
    assert!(lib::parse_ranges("2", 1).unwrap_err().contains("only 1 page"));
    assert_eq!(lib::join_pages(&[1, 2, 3, 7, 9, 10]), "1-3,7,9-10");
}

#[test]
fn merge_keeps_order_and_bookmarks() {
    let d = Dir::new();
    let (a, b) = (pdf(&d, "a.pdf", 2, "Alpha"), pdf(&d, "b.pdf", 3, "Beta"));
    let r = d.run("merge-pdf", Input::files([b, a]), |_| {}).unwrap();
    let out = &r.files[0];
    qpdf_ok(out);
    assert_eq!(words(&d, out), ["Beta 1", "Beta 2", "Beta 3", "Alpha 1", "Alpha 2"]);
    let doc = lopdf::Document::load(out).unwrap();
    let toc: Vec<_> = doc.get_toc().unwrap().toc.into_iter().map(|t| (t.title, t.page)).collect();
    let want = [
        ("Beta mark 1", 1),
        ("Beta mark 2", 2),
        ("Beta mark 3", 3),
        ("Alpha mark 1", 4),
        ("Alpha mark 2", 5),
    ];
    assert_eq!(toc, want.map(|(t, p)| (t.to_string(), p)));
}

#[test]
fn split_three_ways() {
    let d = Dir::new();
    let src = pdf(&d, "100%d five.pdf", 5, "P");
    let names = |set: &dyn Fn(&mut workbench_core::tool::Options)| {
        let mut n: Vec<_> = std::fs::read_dir(d.one("split-pdf", &src, |o| set(o)))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        n.sort();
        n.join(" ")
    };
    assert_eq!(names(&|_| {}), "page-1.pdf page-2.pdf page-3.pdf page-4.pdf page-5.pdf");
    assert_eq!(names(&|o| drop(o.set("by", choice("Every")))), "page-1-2.pdf page-3-4.pdf page-5.pdf");
    let run = |set: &dyn Fn(&mut workbench_core::tool::Options)| {
        let dir = d.one("split-pdf", &src, |o| set(o));
        let mut files: Vec<_> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).collect();
        files.sort();
        files.iter().map(|f| words(&d, f).len()).collect::<Vec<_>>()
    };
    assert_eq!(run(&|_| {}), [1, 1, 1, 1, 1]);
    assert_eq!(run(&|o| drop(o.set("by", choice("Every")))), [2, 2, 1]);
    assert_eq!(run(&|o| drop(o.set("by", choice("Ranges")).set("pages", text("1-3, 2, 4-")))), [3, 1, 2]);
}

#[test]
fn rotate_and_remove() {
    let d = Dir::new();
    let src = pdf(&d, "five.pdf", 5, "P");
    let out = d.one("rotate-pdf", &src, |o| {
        o.set("which", choice("Some")).set("pages", text("2, 4-"));
    });
    let doc = lopdf::Document::load(&out).unwrap();
    let turns: Vec<_> = doc
        .page_iter()
        .map(|p| doc.get_dictionary(p).unwrap().get(b"Rotate").map_or(0, |r| r.as_i64().unwrap()))
        .collect();
    assert_eq!(turns, [0, 90, 0, 90, 90]);
    let out = d.one("remove-pages", &src, |o| {
        o.set("pages", text("1, 3-4"));
    });
    assert_eq!(words(&d, &out), ["P 2", "P 5"]);
    let e = d.run("remove-pages", Input::files([src]), |o| {
        o.set("pages", text("1-"));
    });
    assert!(e.unwrap_err().to_string().contains("At least one page"));
}

fn with_password(path: &Path, pw: &str) -> Input {
    let mut i = Input::files([path.to_path_buf()]);
    i.passwords.insert(path.to_path_buf(), pw.into());
    i
}

#[test]
fn passwords() {
    let d = Dir::new();
    let src = pdf(&d, "five.pdf", 5, "Secret");
    let pw = "pässwörd 日本 \"1\"";
    let locked = d.one("add-password", &src, |o| {
        o.set("password", text(pw)).set("again", text(pw)).set("print", Value::Toggle(false));
    });
    let show = Command::new(Bins::locate().qpdf)
        .arg(format!("--password={pw}"))
        .args(["--show-encryption"])
        .arg(&locked)
        .output()
        .unwrap();
    let show = String::from_utf8_lossy(&show.stdout).into_owned();
    assert!(
        show.contains("AESv3")
            && show.contains("print low resolution: not allowed")
            && show.contains("extract for any purpose: allowed"),
        "{show}"
    );

    let plain = || Input::files([locked.clone()]);
    assert!(matches!(d.run("remove-password", plain(), |_| {}), Err(Error::PasswordNeeded)));
    assert!(matches!(
        d.run("remove-password", with_password(&locked, "nope"), |_| {}),
        Err(Error::WrongPassword)
    ));
    let open = d.run("remove-password", with_password(&locked, pw), |_| {}).unwrap();
    assert_eq!(words(&d, &open.files[0]).len(), 5);

    // Every other tool accepts the password too.
    for t in tools::TOOLS.iter().filter(|t| t.info().extensions == ["pdf"]) {
        let id = t.info().id;
        let mut input = with_password(&locked, pw);
        if id == "merge-pdf" {
            input.files.push(src.clone());
        }
        let r = d.run(id, input, |o| match id {
            "remove-pages" => drop(o.set("pages", text("1"))),
            "add-password" => drop(o.set("password", text("x")).set("again", text("x"))),
            _ => {}
        });
        assert!(r.is_ok(), "{id}: {:?}", r.err());
        assert!(
            d.run(
                id,
                if id == "merge-pdf" { Input::files([locked.clone(), src.clone()]) } else { plain() },
                |o| match id {
                    "remove-pages" => drop(o.set("pages", text("1"))),
                    "add-password" => drop(o.set("password", text("x")).set("again", text("x"))),
                    _ => {}
                }
            )
            .unwrap_err()
            .to_string()
            .contains("password"),
            "{id}"
        );
    }
    // Split parts stay protected, also when the file has limits but opens without a password.
    let limited = d.0.join("limited.pdf");
    let made = Command::new(Bins::locate().qpdf)
        .arg(&src)
        .args(["--encrypt", "--owner-password=o", "--bits=256", "--print=none", "--"])
        .arg(&limited)
        .status();
    assert!(made.unwrap().success());
    for (input, needs_password) in [(with_password(&locked, pw), true), (Input::files([limited]), false)] {
        let dir = d.run("split-pdf", input, |_| {}).unwrap().files[0].clone();
        let part = std::fs::read_dir(dir).unwrap().next().unwrap().unwrap().path();
        assert_eq!(describe(&d.ctx(), &part, None).unwrap().locked, needs_password);
        let encrypted = Command::new(Bins::locate().qpdf).arg("--is-encrypted").arg(&part).status().unwrap();
        assert_eq!(encrypted.code(), Some(0), "a split part lost its protection");
    }
    let info = describe(&d.ctx(), &locked, None).unwrap();
    assert!(info.locked && info.pages == 0);
    assert_eq!(describe(&d.ctx(), &locked, Some(pw)).unwrap().pages, 5);
    let e = d.run("add-password", Input::files([src]), |o| {
        o.set("password", text("a")).set("again", text("b"));
    });
    assert!(e.unwrap_err().to_string().contains("not the same"));
}

/// Page pictures through PDF to Images.
fn shots(d: &Dir, path: &Path) -> Vec<RgbImage> {
    let dir = d.one("pdf-images", path, |o| {
        o.set("dpi", choice("D72"));
    });
    let mut files: Vec<_> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).collect();
    files.sort();
    files.iter().map(|f| image::open(f).unwrap().into_rgb8()).collect()
}

/// Share of pixels that are not white inside a box given in fractions.
fn ink(img: &RgbImage, x: (f32, f32), y: (f32, f32)) -> f32 {
    let (w, h) = (img.width() as f32, img.height() as f32);
    let (mut dark, mut all) = (0, 0);
    for j in (y.0 * h) as u32..(y.1 * h) as u32 {
        for i in (x.0 * w) as u32..(x.1 * w) as u32 {
            all += 1;
            dark += u32::from(img.get_pixel(i, j).0.iter().any(|c| *c < 235));
        }
    }
    dark as f32 / all as f32
}

#[test]
fn watermark_and_numbers_also_on_rotated_pages() {
    let d = Dir::new();
    let src = pdf(&d, "three.pdf", 3, "P");
    let turned = d.one("rotate-pdf", &src, |o| {
        o.set("which", choice("Some")).set("pages", text("2"));
    });
    let marked = d.one("watermark-pdf", &turned, |_| {});
    qpdf_ok(&marked);
    for img in shots(&d, &marked) {
        assert!(ink(&img, (0.3, 0.7), (0.3, 0.7)) > 0.05);
        assert!(ink(&img, (0.0, 0.12), (0.4, 0.6)) == 0.0);
    }
    assert!(words(&d, &marked)[0].contains("P 1"));
    let tiled = d.one("watermark-pdf", &src, |o| {
        o.set("layout", choice("Tiled"))
            .set("size", num(30.0))
            .set("text", text("Приват ü"))
            .set("color", text("#ff0000"));
    });
    let img = &shots(&d, &tiled)[0];
    for (x, y) in [((0.0, 0.4), (0.5, 0.9)), ((0.6, 1.0), (0.5, 0.9)), ((0.5, 1.0), (0.1, 0.4))] {
        assert!(ink(img, x, y) > 0.01, "{x:?} {y:?}");
    }
    assert!(words(&d, &tiled)[0].contains("Приват ü"));
    assert!(d.run("watermark-pdf", Input::files([src]), |o| drop(o.set("text", text("日本")))).is_err());

    let numbered = d.one("page-numbers", &turned, |o| {
        o.set("format", choice("Words"))
            .set("skip", Value::Toggle(true))
            .set("position", choice("BottomRight"));
    });
    let t = words(&d, &numbered);
    assert!(!t[0].contains("Page") && t[1].contains("Page 2 of 3") && t[2].contains("Page 3 of 3"), "{t:?}");
    let imgs = shots(&d, &numbered);
    assert_eq!(imgs[1].dimensions(), (792, 612));
    for img in &imgs[1..] {
        assert!(ink(img, (0.75, 1.0), (0.92, 1.0)) > 0.005);
        assert_eq!(ink(img, (0.0, 0.7), (0.92, 1.0)), 0.0);
    }
    let tool = tools::find("watermark-pdf").unwrap();
    let pic = tool.preview(&Input::files([turned]), &common::defaults(tool), &d.ctx()).unwrap();
    assert_eq!(pic.rgba.len(), (pic.width * pic.height * 4) as usize);
}

fn noise(d: &Dir, name: &str, w: u32, h: u32) -> PathBuf {
    let mut seed = 1u32;
    let img = RgbImage::from_fn(w, h, |x, y| {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
        let n = (seed >> 16) as u8 % 40;
        Rgb([(x * 200 / w) as u8 + n, (y * 200 / h) as u8 + n, 100 + n])
    });
    let path = d.0.join(name);
    img.save(&path).unwrap();
    path
}

#[test]
fn images_to_pdf_and_back() {
    let d = Dir::new();
    let files = [noise(&d, "wide.png", 400, 200), noise(&d, "tall [1] 日本.jpg", 200, 300)];
    let fit = d.run("images-pdf", Input::files(files.clone()), |_| {}).unwrap().files[0].clone();
    qpdf_ok(&fit);
    let sizes: Vec<_> = shots(&d, &fit).iter().map(RgbImage::dimensions).collect();
    assert_eq!(sizes, [(300, 150), (150, 225)]);
    let a4 = d.run("images-pdf", Input::files(files), |o| {
        o.set("size", choice("A4")).set("margin", num(20.0));
    });
    let imgs = shots(&d, &a4.unwrap().files[0]);
    assert_eq!((imgs[0].dimensions(), imgs[1].dimensions()), ((842, 595), (595, 842)));
    assert!(ink(&imgs[0], (0.0, 0.06), (0.0, 1.0)) == 0.0 && ink(&imgs[0], (0.3, 0.7), (0.4, 0.6)) == 1.0);
}

#[test]
fn compress_shrinks_pictures_and_keeps_text() {
    let d = Dir::new();
    let photo = noise(&d, "photo.jpg", 2400, 1800);
    let scans =
        d.run("images-pdf", Input::files([photo]), |o| drop(o.set("size", choice("A4")))).unwrap().files[0]
            .clone();
    let mixed =
        d.run("merge-pdf", Input::files([scans, pdf(&d, "t.pdf", 1, "Selectable")]), |_| {}).unwrap().files
            [0]
        .clone();
    let before = std::fs::metadata(&mixed).unwrap().len();
    let mut last = before;
    for level in ["High", "Medium", "Low"] {
        let out = d.one("compress-pdf", &mixed, |o| drop(o.set("level", choice(level))));
        qpdf_ok(&out);
        let size = std::fs::metadata(&out).unwrap().len();
        assert!(size < last, "{level}: {size} of {last}");
        assert!(words(&d, &out).contains(&"Selectable 1".to_string()));
        assert!(ink(&shots(&d, &out)[0], (0.3, 0.7), (0.4, 0.6)) == 1.0);
        last = size;
    }
    assert!(last < before / 5);
    let tiny = d.one("compress-pdf", &pdf(&d, "tiny.pdf", 1, "T"), |_| {});
    let again = d.run("compress-pdf", Input::files([tiny.clone()]), |_| {}).unwrap();
    assert!(again.note.unwrap().contains("copy of the original"));
    assert_eq!(sha(&again.files[0]), sha(&tiny));
}

#[test]
fn text_and_scans() {
    let d = Dir::new();
    let src = pdf(&d, "t.pdf", 5, "Line");
    let r = d.run("pdf-text", Input::files([src.clone()]), |_| {}).unwrap();
    assert!(r.note.is_none() && r.text.as_ref().unwrap().contains("Line 5"));
    assert_eq!(std::fs::read_to_string(&r.files[0]).unwrap(), r.text.unwrap());
    let img = d.0.join("scan.png");
    let ok = Command::new(Bins::locate().magick)
        .args([
            "-size",
            "900x500",
            "-background",
            "white",
            "-fill",
            "black",
            "-font",
            "Arial",
            "-pointsize",
            "60",
            "label:Invoice 2047",
        ])
        .arg(&img)
        .status();
    assert!(ok.unwrap().success());
    let scan = d.run("images-pdf", Input::files([img]), |_| {}).unwrap().files[0].clone();
    let r = d.run("pdf-text", Input::files([scan.clone()]), |_| {}).unwrap();
    assert!(r.note.unwrap().contains("Read scanned pages"));
    let r = d.run("pdf-text", Input::files([scan]), |o| drop(o.set("ocr", Value::Toggle(true)))).unwrap();
    assert!(r.text.unwrap().contains("Invoice 2047"));
}

#[test]
fn damaged_and_thumbs() {
    let d = Dir::new();
    let bad = d.0.join("bad.pdf");
    std::fs::write(&bad, "%PDF-1.7 broken").unwrap();
    for id in [
        "split-pdf",
        "rotate-pdf",
        "compress-pdf",
        "watermark-pdf",
        "pdf-images",
        "pdf-text",
        "remove-password",
    ] {
        let e = d.run(id, Input::files([bad.clone()]), |_| {}).unwrap_err();
        assert!(e.to_string().contains("bad.pdf"), "{id}: {e}");
    }
    let src = pdf(&d, "t.pdf", 3, "Line");
    let mut n = 0;
    lib::thumbs(&d.ctx(), &Input::files([src.clone()]), &src, |p| n += usize::from(p.width > 80)).unwrap();
    assert_eq!((n, pages(&d, &src)), (3, 3));
}
