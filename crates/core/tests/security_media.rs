#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;

use common::Dir;
use workbench_core::preview;
use workbench_core::probe::probe;
use workbench_core::tools::audio_ext;
use workbench_core::tools::video::MEDIA_EXT;

/// Both point to a real clip next to them, so ffmpeg would open them happily if allowed to.
#[test]
fn disguised_playlists_are_refused() {
    let d = Dir::new();
    let v = "testsrc2=size=320x240:rate=25:duration=1";
    let fragments = "frag_keyframe+empty_moov";
    d.ffmpeg("real.mp4", &["-f", "lavfi", "-i", v, "-pix_fmt", "yuv420p", "-movflags", fragments]);
    let dash = r#"<?xml version="1.0"?>
<MPD xmlns="urn:mpeg:dash:schema:mpd:2011" type="static" mediaPresentationDuration="PT1S"
 profiles="urn:mpeg:dash:profile:isoff-on-demand:2011" minBufferTime="PT1S"><Period>
<AdaptationSet mimeType="video/mp4"><Representation id="0" bandwidth="1" width="320" height="240">
<BaseURL>real.mp4</BaseURL><SegmentBase indexRange="0-0"/></Representation></AdaptationSet>
</Period></MPD>"#;
    for (name, text) in [("dash.mp4", dash), ("concat.mp4", "ffconcat version 1.0\nfile real.mp4\n")] {
        let file = d.0.join(name);
        std::fs::write(&file, text).unwrap();
        let probed = probe(&d.ctx(), &file).map(|p| p.format).map_err(|e| e.to_string());
        let message = format!("{name} could not be read. It may be damaged or not a media file.");
        let shown = preview::frame(&d.ctx(), &file, 0.0, (64, 48)).is_ok();
        assert_eq!((probed, shown), (Err(message), false));
    }
}

#[test]
fn every_accepted_extension_opens() {
    let d = Dir::new();
    let clip = d.video("clip.mp4", "320x240", 1);
    let clip = clip.to_str().unwrap();
    for ext in MEDIA_EXT {
        let name = format!("file.{ext}");
        let file = match ext {
            "3gp" => d.ffmpeg(&name, &["-i", clip, "-c", "copy"]),
            _ if audio_ext(name.as_ref()) => d.tone(&name, 1),
            _ => d.video(&name, "320x240", 2),
        };
        let p = d.probe(&file);
        assert!(p.audio.is_some(), "{name}");
        if p.video.is_some() {
            preview::frame(&d.ctx(), &file, 0.0, (64, 48)).unwrap();
        }
    }
    // Common mix-ups of content and extension.
    for (name, format) in [("adts.m4a", "adts"), ("mp3.wav", "mp3"), ("w64.wav", "w64"), ("ts.mpg", "mpegts")]
    {
        d.probe(&d.ffmpeg(name, &["-i", clip, "-map", "0:a", "-f", format]));
    }
}
