#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;

use std::path::{Path, PathBuf};

use common::{Dir, frame_color, mean_db, pitch};
use workbench_core::tool::{Input, Value};
use workbench_core::{probe::Probe, tools};

fn choice(s: &str) -> Value {
    Value::Choice(s.into())
}

fn text(s: &str) -> Value {
    Value::Text(s.into())
}

fn size(p: &Probe) -> (u32, u32) {
    let v = p.video.as_ref().unwrap();
    (v.width, v.height)
}

fn close(a: f64, b: f64, by: f64) {
    assert!((a - b).abs() <= by, "{a} is not close to {b}");
}

/// One second each of red, green and blue, with sound only in the first second.
fn colours(d: &Dir) -> PathBuf {
    d.ffmpeg(
        "rgb.mp4",
        &[
            "-f",
            "lavfi",
            "-i",
            "color=red:s=320x180:r=25:d=1",
            "-f",
            "lavfi",
            "-i",
            "color=lime:s=320x180:r=25:d=1",
            "-f",
            "lavfi",
            "-i",
            "color=blue:s=320x180:r=25:d=1",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=1,apad=whole_dur=3",
            "-filter_complex",
            "[0][1][2]concat=n=3:v=1[v]",
            "-map",
            "[v]",
            "-map",
            "3:a",
            "-pix_fmt",
            "yuv420p",
        ],
    )
}

fn is(c: [u8; 3], main: usize) {
    assert!(c[main] > 150 && (0..3).all(|i| i == main || c[i] < 90), "{c:?} is not colour {main}");
}

#[test]
fn compress() {
    let d = Dir::new();
    let big = d.ffmpeg(
        "big.mp4",
        &[
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=1280x720:rate=25:duration=2",
            "-crf",
            "5",
            "-pix_fmt",
            "yuv420p",
        ],
    );
    let out = d.one("compress-video", &big, |o| {
        o.set("cap", choice("P480")).set("quality", choice("Small"));
    });
    let p = d.probe(&out);
    assert_eq!(size(&p), (854, 480));
    assert_eq!(p.video.unwrap().codec, "h264");
    assert!(p.size < std::fs::metadata(&big).unwrap().len());
    // Small clips are never enlarged.
    let small = d.ffmpeg(
        "s.mp4",
        &["-f", "lavfi", "-i", "testsrc2=size=322x242:duration=1", "-crf", "5", "-pix_fmt", "yuv420p"],
    );
    let same = d.one("compress-video", &small, |o| {
        o.set("cap", choice("P1080"));
    });
    assert_eq!(size(&d.probe(&same)), (322, 242));
    // Already tiny: the original comes back.
    let tiny = d.ffmpeg(
        "tiny.mp4",
        &["-f", "lavfi", "-i", "testsrc2=size=320x240:duration=1", "-crf", "45", "-pix_fmt", "yuv420p"],
    );
    let r = d.run("compress-video", Input::files([tiny.clone()]), |_| {}).unwrap();
    assert!(r.note.unwrap().contains("copy of the original"));
    assert_eq!(common::sha(&r.files[0]), common::sha(&tiny));
}

#[test]
fn convert_to_every_container() {
    let d = Dir::new();
    let src = d.video("a.mkv", "320x240", 1);
    for (id, ext, v, a) in [
        ("Mp4", "mp4", "h264", "aac"),
        ("Mov", "mov", "h264", "aac"),
        ("Mkv", "mkv", "h264", "vorbis"),
        ("Webm", "webm", "vp9", "vorbis"),
        ("Avi", "avi", "mpeg4", "mp3"),
    ] {
        let out = d.one("convert-video", &src, |o| {
            o.set("format", choice(id));
        });
        assert_eq!(out.extension().unwrap(), ext);
        let p = d.probe(&out);
        assert_eq!(
            (p.video.as_ref().unwrap().codec.as_str(), p.audio.unwrap().codec.as_str()),
            (v, a),
            "{id}"
        );
        close(p.duration, 1.0, 0.15);
    }
}

#[test]
fn convert_copies_or_encodes_by_choice() {
    let d = Dir::new();
    let src = d.video("a.mp4", "320x240", 1);
    let copied = d.run("convert-video", Input::files([src.clone()]), |o| {
        o.set("format", choice("Mkv"));
    });
    assert!(copied.unwrap().note.unwrap().contains("copied"));
    let encoded = d.run("convert-video", Input::files([src]), |o| {
        o.set("format", choice("Mkv")).set("copy", Value::Toggle(false));
    });
    assert!(encoded.unwrap().note.is_none());
}

#[test]
fn trim_exact_and_fast() {
    let d = Dir::new();
    let src = colours(&d);
    let exact = d.one("trim-video", &src, |o| {
        o.set("start", text("1.2")).set("end", text("0:01.8"));
    });
    close(d.probe(&exact).duration, 0.6, 0.06);
    is(frame_color(&exact, 0.0), 1);
    let fast = d.one("trim-video", &src, |o| {
        o.set("start", text("1.2")).set("cut", choice("Fast"));
    });
    // It may begin earlier, at a keyframe, but never later.
    let len = d.probe(&fast).duration;
    assert!((1.7..=3.1).contains(&len), "{len}");
    for (start, end, want) in [("2", "1", "after the start"), ("9", "", "after the end of the file")] {
        let e = d.run("trim-video", Input::files([src.clone()]), |o| {
            o.set("start", text(start)).set("end", text(end));
        });
        assert!(e.unwrap_err().to_string().contains(want));
    }
}

#[test]
fn resize_keeps_the_shape_and_rotation() {
    let d = Dir::new();
    let src = d.video("a.mp4", "640x360", 1);
    assert_eq!(size(&d.probe(&d.one("resize-video", &src, |_| {}))), (1280, 720));
    let custom = d.one("resize-video", &src, |o| {
        o.set("size", choice("Custom")).set("width", Value::Number(333.0));
    });
    assert_eq!(size(&d.probe(&custom)), (334, 188));
    // A phone clip: stored sideways with a rotation tag.
    let phone = d.0.join("phone.mp4");
    let ok = std::process::Command::new(d.ctx().bins.ffmpeg)
        .args(["-loglevel", "error", "-display_rotation", "90", "-i"])
        .arg(&src)
        .args(["-c", "copy"])
        .arg(&phone)
        .status();
    assert!(ok.unwrap().success());
    assert_eq!(size(&d.probe(&phone)), (360, 640));
    let up = d.one("resize-video", &phone, |o| {
        o.set("size", choice("P480"));
    });
    assert_eq!(size(&d.probe(&up)), (480, 854));
    assert_eq!(size(&d.probe(&d.one("mute-video", &phone, |_| {}))), (360, 640));
}

#[test]
fn gif() {
    let d = Dir::new();
    let src = d.video("100% a.mp4", "640x360", 2);
    let out = d.one("video-gif", &src, |o| {
        o.set("start", text("0.5")).set("end", text("1.5")).set("width", choice("W320"));
    });
    let p = d.probe(&out);
    assert_eq!((p.video.as_ref().unwrap().codec.as_str(), size(&p)), ("gif", (320, 180)));
    close(p.duration, 1.0, 0.1);
    let bytes = std::fs::read(&out).unwrap();
    assert!(bytes.windows(11).any(|w| w == b"NETSCAPE2.0"), "should loop");
    let hint =
        |o| tools::find("video-gif").unwrap().hint(&Input::files([src.clone()]), &o, &d.ctx()).unwrap();
    let h = hint(common::defaults(tools::find("video-gif").unwrap()));
    assert!(h.text.starts_with("Estimated size: about") && !h.text.ends_with(" 0 B"), "{}", h.text);
    let once = d.one("video-gif", &src, |o| {
        o.set("loop", Value::Toggle(false));
    });
    assert!(!std::fs::read(once).unwrap().windows(11).any(|w| w == b"NETSCAPE2.0"));
}

#[test]
fn extract_audio() {
    let d = Dir::new();
    let src = d.video("a.mp4", "160x120", 2);
    for (id, ext, codec) in
        [("Mp3", "mp3", "mp3"), ("M4a", "m4a", "aac"), ("Wav", "wav", "pcm_s16le"), ("Flac", "flac", "flac")]
    {
        let r = d.run("extract-audio", Input::files([src.clone()]), |o| {
            o.set("format", choice(id));
        });
        let r = r.unwrap();
        assert_eq!(r.files[0].extension().unwrap(), ext);
        assert_eq!(r.note.is_some(), id == "M4a", "only AAC can be copied");
        let p = d.probe(&r.files[0]);
        assert_eq!(p.audio.unwrap().codec, codec);
        close(p.duration, 2.0, 0.1);
    }
    let silent = d.silent_video("quiet.mp4", "160x120", 1);
    let e = d.run("extract-audio", Input::files([silent]), |_| {}).unwrap_err();
    assert!(e.to_string().contains("no sound"));
}

#[test]
fn speed() {
    let d = Dir::new();
    let src = d.video("a.mp4", "160x120", 3);
    let fast = d.one("speed-video", &src, |_| {});
    let p = d.probe(&fast);
    close(p.duration, 2.0, 0.1);
    close(p.video.unwrap().fps_value(), 25.0, 0.1);
    close(pitch(&d, &fast, 0.5), 440.0, 15.0);
    let high = d.one("speed-video", &src, |o| {
        o.set("speed", Value::Number(2.0)).set("pitch", Value::Toggle(false));
    });
    close(pitch(&d, &high, 0.5), 880.0, 25.0);
    let slow = d.one("speed-video", &src, |o| {
        o.set("speed", Value::Number(0.25));
    });
    close(d.probe(&slow).duration, 12.0, 0.2);
    let silent = d.silent_video("q.mp4", "160x120", 1);
    assert!(d.probe(&d.one("speed-video", &silent, |_| {})).audio.is_none());
}

#[test]
fn merge() {
    let d = Dir::new();
    let a = colours(&d);
    let b = d.silent_video("tall.mov", "120x240", 1);
    let c = d.video("c.webm", "320x240", 1);
    let r = d.run("merge-videos", Input::files([b.clone(), a.clone()]), |_| {}).unwrap();
    assert_eq!(size(&d.probe(&r.files[0])), (120, 240));
    let r = d.run("merge-videos", Input::files([a, b.clone(), c]), |_| {}).unwrap();
    let p = d.probe(&r.files[0]);
    assert_eq!(size(&p), (320, 180));
    close(p.duration, 5.0, 0.2);
    is(frame_color(&r.files[0], 0.5), 0);
    assert!(mean_db(&r.files[0], 3.1, 0.7) < -60.0, "the silent clip should be silent");
    assert!(mean_db(&r.files[0], 4.2, 0.6) > -40.0, "sound should be back");
    assert!(d.run("merge-videos", Input::files([b]), |_| {}).is_err());
}

fn corner_red(path: &Path, crop: &str) -> bool {
    let out = std::process::Command::new(workbench_core::ctx::Bins::locate().ffmpeg)
        .args(["-loglevel", "error", "-i"])
        .arg(path)
        .args([
            "-frames:v",
            "1",
            "-vf",
            &format!("crop={crop},scale=1:1:flags=area"),
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgb24",
            "pipe:1",
        ])
        .output()
        .unwrap()
        .stdout;
    out[0] > 150 && out[1] < 90
}

#[test]
fn rotate() {
    let d = Dir::new();
    // Black with a red block in the top left corner.
    let src = d.ffmpeg(
        "c.mp4",
        &[
            "-f",
            "lavfi",
            "-i",
            "color=black:s=320x180:d=0.5,drawbox=0:0:80:80:red:fill",
            "-pix_fmt",
            "yuv420p",
        ],
    );
    for (id, dims, at) in [
        ("Right", (180, 320), "40:40:iw-60:20"),
        ("Left", (180, 320), "40:40:20:ih-60"),
        ("Half", (320, 180), "40:40:iw-60:ih-60"),
        ("FlipH", (320, 180), "40:40:iw-60:20"),
        ("FlipV", (320, 180), "40:40:20:ih-60"),
    ] {
        let out = d.one("rotate-video", &src, |o| {
            o.set("turn", choice(id));
        });
        assert_eq!(size(&d.probe(&out)), dims, "{id}");
        assert!(corner_red(&out, at), "{id}: the red corner is in the wrong place");
    }
}

#[test]
fn crop() {
    let d = Dir::new();
    let src = d.video("a.mp4", "640x360", 1);
    for (id, want) in
        [("Square", (360, 360)), ("Tall", (202, 360)), ("Wide", (640, 360)), ("Portrait", (288, 360))]
    {
        let out = d.one("crop-video", &src, |o| {
            o.set("ratio", choice(id));
        });
        assert_eq!(size(&d.probe(&out)), want, "{id}");
    }
}

#[test]
fn extract_frames() {
    let d = Dir::new();
    let src = colours(&d);
    let files = |dir: &Path| {
        let mut f: Vec<_> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).collect();
        f.sort();
        f
    };
    let every = files(&d.one("extract-frames", &src, |_| {}));
    assert_eq!(every.len(), 3);
    for (i, f) in every.iter().enumerate() {
        assert_eq!(f.extension().unwrap(), "jpg");
        is(frame_color(f, 0.0), i);
    }
    let spread = files(&d.one("extract-frames", &src, |o| {
        o.set("pick", choice("Spread")).set("count", Value::Number(6.0)).set("format", choice("Png"));
    }));
    assert_eq!(spread.len(), 6);
    is(frame_color(&spread[3], 0.0), 1);
    let one = d.one("extract-frames", &src, |o| {
        o.set("pick", choice("At")).set("time", text("2.5"));
    });
    is(frame_color(&one, 0.0), 2);
    let pct = d.0.join("50% off %d.mp4");
    std::fs::copy(&src, &pct).unwrap();
    let all = d.one("extract-frames", &pct, |o| {
        o.set("pick", choice("All"));
    });
    assert_eq!(files(&all).len(), 75);
    let tool = tools::find("extract-frames").unwrap();
    let mut o = common::defaults(tool);
    o.set("seconds", Value::Number(0.1));
    let h = tool.hint(&Input::files([src]), &o, &d.ctx()).unwrap();
    assert!(h.text.contains("30") && !h.confirm, "{}", h.text);
}

#[test]
fn reverse_in_pieces() {
    let d = Dir::new();
    let src = colours(&d);
    let out = d.one("reverse-video", &src, |_| {});
    for (at, c) in [(0.4, 2), (1.5, 1), (2.6, 0)] {
        is(frame_color(&out, at), c);
    }
    assert!(mean_db(&out, 0.2, 1.5) < -60.0 && mean_db(&out, 2.3, 0.6) > -40.0);
    // Big enough to be split into several pieces.
    let big = d.ffmpeg(
        "big.mp4",
        &[
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=3840x2160:rate=30:duration=2",
            "-preset",
            "ultrafast",
            "-pix_fmt",
            "yuv420p",
        ],
    );
    let p = d.probe(&d.one("reverse-video", &big, |_| {}));
    close(p.duration, 2.0, 0.1);
    let frames = p.raw["streams"][0]["nb_frames"].as_str().unwrap().to_string();
    assert_eq!(frames, "60", "no frame lost or repeated at the joins");
}

#[test]
fn media_info() {
    let d = Dir::new();
    let src = d.video("a.mp4", "320x240", 2);
    let t = d.run("media-info", Input::files([src]), |_| {}).unwrap().text.unwrap();
    for want in ["h264", "320 x 240", "25.000 fps", "aac", "44100 Hz", "0:02", "Tracks"] {
        assert!(t.contains(want), "{want} missing in {t}");
    }
    let song = d.tone("a.flac", 1);
    let r = d.run("media-info", Input::files([song]), |o| {
        o.set("format", choice("Json"));
    });
    let json: serde_json::Value = serde_json::from_str(&r.unwrap().text.unwrap()).unwrap();
    assert_eq!(json["streams"][0]["codec_name"], "flac");
}

#[test]
fn hdr_becomes_normal_colour() {
    let d = Dir::new();
    let src = d.ffmpeg("hdr.mkv", &[
        "-f", "lavfi", "-i", "testsrc2=size=320x240:duration=0.4", "-vf",
        "format=yuv420p10le,setparams=color_primaries=bt2020:color_trc=smpte2084:colorspace=bt2020nc:range=tv",
        "-c:v", "libx265", "-x265-params", "log-level=error", "-color_trc", "smpte2084",
    ]);
    assert!(d.probe(&src).video.unwrap().hdr.is_some());
    let v = d.probe(&d.one("rotate-video", &src, |_| {})).video.unwrap();
    assert!(v.hdr.is_none() && v.pix_fmt == "yuv420p");
}
