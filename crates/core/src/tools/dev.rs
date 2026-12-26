//! Developer tools.

use std::fs::File;
use std::io::Read;

use base64::Engine as _;
use sha2::digest::DynDigest;

use crate::choices;
use crate::ctx::Ctx;
use crate::error::{Error, Result};
use crate::tool::{
    Category, Input, InputKind, Kind, OptionDef, Options, Output, Preview, Tool, ToolInfo, parse_color,
};
use crate::tools::name;

choices!(Algorithm {
    Md5 = "MD5",
    Sha1 = "SHA-1",
    Sha256 = "SHA-256",
    Sha384 = "SHA-384",
    Sha512 = "SHA-512",
});

pub struct HashFiles;

pub fn hash_reader(
    alg: Algorithm,
    mut r: impl Read,
    mut read: impl FnMut(u64) -> Result<()>,
) -> Result<String> {
    let mut h: Box<dyn DynDigest> = match alg {
        Algorithm::Md5 => Box::new(md5::Md5::default()),
        Algorithm::Sha1 => Box::new(sha1::Sha1::default()),
        Algorithm::Sha256 => Box::new(sha2::Sha256::default()),
        Algorithm::Sha384 => Box::new(sha2::Sha384::default()),
        Algorithm::Sha512 => Box::new(sha2::Sha512::default()),
    };
    let mut buf = vec![0; 1 << 20];
    let mut total = 0;
    loop {
        let n = r.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        total += n as u64;
        read(total)?;
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Accepts what people paste: spaces, upper case, "sha256:" and "hash  file name".
fn clean_hash(s: &str) -> String {
    let s = s.trim();
    let s = s.split_once(':').map_or(s, |(_, h)| h.trim());
    s.split_whitespace().next().unwrap_or_default().to_lowercase()
}

impl Tool for HashFiles {
    fn info(&self) -> &ToolInfo {
        &ToolInfo {
            id: "hash",
            name: "Hash Files",
            description: "Get the checksum of files or text, and compare it with one you were given.",
            category: Category::Developer,
            icon: "\u{E928}",
            keywords: &["checksum", "md5", "sha1", "sha256", "sha512", "verify", "digest", "integrity"],
            extensions: &[],
            input: InputKind::Text { files: true },
            preview: Preview::None,
        }
    }

    fn options(&self) -> Vec<OptionDef> {
        vec![
            OptionDef::choice("algorithm", "Algorithm", Algorithm::Sha256),
            OptionDef::text("expected", "Expected hash", "Paste a hash to compare"),
        ]
    }

    fn run(&self, input: &Input, o: &Options, ctx: &Ctx) -> Result<Output> {
        let alg = o.choice::<Algorithm>("algorithm");
        let (hash, label) = match input.files.first() {
            Some(path) => {
                let file = File::open(path)?;
                let size = file.metadata()?.len().max(1);
                let hash = hash_reader(alg, file, |n| {
                    ctx.progress((n as f64 / size as f64) as f32, "");
                    ctx.check()
                })?;
                (hash, format!("  {}", name(path)))
            }
            None => (hash_reader(alg, input.text.as_bytes(), |_| ctx.check())?, String::new()),
        };
        let expected = clean_hash(o.text("expected"));
        let out = Output::text(format!("{hash}{label}"));
        Ok(match expected.as_str() {
            "" => out,
            e if e == hash => out.note("Match: this is the expected hash."),
            e if e.len() != hash.len() => {
                out.note("No match: the expected hash has a different length. Check the algorithm.")
            }
            _ => out.note("No match: the content differs from what the hash was made for."),
        })
    }
}

/// Kept here so the Base64 tool and data links share one decoder.
pub fn decode_base64(text: &str) -> Result<Vec<u8>> {
    let body = match text.trim().strip_prefix("data:") {
        Some(rest) => rest.split_once(',').map_or(rest, |(_, b)| b),
        None => text,
    };
    let mut s: String = body.chars().filter(|c| !c.is_whitespace()).collect();
    s = s.replace('-', "+").replace('_', "/");
    let s = s.trim_end_matches('=');
    base64::engine::general_purpose::STANDARD_NO_PAD
        .decode(s)
        .map_err(|e| Error::with("This is not valid Base64. Check that the whole text was pasted.", e))
}

const fn text_tool(
    id: &'static str,
    name: &'static str,
    icon: &'static str,
    description: &'static str,
    keywords: &'static [&'static str],
) -> ToolInfo {
    ToolInfo::new(id, name, Category::Developer, icon, &[], description, keywords)
        .input(InputKind::Text { files: false })
}

// ---- QR ----

choices!(QrKind { Text = "Link or text", Wifi = "Wi-Fi" });
choices!(Security { Wpa = "WPA / WPA2 / WPA3", Wep = "WEP", Open = "No password" });
choices!(Correction { Low = "Low (7%)", Medium = "Medium (15%)", Quartile = "Good (25%)", High = "High (30%)" });

pub struct Qr;

/// What the code holds.
fn qr_text(input: &Input, o: &Options) -> String {
    if o.choice::<QrKind>("kind") == QrKind::Text {
        return input.text.trim().to_string();
    }
    let esc = |s: &str| {
        let mut out = String::new();
        for c in s.chars() {
            if matches!(c, '\\' | ';' | ',' | ':' | '"') {
                out.push('\\');
            }
            out.push(c);
        }
        out
    };
    let ssid = o.text("ssid");
    if ssid.is_empty() {
        return String::new();
    }
    let hidden = if o.on("hidden") { "H:true;" } else { "" };
    match o.choice("security") {
        Security::Open => format!("WIFI:T:nopass;S:{};{hidden};", esc(ssid)),
        s => {
            let kind = if s == Security::Wep { "WEP" } else { "WPA" };
            format!("WIFI:T:{kind};S:{};P:{};{hidden};", esc(ssid), esc(o.text("password")))
        }
    }
}

fn luminance(c: [u8; 3]) -> f64 {
    let f = |v: u8| {
        let v = f64::from(v) / 255.0;
        if v <= 0.039_28 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * f(c[0]) + 0.7152 * f(c[1]) + 0.0722 * f(c[2])
}

impl Tool for Qr {
    fn info(&self) -> &ToolInfo {
        const I: ToolInfo = text_tool(
            "qr-code",
            "QR Code",
            "\u{ED14}",
            "Make a QR code for a link, a text or your Wi-Fi.",
            &["barcode", "wifi", "link", "scan", "generate", "svg"],
        )
        .preview(Preview::Qr);
        &I
    }

    fn options(&self) -> Vec<OptionDef> {
        vec![
            OptionDef::choice("kind", "Content", QrKind::Text),
            OptionDef::text("ssid", "Network name", "").when("kind", &["Wifi"]),
            OptionDef::choice("security", "Security", Security::Wpa).when("kind", &["Wifi"]),
            OptionDef::new("password", "Network password", Kind::Password).when("kind", &["Wifi"]),
            OptionDef::toggle("hidden", "Hidden network", false).when("kind", &["Wifi"]),
            OptionDef::new("dark", "Code colour", Kind::Color("#000000")),
            OptionDef::new("light", "Background", Kind::Color("#ffffff")),
            OptionDef::number("size", "Size", (64.0, 4096.0, 16.0), 512.0, "px"),
            OptionDef::choice("correction", "Error correction", Correction::Medium)
                .help("Higher still scans when part of the code is covered."),
        ]
    }

    fn validate(&self, _: &Input, o: &Options) -> std::result::Result<(), String> {
        crate::tools::images::check_color(o.text("dark"))?;
        crate::tools::images::check_color(o.text("light"))
    }

    fn run(&self, input: &Input, o: &Options, _: &Ctx) -> Result<Output> {
        let text = qr_text(input, o);
        if text.is_empty() {
            return Ok(Output::default().note("Type a link or text, or a network name for Wi-Fi."));
        }
        let level = match o.choice("correction") {
            Correction::Low => qrcode::EcLevel::L,
            Correction::Medium => qrcode::EcLevel::M,
            Correction::Quartile => qrcode::EcLevel::Q,
            Correction::High => qrcode::EcLevel::H,
        };
        let code = qrcode::QrCode::with_error_correction_level(&text, level).map_err(|e| {
            Error::with("This is too much text for one QR code. Shorten it or lower the error correction.", e)
        })?;
        let n = code.width();
        let cells = code.to_colors();
        let on = |x: usize, y: usize| cells[y * n + x] == qrcode::Color::Dark;
        let (dark, light) = (
            parse_color(o.text("dark")).unwrap_or_default(),
            parse_color(o.text("light")).unwrap_or([255; 3]),
        );

        // Whole pixels per module keep the edges sharp; the rest becomes margin.
        let size = o.number("size") as usize;
        let scale = (size / (n + 8)).max(1);
        let size = size.max(n + 8);
        let edge = (size - n * scale) / 2;
        let mut rgba = Vec::with_capacity(size * size * 4);
        for y in 0..size {
            for x in 0..size {
                let inside = |v: usize| v.checked_sub(edge).map(|v| v / scale).filter(|v| *v < n);
                let is_on = matches!((inside(x), inside(y)), (Some(x), Some(y)) if on(x, y));
                let c = if is_on { dark } else { light };
                rgba.extend([c[0], c[1], c[2], 255]);
            }
        }
        let side = size as u32;
        let mut png = Vec::new();
        image::ImageEncoder::write_image(
            image::codecs::png::PngEncoder::new(&mut png),
            &rgba,
            side,
            side,
            image::ExtendedColorType::Rgba8,
        )
        .map_err(|e| Error::with("The picture could not be made.", e))?;

        let hex = |c: [u8; 3]| format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2]);
        let mut path = String::new();
        for y in 0..n {
            for x in (0..n).filter(|x| on(*x, y)) {
                path += &format!("M{} {}h1v1h-1z", x + 4, y + 4);
            }
        }
        let svg = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{size}\" height=\"{size}\" viewBox=\"0 0 {m} {m}\" shape-rendering=\"crispEdges\"><rect width=\"{m}\" height=\"{m}\" fill=\"{}\"/><path d=\"{path}\" fill=\"{}\"/></svg>",
            hex(light),
            hex(dark),
            m = n + 8
        );
        let (a, b) = (luminance(light), luminance(dark));
        let out = Output {
            picture: Some(crate::preview::Picture { width: side, height: side, rgba }),
            save: vec![("png", png), ("svg", svg.into_bytes())],
            ..Output::default()
        };
        Ok(if a < b {
            out.note("The background is darker than the code. Many phones cannot scan that.")
        } else if (a + 0.05) / (b + 0.05) < 3.0 {
            out.note("The two colours are close. Some phones may not be able to scan this.")
        } else {
            out
        })
    }
}

// ---- JSON ----

choices!(Indent { Two = "2 spaces", Four = "4 spaces", Tabs = "Tabs", Minify = "Minify" });

pub struct Json;

fn sorted(v: serde_json::Value) -> serde_json::Value {
    use serde_json::Value;
    match v {
        Value::Object(map) => {
            let mut all: Vec<_> = map.into_iter().map(|(k, v)| (k, sorted(v))).collect();
            all.sort_by(|a, b| a.0.cmp(&b.0));
            Value::Object(all.into_iter().collect())
        }
        Value::Array(list) => Value::Array(list.into_iter().map(sorted).collect()),
        v => v,
    }
}

impl Tool for Json {
    fn info(&self) -> &ToolInfo {
        const I: ToolInfo = {
            let mut i = text_tool(
                "json",
                "JSON Formatter",
                "\u{E943}",
                "Make JSON readable or compact, and find mistakes in it.",
                &["pretty", "beautify", "minify", "validate", "indent", "lint"],
            );
            i.extensions = &["json"];
            i
        };
        &I
    }

    fn options(&self) -> Vec<OptionDef> {
        vec![
            OptionDef::choice("indent", "Indent", Indent::Two),
            OptionDef::toggle("sort", "Sort keys", false),
        ]
    }

    fn run(&self, input: &Input, o: &Options, _: &Ctx) -> Result<Output> {
        // shortcut: when a key appears twice in one object only the last is kept, as in browsers.
        let text = input.text.trim_start_matches('\u{FEFF}');
        let mut v: serde_json::Value = serde_json::from_str(text).map_err(|e| {
            let what = e.to_string();
            let what = what.split(" at line ").next().unwrap_or_default().to_string();
            Error::msg(format!("Line {}, column {}: {what}", e.line(), e.column()))
        })?;
        if o.on("sort") {
            v = sorted(v);
        }
        let indent: &[u8] = match o.choice("indent") {
            Indent::Two => b"  ",
            Indent::Four => b"    ",
            Indent::Tabs => b"\t",
            Indent::Minify => return Ok(json_output(v.to_string())),
        };
        let mut out = Vec::new();
        let style = serde_json::ser::PrettyFormatter::with_indent(indent);
        serde::Serialize::serialize(&v, &mut serde_json::Serializer::with_formatter(&mut out, style))
            .map_err(|e| Error::with("The JSON could not be written.", e))?;
        Ok(json_output(String::from_utf8_lossy(&out).into_owned()))
    }
}

fn json_output(text: String) -> Output {
    Output { save: vec![("json", text.clone().into_bytes())], ..Output::text(text) }
}

// ---- Base64 ----

choices!(Direction { Encode = "Encode", Decode = "Decode" });
choices!(Wrap { None = "No line breaks", W64 = "Every 64 characters", W76 = "Every 76 characters" });

pub struct Base64;

/// The text pane gets slow with very long text.
const SHOW: usize = 200_000;

fn shown(text: String, ext: &'static str) -> Output {
    if text.len() <= SHOW {
        return Output { save: vec![(ext, text.clone().into_bytes())], ..Output::text(text) };
    }
    let mut cut = SHOW;
    while !text.is_char_boundary(cut) {
        cut -= 1;
    }
    let out = Output { save: vec![(ext, text.clone().into_bytes())], ..Output::text(&text[..cut]) };
    out.note("Only the beginning is shown. Save has all of it.")
}

fn sniff(data: &[u8]) -> &'static str {
    match data {
        [0x89, b'P', b'N', b'G', ..] => "png",
        [0xFF, 0xD8, 0xFF, ..] => "jpg",
        [b'G', b'I', b'F', b'8', ..] => "gif",
        [b'%', b'P', b'D', b'F', ..] => "pdf",
        [b'P', b'K', 3, 4, ..] => "zip",
        _ => "bin",
    }
}

impl Tool for Base64 {
    fn info(&self) -> &ToolInfo {
        const I: ToolInfo = text_tool(
            "base64",
            "Base64",
            "\u{E8C1}",
            "Turn text or files into Base64, and back.",
            &["encode", "decode", "data url", "convert", "binary"],
        )
        .input(InputKind::Text { files: true });
        &I
    }

    fn options(&self) -> Vec<OptionDef> {
        vec![
            OptionDef::choice("direction", "Direction", Direction::Encode),
            OptionDef::toggle("url", "URL-safe", false)
                .help("Uses - and _ and leaves out the = at the end.")
                .when("direction", &["Encode"]),
            OptionDef::choice("wrap", "Line breaks", Wrap::None).when("direction", &["Encode"]),
        ]
    }

    fn run(&self, input: &Input, o: &Options, _: &Ctx) -> Result<Output> {
        let data = match input.files.first() {
            // shortcut: works in memory, move to streaming if files over 500 MB are ever needed.
            Some(f) if std::fs::metadata(f)?.len() > 500 << 20 => {
                return Err(Error::msg("This file is too large for Base64. The limit is 500 MB."));
            }
            Some(f) => std::fs::read(f)?,
            None => input.text.clone().into_bytes(),
        };
        if o.choice::<Direction>("direction") == Direction::Decode {
            let data = decode_base64(&String::from_utf8_lossy(&data))?;
            return Ok(match String::from_utf8(data) {
                Ok(text) if !text.contains('\0') => shown(text, "txt"),
                other => {
                    let data = other.map_or_else(|e| e.into_bytes(), String::into_bytes);
                    let size = crate::tool::format_size(data.len() as u64);
                    let kind = sniff(&data);
                    let what = if kind == "bin" {
                        "a file".into()
                    } else {
                        format!("a {} file", kind.to_uppercase())
                    };
                    let note = format!("This is {what} of {size}, not text. Use Save to keep it.");
                    Output { save: vec![(kind, data)], ..Output::default() }.note(note)
                }
            });
        }
        use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
        let text = if o.on("url") { URL_SAFE_NO_PAD.encode(&data) } else { STANDARD.encode(&data) };
        let width = match o.choice("wrap") {
            Wrap::None => return Ok(shown(text, "txt")),
            Wrap::W64 => 64,
            Wrap::W76 => 76,
        };
        // Base64 is plain ASCII, so any byte is a safe place to cut.
        let lines: Vec<_> = text.as_bytes().chunks(width).map(String::from_utf8_lossy).collect();
        Ok(shown(lines.join("\r\n"), "txt"))
    }
}

// ---- UUID ----

choices!(Version { V4 = "Version 4 (random)", V7 = "Version 7 (sorted by time)" });

pub struct Uuids;

impl Tool for Uuids {
    fn info(&self) -> &ToolInfo {
        const I: ToolInfo = text_tool(
            "uuid",
            "UUID Generator",
            "\u{E8EC}",
            "Make one or thousands of unique ids.",
            &["guid", "unique", "random", "id", "generate", "v4", "v7"],
        )
        .input(InputKind::Generate);
        &I
    }

    fn options(&self) -> Vec<OptionDef> {
        vec![
            OptionDef::choice("version", "Version", Version::V4),
            OptionDef::number("count", "How many", (1.0, 10_000.0, 1.0), 1.0, ""),
            OptionDef::toggle("upper", "Upper case", false),
            OptionDef::toggle("plain", "Without hyphens", false),
        ]
    }

    fn run(&self, _: &Input, o: &Options, _: &Ctx) -> Result<Output> {
        let one = |_| {
            let id = if o.choice::<Version>("version") == Version::V4 {
                uuid::Uuid::new_v4()
            } else {
                uuid::Uuid::now_v7()
            };
            let s = if o.on("plain") { id.simple().to_string() } else { id.to_string() };
            if o.on("upper") { s.to_uppercase() } else { s }
        };
        let list: Vec<String> = (0..o.number("count") as u32).map(one).collect();
        let text = list.join("\r\n");
        // All of them, even 10,000: this text is short enough.
        Ok(Output { save: vec![("txt", text.clone().into_bytes())], ..Output::text(text) })
    }
}

// ---- URL ----

choices!(Scope { Component = "Component", Whole = "Whole URL" });

pub struct UrlCode;

const RESERVED: &[u8] = b":/?#[]@!$&'()*+,;=";

fn url_encode(text: &str, scope: Scope) -> String {
    use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
    const PART: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.').remove(b'~');
    if scope == Scope::Component {
        return utf8_percent_encode(text, PART).to_string();
    }
    let b = text.as_bytes();
    let mut out = String::new();
    for (i, c) in text.char_indices() {
        let escaped = c == '%' && b.get(i + 1..i + 3).is_some_and(|h| h.iter().all(u8::is_ascii_hexdigit));
        if escaped || (c.is_ascii() && RESERVED.contains(&(c as u8))) {
            out.push(c); // already part of the URL's structure
        } else {
            out.extend(utf8_percent_encode(c.encode_utf8(&mut [0; 4]), PART));
        }
    }
    out
}

fn url_decode(text: &str, scope: Scope) -> Result<String> {
    let b = text.as_bytes();
    let (mut out, mut i) = (Vec::with_capacity(b.len()), 0);
    while i < b.len() {
        if b[i] != b'%' {
            out.push(b[i]);
            i += 1;
            continue;
        }
        let hex = b
            .get(i + 1..i + 3)
            .and_then(|h| std::str::from_utf8(h).ok())
            .filter(|h| h.bytes().all(|c| c.is_ascii_hexdigit()));
        let Some(byte) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) else {
            let at = text[..i].chars().count() + 1;
            let bad: String = text[i..].chars().take(3).collect();
            return Err(Error::msg(format!(
                "\"{bad}\" at character {at} is not a valid code. A % needs two hex digits after it."
            )));
        };
        if scope == Scope::Whole && (RESERVED.contains(&byte) || byte == b'%') {
            out.extend_from_slice(&b[i..i + 3]); // decoding these would change what the URL means
        } else {
            out.push(byte);
        }
        i += 3;
    }
    String::from_utf8(out).map_err(|e| Error::with("The codes do not form valid text (UTF-8).", e))
}

impl Tool for UrlCode {
    fn info(&self) -> &ToolInfo {
        const I: ToolInfo = text_tool(
            "url-code",
            "URL Encode / Decode",
            "\u{E71B}",
            "Make text safe for links, or read encoded links.",
            &["percent", "escape", "unescape", "uri", "query", "link"],
        );
        &I
    }

    fn options(&self) -> Vec<OptionDef> {
        vec![
            OptionDef::choice("direction", "Direction", Direction::Encode),
            OptionDef::choice("scope", "Treat the text as", Scope::Component)
                .help("Whole URL keeps characters such as / ? & that hold a link together."),
        ]
    }

    fn run(&self, input: &Input, o: &Options, _: &Ctx) -> Result<Output> {
        let scope = o.choice("scope");
        Ok(Output::text(match o.choice("direction") {
            Direction::Encode => url_encode(&input.text, scope),
            Direction::Decode => url_decode(&input.text, scope)?,
        }))
    }
}
