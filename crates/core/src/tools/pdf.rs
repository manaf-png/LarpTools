//! PDF tools. qpdf changes structure, PDFium draws and reads, lopdf rewrites embedded images.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, OnceLock, PoisonError};

use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, ExtendedColorType, ImageEncoder};
use lopdf::content::Content;
use lopdf::{Bookmark, Dictionary, Document, Object, ObjectId, Stream};
use pdfium_render::prelude::*;

use crate::choices;
use crate::ctx::Ctx;
use crate::error::{Error, Result};
use crate::jobs::parts;
use crate::output::{self, Pending};
use crate::preview::{Picture, fit};
use crate::process::{self, Finished};
use crate::tool::{
    Category, Input, InputKind, Kind, OptionDef, Options, Output, Preview, Tool, ToolInfo, parse_color,
};
use crate::tools::images::{self, check_color, ocr_language_option, read_text, save_text, tempdir};
use crate::tools::name;

pub const EXT: &[&str] = &["pdf"];

const fn info(
    id: &'static str,
    name: &'static str,
    icon: &'static str,
    description: &'static str,
    keywords: &'static [&'static str],
) -> ToolInfo {
    ToolInfo::new(id, name, Category::Pdf, icon, EXT, description, keywords)
}

// ---- Page ranges ----

/// Reads `1-3, 5, 9-`. An open end means the last page.
pub fn parse_ranges(text: &str, pages: u32) -> std::result::Result<Vec<(u32, u32)>, String> {
    let mut list = Vec::new();
    for part in text.split([',', ';']).map(str::trim).filter(|p| !p.is_empty()) {
        let bad = || format!("\"{part}\" is not a page range. Use numbers such as 1-3, 5, 9-.");
        let num = |s: &str| s.trim().parse::<u32>().ok().filter(|n| *n > 0).ok_or_else(bad);
        let (from, to) = match part.split_once('-') {
            Some((a, b)) if b.trim().is_empty() => (num(a)?, pages.max(num(a)?)),
            Some((a, b)) => (num(a)?, num(b)?),
            None => (num(part)?, num(part)?),
        };
        if from > to {
            return Err(format!("\"{part}\" runs backwards. Write the smaller page first."));
        }
        if to > pages {
            return Err(match pages {
                1 => "This PDF has only 1 page.".into(),
                n => format!("\"{part}\" goes past the end. This PDF has {n} pages."),
            });
        }
        list.push((from, to));
    }
    if list.is_empty() { Err("Type the pages, such as 1-3, 5, 9-.".into()) } else { Ok(list) }
}

/// Checks the wording only, when the page count is not known yet.
fn check_ranges(text: &str) -> std::result::Result<(), String> {
    parse_ranges(text, u32::MAX).map(drop)
}

/// All pages, or the ones in the "pages" option when "which" asks for it.
fn chosen(o: &Options, pages: u32) -> Result<Vec<u32>> {
    if o.choice::<Which>("which") == Which::All {
        return Ok((1..=pages).collect());
    }
    let ranges = parse_ranges(o.text("pages"), pages).map_err(Error::msg)?;
    let mut list: Vec<u32> = ranges.into_iter().flat_map(|(a, b)| a..=b).collect();
    list.sort_unstable();
    list.dedup();
    Ok(list)
}

/// `[1,2,3,7]` as `1-3,7`.
pub fn join_pages(pages: &[u32]) -> String {
    let mut runs: Vec<(u32, u32)> = Vec::new();
    for &p in pages {
        match runs.last_mut() {
            Some(r) if r.1 + 1 == p => r.1 = p,
            _ => runs.push((p, p)),
        }
    }
    let show = |&(a, b): &(u32, u32)| if a == b { a.to_string() } else { format!("{a}-{b}") };
    runs.iter().map(show).collect::<Vec<_>>().join(",")
}

choices!(Which { All = "All pages", Some = "Selected pages" });

fn which_options() -> [OptionDef; 2] {
    [
        OptionDef::choice("which", "Pages", Which::All),
        OptionDef::new("pages", "Selected pages", Kind::PageRange { default: "" }).when("which", &["Some"]),
    ]
}

fn check_which(o: &Options) -> std::result::Result<(), String> {
    if o.choice::<Which>("which") == Which::Some { check_ranges(o.text("pages")) } else { Ok(()) }
}

// ---- qpdf ----

/// Runs qpdf with every argument on stdin, so passwords never show in the process list.
fn qpdf(ctx: &Ctx, src: &Path, args: &[OsString]) -> Result<Finished> {
    let mut lines = String::new();
    for a in args {
        let a = a.to_str().filter(|a| !a.contains(['\n', '\r']));
        lines +=
            a.ok_or_else(|| Error::msg("A file name or password has a character that cannot be used."))?;
        lines.push('\n');
    }
    let out = process::run(ctx, Command::new(&ctx.bins.qpdf).arg("@-"), Some(lines.into_bytes()))?;
    // 3 means it worked with warnings, which is common with sloppy PDF writers.
    match out.code {
        0 | 3 => Ok(out),
        _ if out.stderr.contains("invalid password") => Err(Error::WrongPassword),
        _ => Err(Error::with(
            format!("{} could not be processed. The PDF may be damaged.", name(src)),
            out.stderr.trim(),
        )),
    }
}

macro_rules! args {
    ($($a:expr),* $(,)?) => { vec![$(OsString::from($a)),*] };
}

fn password<'a>(input: &'a Input, path: &Path) -> Option<&'a str> {
    input.passwords.get(path).map(String::as_str).filter(|p| !p.is_empty())
}

fn password_arg(input: &Input, path: &Path) -> Vec<OsString> {
    password(input, path).map(|p| format!("--password={p}").into()).into_iter().collect()
}

// ---- PDFium ----

/// PDFium must only be used by one thread at a time.
fn with_pdfium<T>(ctx: &Ctx, f: impl FnOnce(&Pdfium) -> Result<T>) -> Result<T> {
    static PDFIUM: OnceLock<std::result::Result<Pdfium, String>> = OnceLock::new();
    static TURN: Mutex<()> = Mutex::new(());
    let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    let lib = PDFIUM.get_or_init(|| {
        Pdfium::bind_to_library(&ctx.bins.pdfium).map(Pdfium::new).map_err(|e| e.to_string())
    });
    match lib {
        Ok(p) => f(p),
        Err(e) => Err(Error::with("The PDF component could not start. Reinstall the app to repair it.", e)),
    }
}

fn pdf_err(e: PdfiumError) -> Error {
    Error::with("The PDF could not be processed. It may be damaged.", format!("{e:?}"))
}

fn open<'a>(p: &'a Pdfium, input: &Input, path: &Path) -> Result<PdfDocument<'a>> {
    let pw = password(input, path);
    std::fs::metadata(path)?;
    p.load_pdf_from_file(path, pw).map_err(|e| match e {
        PdfiumError::PdfiumLibraryInternalError(PdfiumInternalError::PasswordError) => match pw {
            Some(_) => Error::WrongPassword,
            None => Error::PasswordNeeded,
        },
        e => Error::with(
            format!("{} could not be opened. It may be damaged or not a PDF.", name(path)),
            format!("{e:?}"),
        ),
    })
}

/// Opens the file once to check it and the password. Returns the page count.
fn page_count(ctx: &Ctx, input: &Input, path: &Path) -> Result<u32> {
    with_pdfium(ctx, |p| Ok(open(p, input, path)?.pages().len() as u32))
}

fn render(page: &PdfPage, w: u32, h: u32) -> Result<Picture> {
    let config = PdfRenderConfig::new().set_fixed_size(w as i32, h as i32).render_form_data(true);
    let bmp = page.render_with_config(&config).map_err(pdf_err)?;
    Ok(Picture { width: bmp.width() as u32, height: bmp.height() as u32, rgba: bmp.as_rgba_bytes() })
}

fn render_fit(page: &PdfPage, max: (u32, u32)) -> Result<Picture> {
    // Scale up first: `fit` never enlarges and points are small.
    let (w, h) = ((page.width().value * 10.0) as u32, (page.height().value * 10.0) as u32);
    let (w, h) = fit(w, h, max.0, max.1);
    render(page, w, h)
}

/// Page count and a picture of page 1.
pub fn describe(ctx: &Ctx, path: &Path, pw: Option<&str>, max: (u32, u32)) -> Result<(u32, Picture)> {
    let mut input = Input::files([path.to_path_buf()]);
    if let Some(pw) = pw {
        input.passwords.insert(path.to_path_buf(), pw.to_string());
    }
    with_pdfium(ctx, |p| {
        let doc = open(p, &input, path)?;
        let page = doc.pages().first().map_err(pdf_err)?;
        Ok((doc.pages().len() as u32, render_fit(&page, max)?))
    })
}

/// Small pictures of every page, handed over one by one.
pub fn thumbs(ctx: &Ctx, input: &Input, path: &Path, mut on_page: impl FnMut(Picture)) -> Result<()> {
    for i in 0..page_count(ctx, input, path)? {
        ctx.check()?;
        // A short turn per page, so a running job is not blocked for long.
        on_page(with_pdfium(ctx, |p| {
            let doc = open(p, input, path)?;
            render_fit(&doc.pages().get(i as _).map_err(pdf_err)?, (160, 200))
        })?);
    }
    Ok(())
}

// ---- Merge ----

struct Mark {
    title: String,
    page: u32,
    children: Vec<Mark>,
}

/// Reads bookmarks with their children. `left` guards against damaged files that loop.
fn marks(first: Option<PdfBookmark>, offset: u32, depth: u32, left: &mut u32) -> Vec<Mark> {
    let mut list = Vec::new();
    let mut next = first;
    while let Some(b) = next {
        if *left == 0 || depth == 0 {
            break;
        }
        *left -= 1;
        let page = b.destination().and_then(|d| d.page_index().ok()).map_or(0, |p| p as u32);
        let children = marks(b.first_child(), offset, depth - 1, left);
        list.push(Mark { title: b.title().unwrap_or_default(), page: page + offset, children });
        next = b.next_sibling();
    }
    list
}

fn add_marks(doc: &mut Document, list: &[Mark], parent: Option<u32>, pages: &[ObjectId]) {
    for m in list {
        if let Some(page) = pages.get(m.page as usize) {
            let id = doc.add_bookmark(Bookmark::new(m.title.clone(), [0.0; 3], 0, *page), parent);
            add_marks(doc, &m.children, Some(id), pages);
        }
    }
}

fn lopdf_err(e: lopdf::Error) -> Error {
    Error::with("The PDF could not be processed. It may be damaged.", e)
}

pub struct Merge;

impl Tool for Merge {
    fn info(&self) -> &ToolInfo {
        const I: ToolInfo = info(
            "merge-pdf",
            "Merge PDFs",
            "\u{E71B}",
            "Join PDF files into one, in the order you choose. Bookmarks are kept.",
            &["combine", "join", "append", "together", "concatenate"],
        )
        .input(InputKind::Combine { min: 2 });
        &I
    }

    fn options(&self) -> Vec<OptionDef> {
        vec![]
    }

    fn run(&self, input: &Input, _: &Options, ctx: &Ctx) -> Result<Output> {
        let first = input.file()?;
        let (mut all, mut offset) = (Vec::new(), 0);
        for f in &input.files {
            with_pdfium(ctx, |p| {
                let doc = open(p, input, f).map_err(|e| match e {
                    // Say which one, there are several.
                    Error::PasswordNeeded | Error::WrongPassword => Error::msg(format!("{}: {e}", name(f))),
                    e => e,
                })?;
                all.extend(marks(doc.bookmarks().root(), offset, 32, &mut 20_000));
                offset += doc.pages().len() as u32;
                Ok(())
            })?;
        }
        let size = input.files.iter().filter_map(|f| std::fs::metadata(f).ok()).map(|m| m.len()).sum();
        ctx.need_space(first, size)?;
        ctx.progress(0.2, "");
        let out = ctx.output(first, "-merged", "pdf")?;
        let mut args = args!["--empty", "--pages"];
        for f in &input.files {
            args.push(f.into());
            args.extend(password_arg(input, f));
        }
        args.extend(args!["--", out.path()]);
        qpdf(ctx, first, &args)?;
        ctx.progress(0.7, "");
        if !all.is_empty() {
            // qpdf joins pages but leaves the bookmarks behind.
            let mut doc = Document::load(out.path()).map_err(lopdf_err)?;
            let pages: Vec<_> = doc.page_iter().collect();
            add_marks(&mut doc, &all, None, &pages);
            if let Some(id) = doc.build_outline() {
                doc.catalog_mut().map_err(lopdf_err)?.set("Outlines", Object::Reference(id));
                doc.save(out.path())?;
            }
        }
        Ok(Output::file(out.commit()?).note(format!("{offset} pages")))
    }
}

// ---- Split ----

choices!(SplitBy { Each = "Every page", Every = "Every few pages", Ranges = "Page ranges" });

pub struct Split;

impl Tool for Split {
    fn info(&self) -> &ToolInfo {
        const I: ToolInfo = info(
            "split-pdf",
            "Split PDF",
            "\u{E8C6}",
            "Cut a PDF into single pages, equal parts or your own page ranges.",
            &["separate", "extract pages", "divide", "cut"],
        );
        &I
    }

    fn options(&self) -> Vec<OptionDef> {
        vec![
            OptionDef::choice("by", "Split", SplitBy::Each),
            OptionDef::number("count", "Pages in each file", (1.0, 5000.0, 1.0), 2.0, "")
                .when("by", &["Every"]),
            OptionDef::new("pages", "Page ranges", Kind::PageRange { default: "" })
                .help("Each range becomes one file. An open end such as 9- means the last page.")
                .when("by", &["Ranges"]),
        ]
    }

    fn validate(&self, _: &Input, o: &Options) -> std::result::Result<(), String> {
        if o.choice::<SplitBy>("by") == SplitBy::Ranges { check_ranges(o.text("pages")) } else { Ok(()) }
    }

    fn run(&self, input: &Input, o: &Options, ctx: &Ctx) -> Result<Output> {
        let src = input.file()?;
        let pages = page_count(ctx, input, src)?;
        let step = |n: u32| (1..=pages).step_by(n as usize).map(|a| (a, (a + n - 1).min(pages))).collect();
        let ranges: Vec<(u32, u32)> = match o.choice("by") {
            SplitBy::Each => step(1),
            SplitBy::Every => step((o.number("count") as u32).max(1)),
            SplitBy::Ranges => parse_ranges(o.text("pages"), pages).map_err(Error::msg)?,
        };
        ctx.need_space(src, std::fs::metadata(src)?.len())?;
        let out = ctx.output_folder(src, "-split")?;
        let width = pages.to_string().len();
        let n = ranges.len();
        let by = o.choice::<SplitBy>("by");
        // Works (exit code 0) only for encrypted files, also those that open without a password.
        let locked =
            qpdf(ctx, src, &[args!["--is-encrypted", src], password_arg(input, src)].concat()).is_ok();
        // qpdf cuts equal parts in one go, with the same names. That would drop the encryption, and it
        // would replace a %d in the folder name.
        if by != SplitBy::Ranges && !locked && !out.path().to_string_lossy().contains("%d") {
            let step = if by == SplitBy::Each { 1 } else { (o.number("count") as u32).max(1) };
            let mut args = args![src];
            args.extend(password_arg(input, src));
            args.extend(args![format!("--split-pages={step}"), out.path().join("page.pdf")]);
            qpdf(ctx, src, &args)?;
            if step > 1 && pages % step == 1 {
                // qpdf calls a last page on its own "5-5".
                let file = |part: String| out.path().join(format!("page-{part}.pdf"));
                output::rename(&file(format!("{pages}-{pages}")), &file(pages.to_string()))?;
            }
            return Ok(
                Output::file(out.commit()?).note(format!("{n} {}", if n == 1 { "file" } else { "files" }))
            );
        }
        for (i, (a, b)) in ranges.iter().enumerate() {
            let part = if a == b { format!("{a:0width$}") } else { format!("{a:0width$}-{b:0width$}") };
            // Two equal ranges are allowed, so the number may repeat.
            let mut file = out.path().join(format!("page-{part}.pdf"));
            if file.exists() {
                file = out.path().join(format!("page-{part} ({}).pdf", i + 1));
            }
            let mut args = args![src];
            args.extend(password_arg(input, src));
            args.extend(args!["--pages", ".", format!("{a}-{b}"), "--", &file]);
            qpdf(ctx, src, &args)?;
            ctx.progress((i + 1) as f32 / ranges.len() as f32, "");
        }
        Ok(Output::file(out.commit()?).note(format!("{n} {}", if n == 1 { "file" } else { "files" })))
    }
}

// ---- Compress ----

choices!(Level { High = "High", Medium = "Medium", Low = "Low" });

pub struct Compress;

type Matrix = [f64; 6];

fn times(m: Matrix, n: Matrix) -> Matrix {
    [
        m[0] * n[0] + m[1] * n[2],
        m[0] * n[1] + m[1] * n[3],
        m[2] * n[0] + m[3] * n[2],
        m[2] * n[1] + m[3] * n[3],
        m[4] * n[0] + m[5] * n[2] + n[4],
        m[4] * n[1] + m[5] * n[3] + n[5],
    ]
}

/// Biggest size in inches each image is shown at, from the page contents.
fn shown_sizes(ctx: &Ctx, doc: &Document) -> Result<HashMap<ObjectId, (f64, f64)>> {
    let mut sizes = HashMap::new();
    for page in doc.page_iter() {
        ctx.check()?;
        let mut names: HashMap<Vec<u8>, ObjectId> = HashMap::new();
        let Ok((own, inherited)) = doc.get_page_resources(page) else { continue };
        let shared = inherited.iter().filter_map(|id| doc.get_dictionary(*id).ok());
        for res in own.into_iter().chain(shared) {
            let Ok((_, Object::Dictionary(list))) = res.get(b"XObject").and_then(|x| doc.dereference(x))
            else {
                continue;
            };
            for (k, v) in list {
                if let Ok(id) = v.as_reference() {
                    names.entry(k.clone()).or_insert(id);
                }
            }
        }
        // Read contents take about 30 times the space, and a tiny file can hold gigabytes of them.
        let Ok(content) = doc.get_page_content_with_limit(page, 16 << 20) else { continue };
        let Ok(content) = Content::decode(&content) else { continue };
        let mut now: Matrix = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
        let mut stack = Vec::new();
        for op in content.operations {
            match op.operator.as_str() {
                "q" => stack.push(now),
                "Q" => now = stack.pop().unwrap_or(now),
                "cm" => {
                    let n: Vec<f64> =
                        op.operands.iter().filter_map(|o| o.as_float().ok()).map(f64::from).collect();
                    if let Ok(m) = Matrix::try_from(n) {
                        now = times(m, now);
                    }
                }
                "Do" => {
                    let key = op.operands.first().and_then(|o| o.as_name().ok());
                    if let Some(id) = key.and_then(|k| names.get(k)) {
                        let (w, h) = (now[0].hypot(now[1]) / 72.0, now[2].hypot(now[3]) / 72.0);
                        let s: &mut (f64, f64) = sizes.entry(*id).or_default();
                        *s = (s.0.max(w), s.1.max(h));
                    }
                }
                _ => {}
            }
        }
    }
    Ok(sizes)
}

/// 1 for grey, 3 for RGB, `None` for kinds that are left alone.
fn channels(doc: &Document, dict: &Dictionary) -> Option<u8> {
    let (_, cs) = doc.dereference(dict.get(b"ColorSpace").ok()?).ok()?;
    match cs {
        Object::Name(n) if n == b"DeviceRGB" => Some(3),
        Object::Name(n) if n == b"DeviceGray" => Some(1),
        Object::Array(a) if a.first()?.as_name().ok()? == b"ICCBased" => {
            let (_, icc) = doc.dereference(a.get(1)?).ok()?;
            match icc.as_stream().ok()?.dict.get(b"N").ok()?.as_i64().ok()? {
                3 => Some(3),
                1 => Some(1),
                _ => None,
            }
        }
        _ => None,
    }
}

/// A smaller version of one embedded image, or `None` to keep it.
fn shrink(doc: &Document, s: &Stream, shown: Option<(f64, f64)>, dpi: f64, quality: u8) -> Option<Stream> {
    let d = &s.dict;
    let is = |k: &[u8], v: &[u8]| d.get(k).and_then(Object::as_name).is_ok_and(|n| n == v);
    if !is(b"Subtype", b"Image") || d.has(b"Mask") || d.has(b"Decode") || d.has(b"ImageMask") {
        return None;
    }
    let int = |k: &[u8]| doc.dereference(d.get(k).ok()?).ok()?.1.as_i64().ok();
    let (w, h) = (u32::try_from(int(b"Width")?).ok()?, u32::try_from(int(b"Height")?).ok()?);
    let n = channels(doc, d)?;
    if int(b"BitsPerComponent")? != 8 || w < 32 || h < 32 {
        return None;
    }
    let filter = match doc.dereference(d.get(b"Filter").ok()?).ok()?.1 {
        Object::Name(f) => f.as_slice(),
        Object::Array(a) if a.len() == 1 => a[0].as_name().ok()?,
        _ => return None,
    };
    let img = match filter {
        b"DCTDecode" => image::load_from_memory_with_format(&s.content, image::ImageFormat::Jpeg).ok()?,
        b"FlateDecode" => {
            // No more than the picture needs: a tiny stream can unpack to gigabytes.
            let need = usize::try_from(u64::from(w) * u64::from(h) * u64::from(n)).ok()?;
            if need > 256 << 20 {
                return None;
            }
            let mut raw = s.decompressed_content_with_limit(need + 4096).ok()?;
            raw.truncate(need);
            match n {
                3 => DynamicImage::ImageRgb8(image::RgbImage::from_raw(w, h, raw)?),
                _ => DynamicImage::ImageLuma8(image::GrayImage::from_raw(w, h, raw)?),
            }
        }
        _ => return None,
    };
    if img.color().channel_count() != n {
        return None;
    }
    let img = match shown {
        Some((iw, ih)) if iw > 0.0 && ih > 0.0 => {
            let k = (iw * dpi / f64::from(w)).max(ih * dpi / f64::from(h));
            if k < 0.9 {
                let to = |v: u32| ((f64::from(v) * k).round() as u32).max(16);
                img.resize_exact(to(w), to(h), image::imageops::FilterType::Lanczos3)
            } else {
                img
            }
        }
        _ => img,
    };
    let mut jpg = Vec::new();
    let color = if n == 3 { ExtendedColorType::Rgb8 } else { ExtendedColorType::L8 };
    JpegEncoder::new_with_quality(&mut jpg, quality)
        .write_image(img.as_bytes(), img.width(), img.height(), color)
        .ok()?;
    if jpg.len() * 10 > s.content.len() * 9 {
        return None;
    }
    let mut dict = d.clone();
    dict.remove(b"DecodeParms");
    dict.set("Filter", "DCTDecode");
    dict.set("Width", i64::from(img.width()));
    dict.set("Height", i64::from(img.height()));
    Some(Stream::new(dict, jpg).with_compression(false))
}

impl Tool for Compress {
    fn info(&self) -> &ToolInfo {
        const I: ToolInfo = info(
            "compress-pdf",
            "Compress PDF",
            "\u{E73F}",
            "Make a PDF smaller by shrinking its pictures. Text stays sharp and selectable.",
            &["shrink", "reduce", "smaller", "size", "optimize", "email"],
        );
        &I
    }

    fn options(&self) -> Vec<OptionDef> {
        vec![OptionDef::choice("level", "Quality", Level::Medium)]
    }

    fn run(&self, input: &Input, o: &Options, ctx: &Ctx) -> Result<Output> {
        let src = input.file()?;
        page_count(ctx, input, src)?;
        let size = std::fs::metadata(src)?.len();
        ctx.need_space(src, size * 2)?;
        let (dpi, quality) = match o.choice("level") {
            Level::High => (220.0, 85),
            Level::Medium => (150.0, 70),
            Level::Low => (96.0, 50),
        };
        // qpdf writes a clean, unprotected copy to memory for lopdf to edit.
        let mut args = args![src];
        args.extend(password_arg(input, src));
        args.extend(args!["--decrypt", "-"]);
        let plain = qpdf(ctx, src, &args)?.stdout;
        let mut doc = Document::load_mem(&plain).map_err(lopdf_err)?;
        let was_protected = password(input, src).is_some();
        ctx.progress(0.1, "");
        let shown = shown_sizes(ctx, &doc)?;
        let ids: Vec<ObjectId> = doc.objects.keys().copied().collect();
        let smaller = Mutex::new(Vec::new());
        parts(ctx, ids.len(), (0.1, 0.9), |i| {
            let id = &ids[i];
            let new = match doc.objects.get(id) {
                Some(Object::Stream(s)) => shrink(&doc, s, shown.get(id).copied(), dpi, quality),
                _ => None,
            };
            if let Some(s) = new {
                smaller.lock().unwrap_or_else(PoisonError::into_inner).push((*id, Object::Stream(s)));
            }
            Ok(())
        })?;
        doc.objects.extend(smaller.into_inner().unwrap_or_else(PoisonError::into_inner));
        let work = ctx.output(src, "", "pdf")?;
        doc.save(work.path())?;
        let out = ctx.output(src, "-compressed", "pdf")?;
        let tidy = args![
            work.path(),
            "--object-streams=generate",
            "--recompress-flate",
            "--compression-level=9",
            out.path()
        ];
        qpdf(ctx, src, &tidy)?;
        if std::fs::metadata(out.path())?.len() >= size {
            return Ok(Output::file(ctx.copy_original(src, "-compressed")?)
                .note("Already well compressed, so this is a copy of the original."));
        }
        let done = Output::file(out.commit()?);
        Ok(if was_protected { done.note("The smaller copy has no password.") } else { done })
    }
}

// ---- Rotate ----

choices!(Turn { Right = "90° right", Left = "90° left", Half = "180°" });

pub struct Rotate;

impl Tool for Rotate {
    fn info(&self) -> &ToolInfo {
        const I: ToolInfo = info(
            "rotate-pdf",
            "Rotate PDF",
            "\u{E7AD}",
            "Turn all pages or only some of them.",
            &["turn", "sideways", "upside down", "orientation", "landscape", "portrait"],
        );
        &I
    }

    fn options(&self) -> Vec<OptionDef> {
        let mut o = vec![OptionDef::choice("turn", "Rotate", Turn::Right)];
        o.extend(which_options());
        o
    }

    fn validate(&self, _: &Input, o: &Options) -> std::result::Result<(), String> {
        check_which(o)
    }

    fn run(&self, input: &Input, o: &Options, ctx: &Ctx) -> Result<Output> {
        let src = input.file()?;
        let pages = chosen(o, page_count(ctx, input, src)?)?;
        let turn = match o.choice("turn") {
            Turn::Right => "+90",
            Turn::Left => "-90",
            Turn::Half => "+180",
        };
        let out = ctx.output(src, "-rotated", "pdf")?;
        let mut args = args![src];
        args.extend(password_arg(input, src));
        args.extend(args![format!("--rotate={turn}:{}", join_pages(&pages)), out.path()]);
        qpdf(ctx, src, &args)?;
        Ok(Output::file(out.commit()?))
    }
}

// ---- Remove pages ----

pub struct RemovePages;

impl Tool for RemovePages {
    fn info(&self) -> &ToolInfo {
        const I: ToolInfo = info(
            "remove-pages",
            "Remove Pages",
            "\u{E74D}",
            "Click the pages you do not need and save the rest.",
            &["delete", "drop", "take out", "page"],
        )
        .input(InputKind::One)
        .preview(Preview::PdfPages);
        &I
    }

    fn options(&self) -> Vec<OptionDef> {
        vec![OptionDef::new("pages", "Pages to remove", Kind::PageRange { default: "" })]
    }

    fn validate(&self, _: &Input, o: &Options) -> std::result::Result<(), String> {
        check_ranges(o.text("pages")).map_err(|e| {
            if o.text("pages").trim().is_empty() {
                "Click the pages to remove, or type them.".into()
            } else {
                e
            }
        })
    }

    fn run(&self, input: &Input, o: &Options, ctx: &Ctx) -> Result<Output> {
        let src = input.file()?;
        let pages = page_count(ctx, input, src)?;
        let drop = parse_ranges(o.text("pages"), pages).map_err(Error::msg)?;
        let keep: Vec<u32> =
            (1..=pages).filter(|p| !drop.iter().any(|(a, b)| (a..=b).contains(&p))).collect();
        if keep.is_empty() {
            return Err(Error::msg("At least one page must stay. Leave a page out of the list."));
        }
        let out = ctx.output(src, "-pages-removed", "pdf")?;
        let mut args = args![src];
        args.extend(password_arg(input, src));
        args.extend(args!["--pages", ".", join_pages(&keep), "--", out.path()]);
        qpdf(ctx, src, &args)?;
        Ok(Output::file(out.commit()?).note(format!("{} pages left", keep.len())))
    }
}

// ---- Passwords ----

pub struct AddPassword;

impl Tool for AddPassword {
    fn info(&self) -> &ToolInfo {
        const I: ToolInfo = info(
            "add-password",
            "Add Password",
            "\u{E72E}",
            "Lock a PDF with a password, using AES-256 encryption.",
            &["protect", "encrypt", "lock", "secure", "permissions"],
        );
        &I
    }

    fn options(&self) -> Vec<OptionDef> {
        vec![
            OptionDef::new("password", "Password", Kind::Password)
                .help("There is no way back in without it."),
            OptionDef::new("again", "Password again", Kind::Password),
            OptionDef::toggle("print", "Allow printing", true),
            OptionDef::toggle("copy", "Allow copying text", true)
                .help("Some PDF readers ignore the printing and copying limits."),
        ]
    }

    fn validate(&self, _: &Input, o: &Options) -> std::result::Result<(), String> {
        match (o.text("password"), o.text("again")) {
            ("", _) => Err("Type a password.".into()),
            // 127 bytes is the limit of the format; more would be cut off silently.
            (a, _) if a.len() > 127 => Err("The password is too long. Use at most 127 characters.".into()),
            (a, b) if a != b => Err("The two passwords are not the same.".into()),
            _ => Ok(()),
        }
    }

    fn run(&self, input: &Input, o: &Options, ctx: &Ctx) -> Result<Output> {
        let src = input.file()?;
        page_count(ctx, input, src)?;
        let out = ctx.output(src, "-protected", "pdf")?;
        // The owner password would lift the limits, so nobody gets to know it.
        let owner = uuid::Uuid::new_v4().simple();
        let mut args = args![src];
        args.extend(password_arg(input, src));
        args.extend(args![
            "--encrypt",
            format!("--user-password={}", o.text("password")),
            format!("--owner-password={owner}"),
            "--bits=256",
            format!("--print={}", if o.on("print") { "full" } else { "none" }),
            format!("--extract={}", if o.on("copy") { "y" } else { "n" }),
            "--",
            out.path(),
        ]);
        qpdf(ctx, src, &args)?;
        Ok(Output::file(out.commit()?))
    }
}

pub struct RemovePassword;

impl Tool for RemovePassword {
    fn info(&self) -> &ToolInfo {
        const I: ToolInfo = info(
            "remove-password",
            "Remove Password",
            "\u{E785}",
            "Save an unlocked copy of a PDF. You need to know its password.",
            &["unlock", "decrypt", "unprotect"],
        );
        &I
    }

    fn options(&self) -> Vec<OptionDef> {
        vec![]
    }

    fn run(&self, input: &Input, _: &Options, ctx: &Ctx) -> Result<Output> {
        let src = input.file()?;
        page_count(ctx, input, src)?;
        let out = ctx.output(src, "-unlocked", "pdf")?;
        let mut args = args![src];
        args.extend(password_arg(input, src));
        args.extend(args!["--decrypt", out.path()]);
        qpdf(ctx, src, &args)?;
        let done = Output::file(out.commit()?);
        Ok(if password(input, src).is_none() {
            done.note("This PDF did not need a password to open.")
        } else {
            done
        })
    }
}

// ---- Drawing on pages ----

/// Text to draw, in points as the page is seen, from its bottom left corner.
struct Stamp<'t> {
    text: &'t str,
    size: f32,
    color: PdfColor,
    angle: f32,
    /// Where the middle of the text goes.
    at: Vec<(f32, f32)>,
}

/// Built-in Helvetica covers Western text. Others need a Windows font, which is embedded.
fn font_for(doc: &mut PdfDocument, text: &str) -> Result<PdfFontToken> {
    if text.chars().all(|c| matches!(c, ' '..='~' | '\u{A0}'..='\u{FF}')) {
        return Ok(doc.fonts_mut().helvetica());
    }
    let root = std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
    doc.fonts_mut().load_true_type_from_file(&root.join("Fonts").join("segoeui.ttf"), true).map_err(pdf_err)
}

fn check_text(text: &str) -> std::result::Result<(), String> {
    match text.chars().find(|c| *c > '\u{2E7F}' || ('\u{0590}'..'\u{0E80}').contains(c)) {
        Some(c) => Err(format!("\"{c}\" cannot be drawn yet. Use Latin, Greek or Cyrillic letters.")),
        None => Ok(()),
    }
}

fn text_width(doc: &PdfDocument, font: PdfFontToken, text: &str, size: f32) -> Result<f32> {
    let t = PdfPageTextObject::new(doc, text, font, PdfPoints::new(size)).map_err(pdf_err)?;
    let b = t.bounds().map_err(pdf_err)?;
    Ok(b.right().value - b.left().value)
}

fn stamp<'a>(doc: &PdfDocument<'a>, page: &mut PdfPage<'a>, font: PdfFontToken, s: &Stamp) -> Result<()> {
    let turn = match page.rotation().map_err(pdf_err)? {
        PdfPageRenderRotation::None => 0,
        PdfPageRenderRotation::Degrees90 => 90,
        PdfPageRenderRotation::Degrees180 => 180,
        PdfPageRenderRotation::Degrees270 => 270,
    };
    let (vw, vh) = (page.width().value, page.height().value);
    // Page contents ignore the page's own rotation and may not start at zero.
    let b = page.boundaries();
    let origin = b
        .crop()
        .or_else(|_| b.media())
        .map_or((0.0, 0.0), |b| (b.bounds.left().value, b.bounds.bottom().value));
    let half = text_width(doc, font, s.text, s.size)? / 2.0;
    for &(u, v) in &s.at {
        let (x, y) = match turn {
            90 => (vh - v, u),
            180 => (vw - u, vh - v),
            270 => (v, vw - u),
            _ => (u, v),
        };
        let mut t = PdfPageTextObject::new(doc, s.text, font, PdfPoints::new(s.size)).map_err(pdf_err)?;
        t.set_fill_color(s.color).map_err(pdf_err)?;
        t.translate(PdfPoints::new(-half), PdfPoints::new(-s.size * 0.35)).map_err(pdf_err)?;
        t.rotate_counter_clockwise_degrees(s.angle + turn as f32).map_err(pdf_err)?;
        t.translate(PdfPoints::new(x + origin.0), PdfPoints::new(y + origin.1)).map_err(pdf_err)?;
        page.objects_mut().add_text_object(t).map_err(pdf_err)?;
    }
    Ok(())
}

/// Saves what PDFium changed, then lets qpdf pack it.
fn save_drawn(ctx: &Ctx, doc: &PdfDocument, src: &Path, suffix: &str) -> Result<Pending> {
    let raw = ctx.output(src, "", "pdf")?;
    doc.save_to_file(raw.path()).map_err(pdf_err)?;
    let out = ctx.output(src, suffix, "pdf")?;
    let pack = [raw.path().into(), "--object-streams=generate".into(), out.path().into()];
    qpdf(ctx, src, &pack)?;
    Ok(out)
}

/// An unprotected copy to draw on, when the original needs a password.
fn unlocked(ctx: &Ctx, input: &Input, src: &Path) -> Result<Option<Pending>> {
    if password(input, src).is_none() {
        return Ok(None);
    }
    let copy = ctx.output(src, "", "pdf")?;
    let mut args = args![src];
    args.extend(password_arg(input, src));
    args.extend(args!["--decrypt", copy.path()]);
    qpdf(ctx, src, &args)?;
    Ok(Some(copy))
}

/// Runs `draw` on every page and saves the result.
fn draw_pages(
    ctx: &Ctx,
    input: &Input,
    suffix: &str,
    text_for_font: &str,
    draw: impl for<'a> Fn(&PdfDocument<'a>, &mut PdfPage<'a>, PdfFontToken, u32, u32) -> Result<()>,
) -> Result<Output> {
    let src = input.file()?;
    page_count(ctx, input, src)?;
    ctx.need_space(src, std::fs::metadata(src)?.len() * 2)?;
    let copy = unlocked(ctx, input, src)?;
    let path = copy.as_ref().map_or(src.as_path(), Pending::path);
    let out = with_pdfium(ctx, |p| {
        let mut doc = open(p, &Input::default(), path)?;
        let font = font_for(&mut doc, text_for_font)?;
        let total = doc.pages().len() as u32;
        for i in 0..total {
            ctx.check()?;
            let mut page = doc.pages().get(i as _).map_err(pdf_err)?;
            draw(&doc, &mut page, font, i, total)?;
            ctx.progress(0.9 * (i + 1) as f32 / total as f32, "");
        }
        save_drawn(ctx, &doc, src, suffix)
    })?;
    let done = Output::file(out.commit()?);
    Ok(if copy.is_some() { done.note("The new copy has no password.") } else { done })
}

choices!(Layout { Centre = "Once, in the centre", Tiled = "Tiled over the page" });

pub struct Watermark;

impl Watermark {
    fn draw<'a>(
        o: &Options,
        doc: &PdfDocument<'a>,
        page: &mut PdfPage<'a>,
        font: PdfFontToken,
    ) -> Result<()> {
        let (w, h) = (page.width().value, page.height().value);
        let text = o.text("text").trim();
        let size = o.number("size") as f32;
        let [r, g, b] = parse_color(o.text("color")).unwrap_or_default();
        let color = PdfColor::new(r, g, b, (o.number("opacity") * 2.55).round() as u8);
        let angle = if o.on("diagonal") { h.atan2(w).to_degrees().min(60.0) } else { 0.0 };
        let at = if o.choice::<Layout>("layout") == Layout::Centre {
            vec![(w / 2.0, h / 2.0)]
        } else {
            let wide = text_width(doc, font, text, size)?;
            let (sin, cos) = angle.to_radians().sin_cos();
            let step = ((wide * cos + size).max(size * 3.0) + size, wide * sin + size * 3.0);
            let (nx, ny) = ((w / step.0).ceil(), (h / step.1).ceil());
            if nx * ny > 100_000.0 {
                return Err(Error::msg(
                    "This page is too large to fill with text. Use a bigger text size or write it once.",
                ));
            }
            let (nx, ny) = (nx as i32 + 1, ny as i32 + 1);
            let spot = |n: i32, count: i32, step: f32, whole: f32| {
                whole / 2.0 + (n as f32 - (count - 1) as f32 / 2.0) * step
            };
            (0..ny)
                .flat_map(|j| (0..nx).map(move |i| (spot(i, nx, step.0, w), spot(j, ny, step.1, h))))
                .collect()
        };
        stamp(doc, page, font, &Stamp { text, size, color, angle, at })
    }
}

impl Tool for Watermark {
    fn info(&self) -> &ToolInfo {
        const I: ToolInfo = info(
            "watermark-pdf",
            "Watermark PDF",
            "\u{EB42}",
            "Write a see-through text over every page, such as DRAFT.",
            &["stamp", "draft", "confidential", "text", "overlay", "copyright"],
        )
        .preview(Preview::Watermark);
        &I
    }

    fn options(&self) -> Vec<OptionDef> {
        vec![
            OptionDef::new("text", "Text", Kind::Text { default: "DRAFT", placeholder: "Such as DRAFT" }),
            OptionDef::number("size", "Text size", (6.0, 300.0, 1.0), 72.0, "pt"),
            OptionDef::new("color", "Colour", Kind::Color("#808080")),
            OptionDef::number("opacity", "Opacity", (1.0, 100.0, 1.0), 30.0, "%"),
            OptionDef::toggle("diagonal", "Diagonal", true),
            OptionDef::choice("layout", "Layout", Layout::Centre),
        ]
    }

    fn validate(&self, _: &Input, o: &Options) -> std::result::Result<(), String> {
        if o.text("text").trim().is_empty() {
            return Err("Type the watermark text.".into());
        }
        check_text(o.text("text"))?;
        check_color(o.text("color"))
    }

    fn preview(&self, input: &Input, o: &Options, ctx: &Ctx) -> Result<Picture> {
        let src = input.file()?;
        with_pdfium(ctx, |p| {
            let mut doc = open(p, input, src)?;
            let font = font_for(&mut doc, o.text("text"))?;
            let mut page = doc.pages().first().map_err(pdf_err)?;
            if self.validate(input, o).is_ok() {
                Self::draw(o, &doc, &mut page, font)?;
            }
            render_fit(&page, (900, 600))
        })
    }

    fn run(&self, input: &Input, o: &Options, ctx: &Ctx) -> Result<Output> {
        draw_pages(ctx, input, "-watermarked", o.text("text"), |doc, page, font, _, _| {
            Self::draw(o, doc, page, font)
        })
    }
}

choices!(Position {
    BottomCentre = "Bottom centre",
    BottomLeft = "Bottom left",
    BottomRight = "Bottom right",
    TopCentre = "Top centre",
    TopLeft = "Top left",
    TopRight = "Top right",
});
choices!(NumberFormat { Plain = "1", Of = "1 / 10", Words = "Page 1 of 10" });

pub struct PageNumbers;

impl Tool for PageNumbers {
    fn info(&self) -> &ToolInfo {
        const I: ToolInfo = info(
            "page-numbers",
            "Page Numbers",
            "\u{E8A5}",
            "Print a number on every page, where and how you like.",
            &["number", "footer", "header", "count", "pagination"],
        );
        &I
    }

    fn options(&self) -> Vec<OptionDef> {
        vec![
            OptionDef::choice("position", "Position", Position::BottomCentre),
            OptionDef::choice("format", "Format", NumberFormat::Plain),
            OptionDef::number("start", "First number", (0.0, 100_000.0, 1.0), 1.0, ""),
            OptionDef::toggle("skip", "Skip the first page", false)
                .help("The first page stays blank but still counts."),
        ]
    }

    fn run(&self, input: &Input, o: &Options, ctx: &Ctx) -> Result<Output> {
        let start = o.number("start") as u32;
        draw_pages(ctx, input, "-numbered", "1", |doc, page, font, i, total| {
            if i == 0 && o.on("skip") {
                return Ok(());
            }
            let (n, last) = (start + i, start + total - 1);
            let text = match o.choice("format") {
                NumberFormat::Plain => n.to_string(),
                NumberFormat::Of => format!("{n} / {last}"),
                NumberFormat::Words => format!("Page {n} of {last}"),
            };
            let size = 11.0;
            let (w, h) = (page.width().value, page.height().value);
            let half = text_width(doc, font, &text, size)? / 2.0;
            let (margin, low, high) = (36.0, 28.0, h - 28.0);
            let (left, right) = (margin + half, w - margin - half);
            let at = match o.choice("position") {
                Position::BottomCentre => (w / 2.0, low),
                Position::BottomLeft => (left, low),
                Position::BottomRight => (right, low),
                Position::TopCentre => (w / 2.0, high),
                Position::TopLeft => (left, high),
                Position::TopRight => (right, high),
            };
            let color = PdfColor::new(0, 0, 0, 255);
            stamp(doc, page, font, &Stamp { text: &text, size, color, angle: 0.0, at: vec![at] })
        })
    }
}

// ---- Images to PDF ----

choices!(PageSize { Fit = "Fit image", A4 = "A4", Letter = "Letter" });
choices!(Orientation { Auto = "Automatic", Portrait = "Portrait", Landscape = "Landscape" });

pub struct FromImages;

impl Tool for FromImages {
    fn info(&self) -> &ToolInfo {
        const I: ToolInfo = ToolInfo::new(
            "images-pdf",
            "Images to PDF",
            Category::Pdf,
            "\u{E91B}",
            images::EXT,
            "Put pictures or scans into one PDF, one per page.",
            &["combine", "jpg to pdf", "photo", "scan", "convert", "png"],
        )
        .input(InputKind::Combine { min: 1 });
        &I
    }

    fn options(&self) -> Vec<OptionDef> {
        let paper: &[&str] = &["A4", "Letter"];
        vec![
            OptionDef::choice("size", "Page size", PageSize::Fit),
            OptionDef::choice("orientation", "Orientation", Orientation::Auto).when("size", paper),
            OptionDef::number("margin", "Margin", (0.0, 50.0, 1.0), 10.0, "mm").when("size", paper),
        ]
    }

    fn run(&self, input: &Input, o: &Options, ctx: &Ctx) -> Result<Output> {
        let first = input.file()?;
        let margin = PdfPoints::from_mm(o.number("margin") as f32).value;
        // Prepared outside the PDFium turn, because this is the slow part.
        let work = tempdir()?;
        let mut sizes = Vec::new();
        for (i, f) in input.files.iter().enumerate() {
            let (jpg, w, h) = images::jpeg_for_pdf(ctx, f)?;
            std::fs::write(work.0.join(format!("{i}.jpg")), jpg)?;
            sizes.push((w as f32, h as f32));
            ctx.progress(0.7 * (i + 1) as f32 / input.files.len() as f32, "");
        }
        let out = with_pdfium(ctx, |p| {
            let mut doc = p.create_new_pdf().map_err(pdf_err)?;
            for (i, &(w, h)) in sizes.iter().enumerate() {
                ctx.check()?;
                let paper = match o.choice("size") {
                    PageSize::Fit => None,
                    PageSize::A4 => Some((595.28, 841.89)),
                    PageSize::Letter => Some((612.0, 792.0)),
                };
                // Without paper, one pixel is 1/96 inch, as on screen.
                let (pw, ph, m) = match paper {
                    None => (w * 0.75, h * 0.75, 0.0),
                    Some((a, b)) => match o.choice("orientation") {
                        Orientation::Landscape => (b, a, margin),
                        Orientation::Auto if w > h => (b, a, margin),
                        _ => (a, b, margin),
                    },
                };
                let k = ((pw - 2.0 * m) / w).min((ph - 2.0 * m) / h);
                let (iw, ih) = (w * k, h * k);
                let mut img = PdfPageImageObject::new_from_jpeg_file(&doc, &work.0.join(format!("{i}.jpg")))
                    .map_err(pdf_err)?;
                img.scale(iw, ih).map_err(pdf_err)?;
                img.translate(PdfPoints::new((pw - iw) / 2.0), PdfPoints::new((ph - ih) / 2.0))
                    .map_err(pdf_err)?;
                let size = PdfPagePaperSize::Custom(PdfPoints::new(pw), PdfPoints::new(ph));
                let mut page = doc.pages_mut().create_page_at_end(size).map_err(pdf_err)?;
                page.objects_mut().add_image_object(img).map_err(pdf_err)?;
            }
            save_drawn(ctx, &doc, first, "")
        })?;
        Ok(Output::file(out.commit()?))
    }
}

// ---- PDF to images ----

choices!(StillFormat { Png = "PNG", Jpg = "JPG" });
choices!(Dpi { D150 = "150 dpi", D72 = "72 dpi", D300 = "300 dpi" });

pub struct ToImages;

impl Tool for ToImages {
    fn info(&self) -> &ToolInfo {
        const I: ToolInfo = info(
            "pdf-images",
            "PDF to Images",
            "\u{E8B9}",
            "Save each page as a PNG or JPG picture.",
            &["png", "jpg", "jpeg", "convert", "render", "picture", "page"],
        );
        &I
    }

    fn options(&self) -> Vec<OptionDef> {
        let mut o = vec![
            OptionDef::choice("format", "Format", StillFormat::Png),
            OptionDef::choice("dpi", "Sharpness", Dpi::D150),
        ];
        o.extend(which_options());
        o
    }

    fn validate(&self, _: &Input, o: &Options) -> std::result::Result<(), String> {
        check_which(o)
    }

    fn run(&self, input: &Input, o: &Options, ctx: &Ctx) -> Result<Output> {
        let src = input.file()?;
        let total = page_count(ctx, input, src)?;
        let pages = chosen(o, total)?;
        let dpi = match o.choice("dpi") {
            Dpi::D72 => 72.0,
            Dpi::D150 => 150.0,
            Dpi::D300 => 300.0,
        };
        let png = o.choice::<StillFormat>("format") == StillFormat::Png;
        let out = ctx.output_folder(src, "-pages")?;
        let digits = total.to_string().len();
        // PDFium draws one page at a time, but saving the pictures is most of the work.
        parts(ctx, pages.len(), (0.0, 1.0), |i| {
            let n = pages[i];
            let size_of_page = |doc: &PdfDocument| -> Result<(u32, u32)> {
                let page = doc.pages().get((n - 1) as _).map_err(pdf_err)?;
                let (w, h) = (page.width().value * dpi / 72.0, page.height().value * dpi / 72.0);
                // Posters at 300 dpi would need gigabytes.
                let k = (16_000.0 / w.max(h)).min(1.0);
                Ok((((w * k).round() as u32).max(1), ((h * k).round() as u32).max(1)))
            };
            let (w, h) = with_pdfium(ctx, |p| size_of_page(&open(p, input, src)?))?;
            // A poster takes about a gigabyte, so only one of those at a time, across all files.
            static HUGE: Mutex<()> = Mutex::new(());
            let _one = (u64::from(w) * u64::from(h) > 30_000_000)
                .then(|| HUGE.lock().unwrap_or_else(PoisonError::into_inner));
            let pic = with_pdfium(ctx, |p| {
                let doc = open(p, input, src)?;
                render(&doc.pages().get((n - 1) as _).map_err(pdf_err)?, w, h)
            })?;
            let rgb = image::RgbaImage::from_raw(pic.width, pic.height, pic.rgba)
                .map(|i| DynamicImage::ImageRgba8(i).into_rgb8())
                .ok_or_else(|| Error::msg(format!("Page {n} could not be drawn.")))?;
            let file = out.path().join(format!("page-{n:0digits$}.{}", if png { "png" } else { "jpg" }));
            let saved = if png {
                rgb.save(&file)
            } else {
                rgb.write_with_encoder(JpegEncoder::new_with_quality(std::fs::File::create(&file)?, 90))
            };
            saved.map_err(|e| Error::with("A page could not be saved. Check the free disk space.", e))?;
            Ok(())
        })?;
        let n = pages.len();
        Ok(Output::file(out.commit()?).note(format!("{n} {}", if n == 1 { "picture" } else { "pictures" })))
    }
}

// ---- Extract text ----

pub struct ExtractText;

impl Tool for ExtractText {
    fn info(&self) -> &ToolInfo {
        const I: ToolInfo = info(
            "pdf-text",
            "Extract Text",
            "\u{E8D2}",
            "Get the text of a PDF to copy or save. Can read scanned pages too.",
            &["copy", "txt", "ocr", "scan", "words", "read"],
        );
        &I
    }

    fn options(&self) -> Vec<OptionDef> {
        vec![
            OptionDef::toggle("ocr", "Read scanned pages", false)
                .help("Uses Windows text recognition on pages that have no text of their own."),
            ocr_language_option().when("ocr", &["true"]),
            OptionDef::toggle("save", "Save a .txt file for each PDF", true),
        ]
    }

    fn run(&self, input: &Input, o: &Options, ctx: &Ctx) -> Result<Output> {
        let src = input.file()?;
        let pages = page_count(ctx, input, src)?;
        let (mut all, mut empty) = (Vec::new(), 0);
        for i in 0..pages {
            ctx.check()?;
            let (mut text, scan) = with_pdfium(ctx, |p| {
                let doc = open(p, input, src)?;
                let page = doc.pages().get(i as _).map_err(pdf_err)?;
                // `all()` clips to the page size before rotation and so loses text on turned pages.
                let text = page.text().map_err(pdf_err)?;
                let text: String = text.chars().iter().filter_map(|c| c.unicode_char()).collect();
                let has_text = text.chars().any(|c| !c.is_whitespace());
                // About 200 dpi is what text recognition likes.
                let scan =
                    if !has_text && o.on("ocr") { Some(render_fit(&page, (1700, 2300))?) } else { None };
                Ok((if has_text { text } else { String::new() }, scan))
            })?;
            if let Some(pic) = scan {
                let mut png = Vec::new();
                image::codecs::png::PngEncoder::new(&mut png)
                    .write_image(&pic.rgba, pic.width, pic.height, ExtendedColorType::Rgba8)
                    .map_err(|e| Error::with("A page could not be read.", e))?;
                text = read_text(ctx, &png, o.choice_id("language"))?;
            }
            if text.is_empty() {
                empty += 1;
            }
            all.push(text.trim_end().to_string());
            ctx.progress((i + 1) as f32 / pages as f32, "");
        }
        let text = all.join("\r\n\r\n");
        let mut out = Output::text(text.trim());
        if o.on("save") && !text.trim().is_empty() {
            out.files.push(save_text(ctx.output(src, "", "txt")?, text.trim())?);
        }
        let which =
            if empty == pages { "No page has".into() } else { format!("{empty} of {pages} pages have no") };
        Ok(match (empty, o.on("ocr")) {
            (0, _) => out,
            (_, true) => out.note(format!("{which} text that could be read.")),
            (_, false) => out.note(format!(
                "{which} text. If these are scans, turn on \"Read scanned pages\" and start again."
            )),
        })
    }
}
