//! Files made to attack the image tools: wrong contents, planted programs and picture bombs.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;

use std::path::{Path, PathBuf};
use std::process::Command;

use common::Dir;
use workbench_core::ctx::{Bins, Cancel, Ctx};
use workbench_core::describe::describe;
use workbench_core::output::OutputDir;
use workbench_core::tool::{Input, Value};
use workbench_core::tools;

const POSTSCRIPT: &[u8] = b"%!PS-Adobe-3.0\nshowpage\n";
const NOT_PICTURES: [(&str, &[u8]); 6] = [
    ("ps", POSTSCRIPT),
    ("eps", b"%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 9 9\nshowpage\n"),
    ("pdf", b"%PDF-1.4\n1 0 obj<</Type/Catalog>>endobj\n%%EOF\n"),
    ("svg", b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"9\" height=\"9\"/>"),
    ("mvg", b"push graphic-context\nviewbox 0 0 9 9\npop graphic-context\n"),
    ("empty", b""),
];

fn png(d: &Dir, name: &str, source: &str) -> PathBuf {
    d.ffmpeg(name, &["-f", "lavfi", "-i", source, "-frames:v", "1"])
}

/// What ImageMagick says when it opens `path` by its contents, as the app does.
fn open_with(mut magick: Command, path: &Path) -> String {
    let file = std::fs::File::open(path).unwrap();
    let out = magick.args(["-", "png:-"]).stdin(file).output().unwrap();
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[test]
fn strict_policy_is_installed() {
    let read = |p: &Path| std::fs::read_to_string(p).unwrap().replace('\r', "");
    let ours = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/imagemagick-policy.xml");
    let installed = Bins::locate().magick.with_file_name("policy.xml");
    assert!(
        read(&installed) == read(&ours),
        "{} is not the strict policy. Copy {} over it.",
        installed.display(),
        ours.display()
    );
}

#[test]
fn other_contents_are_refused_before_imagemagick_starts() {
    let d = Dir::new();
    // With no ImageMagick to run, an error about the contents proves that none was started.
    let bins = Bins { magick: d.0.join("missing.exe"), ..Bins::locate() };
    let ctx = Ctx::new(bins, OutputDir::Fixed(d.out()), Cancel::default(), |_, _| {});
    for (kind, data) in NOT_PICTURES {
        let file = d.0.join(format!("{kind}.png"));
        std::fs::write(&file, data).unwrap();
        for id in ["compress-images", "convert-images", "remove-metadata", "image-text", "images-pdf"] {
            let tool = tools::find(id).unwrap();
            let input = Input::files([file.clone()]);
            let e = tool.run(&input, &common::defaults(tool), &ctx).unwrap_err();
            assert!(e.to_string().contains("not a picture"), "{id} {kind}: {e}");
            assert!(e.details().contains("first bytes"), "{id} {kind}: {}", e.details());
        }
        assert!(describe(&ctx, &file, None).unwrap_err().details().contains("first bytes"), "{kind}");
    }
}

/// The policy alone must stop these too, should a file get past the check of its first bytes.
#[test]
fn policy_starts_no_other_program() {
    let d = Dir::new();
    // A stand-in for Ghostscript in the current folder: ffprobe, which leaves a log when it starts.
    let trap = d.0.join("trap");
    std::fs::create_dir(&trap).unwrap();
    std::fs::copy(Bins::locate().ffprobe, trap.join("gswin64c.exe")).unwrap();
    let mark = trap.join("started.log");
    let set = |mut c: Command| {
        c.current_dir(&trap).env("FFREPORT", "file=started.log");
        c.env_remove("NoDefaultCurrentDirectoryInExePath");
        c
    };
    let ps = d.0.join("ps.png");
    std::fs::write(&ps, POSTSCRIPT).unwrap();
    open_with(set(d.free_magick()), &ps);
    assert!(mark.exists(), "the trap does not work, so this test proves nothing");
    std::fs::remove_file(&mark).unwrap();

    for (kind, data) in NOT_PICTURES {
        let file = d.0.join(format!("{kind}.png"));
        std::fs::write(&file, data).unwrap();
        let said = open_with(set(Command::new(Bins::locate().magick)), &file);
        assert!(said.contains("security policy") || said.contains("no decode delegate"), "{kind}: {said}");
        assert!(!mark.exists(), "{kind} started another program");
    }
    // "@" reads the arguments from a file.
    let secret = d.0.join("secret.txt");
    std::fs::write(&secret, "secret").unwrap();
    let out = Command::new(Bins::locate().magick)
        .arg(png(&d, "a.png", "color=red:size=8x8"))
        .args(["-format", &format!("@{}", secret.display()), "info:-"])
        .output()
        .unwrap();
    assert!(!String::from_utf8_lossy(&out.stdout).contains("secret"));
}

#[test]
fn picture_bombs_are_refused() {
    let d = Dir::new();
    // 31 KB that become 3 GB.
    let bomb = d.ffmpeg(
        "bomb.png",
        &["-f", "lavfi", "-i", "color=black:size=16000x16000", "-frames:v", "1", "-pix_fmt", "monob"],
    );
    for id in ["compress-images", "convert-images", "image-text", "images-pdf"] {
        let e = d.run(id, Input::files([bomb.clone()]), |_| {}).unwrap_err().to_string();
        assert!(e.contains("too large") && e.contains("16000 x 16000"), "{id}: {e}");
    }
    let e = describe(&d.ctx(), &bomb, None).unwrap_err().to_string();
    assert!(e.contains("too large"), "{e}");

    // A result beyond the limits of the policy ends in a plain error, and at once.
    let small = png(&d, "small.png", "testsrc2=size=64x64");
    let e = d.run("resize-images", Input::files([small]), |o| {
        o.set("by", Value::Choice("Longest".into()));
        o.set("longest", Value::Number(20_000.0)).set("enlarge", Value::Toggle(true));
    });
    let e = e.unwrap_err();
    assert!(e.to_string().contains("too large"), "{e}: {}", e.details());
}

/// A box of an MP4 or HEIC file.
fn boxed(kind: &str, body: &[&[u8]]) -> Vec<u8> {
    let body = body.concat();
    [&(body.len() as u32 + 8).to_be_bytes(), kind.as_bytes(), &body].concat()
}

/// The contents of the first box of this kind.
fn unboxed<'a>(file: &'a [u8], kind: &str) -> &'a [u8] {
    let at = file.windows(4).position(|w| w == kind.as_bytes()).unwrap();
    let len = u32::from_be_bytes(file[at - 4..at].try_into().unwrap()) as usize;
    &file[at + 4..at - 4 + len]
}

/// A photo as an iPhone stores it. Nothing here can write HEIC, so one video frame is packed by hand.
fn heic(d: &Dir) -> PathBuf {
    let video = d.ffmpeg(
        "frame.mp4",
        &[
            "-f",
            "lavfi",
            "-i",
            "color=red:size=128x96",
            "-frames:v",
            "1",
            "-c:v",
            "libx265",
            "-x265-params",
            "log-level=none:info=0",
            "-pix_fmt",
            "yuv420p",
        ],
    );
    let video = std::fs::read(video).unwrap();
    let frame = unboxed(&video, "mdat");
    let ftyp = boxed("ftyp", &[b"heic\0\0\0\0mif1heic"]);
    let meta = |at: u32| {
        let infe = boxed("infe", &[b"\x02\0\0\0\0\x01\0\0hvc1\0"]);
        let size = boxed("ispe", &[&[0; 4], &128u32.to_be_bytes(), &96u32.to_be_bytes()]);
        let ipco = boxed("ipco", &[&boxed("hvcC", &[unboxed(&video, "hvcC")]), &size]);
        let ipma = boxed("ipma", &[b"\0\0\0\0\0\0\0\x01\0\x01\x02\x81\x02"]);
        let place = [at.to_be_bytes(), (frame.len() as u32).to_be_bytes()].concat();
        boxed(
            "meta",
            &[
                &[0; 4],
                &boxed("hdlr", &[&[0; 8], b"pict", &[0; 13]]),
                &boxed("pitm", &[&[0, 0, 0, 0, 0, 1]]),
                &boxed("iloc", &[b"\0\0\0\0\x44\0\0\x01\0\x01\0\0\0\x01", &place]),
                &boxed("iinf", &[&[0, 0, 0, 0, 0, 1], &infe]),
                &boxed("iprp", &[&ipco, &ipma]),
            ],
        )
    };
    let at = ftyp.len() + meta(0).len() + 8;
    let path = d.0.join("IMG_1.heic");
    std::fs::write(&path, [ftyp, meta(at as u32), boxed("mdat", &[frame])].concat()).unwrap();
    path
}

#[test]
fn every_accepted_type_opens_and_converts() {
    let d = Dir::new();
    let src = png(&d, "src.png", "color=red:size=128x96");
    let mut files = vec![heic(&d)];
    for ext in ["jpg", "jpeg", "png", "webp", "bmp", "tif", "tiff", "gif", "avif"] {
        let file = d.0.join(format!("a.{ext}"));
        assert!(d.free_magick().arg(&src).arg(&file).status().unwrap().success());
        files.push(file);
    }
    for file in files {
        let info = describe(&d.ctx(), &file, None).unwrap();
        assert_eq!((info.width, info.height), (128, 96), "{}", file.display());
        for format in ["Jpg", "Png", "Webp", "Bmp", "Tiff"] {
            let out = d.one("convert-images", &file, |o| {
                o.set("format", Value::Choice(format.into()));
            });
            let (p, _) = tools::images::load(&d.ctx(), &out, (128, 96)).unwrap();
            let [r, g, b] = p.rgba[..3] else { panic!() };
            assert!(r > 230 && g < 30 && b < 30, "{} to {format}: {r} {g} {b}", file.display());
        }
        // These two keep the type, so they also write it.
        for id in ["resize-images", "remove-metadata"] {
            assert!(d.one(id, &file, |_| {}).exists(), "{id} {}", file.display());
        }
    }
}

/// A GIF with a canvas of this size whose frames are all one pixel large.
fn tiny_frames(d: &Dir, side: u16, frames: usize) -> PathBuf {
    let s = side.to_le_bytes();
    let mut gif = [b"GIF89a", &s[..], &s, &[0x80, 0, 0], &[0, 0, 0, 255, 255, 255]].concat();
    for _ in 0..frames {
        gif.extend(b"\x21\xF9\x04\x04\x05\0\0\0\x2C\0\0\0\0\x01\0\x01\0\0\x02\x02\x44\x01\0");
    }
    gif.push(b';');
    let path = d.0.join(format!("{side}x{frames}.gif"));
    std::fs::write(&path, gif).unwrap();
    path
}

#[test]
fn animation_bombs_are_refused() {
    let d = Dir::new();
    let resize = |file: PathBuf| d.run("resize-images", Input::files([file]), |_| {});
    for (side, frames, why) in
        [(10_000, 900, "too large"), (4000, 200, "too large"), (64, 1100, "too many frames")]
    {
        let e = resize(tiny_frames(&d, side, frames)).unwrap_err();
        assert!(e.to_string().contains(why), "{side} {frames}: {e} {}", e.details());
    }
    // 300 frames in 720p are fine.
    let film = d.ffmpeg("film.gif", &["-f", "lavfi", "-i", "color=red:size=1280x720:rate=25:duration=12"]);
    assert!(resize(film).is_ok());
}
