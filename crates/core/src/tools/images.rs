//! Image tools. ImageMagick gets the picture on stdin and answers on stdout, because it reads
//! characters such as % and [ in file names as commands.

use std::path::{Path, PathBuf};
use std::process::Command;

use image::{DynamicImage, ImageDecoder, ImageReader};

use crate::choices;
use crate::ctx::Ctx;
use crate::error::{Error, Result};
use crate::output::Pending;
use crate::preview::{Picture, fit};
use crate::process;
use crate::tool::{
    Category, Input, InputKind, Kind, OptionDef, Options, Output, Preview, Tool, ToolInfo, parse_color,
};
use crate::tools::name;
use crate::win;

pub const EXT: &[&str] = &["jpg", "jpeg", "png", "webp", "bmp", "tiff", "tif", "gif", "heic", "avif"];

const fn info(
    id: &'static str,
    name: &'static str,
    icon: &'static str,
    description: &'static str,
    keywords: &'static [&'static str],
) -> ToolInfo {
    ToolInfo::new(id, name, Category::Images, icon, EXT, description, keywords)
}

// ---- ImageMagick ----

/// The largest phone cameras make 200 megapixels, which already take 2.4 GB in ImageMagick.
const MAX_PIXELS: u64 = 200_000_000;
/// All frames of an animation together. A tiny GIF can hold hundreds of huge ones.
const MAX_FILM: u64 = 500_000_000;

/// Whether the first bytes are those of an accepted type. ImageMagick knows hundreds more, and
/// starts other programs for some of them.
fn is_picture(data: &[u8]) -> bool {
    let has =
        |at: usize, want: &[&[u8]]| want.iter().any(|w| data.get(at..).is_some_and(|d| d.starts_with(w)));
    has(0, &[b"\xFF\xD8\xFF", b"\x89PNG\r\n\x1A\n", b"GIF87a", b"GIF89a", b"BM"])
        || has(0, &[b"II*\0", b"MM\0*", b"II+\0", b"MM\0+"]) // TIFF
        || has(0, &[b"RIFF"]) && has(8, &[b"WEBP"])
        || has(4, &[b"ftyphe", b"ftypmif1", b"ftypmsf1", b"ftypavif", b"ftypavis"]) // HEIC and AVIF
}

/// Runs `magick <input> <args> <format>:-` and returns the new picture.
fn magick(ctx: &Ctx, input: &str, data: &[u8], args: &[&str], format: &str) -> Result<Vec<u8>> {
    if !is_picture(data) {
        return Err(Error::with(
            "This file is not a picture, although its name says so.",
            "The first bytes are not those of a JPG, PNG, WebP, BMP, TIFF, GIF, HEIC or AVIF file.",
        ));
    }
    // Large pictures are worked on in files here, which would stay behind after Cancel.
    let work = tempdir()?;
    let mut c = Command::new(&ctx.bins.magick);
    c.env("MAGICK_TEMPORARY_PATH", &work.0);
    c.arg(input).args(args).arg(format!("{format}:-"));
    let out = process::run(ctx, &mut c, Some(data.to_vec()))?;
    if out.stderr.contains("resources exhausted") {
        return Err(Error::with("This picture is too large to work on.", out.stderr.trim()));
    }
    if !out.ok() || out.stdout.is_empty() {
        return Err(Error::with(
            "This picture could not be processed. It may be damaged or use an unusual format.",
            out.stderr.trim(),
        ));
    }
    Ok(out.stdout)
}

/// Facts about a picture, with the size as it is seen.
struct Meta {
    format: String,
    width: u32,
    height: u32,
    frames: u32,
    cmyk: bool,
    icc: bool,
}

/// One opened picture.
struct Source {
    data: Vec<u8>,
    meta: Meta,
}

impl Source {
    fn open(ctx: &Ctx, path: &Path) -> Result<Self> {
        let data = std::fs::read(path)?;
        // -ping reads the header only, so the size is still the one before rotation.
        const ASK: &[&str] = &["-format", "%m|%w|%h|%n|%[colorspace]|%[profile:icc]|%[orientation]|%W|%H\n"];
        let text = magick(ctx, "-ping", &data, &[&["-"], ASK].concat(), "info").map_err(|e| {
            let details = e.details().to_string();
            let why = if details.contains("list length exceeds limit") {
                "has too many frames. The most is 1000."
            } else {
                "could not be opened. It may be damaged or not a picture."
            };
            Error::with(format!("{} {why}", name(path)), details)
        })?;
        let text = String::from_utf8_lossy(&text).into_owned();
        let mut f = text.lines().next().unwrap_or_default().split('|');
        let mut next = || f.next().unwrap_or_default().trim().to_string();
        let mut meta = Meta {
            format: next().to_lowercase(),
            width: next().parse().unwrap_or(0),
            height: next().parse().unwrap_or(0),
            frames: next().parse().unwrap_or(1),
            cmyk: next().eq_ignore_ascii_case("cmyk"),
            icc: !next().is_empty(),
        };
        if matches!(next().as_str(), "LeftTop" | "RightTop" | "RightBottom" | "LeftBottom") {
            std::mem::swap(&mut meta.width, &mut meta.height);
        }
        if u64::from(meta.width) * u64::from(meta.height) > MAX_PIXELS {
            return Err(Error::msg(format!(
                "{} is too large, with {} x {} pixels. The most is 200 megapixels.",
                name(path),
                meta.width,
                meta.height
            )));
        }
        // Frames of an animation are filled up to the size of the whole canvas.
        let mut side = |own: u32| u64::from(next().parse().unwrap_or(0).max(own));
        let canvas = side(meta.width) * side(meta.height);
        if canvas > MAX_PIXELS || meta.frames > 1 && canvas * u64::from(meta.frames) > MAX_FILM {
            return Err(Error::msg(format!(
                "{} is too large. Its frames are too big or too many.",
                name(path)
            )));
        }
        Ok(Self { data, meta })
    }

    /// The format to save in when the tool keeps the type. HEIC can only be read, so it becomes JPG.
    fn keep(&self) -> &'static str {
        match self.meta.format.as_str() {
            "png" => "png",
            "webp" => "webp",
            "bmp" | "bmp3" => "bmp",
            "tiff" => "tiff",
            "gif" => "gif",
            "avif" => "avif",
            _ => "jpg",
        }
    }

    /// Applies rotation and `ops`, then saves as `format`. Animations stay animated when they can.
    fn render(&self, ctx: &Ctx, ops: &[&str], format: &str) -> Result<Vec<u8>> {
        let animated = self.meta.frames > 1 && format == self.keep();
        let film = animated && matches!(format, "gif" | "webp");
        let mut args = vec!["-auto-orient"];
        if film {
            args.insert(0, "-coalesce");
        }
        let profile = ctx.bins.magick.with_file_name("sRGB.icc").to_string_lossy().into_owned();
        if self.meta.cmyk && !matches!(format, "jpg" | "tiff") {
            // These formats only hold RGB.
            args.extend(if self.meta.icc { ["-profile", &profile] } else { ["-colorspace", "sRGB"] });
        }
        args.extend_from_slice(ops);
        if format == "png" {
            // Otherwise a plain sRGB profile is swapped for a short marker.
            args.extend(["-define", "png:preserve-iCCP=true"]);
        }
        if film && format == "gif" {
            args.extend(["-layers", "optimize"]);
        }
        let input = if animated { "-" } else { "-[0]" };
        magick(ctx, input, &self.data, &args, format)
    }
}

fn save(ctx: &Ctx, src: &Path, suffix: &str, format: &str, data: &[u8]) -> Result<PathBuf> {
    ctx.need_space(src, data.len() as u64)?;
    let out = ctx.output(src, suffix, format)?;
    std::fs::write(out.path(), data)?;
    out.commit()
}

/// The common shape: open, change, save in the same format.
fn change(
    ctx: &Ctx,
    src: &Path,
    suffix: &str,
    ops: impl FnOnce(&Meta) -> Result<Vec<String>>,
) -> Result<Output> {
    let s = Source::open(ctx, src)?;
    let ops = ops(&s.meta)?;
    let ops: Vec<&str> = ops.iter().map(String::as_str).collect();
    let data = s.render(ctx, &ops, s.keep())?;
    Ok(Output::file(save(ctx, src, suffix, s.keep(), &data)?))
}

fn strings<const N: usize>(list: [&str; N]) -> Vec<String> {
    list.map(str::to_string).to_vec()
}

/// Decodes a picture, upright, at most `max` in size. Returns the full size too.
pub fn load(ctx: &Ctx, path: &Path, max: (u32, u32)) -> Result<(Picture, (u32, u32))> {
    let quick = || -> Option<DynamicImage> {
        let mut d = ImageReader::open(path).ok()?.with_guessed_format().ok()?.into_decoder().ok()?;
        let (w, h) = d.dimensions();
        if u64::from(w) * u64::from(h) > MAX_PIXELS || d.total_bytes() > MAX_PIXELS * 4 {
            return None;
        }
        let turn = d.orientation().ok()?;
        let mut img = DynamicImage::from_decoder(d).ok()?;
        img.apply_orientation(turn);
        Some(img)
    };
    let img = match quick() {
        Some(img) => img,
        // HEIC, AVIF, rare variants, and pictures that are too large, which `open` refuses.
        None => {
            let s = Source::open(ctx, path)?;
            let png = magick(ctx, "-[0]", &s.data, &["-auto-orient", "-depth", "8"], "png")?;
            image::load_from_memory(&png).map_err(|e| Error::with("This picture could not be opened.", e))?
        }
    };
    let full = (img.width(), img.height());
    let (w, h) = fit(full.0, full.1, max.0, max.1);
    let small = if (w, h) == full { img } else { img.thumbnail_exact(w, h) };
    let rgba = small.into_rgba8();
    Ok((Picture { width: rgba.width(), height: rgba.height(), rgba: rgba.into_raw() }, full))
}

// ---- Compress ----

choices!(Level { High = "High", Medium = "Medium", Low = "Low", Target = "Target size" });

pub struct Compress;

/// Encodes at a quality of 1 to 100 and a scale of 0 to 1.
fn squeeze(s: &Source, ctx: &Ctx, quality: u32, scale: f64) -> Result<Vec<u8>> {
    let percent = format!("{:.2}%", scale * 100.0);
    let q = quality.to_string();
    // PNG has no quality setting: fewer colours is what makes it smaller.
    let colors = (quality * 256 / 80).clamp(8, 256).to_string();
    let mut ops = Vec::new();
    if scale < 1.0 {
        ops.extend(["-resize", &percent]);
    }
    match s.keep() {
        "png" => {
            if quality < 90 {
                ops.extend(["-colors", &colors]);
            }
            // Row filters help true colour and hurt palettes.
            let filter = if quality < 90 { "png:compression-filter=0" } else { "png:compression-filter=5" };
            ops.extend(["-define", "png:compression-level=9", "-define", filter]);
        }
        "jpg" => ops.extend(["-quality", &q, "-sampling-factor", "4:2:0", "-interlace", "JPEG"]),
        _ => ops.extend(["-quality", &q, "-define", "webp:method=6"]),
    }
    s.render(ctx, &ops, s.keep())
}

/// Best quality that fits, then smaller dimensions if even low quality is too big.
fn to_size(s: &Source, ctx: &Ctx, limit: usize) -> Result<(Vec<u8>, f64)> {
    let mut scale = 1.0;
    for round in 0..12 {
        let (mut low, mut high, mut best) = (20, 95, None);
        while low <= high {
            let q = (low + high) / 2;
            let data = squeeze(s, ctx, q, scale)?;
            if data.len() <= limit {
                low = q + 1;
                best = Some(data);
            } else {
                high = q - 1;
            }
        }
        if let Some(data) = best {
            return Ok((data, scale));
        }
        ctx.progress((round + 1) as f32 / 12.0, "");
        scale *= 0.75;
    }
    Err(Error::msg("This picture cannot be made that small. Try a larger target size."))
}

impl Tool for Compress {
    fn info(&self) -> &ToolInfo {
        const I: ToolInfo = ToolInfo::new(
            "compress-images",
            "Compress Images",
            Category::Images,
            "\u{E73F}",
            &["jpg", "jpeg", "png", "webp"],
            "Make JPG, PNG and WebP files smaller, by quality or to a target size.",
            &["shrink", "reduce", "smaller", "optimize", "jpg", "jpeg", "png", "webp", "photo", "kb"],
        );
        &I
    }

    fn options(&self) -> Vec<OptionDef> {
        vec![
            OptionDef::choice("level", "Quality", Level::Medium),
            OptionDef::number("kb", "Largest file size", (5.0, 50_000.0, 1.0), 500.0, "KB")
                .when("level", &["Target"]),
        ]
    }

    fn run(&self, input: &Input, o: &Options, ctx: &Ctx) -> Result<Output> {
        let src = input.file()?;
        let s = Source::open(ctx, src)?;
        let mut note = None;
        let target = o.choice::<Level>("level") == Level::Target;
        let limit = (o.number("kb") * 1024.0) as usize;
        if target && s.data.len() <= limit {
            let copy = ctx.copy_original(src, "-compressed")?;
            return Ok(
                Output::file(copy).note("Already under the target size, so this is a copy of the original.")
            );
        }
        let data = match o.choice("level") {
            Level::High => squeeze(&s, ctx, if s.keep() == "png" { 95 } else { 87 }, 1.0)?,
            Level::Medium => squeeze(&s, ctx, 76, 1.0)?,
            Level::Low => squeeze(&s, ctx, 50, 1.0)?,
            Level::Target => {
                let (data, scale) = to_size(&s, ctx, limit)?;
                if scale < 1.0 {
                    note = Some(format!("Also resized to {:.0}% to reach the target size.", scale * 100.0));
                }
                data
            }
        };
        if data.len() >= s.data.len() {
            return Ok(Output::file(ctx.copy_original(src, "-compressed")?)
                .note("Already well compressed, so this is a copy of the original."));
        }
        let mut out = Output::file(save(ctx, src, "-compressed", s.keep(), &data)?);
        out.note = note;
        Ok(out)
    }
}

// ---- Convert ----

choices!(Format { Jpg = "JPG", Png = "PNG", Webp = "WebP", Bmp = "BMP", Tiff = "TIFF" });

pub struct Convert;

impl Tool for Convert {
    fn info(&self) -> &ToolInfo {
        const I: ToolInfo = info(
            "convert-images",
            "Convert Images",
            "\u{E8AB}",
            "Change pictures to JPG, PNG, WebP, BMP or TIFF. Opens HEIC and AVIF too.",
            &["jpg", "jpeg", "png", "webp", "heic", "avif", "bmp", "tiff", "format", "iphone", "photo"],
        );
        &I
    }

    fn options(&self) -> Vec<OptionDef> {
        vec![
            OptionDef::choice("format", "Convert to", Format::Jpg),
            OptionDef::number("quality", "Quality", (1.0, 100.0, 1.0), 90.0, "%")
                .when("format", &["Jpg", "Webp"]),
            OptionDef::new("background", "Background", Kind::Color("#ffffff"))
                .help("Fills transparent parts, which JPG and BMP cannot store.")
                .when("format", &["Jpg", "Bmp"]),
        ]
    }

    fn validate(&self, _: &Input, o: &Options) -> std::result::Result<(), String> {
        check_color(o.text("background"))
    }

    fn run(&self, input: &Input, o: &Options, ctx: &Ctx) -> Result<Output> {
        let src = input.file()?;
        let s = Source::open(ctx, src)?;
        let quality = o.number("quality").to_string();
        let background = format!("#{}", o.text("background").trim().trim_start_matches('#'));
        let flat = ["-background", &background, "-alpha", "remove", "-alpha", "off"];
        let (format, ops): (&str, Vec<&str>) = match o.choice("format") {
            Format::Jpg => ("jpg", [&flat[..], &["-quality", &quality]].concat()),
            Format::Png => ("png", vec![]),
            Format::Webp => ("webp", vec!["-quality", &quality]),
            Format::Bmp => ("bmp", flat.to_vec()),
            Format::Tiff => ("tiff", vec!["-compress", "LZW"]),
        };
        let done = Output::file(save(ctx, src, "", format, &s.render(ctx, &ops, format)?)?);
        let lost = s.meta.frames > 1 && format != s.keep();
        Ok(if lost { done.note("Only the first frame was used.") } else { done })
    }
}

pub fn check_color(s: &str) -> std::result::Result<(), String> {
    match parse_color(s) {
        Some(_) => Ok(()),
        None => Err(format!("\"{s}\" is not a colour. Use six digits such as #ffffff.")),
    }
}

// ---- Resize ----

choices!(By { Percent = "Percentage", Width = "Width", Longest = "Longest side" });

pub struct Resize;

impl Tool for Resize {
    fn info(&self) -> &ToolInfo {
        const I: ToolInfo = info(
            "resize-images",
            "Resize Images",
            "\u{E740}",
            "Make pictures smaller or larger by percentage, width or longest side.",
            &["scale", "dimensions", "smaller", "pixels", "photo", "thumbnail"],
        );
        &I
    }

    fn options(&self) -> Vec<OptionDef> {
        let px = (1.0, 20_000.0, 1.0);
        vec![
            OptionDef::choice("by", "Resize by", By::Percent)
                .help("The shape of the picture always stays the same."),
            OptionDef::number("percent", "Size", (1.0, 400.0, 1.0), 50.0, "%").when("by", &["Percent"]),
            OptionDef::number("width", "Width", px, 1920.0, "px").when("by", &["Width"]),
            OptionDef::number("longest", "Longest side", px, 1920.0, "px").when("by", &["Longest"]),
            OptionDef::toggle("enlarge", "Allow enlarging", false).help("Enlarging adds pixels, not detail."),
        ]
    }

    fn validate(&self, _: &Input, o: &Options) -> std::result::Result<(), String> {
        if o.choice::<By>("by") == By::Percent && o.number("percent") > 100.0 && !o.on("enlarge") {
            return Err("Turn on \"Allow enlarging\" to go above 100%.".into());
        }
        Ok(())
    }

    fn run(&self, input: &Input, o: &Options, ctx: &Ctx) -> Result<Output> {
        let src = input.file()?;
        let mut kept = false;
        let out = change(ctx, src, "-resized", |m| {
            let (w, h) = (f64::from(m.width), f64::from(m.height));
            let k = match o.choice("by") {
                By::Percent => o.number("percent") / 100.0,
                By::Width => o.number("width") / w,
                By::Longest => o.number("longest") / w.max(h),
            };
            kept = k > 1.0 && !o.on("enlarge");
            if kept || k == 1.0 {
                return Ok(vec![]);
            }
            let size = |v: f64| (v * k).round().max(1.0);
            Ok(strings(["-resize", &format!("{}x{}!", size(w), size(h))]))
        })?;
        Ok(if kept { out.note("Already smaller than that, so the size was not changed.") } else { out })
    }
}

// ---- Rotate ----

choices!(Turn {
    Right = "90° right",
    Left = "90° left",
    Half = "180°",
    FlipH = "Flip horizontal",
    FlipV = "Flip vertical",
});

pub struct Rotate;

impl Tool for Rotate {
    fn info(&self) -> &ToolInfo {
        const I: ToolInfo = info(
            "rotate-images",
            "Rotate Images",
            "\u{E7AD}",
            "Turn pictures or mirror them.",
            &["turn", "flip", "mirror", "sideways", "upside down", "orientation"],
        );
        &I
    }

    fn options(&self) -> Vec<OptionDef> {
        vec![OptionDef::choice("turn", "Rotate", Turn::Right)]
    }

    fn run(&self, input: &Input, o: &Options, ctx: &Ctx) -> Result<Output> {
        change(ctx, input.file()?, "-rotated", |_| {
            let mut ops = match o.choice("turn") {
                Turn::Right => strings(["-rotate", "90"]),
                Turn::Left => strings(["-rotate", "270"]),
                Turn::Half => strings(["-rotate", "180"]),
                Turn::FlipH => strings(["-flop"]),
                Turn::FlipV => strings(["-flip"]),
            };
            ops.push("+repage".into());
            Ok(ops)
        })
    }
}

// ---- Crop ----

choices!(Ratio { Free = "Free", Square = "1:1", R43 = "4:3", R169 = "16:9", R916 = "9:16" });

pub struct Crop;

impl Tool for Crop {
    fn info(&self) -> &ToolInfo {
        const I: ToolInfo = info(
            "crop-images",
            "Crop Images",
            "\u{E7A8}",
            "Drag a box around the part to keep. Several pictures use the same area.",
            &["cut", "trim", "square", "frame", "aspect"],
        )
        .preview(Preview::CropImage);
        &I
    }

    fn options(&self) -> Vec<OptionDef> {
        let at = (0.0, 100_000.0, 1.0);
        let size = (1.0, 100_000.0, 1.0);
        vec![
            OptionDef::choice("ratio", "Shape", Ratio::Free),
            OptionDef::number("x", "Left", at, 0.0, "px"),
            OptionDef::number("y", "Top", at, 0.0, "px"),
            OptionDef::number("width", "Width", size, 100.0, "px"),
            OptionDef::number("height", "Height", size, 100.0, "px"),
        ]
    }

    fn run(&self, input: &Input, o: &Options, ctx: &Ctx) -> Result<Output> {
        let src = input.file()?;
        // The box is measured on the first picture; the others use the same share of theirs.
        let base = match &input.first {
            Some(first) if first != src => {
                let m = Source::open(ctx, first)?.meta;
                Some((f64::from(m.width), f64::from(m.height)))
            }
            _ => None,
        };
        change(ctx, src, "-cropped", |m| {
            let (w, h) = (f64::from(m.width), f64::from(m.height));
            let (kx, ky) = base.map_or((1.0, 1.0), |(bw, bh)| (w / bw, h / bh));
            let x = (o.number("x") * kx).round();
            let y = (o.number("y") * ky).round();
            if x >= w || y >= h {
                return Err(Error::msg(format!(
                    "The box is outside the picture, which is {w} x {h} pixels."
                )));
            }
            let cw = (o.number("width") * kx).round().clamp(1.0, w - x);
            let ch = (o.number("height") * ky).round().clamp(1.0, h - y);
            Ok(strings(["-crop", &format!("{cw}x{ch}+{x}+{y}"), "+repage"]))
        })
    }
}

// ---- Remove metadata ----

pub struct RemoveMetadata;

/// What a picture says about its owner, in plain words, and whether it is stored upright.
fn found(ctx: &Ctx, s: &Source) -> Result<(Vec<String>, bool)> {
    const ASK: &[&str] =
        &["-format", "%[EXIF:*]profiles=%[profiles]\norientation=%[orientation]\ncomment=%[comment]\n"];
    let text = magick(ctx, "-[0]", &s.data, ASK, "info")?;
    let text = String::from_utf8_lossy(&text).to_lowercase();
    let value = |key: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
            .map(str::trim)
            .filter(|v| !v.is_empty())
    };
    let mut list = Vec::new();
    if text.contains("exif:gps") {
        list.push("GPS location".to_string());
    }
    if value("exif:make").or(value("exif:model")).is_some() {
        list.push("camera".into());
    }
    if text.contains("exif:datetime") {
        list.push("date taken".into());
    }
    if list.is_empty() && text.contains("exif:") {
        list.push("EXIF details".into());
    }
    let profiles = value("profiles").unwrap_or_default();
    for (key, label) in [("xmp", "XMP"), ("iptc", "IPTC"), ("8bim", "Photoshop data")] {
        if profiles.contains(key) {
            list.push(label.into());
        }
    }
    if value("comment").is_some() {
        list.push("comment".into());
    }
    let upright = matches!(value("orientation"), None | Some("undefined" | "topleft"));
    Ok((list, upright))
}

fn damaged(path: &Path) -> Error {
    Error::msg(format!("{} is cut off or damaged, so it cannot be cleaned.", name(path)))
}

/// Drops every private section of a JPG and keeps the picture data as it is.
fn clean_jpeg(jpg: &[u8]) -> Option<Vec<u8>> {
    let mut out = jpg.get(..2)?.to_vec();
    let mut i = 2;
    loop {
        if *jpg.get(i)? != 0xFF {
            return None;
        }
        let kind = *jpg.get(i + 1)?;
        match kind {
            0xFF => i += 1, // padding
            0xD9 => {
                // Anything after the end, such as a motion photo's video, is left out.
                out.extend([0xFF, 0xD9]);
                return Some(out);
            }
            _ => {
                let len = usize::from(u16::from_be_bytes([*jpg.get(i + 2)?, *jpg.get(i + 3)?]));
                let mut end = i + 2 + len;
                let body = jpg.get(i + 4..end)?;
                let keep = match kind {
                    0xE0 | 0xEE => true, // JFIF and Adobe say how to read the colours
                    0xE2 => body.starts_with(b"ICC_PROFILE"),
                    0xE1..=0xEF | 0xFE => false,
                    _ => true,
                };
                if kind == 0xDA {
                    // Picture data runs to the next real marker.
                    while *jpg.get(end)? != 0xFF || matches!(jpg.get(end + 1)?, 0x00 | 0xD0..=0xD7) {
                        end += 1;
                    }
                }
                if keep {
                    out.extend_from_slice(&jpg[i..end]);
                }
                i = end;
            }
        }
    }
}

/// The same for PNG: only text, time and EXIF blocks go.
fn clean_png(png: &[u8]) -> Option<Vec<u8>> {
    let mut out = png.get(..8)?.to_vec();
    let mut i = 8;
    loop {
        let len = u32::from_be_bytes(png.get(i..i + 4)?.try_into().ok()?) as usize;
        let block = png.get(i..i + 12 + len)?;
        let kind = &block[4..8];
        if !matches!(kind, b"tEXt" | b"zTXt" | b"iTXt" | b"tIME" | b"eXIf") {
            out.extend_from_slice(block);
        }
        if kind == b"IEND" {
            return Some(out);
        }
        i += block.len();
    }
}

/// For the other types ImageMagick does it. It takes the colour profile too, so that is put back.
fn strip(ctx: &Ctx, s: &Source) -> Result<Vec<u8>> {
    let work = tempdir()?;
    let profile = work.0.join("p.icc");
    let profile_arg = profile.to_string_lossy().into_owned();
    let mut ops = vec!["-strip"];
    // Asked for directly: the quick header read does not see profiles in WebP. An error means there is none.
    if let Ok(icc) = magick(ctx, "-[0]", &s.data, &[], "icc") {
        std::fs::write(&profile, icc)?;
        ops.extend(["-profile", &profile_arg]);
    }
    s.render(ctx, &ops, s.keep())
}

impl Tool for RemoveMetadata {
    fn info(&self) -> &ToolInfo {
        const I: ToolInfo = info(
            "remove-metadata",
            "Remove Metadata",
            "\u{E72E}",
            "Take out GPS location, camera, dates and other hidden details before sharing.",
            &["exif", "gps", "privacy", "location", "strip", "clean", "xmp", "iptc", "anonymous"],
        );
        &I
    }

    fn options(&self) -> Vec<OptionDef> {
        vec![]
    }

    fn run(&self, input: &Input, _: &Options, ctx: &Ctx) -> Result<Output> {
        let src = input.file()?;
        let s = Source::open(ctx, src)?;
        let (list, upright) = found(ctx, &s)?;
        let same_type = s.meta.format == s.keep() || (s.meta.format == "jpeg" && s.keep() == "jpg");
        // JPG and PNG are cleaned without touching the pixels, unless rotation must be baked in.
        let picture = if same_type && upright { s.data.clone() } else { s.render(ctx, &[], s.keep())? };
        let data = match s.keep() {
            "jpg" => clean_jpeg(&picture).ok_or_else(|| damaged(src))?,
            "png" => clean_png(&picture).ok_or_else(|| damaged(src))?,
            _ => strip(ctx, &s)?,
        };
        let out = Output::file(save(ctx, src, "-clean", s.keep(), &data)?);
        Ok(out.note(match list.as_slice() {
            [] => "No hidden details were found.".to_string(),
            list => format!("Removed: {}", list.join(", ")),
        }))
    }
}

/// A scratch folder in the Windows temp folder, deleted on drop.
pub struct TempDir(pub PathBuf);

pub fn tempdir() -> Result<TempDir> {
    let dir = std::env::temp_dir().join(format!("wb-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir)?;
    Ok(TempDir(dir))
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

// ---- GIF ----

pub struct ToGif;

impl Tool for ToGif {
    fn info(&self) -> &ToolInfo {
        const I: ToolInfo = info(
            "images-gif",
            "Images to GIF",
            "\u{F4A9}",
            "Turn pictures into an animated GIF, in the order you choose.",
            &["animation", "animated", "slideshow", "combine", "frames"],
        )
        .input(InputKind::Combine { min: 2 });
        &I
    }

    fn options(&self) -> Vec<OptionDef> {
        vec![
            OptionDef::number("seconds", "Seconds per picture", (0.1, 10.0, 0.1), 0.5, "s"),
            OptionDef::number("width", "Width", (16.0, 1920.0, 1.0), 480.0, "px"),
            OptionDef::toggle("loop", "Loop forever", true),
        ]
    }

    fn run(&self, input: &Input, o: &Options, ctx: &Ctx) -> Result<Output> {
        let first = input.file()?;
        let work = tempdir()?;
        let width = o.number("width").round();
        let mut size = String::new();
        let total = input.files.len();
        for (i, file) in input.files.iter().enumerate() {
            let s = Source::open(ctx, file)?;
            if i == 0 {
                let h = (width * f64::from(s.meta.height) / f64::from(s.meta.width.max(1))).round().max(1.0);
                size = format!("{width}x{h}");
            }
            // The first picture sets the shape; others are fitted inside and padded.
            let ops =
                ["-resize", &size, "-background", "white", "-gravity", "center", "-extent", &size, "-strip"];
            std::fs::write(work.0.join(format!("{i:05}.png")), s.render(ctx, &ops, "png")?)?;
            ctx.progress(0.8 * (i + 1) as f32 / total as f32, "");
        }
        let delay = format!("{:.0}", o.number("seconds") * 100.0);
        let mut c = Command::new(&ctx.bins.magick);
        c.current_dir(&work.0).env("MAGICK_TEMPORARY_PATH", &work.0).args([
            "-delay",
            &delay,
            "*.png",
            "-loop",
            if o.on("loop") { "0" } else { "1" },
        ]);
        c.args(["-layers", "optimize", "gif:-"]);
        let out = process::run(ctx, &mut c, None)?;
        if !out.ok() || out.stdout.is_empty() {
            return Err(Error::with("The GIF could not be made. Try fewer or smaller pictures.", out.stderr));
        }
        Ok(Output::file(save(ctx, first, "", "gif", &out.stdout)?))
    }
}

// ---- OCR ----

pub struct Ocr;

/// Language choices for text recognition, from what Windows has installed.
pub fn ocr_language_option() -> OptionDef {
    let mut choices = vec![(String::new(), "Automatic".to_string())];
    choices.extend(win::ocr_languages());
    OptionDef::new("language", "Language", Kind::Choice { choices, default: String::new() })
}

/// Reads text from an encoded picture of any supported type.
pub fn read_text(ctx: &Ctx, picture: &[u8], language: &str) -> Result<String> {
    if win::ocr_languages().is_empty() {
        return Err(Error::msg(
            "Windows has no language installed for reading text. Add one in Windows Settings, under Language.",
        ));
    }
    let max = win::ocr_max_side();
    let limit = format!("{max}x{max}>");
    let ops = ["-auto-orient", "-background", "white", "-alpha", "remove", "-resize", &limit, "-depth", "8"];
    Ok(win::ocr_png(&magick(ctx, "-[0]", picture, &ops, "png")?, language)?)
}

impl Tool for Ocr {
    fn info(&self) -> &ToolInfo {
        const I: ToolInfo = info(
            "image-text",
            "Text from Images",
            "\u{E8D2}",
            "Read the text in photos, scans and screenshots.",
            &["ocr", "recognize", "scan", "copy text", "extract text", "screenshot"],
        );
        &I
    }

    fn options(&self) -> Vec<OptionDef> {
        vec![ocr_language_option(), OptionDef::toggle("save", "Save a .txt file for each picture", false)]
    }

    fn run(&self, input: &Input, o: &Options, ctx: &Ctx) -> Result<Output> {
        let src = input.file()?;
        let text = read_text(ctx, &Source::open(ctx, src)?.data, o.choice_id("language"))?;
        let mut out = Output::text(text.clone());
        if text.is_empty() {
            return Ok(out.note("No text was found in this picture."));
        }
        if o.on("save") {
            out.files.push(save_text(ctx.output(src, "", "txt")?, &text)?);
        }
        Ok(out)
    }
}

pub fn save_text(out: Pending, text: &str) -> Result<PathBuf> {
    std::fs::write(out.path(), text)?;
    out.commit()
}

/// A picture as an upright RGB JPG. A plain JPG is passed on as it is, so nothing is lost.
pub fn jpeg_for_pdf(ctx: &Ctx, path: &Path) -> Result<(Vec<u8>, u32, u32)> {
    let s = Source::open(ctx, path)?;
    let (w, h) = (s.meta.width, s.meta.height);
    let plain = s.meta.format == "jpeg" && !s.meta.cmyk && found(ctx, &s)?.1;
    if plain && let Some(jpg) = clean_jpeg(&s.data) {
        return Ok((jpg, w, h));
    }
    let mut ops = vec!["-background", "white", "-alpha", "remove", "-alpha", "off"];
    ops.extend(["-quality", "93", "-sampling-factor", "4:4:4"]);
    if s.meta.cmyk {
        ops.extend(["-colorspace", "sRGB"]);
    }
    let jpg = magick(ctx, "-[0]", &s.data, &[&["-auto-orient"], &ops[..]].concat(), "jpg")?;
    Ok((jpg, w, h))
}
