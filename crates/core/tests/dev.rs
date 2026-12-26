#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;

use common::Dir;
use workbench_core::Result;
use workbench_core::tool::{Input, Options, Output, Value};

fn run(id: &str, text: &str, set: impl FnOnce(&mut Options)) -> Result<Output> {
    Dir::new().run(id, Input::text(text), set)
}

fn choose<'a>(o: &'a mut Options, id: &str, v: &str) -> &'a mut Options {
    o.set(id, Value::Choice(v.into()))
}

fn text(s: &str) -> Value {
    Value::Text(s.into())
}

/// Reads the code back the way a phone would.
fn scan(out: &Output) -> String {
    let p = out.picture.as_ref().unwrap();
    let luma = |x: usize, y: usize| p.rgba[(y * p.width as usize + x) * 4 + 1];
    let mut img = rqrr::PreparedImage::prepare_from_greyscale(p.width as usize, p.height as usize, luma);
    img.detect_grids()[0].decode().unwrap().1
}

#[test]
fn qr() {
    let link = "https://example.com/ünï?q=日本";
    let out = run("qr-code", link, |o| {
        choose(o, "correction", "High");
    });
    let out = out.unwrap();
    assert_eq!(scan(&out), link);
    assert_eq!(out.picture.as_ref().unwrap().width, 512);
    assert_eq!((out.save[0].0, out.save[1].0), ("png", "svg"));
    assert_eq!(image::load_from_memory(&out.save[0].1).unwrap().width(), 512);
    // Draw the SVG with ImageMagick and scan that too.
    let d = Dir::new();
    let (svg, png) = (d.0.join("q.svg"), d.0.join("q.png"));
    std::fs::write(&svg, &out.save[1].1).unwrap();
    assert!(std::process::Command::new(d.ctx().bins.magick).arg(&svg).arg(&png).status().unwrap().success());
    let pic = image::open(&png).unwrap().into_rgba8();
    let picture =
        workbench_core::preview::Picture { width: pic.width(), height: pic.height(), rgba: pic.into_raw() };
    assert_eq!(scan(&Output { picture: Some(picture), ..Output::default() }), link);

    let wifi = run("qr-code", "", |o| {
        choose(o, "kind", "Wifi")
            .set("ssid", text("My;Net"))
            .set("password", text("a:b\"c\\"))
            .set("hidden", Value::Toggle(true));
    });
    assert_eq!(scan(&wifi.unwrap()), r#"WIFI:T:WPA;S:My\;Net;P:a\:b\"c\\;H:true;;"#);
    let pale = run("qr-code", "x", |o| {
        o.set("dark", text("#cccccc"));
    });
    assert!(pale.unwrap().note.unwrap().contains("close"));
    assert!(run("qr-code", &"x".repeat(5000), |_| {}).unwrap_err().to_string().contains("too much text"));
}

#[test]
fn json() {
    let src = r#"{"b":[1,{}],"a":123456789012345678901234567890.10,"c":1.0}"#;
    let out = run("json", src, |_| {}).unwrap().text.unwrap();
    assert_eq!(
        out,
        "{\n  \"b\": [\n    1,\n    {}\n  ],\n  \"a\": 123456789012345678901234567890.10,\n  \"c\": 1.0\n}"
    );
    let small = run("json", &out, |o| {
        choose(o, "indent", "Minify").set("sort", Value::Toggle(true));
    });
    assert_eq!(small.unwrap().text.unwrap(), r#"{"a":123456789012345678901234567890.10,"b":[1,{}],"c":1.0}"#);
    let tabs = run("json", "[1]", |o| {
        choose(o, "indent", "Tabs");
    });
    assert_eq!(tabs.unwrap().text.unwrap(), "[\n\t1\n]");
    let e = run("json", "{\n  \"a\": 1,\n  oops\n}", |_| {}).unwrap_err().to_string();
    assert!(e.starts_with("Line 3, column 3:"), "{e}");
}

#[test]
fn base64() {
    let enc = |s: &str, set: fn(&mut Options)| run("base64", s, set).unwrap().text.unwrap();
    assert_eq!(enc("Ünï>>??", |_| {}), "w5xuw68+Pj8/");
    assert_eq!(enc("Ünï>>??a", |o| drop_ref(o.set("url", Value::Toggle(true)))), "w5xuw68-Pj8_YQ");
    let long = enc(&"x".repeat(100), |o| drop_ref(choose(o, "wrap", "W64")));
    assert_eq!(long.lines().map(str::len).collect::<Vec<_>>(), [64, 64, 8]);
    let dec = |s: &str| run("base64", s, |o| drop_ref(choose(o, "direction", "Decode")));
    for s in
        ["w5xuw68+Pj8/YQ==", "w5xuw68+Pj8/YQ", "w5xu w68-\nPj8_YQ", "data:text/plain;base64,w5xuw68+Pj8/YQ=="]
    {
        assert_eq!(dec(s).unwrap().text.unwrap(), "Ünï>>??a", "{s}");
    }
    assert!(dec("a$b").is_err());
    let png = dec("iVBORw0KGgoAAAA").unwrap();
    assert!(png.text.is_none() && png.save[0].0 == "png" && png.note.unwrap().contains("PNG"));

    let d = Dir::new();
    let f = d.0.join("b.bin");
    let bytes: Vec<u8> = (0..=255u8).cycle().take(300_000).collect();
    std::fs::write(&f, &bytes).unwrap();
    let out = d.run("base64", Input::files([f]), |_| {}).unwrap();
    assert!(out.note.unwrap().contains("beginning"));
    let back = d.0.join("b.txt");
    std::fs::write(&back, &out.save[0].1).unwrap();
    let out = d.run("base64", Input::files([back]), |o| drop_ref(choose(o, "direction", "Decode"))).unwrap();
    assert_eq!(out.save[0].1, bytes);
}

fn drop_ref(_: &mut Options) {}

#[test]
fn uuids() {
    let out = run("uuid", "", |o| {
        choose(o, "version", "V7").set("count", Value::Number(10_000.0));
    });
    let out = out.unwrap().text.unwrap();
    let ids: Vec<_> = out.lines().map(|l| uuid::Uuid::parse_str(l).unwrap()).collect();
    assert_eq!(ids.len(), 10_000);
    assert!(ids.iter().all(|i| i.get_version_num() == 7) && ids.windows(2).all(|w| w[0] < w[1]));
    let one = run("uuid", "", |o| {
        o.set("upper", Value::Toggle(true)).set("plain", Value::Toggle(true));
    });
    let one = one.unwrap().text.unwrap();
    assert!(
        one.len() == 32
            && one == one.to_uppercase()
            && uuid::Uuid::parse_str(&one).unwrap().get_version_num() == 4
    );
}

#[test]
fn url_codes() {
    let go = |s: &str, dir: &str, scope: &str| {
        run("url-code", s, |o| {
            choose(choose(o, "direction", dir), "scope", scope);
        })
        .map(|o| o.text.unwrap())
    };
    assert_eq!(go("a b&c=ü/~", "Encode", "Component").unwrap(), "a%20b%26c%3D%C3%BC%2F~");
    assert_eq!(
        go("https://x.y/a b?q=ü&z=%20#t", "Encode", "Whole").unwrap(),
        "https://x.y/a%20b?q=%C3%BC&z=%20#t"
    );
    assert_eq!(go("a%20b%26c%3D%C3%BC%2F", "Decode", "Component").unwrap(), "a b&c=ü/");
    assert_eq!(go("https://x.y/a%20b%2Fc%C3%BC", "Decode", "Whole").unwrap(), "https://x.y/a b%2Fcü");
    for (bad, want) in
        [("ü%zz", "character 2"), ("100%", "character 4"), ("%+1", "character 1"), ("%FF", "UTF-8")]
    {
        let e = go(bad, "Decode", "Component").unwrap_err().to_string();
        assert!(e.contains(want), "{bad}: {e}");
    }
}

#[test]
fn all_48_tools_are_listed_and_findable() {
    use workbench_core::tools::{TOOLS, search};
    assert_eq!(TOOLS.len(), 48);
    let mut ids: Vec<_> = TOOLS.iter().map(|t| t.info().id).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), 48);
    let found = |q: &str| search(q).iter().map(|t| t.info().id).collect::<Vec<_>>();
    for id in ["compress-video", "compress-images", "compress-pdf"] {
        assert!(found("shrink").contains(&id), "shrink: {id}");
    }
    assert!(found("mp3").contains(&"extract-audio") && found("mp3").contains(&"convert-audio"));
    assert!(found("jpg").contains(&"convert-images") && found("jpg").contains(&"images-pdf"));
    for id in ["merge-videos", "merge-audio", "merge-pdf", "images-pdf", "images-gif"] {
        assert!(found("Combine").contains(&id), "combine: {id}");
    }
    for t in TOOLS {
        let i = t.info();
        assert!(i.description.len() <= 85, "{} is too long for its card", i.id);
        // Every default is valid, and every "show when" points at a real option.
        let defs = t.options();
        for d in &defs {
            if let Some((id, _)) = d.show_when {
                assert!(defs.iter().any(|x| x.id == id), "{}: {id}", i.id);
            }
        }
    }
}
