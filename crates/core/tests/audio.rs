#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;

use std::path::{Path, PathBuf};

use common::{Dir, lufs, mean_db, pitch};
use workbench_core::tool::{Input, Value};

fn choice(s: &str) -> Value {
    Value::Choice(s.into())
}

fn close(a: f64, b: f64, by: f64) {
    assert!((a - b).abs() <= by, "{a} is not close to {b}");
}

/// A tagged MP3 with a cover picture.
fn song(d: &Dir) -> PathBuf {
    let cover = d.ffmpeg("cover.png", &["-f", "lavfi", "-i", "color=red:s=64x64", "-frames:v", "1"]);
    d.ffmpeg(
        "song.mp3",
        &[
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=44100:duration=2",
            "-i",
            cover.to_str().unwrap(),
            "-map",
            "0",
            "-map",
            "1",
            "-c:v",
            "copy",
            "-disposition:v",
            "attached_pic",
            "-metadata",
            "title=Ünï tëst",
            "-metadata",
            "artist=Me",
        ],
    )
}

fn title(d: &Dir, path: &Path) -> String {
    let raw = d.probe(path).raw;
    let find = |v: &serde_json::Value| {
        let tags = v["tags"].as_object()?;
        tags.iter().find(|(k, _)| k.eq_ignore_ascii_case("title"))?.1.as_str().map(str::to_string)
    };
    find(&raw["format"]).or_else(|| find(&raw["streams"][0])).unwrap_or_default()
}

#[test]
fn convert_keeps_tags_and_cover() {
    let d = Dir::new();
    let src = song(&d);
    for (id, codec) in
        [("Mp3", "mp3"), ("M4a", "aac"), ("Wav", "pcm_s16le"), ("Flac", "flac"), ("Ogg", "vorbis")]
    {
        let out = d.one("convert-audio", &src, |o| {
            o.set("format", choice(id)).set("rate", choice("R48"));
        });
        let p = d.probe(&out);
        let a = p.audio.as_ref().unwrap();
        assert_eq!((a.codec.as_str(), a.sample_rate), (codec, 48_000));
        close(p.duration, 2.0, 0.1);
        assert_eq!(title(&d, &out), "Ünï tëst", "{id}");
        assert_eq!(p.has_cover, id != "Wav", "{id}: cover");
        if id == "Ogg" {
            // And back again: tags sit in another place in Ogg files.
            let back = d.one("convert-audio", &out, |_| {});
            assert_eq!(title(&d, &back), "Ünï tëst");
            assert!(d.probe(&back).has_cover);
        }
    }
}

#[test]
fn every_input_type_opens_and_saves() {
    let d = Dir::new();
    for ext in ["mp3", "m4a", "aac", "wav", "flac", "ogg", "opus", "wma", "aiff"] {
        let src = d.tone(&format!("t.{ext}"), 1);
        let out = d.one("change-volume", &src, |_| {});
        assert_eq!(out.extension().unwrap(), ext);
        close(mean_db(&out, 0.1, 0.7) - mean_db(&src, 0.1, 0.7), 6.0, 0.7);
    }
}

#[test]
fn trim_with_fades() {
    let d = Dir::new();
    let src = d.tone("a.wav", 6);
    let out = d.one("trim-audio", &src, |o| {
        o.set("start", Value::Text("1".into())).set("end", Value::Text("0:05".into()));
        o.set("fade_in", Value::Toggle(true)).set("fade_out", Value::Toggle(true));
    });
    close(d.probe(&out).duration, 4.0, 0.02);
    let mid = mean_db(&out, 1.9, 0.2);
    assert!(mean_db(&out, 0.0, 0.2) < mid - 15.0 && mean_db(&out, 3.8, 0.2) < mid - 15.0);
    let plain = d.one("trim-audio", &src, |o| {
        o.set("end", Value::Text("2".into()));
    });
    close(mean_db(&plain, 0.0, 0.2), mid, 0.5);
}

#[test]
fn normalize() {
    let d = Dir::new();
    let quiet = d.ffmpeg(
        "q.flac",
        &["-f", "lavfi", "-i", "sine=frequency=440:sample_rate=44100:duration=5,volume=-20dB"],
    );
    let r = d.run("normalize-audio", Input::files([quiet]), |_| {}).unwrap();
    close(lufs(&r.files[0]), -16.0, 1.0);
    let note = r.note.unwrap();
    assert!(note.contains("before") && note.contains("after"), "{note}");
    assert_eq!(d.probe(&r.files[0]).audio.unwrap().sample_rate, 44_100);
    let silent = d.ffmpeg("s.wav", &["-f", "lavfi", "-i", "anullsrc=d=2"]);
    let e = d.run("normalize-audio", Input::files([silent]), |_| {}).unwrap_err();
    assert!(e.to_string().contains("silent"));
}

#[test]
fn volume_does_not_clip() {
    let d = Dir::new();
    let src = d.tone("a.wav", 2);
    let peak = |limit: bool| {
        let out = d.one("change-volume", &src, |o| {
            o.set("gain", Value::Number(30.0)).set("limit", Value::Toggle(limit));
        });
        let mut top = 0f32;
        workbench_core::preview::pcm(&d.ctx(), &out, (0.5, 1.5), None, |s| {
            top = s.iter().fold(top, |a, b| a.max(b.abs()));
            Ok(())
        })
        .unwrap();
        top
    };
    // Mono spread over two channels plays 3 dB lower, so full scale reads as 0.707 here.
    let (limited, clipped) =
        (peak(true) / std::f32::consts::FRAC_1_SQRT_2, peak(false) / std::f32::consts::FRAC_1_SQRT_2);
    assert!((0.9..0.98).contains(&limited), "{limited}");
    assert!(clipped > 0.99, "{clipped}");
}

#[test]
fn speed_keeps_the_pitch() {
    let d = Dir::new();
    let src = d.tone("a.wav", 3);
    for (speed, want) in [(1.5, 2.0), (4.0, 0.75), (0.25, 12.0)] {
        let out = d.one("speed-audio", &src, |o| {
            o.set("speed", Value::Number(speed));
        });
        close(d.probe(&out).duration, want, 0.12);
        close(pitch(&d, &out, 0.1), 440.0, 20.0);
    }
}

#[test]
fn clean_up_lowers_noise() {
    let d = Dir::new();
    // A tone for two seconds, then only hiss.
    let src = d.ffmpeg(
        "n.wav",
        &[
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=44100:duration=6",
            "-f",
            "lavfi",
            "-i",
            "anoisesrc=a=0.01:r=44100:d=6:s=1",
            "-filter_complex",
            "[0]volume='if(lt(t,3),2,0)':eval=frame[a];[a][1]amix=normalize=0",
        ],
    );
    let out = d.one("clean-audio", &src, |_| {});
    let gap = |f: &Path| mean_db(f, 0.5, 2.0) - mean_db(f, 4.0, 1.5);
    assert!(gap(&out) > gap(&src) + 4.0, "{} vs {}", gap(&out), gap(&src));
    close(lufs(&out), -16.0, 1.5);
}

#[test]
fn merge_with_a_gap() {
    let d = Dir::new();
    let files = [d.tone("a.wav", 1), song(&d), d.tone("c.ogg", 1)];
    for (id, codec) in [("Mp3", "mp3"), ("M4a", "aac"), ("Wav", "pcm_s16le"), ("Flac", "flac")] {
        let r = d.run("merge-audio", Input::files(files.clone()), |o| {
            o.set("format", choice(id)).set("gap", Value::Number(1.5));
        });
        let out = r.unwrap().files[0].clone();
        let p = d.probe(&out);
        close(p.duration, 7.0, 0.15);
        assert_eq!(p.audio.unwrap().codec, codec);
        assert!(mean_db(&out, 1.2, 1.0) < -60.0);
    }
    let r = d.run("merge-audio", Input::files(files), |_| {}).unwrap();
    close(d.probe(&r.files[0]).duration, 4.0, 0.15);
}

#[test]
fn a_video_without_sound_is_refused_in_plain_words() {
    let d = Dir::new();
    let bad = d.0.join("x.mp3");
    std::fs::write(&bad, vec![7u8; 4000]).unwrap();
    let e = d.run("convert-audio", Input::files([bad]), |_| {}).unwrap_err();
    assert!(e.to_string().contains("x.mp3"));
}

/// ffmpeg's default AAC method hangs on this. See `ffmpeg::AAC`.
#[test]
fn aac_after_silence_finishes() {
    let d = Dir::new();
    let src = d.ffmpeg(
        "s.wav",
        &[
            "-f",
            "lavfi",
            "-i",
            "anullsrc=r=44100:cl=mono:d=1",
            "-f",
            "lavfi",
            "-i",
            "sine=duration=2",
            "-filter_complex",
            "[0][1]concat=n=2:v=0:a=1",
        ],
    );
    let out = d.one("convert-audio", &src, |o| {
        o.set("format", choice("M4a"));
    });
    close(d.probe(&out).duration, 3.0, 0.1);
}
