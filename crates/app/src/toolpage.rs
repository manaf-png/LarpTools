//! One tool's page: files, options, previews, running it and showing results.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use slint::{Color, ComponentHandle, Image, ModelRc, SharedPixelBuffer, SharedString, VecModel};
use workbench_core::ctx::{Cancel, Ctx};
use workbench_core::describe::{FileInfo, describe};
use workbench_core::jobs::{Job, JobEvent};
use workbench_core::preview::{self, Picture};
use workbench_core::tool::{
    Input, InputKind, Kind, OptionDef, Options, Output, Preview, Tool as CoreTool, Value, format_size,
    format_time, parse_time, validate,
};
use workbench_core::tools::{audio, download, images, pdf};
use workbench_core::{Error, tools, win};

use crate::state::{State, dialog, post, with};
use crate::{
    FileRow, MainWindow, Opt, OptKind, PageThumb, PreviewKind, ResultRow, RowState, Tool, player, sync,
};

#[derive(Default, Clone)]
struct RowStatus {
    state: RowState,
    progress: f32,
    message: String,
    details: String,
}

pub struct Running {
    cancel: Cancel,
    queued: bool,
    pub progress: f32,
    text: String,
}

struct Done {
    path: PathBuf,
    detail: String,
}

/// Trim positions in seconds, or crop edges as fractions of the picture.
#[derive(Default)]
struct PreviewState {
    /// What the current picture belongs to, to know when to load another.
    key: Option<PathBuf>,
    picture: Option<Image>,
    note: String,
    duration: f64,
    size: (u32, u32),
    start: f64,
    end: f64,
    position: f64,
    crop: [f64; 4],
    pages: Vec<Image>,
    player: Option<Cancel>,
    /// Cancels the last background picture request.
    load: Cancel,
}

pub struct ToolState {
    pub tool: &'static dyn CoreTool,
    defs: Vec<OptionDef>,
    options: Options,
    /// What is typed in number boxes, kept until it is a valid number.
    typed: HashMap<&'static str, String>,
    input: Input,
    infos: HashMap<PathBuf, FileInfo>,
    thumbs: HashMap<PathBuf, Image>,
    rows: HashMap<PathBuf, RowStatus>,
    pub job: Option<Running>,
    results: Vec<Done>,
    status: String,
    status_bad: bool,
    note: String,
    out_text: Option<String>,
    save: Vec<(&'static str, Vec<u8>)>,
    hint: String,
    confirm: bool,
    live: Cancel,
    preview: PreviewState,
}

struct Models {
    files: Rc<VecModel<FileRow>>,
    options: Rc<VecModel<Opt>>,
    pages: Rc<VecModel<PageThumb>>,
}

thread_local! {
    // Replaced when another tool opens, so controls never carry over.
    static MODELS: std::cell::RefCell<Models> = std::cell::RefCell::new(Models {
        files: Rc::default(),
        options: Rc::default(),
        pages: Rc::default(),
    });
}

pub fn image(p: &Picture) -> Image {
    Image::from_rgba8(SharedPixelBuffer::clone_from_slice(&p.rgba, p.width, p.height))
}

fn show_number(v: f64) -> String {
    format!("{}", (v * 1000.0).round() / 1000.0)
}

fn parse_color(s: &str) -> Color {
    let [r, g, b] = workbench_core::tool::parse_color(s).unwrap_or_default();
    Color::from_rgb_u8(r, g, b)
}

impl ToolState {
    pub fn new(tool: &'static dyn CoreTool, saved: Option<&Options>) -> Self {
        let defs = tool.options();
        let mut options = Options::load(&defs, saved);
        if tool.info().input == InputKind::Links {
            options.set("playlist", Value::Toggle(false)); // belongs to the last link, not to the user
        }
        Self {
            tool,
            defs,
            options,
            typed: HashMap::new(),
            input: Input::default(),
            infos: HashMap::new(),
            thumbs: HashMap::new(),
            rows: HashMap::new(),
            job: None,
            results: Vec::new(),
            status: String::new(),
            status_bad: false,
            note: String::new(),
            out_text: None,
            save: Vec::new(),
            hint: String::new(),
            confirm: false,
            live: Cancel::default(),
            preview: PreviewState { crop: [0.0, 0.0, 1.0, 1.0], ..PreviewState::default() },
        }
    }

    fn is_text(&self) -> bool {
        matches!(self.tool.info().input, InputKind::Text { .. } | InputKind::Generate)
    }

    /// A text tool with nothing in it yet.
    fn is_empty_text(&self) -> bool {
        let info = self.tool.info();
        matches!(info.input, InputKind::Text { .. })
            && info.preview != Preview::Qr
            && self.input.files.is_empty()
            && self.input.text.is_empty()
    }

    pub fn cancel(&self) {
        if let Some(j) = &self.job {
            j.cancel.cancel();
        }
    }

    pub fn stop_player(&mut self) {
        if let Some(p) = self.preview.player.take() {
            p.cancel();
        }
    }

    fn problem(&self) -> String {
        for d in self.defs.iter().filter(|d| d.visible(&self.options)) {
            if self.typed.contains_key(d.id) {
                return format!("{} must be a number.", d.label);
            }
        }
        // A text tool that is still empty is not a mistake.
        if self.is_empty_text() {
            return String::new();
        }
        validate(self.tool, &self.input, &self.options).err().unwrap_or_default()
    }

    fn option_rows(&self) -> Vec<Opt> {
        let row = |d: &OptionDef| {
            let mut o = Opt {
                label: d.label.into(),
                help: d.help.into(),
                visible: d.visible(&self.options),
                ..Opt::default()
            };
            match &d.kind {
                Kind::Choice { choices, .. } => {
                    o.kind = OptKind::Choice;
                    let labels: Vec<SharedString> = choices.iter().map(|c| c.1.as_str().into()).collect();
                    let id = self.options.choice_id(d.id);
                    o.index = choices.iter().position(|c| c.0 == id).unwrap_or(0) as i32;
                    o.choices = ModelRc::new(VecModel::from(labels));
                }
                Kind::Number { min, max, step, unit, .. } => {
                    o.kind = OptKind::Number;
                    (o.minimum, o.maximum, o.step) = (*min as f32, *max as f32, *step as f32);
                    let v = self.options.number(d.id);
                    o.number = v as f32;
                    o.text = self.typed.get(d.id).cloned().unwrap_or_else(|| show_number(v)).into();
                    o.unit = (*unit).into();
                }
                Kind::Toggle(_) => {
                    o.kind = OptKind::Toggle;
                    o.on = self.options.on(d.id);
                }
                Kind::Text { placeholder, .. } => {
                    o.kind = OptKind::Text;
                    o.placeholder = (*placeholder).into();
                }
                Kind::Password => o.kind = OptKind::Password,
                Kind::Time => {
                    o.kind = OptKind::Time;
                    o.placeholder = if d.id == "end" { "to the end" } else { "0:00" }.into();
                }
                Kind::PageRange { .. } => {
                    o.kind = OptKind::Pages;
                    o.placeholder = "such as 1-3, 5, 9-".into();
                }
                Kind::Color(_) => {
                    o.kind = OptKind::Color;
                    o.swatch = parse_color(self.options.text(d.id));
                }
            }
            if !matches!(d.kind, Kind::Number { .. } | Kind::Choice { .. } | Kind::Toggle(_)) {
                o.text = self.options.text(d.id).into();
            }
            o
        };
        self.defs.iter().map(row).collect()
    }

    /// Choice lists compare by identity, so keep the old one when only other fields changed.
    fn sync_options(&self, model: &VecModel<Opt>) {
        use slint::Model as _;
        let mut rows = self.option_rows();
        for (i, row) in rows.iter_mut().enumerate() {
            if let Some(old) = model.row_data(i)
                && old.choices.iter().eq(row.choices.iter())
            {
                row.choices = old.choices;
            }
        }
        sync(model, rows);
    }

    fn file_rows(&self) -> Vec<FileRow> {
        let running = self.job.is_some();
        let row = |p: &PathBuf| {
            let status = self.rows.get(p).cloned().unwrap_or_default();
            let info = self.infos.get(p);
            let link = self.tool.info().input == InputKind::Links;
            let icon = match p {
                _ if link => "\u{E774}",
                p if tools::audio_ext(p) => "\u{E8D6}",
                _ => "\u{E7C3}",
            };
            let file_name = p.file_name().unwrap_or_default().to_string_lossy();
            let name = info.and_then(|i| i.title.as_deref()).unwrap_or(&file_name);
            FileRow {
                name: name.into(),
                detail: info.map_or("Reading...", |i| i.detail.as_str()).into(),
                icon: icon.into(),
                thumb: self.thumbs.get(p).cloned().unwrap_or_default(),
                has_thumb: self.thumbs.contains_key(p),
                state: status.state,
                progress: status.progress,
                message: status.message.into(),
                error_details: status.details.into(),
                locked: !running && info.is_some_and(|i| i.locked),
                password: self.input.passwords.get(p).map(String::as_str).unwrap_or_default().into(),
            }
        };
        self.input.files.iter().map(row).collect()
    }
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>, depth: u32) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = entries.flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        if !p.is_dir() {
            out.push(p);
        } else if depth > 0 && !p.is_symlink() {
            walk(&p, out, depth - 1);
        }
    }
}

fn left_text(left: Duration) -> String {
    match left.as_secs() {
        s @ 0..60 => format!("about {} seconds left", s + 1),
        s @ 60..3600 => format!("about {} minutes left", s.div_ceil(60)),
        s => format!("about {:.1} hours left", s as f64 / 3600.0),
    }
}

impl State {
    fn cur(&mut self) -> Option<&mut ToolState> {
        self.tools.get_mut(self.current?)
    }

    /// Fills the page for a newly opened tool.
    pub fn show_tool(&mut self) {
        let Some(t) = self.current.and_then(|id| self.tools.get(id)) else { return };
        let info = t.tool.info();
        let g = self.ui.global::<Tool>();
        g.set_id(info.id.into());
        g.set_name(info.name.into());
        g.set_description(info.description.into());
        g.set_icon(info.icon.into());
        g.set_takes_text(t.is_text());
        g.set_has_input(matches!(info.input, InputKind::Text { .. }));
        g.set_takes_links(info.input == InputKind::Links);
        g.set_takes_files(!matches!(
            info.input,
            InputKind::Links | InputKind::Generate | InputKind::Text { files: false }
        ));
        g.set_many(!matches!(info.input, InputKind::One));
        g.set_ordered(matches!(info.input, InputKind::Combine { .. }));
        g.set_types(info.extensions.join(", ").into());
        g.set_input_text(t.input.text.as_str().into());
        MODELS.with_borrow_mut(|m| {
            *m = Models { files: Rc::default(), options: Rc::default(), pages: Rc::default() };
            g.set_files(m.files.clone().into());
            g.set_options(m.options.clone().into());
            g.set_pages(m.pages.clone().into());
        });
        self.refresh();
        self.changed();
    }

    /// Brings the page in line with the state.
    pub fn refresh(&mut self) {
        let Some(t) = self.current.and_then(|id| self.tools.get(id)) else { return };
        let g = self.ui.global::<Tool>();
        MODELS.with_borrow(|m| {
            t.sync_options(&m.options);
            sync(&m.files, t.file_rows());
        });
        g.set_problem(t.problem().into());
        g.set_hint(t.hint.as_str().into());
        g.set_status(t.status.as_str().into());
        g.set_status_bad(t.status_bad);
        g.set_note(t.note.as_str().into());
        g.set_has_output_text(t.out_text.is_some() || (t.is_text() && !t.save.is_empty()));
        g.set_output_text(t.out_text.as_deref().unwrap_or_default().into());
        g.set_has_save(!t.save.is_empty());
        let results: Vec<_> = t
            .results
            .iter()
            .map(|d| ResultRow {
                name: d.path.file_name().unwrap_or_default().to_string_lossy().as_ref().into(),
                detail: d.detail.as_str().into(),
                folder: d.path.is_dir(),
            })
            .collect();
        g.set_can_retry(t.job.is_none() && t.rows.values().any(|r| r.state == RowState::Failed));
        g.set_results(ModelRc::new(VecModel::from(results)));
        self.refresh_progress();
        self.refresh_preview();
    }

    fn refresh_progress(&self) {
        let Some(t) = self.current.and_then(|id| self.tools.get(id)) else { return };
        let g = self.ui.global::<Tool>();
        g.set_running(t.job.is_some());
        if let Some(j) = &t.job {
            g.set_queued(j.queued);
            g.set_progress(j.progress);
            g.set_progress_text(j.text.as_str().into());
        }
    }

    fn refresh_preview(&self) {
        let Some(t) = self.current.and_then(|id| self.tools.get(id)) else { return };
        let g = self.ui.global::<Tool>();
        let p = &t.preview;
        g.set_preview(match t.tool.info().preview {
            Preview::None => PreviewKind::None,
            Preview::TrimVideo | Preview::TrimAudio => PreviewKind::Trim,
            Preview::CropVideo | Preview::CropImage => PreviewKind::Crop,
            Preview::PdfPages => PreviewKind::Pages,
            Preview::Watermark | Preview::Qr => PreviewKind::Picture,
            Preview::AudioCompare => PreviewKind::Compare,
        });
        if t.tool.info().preview == Preview::PdfPages {
            let picked = t.picked_pages();
            let row = |(i, p): (usize, &Image)| PageThumb {
                picture: p.clone(),
                picked: picked.binary_search(&(i as u32 + 1)).is_ok(),
            };
            let rows = p.pages.iter().enumerate().map(row).collect();
            MODELS.with_borrow(|m| sync(&m.pages, rows));
        }
        g.set_wave(t.tool.info().preview == Preview::TrimAudio);
        g.set_has_picture(p.picture.is_some());
        g.set_picture(p.picture.clone().unwrap_or_default());
        g.set_preview_note(p.note.as_str().into());
        g.set_duration(p.duration as f32);
        g.set_trim_start(p.start as f32);
        g.set_trim_end(p.end as f32);
        g.set_position(p.position as f32);
        g.set_playing(p.player.is_some());
        g.set_crop_fixed(t.tool.info().preview == Preview::CropVideo);
        g.set_crop_x(p.crop[0] as f32);
        g.set_crop_y(p.crop[1] as f32);
        g.set_crop_w(p.crop[2] as f32);
        g.set_crop_h(p.crop[3] as f32);
    }

    // ---- Files ----

    /// Adds files and the contents of folders. Folders are read on a worker, they can be huge.
    pub fn add_files(&mut self, paths: Vec<PathBuf>) {
        let Some(id) = self.current else { return };
        if !paths.iter().any(|p| p.is_dir()) {
            self.add_plain_files(paths);
            return;
        }
        std::thread::spawn(move || {
            let mut all = Vec::new();
            for p in paths {
                if p.is_dir() { walk(&p, &mut all, 8) } else { all.push(p) }
            }
            post(move |s| {
                if s.current == Some(id) {
                    s.add_plain_files(all);
                }
            });
        });
    }

    fn add_plain_files(&mut self, paths: Vec<PathBuf>) {
        let bins = self.bins.clone();
        let Some(t) = self.cur() else { return };
        if t.job.is_some() {
            return;
        }
        if t.tool.info().input == (InputKind::Text { files: false }) {
            if let Some(p) = paths.first() {
                t.load_text(p);
            }
            self.show_tool();
            return;
        }
        let info = t.tool.info();
        let mut all = paths;
        let count = all.len();
        all.retain(|p| info.accepts(p));
        let skipped = count - all.len();
        if info.input == InputKind::One {
            if all.is_empty() {
                return;
            }
            all.truncate(1);
            t.input.files.clear();
        }
        t.results.clear();
        t.rows.clear();
        t.status_bad = false;
        t.note.clear();
        t.status = match skipped {
            0 => String::new(),
            1 => "1 file was skipped because this tool cannot open its type.".into(),
            n => format!("{n} files were skipped because this tool cannot open their type."),
        };
        let repeat_ok = matches!(info.input, InputKind::Combine { .. });
        let mut fresh = Vec::new();
        for p in all {
            if repeat_ok || !t.input.files.contains(&p) {
                if !t.infos.contains_key(&p) && !fresh.contains(&p) {
                    fresh.push(p.clone());
                }
                t.input.files.push(p);
            }
        }
        t.input.first = t.input.files.first().cloned();
        let id = info.id;
        std::thread::spawn(move || {
            let ctx = Ctx::quiet(bins);
            for p in fresh {
                let info = describe(&ctx, &p, None);
                post(move |s| s.described(id, p, info));
            }
        });
        self.refresh();
        self.changed();
    }

    /// Looks at a protected PDF again after its password changed.
    fn unlock(&mut self, path: PathBuf, password: String) {
        let (bins, Some(id)) = (self.bins.clone(), self.current) else { return };
        std::thread::spawn(move || {
            let info = describe(&Ctx::quiet(bins), &path, Some(&password));
            post(move |s| {
                let now = s.tools.get_mut(id).filter(|t| t.input.passwords.get(&path) == Some(&password));
                if let Some(t) = now {
                    t.preview.key = None;
                    s.described(id, path, info);
                }
            });
        });
    }

    fn described(&mut self, id: &'static str, path: PathBuf, info: workbench_core::Result<FileInfo>) {
        let Some(t) = self.tools.get_mut(id) else { return };
        match info {
            Ok(info) => {
                if let Some(p) = &info.thumb {
                    t.thumbs.insert(path.clone(), image(p));
                }
                t.infos.insert(path.clone(), info);
            }
            Err(e) => {
                t.infos.insert(path.clone(), FileInfo { detail: e.to_string(), ..FileInfo::default() });
            }
        }
        if self.current == Some(id) {
            self.refresh();
            if self.cur().is_some_and(|t| t.input.files.first() == Some(&path)) {
                self.changed();
            }
        }
    }

    pub fn look_up(&mut self) {
        let bins = self.bins.clone();
        let text = self.ui.global::<Tool>().get_links();
        let Some(t) = self.cur() else { return };
        let id = t.tool.info().id;
        let links = match download::parse_links(&text) {
            Ok(links) => links,
            Err(e) => {
                (t.status, t.status_bad) = (e, true);
                self.refresh();
                return;
            }
        };
        (t.status, t.status_bad) = (String::new(), false);
        t.results.clear();
        self.ui.global::<Tool>().set_looking_up(true);
        self.refresh();
        std::thread::spawn(move || {
            let ctx = Ctx::quiet(bins);
            for link in links {
                let found = download::look_up(&ctx, &link);
                post(move |s| s.looked_up(id, &link, found));
            }
            post(|s| s.ui.global::<Tool>().set_looking_up(false));
        });
    }

    fn looked_up(&mut self, id: &'static str, link: &str, found: workbench_core::Result<download::Found>) {
        let Some(t) = self.tools.get_mut(id) else { return };
        match found {
            Ok(f) => {
                let path = PathBuf::from(link);
                let detail = match f.playlist {
                    Some(n) => format!("Playlist  ·  {n} videos"),
                    None if f.duration > 0.0 => format_time(f.duration),
                    None => "Video".into(),
                };
                if let Some(p) = &f.thumb {
                    t.thumbs.insert(path.clone(), image(p));
                }
                if f.playlist.is_some() {
                    t.options.set("playlist", Value::Toggle(true));
                }
                let info = FileInfo { title: Some(f.title), detail, ..FileInfo::default() };
                t.infos.insert(path.clone(), info);
                t.rows.remove(&path);
                if !t.input.files.contains(&path) {
                    t.input.files.push(path);
                }
                let g = self.ui.global::<Tool>();
                let rest: Vec<_> =
                    g.get_links().lines().filter(|l| l.trim() != link).map(str::to_string).collect();
                g.set_links(rest.join("\n").trim().into());
            }
            Err(e) => (t.status, t.status_bad) = (format!("{link}: {e}"), true),
        }
        self.refresh();
    }

    /// Runs the failed files again and leaves the finished ones alone.
    fn retry(&mut self) {
        let Some(t) = self.cur().filter(|t| t.job.is_none()) else { return };
        let id = t.tool.info().id;
        let rows = std::mem::take(&mut t.rows);
        t.input.files.retain(|f| rows.get(f).is_none_or(|r| r.state != RowState::Done));
        self.start_job(id, true);
    }

    fn edit_files(&mut self, f: impl FnOnce(&mut Vec<PathBuf>)) {
        let Some(t) = self.cur().filter(|t| t.job.is_none()) else { return };
        f(&mut t.input.files);
        t.input.first = t.input.files.first().cloned();
        t.status.clear();
        if t.is_text() {
            t.out_text = None;
            t.save.clear();
        }
        self.refresh();
        self.changed();
    }

    // ---- Options ----

    fn set_option(
        &mut self,
        index: i32,
        f: impl FnOnce(&OptionDef, &mut Options, &mut HashMap<&'static str, String>),
    ) {
        let Some(t) = self.cur() else { return };
        let Some(def) = usize::try_from(index).ok().and_then(|i| t.defs.get(i)).cloned() else { return };
        f(&def, &mut t.options, &mut t.typed);
        if matches!(def.kind, Kind::Time)
            && let Ok(v) = parse_time(t.options.text(def.id))
        {
            let p = &mut t.preview;
            match def.id {
                "start" => p.start = v.unwrap_or(0.0).min(p.duration),
                _ => p.end = v.unwrap_or(p.duration).min(p.duration),
            }
        }
        t.crop_from_options(def.id);
        // Kept in memory now, written to disk on Start and on exit. Never passwords.
        let (id, keep) = (t.tool.info().id, t.options.savable(&t.defs));
        self.settings.options.insert(id.into(), keep);
        self.refresh();
        self.changed();
    }

    /// After any change to files, text or options: estimate, live text output, previews.
    fn changed(&mut self) {
        let bins = self.bins.clone();
        let Some(t) = self.cur() else { return };
        t.live.cancel();
        t.live = Cancel::default();
        (t.hint, t.confirm) = (String::new(), false);
        self.load_preview();
        let out = self.settings.output.clone();
        let Some(t) = self.cur() else { return };
        if !t.problem().is_empty() || t.job.is_some() {
            return;
        }
        let (tool, input, options, live) = (t.tool, t.input.clone(), t.options.clone(), t.live.clone());
        let id = tool.info().id;
        let is_text = t.is_text();
        if t.is_empty_text() {
            t.out_text = None;
            t.save.clear();
            t.note.clear();
            self.refresh();
            return;
        }
        std::thread::spawn(move || {
            // Wait for a pause in typing.
            std::thread::sleep(Duration::from_millis(120));
            if live.is_cancelled() {
                return;
            }
            let token = live.clone();
            let ctx = Ctx::new(bins, out, live.clone(), move |f, _| {
                let token = token.clone();
                post(move |s| {
                    if !token.is_cancelled() {
                        s.ui.global::<Tool>().set_progress(f);
                    }
                });
            });
            if !is_text {
                if let Some(h) = tool.hint(&input, &options, &ctx) {
                    post(move |s| {
                        if !live.is_cancelled()
                            && let Some(t) = s.tools.get_mut(id)
                        {
                            (t.hint, t.confirm) = (h.text, h.confirm);
                            s.refresh();
                        }
                    });
                }
                return;
            }
            let slow = !input.files.is_empty();
            let busy = live.clone();
            if slow {
                post(move |s| {
                    if !busy.is_cancelled() {
                        s.ui.global::<Tool>().set_running(true);
                    }
                });
            }
            let result = run_text(tool, &input, &options, &ctx);
            post(move |s| {
                if !live.is_cancelled() {
                    s.live_result(id, result);
                }
            });
        });
    }

    fn live_result(&mut self, id: &'static str, result: workbench_core::Result<Output>) {
        let Some(t) = self.tools.get_mut(id) else { return };
        t.save.clear();
        t.note.clear();
        (t.status, t.status_bad, t.out_text) = (String::new(), false, None);
        match result {
            Ok(out) => {
                t.out_text = out.text;
                t.save = out.save;
                t.note = out.note.unwrap_or_default();
                t.preview.picture = out.picture.as_ref().map(image);
            }
            Err(e) => {
                (t.status, t.status_bad) = (e.to_string(), true);
                t.preview.picture = None;
            }
        }
        self.refresh();
    }

    // ---- Running ----

    pub fn start_job(&mut self, id: &'static str, sure: bool) {
        let Some(t) = self.tools.get_mut(id) else { return };
        if t.job.is_some() || !t.problem().is_empty() {
            return;
        }
        if t.confirm && !sure {
            let text = t.hint.clone();
            self.ask_start(id, &text);
            return;
        }
        t.stop_player();
        t.rows = t
            .input
            .files
            .iter()
            .map(|f| (f.clone(), RowStatus { state: RowState::Waiting, ..RowStatus::default() }))
            .collect();
        t.results.clear();
        t.out_text = None;
        t.note.clear();
        t.status.clear();
        let job = Job {
            tool: t.tool,
            input: t.input.clone(),
            options: t.options.clone(),
            out: self.settings.output.clone(),
            bins: self.bins.clone(),
        };
        self.settings.options.insert(id.into(), t.options.savable(&t.defs));
        let cancel = self.queue.submit(job, move |e| post(move |s| s.job_event(id, e)));
        t.job = Some(Running {
            cancel,
            queued: true,
            progress: 0.0,
            text: "Waiting for another job to finish...".into(),
        });
        self.write_settings();
        self.refresh();
        self.show_jobs();
    }

    fn job_event(&mut self, id: &'static str, event: JobEvent) {
        let Some(t) = self.tools.get_mut(id) else { return };
        let Some(job) = &mut t.job else { return };
        match event {
            JobEvent::Started => {
                job.queued = false;
                job.text = "Working...".into();
            }
            JobEvent::Progress { file, fraction, overall, left, detail } => {
                job.progress = overall;
                let mut parts = vec![format!("{:.0}%", overall * 100.0)];
                if !detail.is_empty() {
                    parts.push(detail);
                } else if let Some(left) = left {
                    parts.push(left_text(left));
                }
                job.text = parts.join("  ·  ");
                if let Some(r) = t.input.files.get(file).and_then(|f| t.rows.get_mut(f)) {
                    r.state = RowState::Running;
                    r.progress = fraction;
                }
            }
            JobEvent::FileDone { file, result } => t.file_done(file, result),
            JobEvent::Finished { cancelled } => {
                t.job = None;
                t.finish(cancelled);
                self.job_finished(id, cancelled);
            }
        }
        if self.current == Some(id) {
            self.refresh();
        }
        self.show_jobs();
    }

    fn job_finished(&mut self, id: &'static str, cancelled: bool) {
        let Some(t) = self.tools.get(id) else { return };
        if cancelled {
            return;
        }
        if self.settings.open_folder_when_done
            && let Some(dir) = t.results.first().and_then(|d| d.path.parent())
        {
            win::open(dir.as_os_str());
        }
        if self.settings.notifications && !self.focused {
            let name = t.tool.info().name;
            if let Err(e) = win::notify(&self.app_id, name, &t.status) {
                tracing::warn!(%e, "notification failed");
            }
        }
    }

    /// The sidebar footer and the taskbar button.
    fn show_jobs(&self) {
        let jobs: Vec<_> = self.tools.values().filter_map(|t| t.job.as_ref().map(|j| (t, j))).collect();
        let app = self.ui.global::<crate::App>();
        let text = match jobs.as_slice() {
            [] => String::new(),
            [(t, _)] => t.tool.info().name.to_string(),
            _ => format!("{} jobs", jobs.len()),
        };
        let mean = jobs.iter().map(|(_, j)| j.progress).sum::<f32>() / jobs.len().max(1) as f32;
        app.set_jobs_text(text.into());
        app.set_jobs_progress(mean);
        win::taskbar_progress(self.hwnd(), (!jobs.is_empty()).then_some(mean));
    }

    // ---- Previews ----

    /// Loads what the preview needs when the first file or its options changed.
    fn load_preview(&mut self) {
        let bins = self.bins.clone();
        let Some(t) = self.cur() else { return };
        let kind = t.tool.info().preview;
        if matches!(kind, Preview::None | Preview::Qr) {
            return;
        }
        let first = t.input.files.first().cloned();
        let is_new = t.preview.key != first;
        if is_new {
            t.stop_player();
            t.preview.load.cancel();
            t.preview = PreviewState { crop: [0.0, 0.0, 1.0, 1.0], ..PreviewState::default() };
        }
        let Some(path) = first else { return };
        let Some(info) = t.infos.get(&path) else { return };
        if is_new {
            t.preview.key = Some(path.clone());
            t.preview.duration = info.duration;
            t.preview.end = info.duration;
            t.preview.size = (info.width, info.height);
            for d in &t.defs {
                if matches!(d.kind, Kind::Time) {
                    t.options.set(d.id, Value::Text(String::new()));
                }
            }
            t.reset_crop();
        } else if kind != Preview::Watermark {
            return;
        }
        if kind == Preview::PdfPages {
            self.load_pages(path);
            return;
        }
        if kind == Preview::AudioCompare {
            self.refresh();
            return;
        }
        t.preview.load.cancel();
        let load = Cancel::default();
        t.preview.load = load.clone();
        let id = t.tool.info().id;
        let (tool, input, options) = (t.tool, t.input.clone(), t.options.clone());
        let (duration, (w, h)) = (t.preview.duration, t.preview.size);
        std::thread::spawn(move || {
            let ctx = Ctx::new(bins, Default::default(), load.clone(), |_, _| {});
            let result = match kind {
                Preview::TrimVideo => preview::frame(&ctx, &path, 0.0, preview::fit(w, h, 960, 540)),
                Preview::CropVideo => {
                    preview::frame(&ctx, &path, duration / 3.0, preview::fit(w, h, 960, 720))
                }
                Preview::CropImage => images::load(&ctx, &path, (960, 720)).map(|p| p.0),
                Preview::TrimAudio => {
                    preview::waveform(&ctx, &path, duration, 900).map(|b| preview::draw_wave(&b))
                }
                _ => tool.preview(&input, &options, &ctx),
            };
            post(move |s| {
                let Some(t) = s.tools.get_mut(id).filter(|_| !load.is_cancelled()) else { return };
                match result {
                    Ok(p) => {
                        t.preview.picture = Some(image(&p));
                        t.preview.note.clear();
                    }
                    Err(Error::Cancelled) => {}
                    Err(e) => t.preview.note = e.to_string(),
                }
                s.refresh_preview();
            });
        });
        self.refresh();
    }

    /// Page pictures arrive one by one.
    fn load_pages(&mut self, path: PathBuf) {
        let bins = self.bins.clone();
        let Some(t) = self.cur() else { return };
        let load = Cancel::default();
        t.preview.load = load.clone();
        let (id, input) = (t.tool.info().id, t.input.clone());
        std::thread::spawn(move || {
            let ctx = Ctx::new(bins, Default::default(), load.clone(), |_, _| {});
            let add = |p: Picture| {
                let load = load.clone();
                post(move |s| {
                    if let Some(t) = s.tools.get_mut(id).filter(|_| !load.is_cancelled()) {
                        t.preview.pages.push(image(&p));
                        s.refresh_preview();
                    }
                });
            };
            let _ = pdf::thumbs(&ctx, &input, &path, add);
        });
        self.refresh();
    }

    fn toggle_page(&mut self, page: i32) {
        let Some(t) = self.cur() else { return };
        let mut picked = t.picked_pages();
        let page = page as u32 + 1;
        match picked.binary_search(&page) {
            Ok(i) => drop(picked.remove(i)),
            Err(i) => picked.insert(i, page),
        }
        t.options.set("pages", Value::Text(pdf::join_pages(&picked)));
        self.refresh();
    }

    fn seek(&mut self, at: f64) {
        let bins = self.bins.clone();
        let Some(t) = self.cur() else { return };
        t.stop_player();
        t.preview.position = at.clamp(0.0, t.preview.duration);
        self.refresh_preview();
        let Some(t) = self.cur() else { return };
        if t.tool.info().preview != Preview::TrimVideo {
            return;
        }
        let Some(path) = t.preview.key.clone() else { return };
        t.preview.load.cancel();
        let load = Cancel::default();
        t.preview.load = load.clone();
        let (w, h) = t.preview.size;
        let id = t.tool.info().id;
        // The last frame ends before the duration.
        let at = at.min(t.preview.duration - 0.1).max(0.0);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(60));
            let ctx = Ctx::new(bins, Default::default(), load.clone(), |_, _| {});
            if let Ok(p) = preview::frame(&ctx, &path, at, preview::fit(w, h, 960, 540)) {
                post(move |s| {
                    if !load.is_cancelled()
                        && let Some(t) = s.tools.get_mut(id)
                    {
                        t.preview.picture = Some(image(&p));
                        s.refresh_preview();
                    }
                });
            }
        });
    }

    fn trim_moved(&mut self) {
        let g = self.ui.global::<Tool>();
        let (start, end) = (f64::from(g.get_trim_start()), f64::from(g.get_trim_end()));
        let Some(t) = self.cur() else { return };
        let moved_end = (end - t.preview.end).abs() > (start - t.preview.start).abs();
        (t.preview.start, t.preview.end) = (start, end);
        let end_text = if end >= t.preview.duration - 0.05 { String::new() } else { format_time(end) };
        let start_text = if start <= 0.0 { String::new() } else { format_time(start) };
        t.options.set("start", Value::Text(start_text)).set("end", Value::Text(end_text));
        self.seek(if moved_end { end } else { start });
        self.refresh();
        self.changed();
    }

    fn play(&mut self, path: PathBuf, range: (f64, f64), filter: Option<String>) {
        let bins = self.bins.clone();
        let Some(t) = self.cur() else { return };
        t.stop_player();
        t.preview.load.cancel();
        let id = t.tool.info().id;
        let (w, h) = t.preview.size;
        let video = (t.tool.info().preview == Preview::TrimVideo).then(|| preview::fit(w, h, 640, 360));
        let tick = move |at: f64, pic: Option<Picture>| {
            post(move |s| {
                let Some(t) = s.tools.get_mut(id).filter(|t| t.preview.player.is_some()) else { return };
                t.preview.position = at;
                if let Some(p) = pic {
                    t.preview.picture = Some(image(&p));
                }
                if s.current == Some(id) {
                    s.refresh_preview();
                }
            });
        };
        let end = move || {
            post(move |s| {
                if let Some(t) = s.tools.get_mut(id) {
                    t.preview.player = None;
                    s.refresh_preview();
                }
            });
        };
        t.preview.player = Some(player::play(bins, path, range, video, filter, tick, end));
        self.refresh_preview();
    }

    fn play_pause(&mut self) {
        let Some(t) = self.cur() else { return };
        if t.preview.player.is_some() {
            t.stop_player();
            self.refresh_preview();
            return;
        }
        let p = &t.preview;
        let from = if p.position >= p.start && p.position < p.end - 0.2 { p.position } else { p.start };
        if let Some(path) = p.key.clone() {
            let range = (from, p.end);
            self.play(path, range, None);
        }
    }

    /// Ten seconds of the first file, as it is or cleaned.
    fn play_compare(&mut self, after: bool) {
        let Some(t) = self.cur() else { return };
        let Some(path) = t.preview.key.clone() else { return };
        let len = t.preview.duration;
        let from = if len > 40.0 { len / 4.0 } else { 0.0 };
        let filter = after.then(|| {
            let clean = audio::clean_filter(t.options.choice("strength"));
            format!("{clean},loudnorm=I=-16:TP=-1.5:LRA=11")
        });
        self.play(path, (from, (from + 10.0).min(len)), filter);
    }

    fn crop_moved(&mut self) {
        let g = self.ui.global::<Tool>();
        let crop = [g.get_crop_x(), g.get_crop_y(), g.get_crop_w(), g.get_crop_h()].map(f64::from);
        let Some(t) = self.cur() else { return };
        t.preview.crop = crop;
        t.crop_to_options();
        self.refresh();
    }
}

fn run_text(
    tool: &dyn CoreTool,
    input: &Input,
    options: &Options,
    ctx: &Ctx,
) -> workbench_core::Result<Output> {
    if input.files.len() < 2 {
        return tool.run(input, options, ctx);
    }
    let mut all = Output::default();
    let mut lines = Vec::new();
    for f in &input.files {
        let one = Input { files: vec![f.clone()], ..input.clone() };
        match tool.run(&one, options, ctx) {
            Ok(out) => {
                lines.extend(out.text);
                all.note = all.note.or(out.note);
            }
            Err(Error::Cancelled) => return Err(Error::Cancelled),
            Err(e) => {
                let name = f.file_name().unwrap_or_default().to_string_lossy();
                lines.push(format!("{name}: {e}"));
            }
        }
    }
    all.text = Some(lines.join("\n"));
    Ok(all)
}

impl ToolState {
    fn load_text(&mut self, path: &Path) {
        const LIMIT: u64 = 5 << 20;
        let text = std::fs::metadata(path)
            .and_then(|m| if m.len() > LIMIT { Ok(None) } else { std::fs::read(path).map(Some) });
        match text.map(|b| b.map(String::from_utf8)) {
            Ok(Some(Ok(text))) => self.input.text = text,
            Ok(Some(Err(_))) => {
                (self.status, self.status_bad) = ("This file is not text (UTF-8).".into(), true)
            }
            Ok(None) => {
                (self.status, self.status_bad) =
                    ("This file is too long to edit here. The limit is 5 MB.".into(), true)
            }
            Err(e) => (self.status, self.status_bad) = (Error::from(e).to_string(), true),
        }
    }

    /// Pages in the "pages" option, sorted. Empty while the text is not valid.
    fn picked_pages(&self) -> Vec<u32> {
        let count = self.preview.pages.len() as u32;
        let ranges = pdf::parse_ranges(self.options.text("pages"), count).unwrap_or_default();
        (1..=count).filter(|p| ranges.iter().any(|(a, b)| (a..=b).contains(&p))).collect()
    }

    /// "16:9" as a number, from the ratio option's label.
    fn ratio(&self) -> Option<f64> {
        let def = self.defs.iter().find(|d| d.id == "ratio")?;
        let Kind::Choice { choices, .. } = &def.kind else { return None };
        let id = self.options.choice_id("ratio");
        let (w, h) = choices.iter().find(|c| c.0 == id)?.1.split_once(':')?;
        Some(w.parse::<f64>().ok()? / h.parse::<f64>().ok()?)
    }

    /// The ratio in fractions of this picture.
    fn crop_aspect(&self) -> Option<f64> {
        let (w, h) = self.preview.size;
        (w > 0 && h > 0).then(|| self.ratio().map(|r| r * f64::from(h) / f64::from(w))).flatten()
    }

    /// Biggest centred area with the chosen ratio.
    fn reset_crop(&mut self) {
        if !matches!(self.tool.info().preview, Preview::CropVideo | Preview::CropImage) {
            return;
        }
        let (w, h) = match self.crop_aspect() {
            Some(a) if a < 1.0 => (a, 1.0),
            Some(a) => (1.0, 1.0 / a),
            // A little inside the picture, so there is something to drag.
            None => (0.8, 0.8),
        };
        self.preview.crop = [(1.0 - w) / 2.0, (1.0 - h) / 2.0, w, h];
        self.crop_to_options();
    }

    fn crop_to_options(&mut self) {
        if self.tool.info().preview != Preview::CropImage {
            return;
        }
        let (w, h) = (f64::from(self.preview.size.0), f64::from(self.preview.size.1));
        let [x, y, cw, ch] = self.preview.crop;
        for (id, v) in [("x", x * w), ("y", y * h), ("width", cw * w), ("height", ch * h)] {
            self.typed.remove(id);
            self.options.set(id, Value::Number(v.round()));
        }
    }

    fn crop_from_options(&mut self, changed: &str) {
        let kind = self.tool.info().preview;
        if !matches!(kind, Preview::CropVideo | Preview::CropImage) {
            return;
        }
        if changed == "ratio" {
            self.reset_crop();
        } else if kind == Preview::CropImage && self.preview.size.0 > 0 {
            let (w, h) = (f64::from(self.preview.size.0), f64::from(self.preview.size.1));
            let get = |id| self.options.number(id);
            self.preview.crop = [get("x") / w, get("y") / h, get("width") / w, get("height") / h];
        }
    }

    fn file_done(&mut self, file: usize, result: workbench_core::Result<Output>) {
        let name = |p: &PathBuf| p.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let src = self.input.files.get(file).cloned();
        let combined = matches!(self.tool.info().input, InputKind::Combine { .. });
        let mut row = RowStatus { state: RowState::Done, progress: 1.0, ..RowStatus::default() };
        match result {
            Ok(out) => {
                let size = |p: &PathBuf| std::fs::metadata(p).ok().filter(|m| m.is_file()).map(|m| m.len());
                let before: u64 = if combined {
                    self.input.files.iter().filter_map(size).sum()
                } else {
                    src.as_ref().and_then(size).unwrap_or(0)
                };
                for path in out.files {
                    let after = size(&path);
                    let detail = match after {
                        Some(a) if before > 0 => {
                            let mut d = format!("{} → {}", format_size(before), format_size(a));
                            if self.tool.info().id.starts_with("compress") && a < before {
                                let saved = 100.0 * (1.0 - a as f64 / before as f64);
                                d += &format!("  ·  {saved:.0}% smaller");
                            }
                            d
                        }
                        Some(a) => format_size(a),
                        None => "Folder".into(),
                    };
                    self.results.push(Done { path, detail });
                }
                if let Some(text) = out.text {
                    let title = src.as_ref().filter(|_| self.input.files.len() > 1).map(name);
                    let all = self.out_text.get_or_insert_default();
                    if let Some(title) = title {
                        if !all.is_empty() {
                            all.push_str("\r\n\r\n");
                        }
                        all.push_str(&format!("=== {title} ===\r\n"));
                    }
                    all.push_str(&text);
                }
                if let Some(note) = out.note {
                    if self.input.files.len() < 2 || combined {
                        self.note = note;
                    } else {
                        row.message = note;
                    }
                }
            }
            Err(e) => {
                row = RowStatus {
                    state: RowState::Failed,
                    message: e.to_string(),
                    details: e.details().into(),
                    ..RowStatus::default()
                };
            }
        }
        if let Some(src) = src {
            self.rows.insert(src, row);
        } else if row.state == RowState::Failed {
            self.note = row.message;
        }
    }

    fn finish(&mut self, cancelled: bool) {
        let failed: Vec<_> = self.rows.values().filter(|r| r.state == RowState::Failed).collect();
        let bad = failed.len();
        let total = self.input.files.len();
        self.status_bad = cancelled || bad > 0 || (total == 0 && self.results.is_empty());
        self.status = if cancelled {
            "Cancelled. Files that were already finished are kept.".into()
        } else if bad == 1 && self.results.is_empty() {
            failed[0].message.clone()
        } else if bad > 0 {
            format!("{} of {total} done, {bad} failed. The reason is next to each file.", total - bad)
        } else if self.status_bad {
            "It did not work.".into()
        } else {
            match self.results.len() {
                0 | 1 => "Done".into(),
                n => format!("Done: {n} results"),
            }
        };
        for r in self.rows.values_mut().filter(|r| matches!(r.state, RowState::Waiting | RowState::Running)) {
            // One result covers the whole list for combined tools.
            r.state = if cancelled || bad > 0 { RowState::Idle } else { RowState::Done };
        }
    }
}

fn clipboard(f: impl FnOnce(&mut arboard::Clipboard) -> Result<(), arboard::Error>) {
    if let Err(e) = arboard::Clipboard::new().and_then(|mut c| f(&mut c)) {
        tracing::warn!(%e, "clipboard");
    }
}

fn copy_text(text: String) {
    clipboard(|c| c.set_text(text));
}

fn result_path(i: i32) -> Option<PathBuf> {
    let mut path = None;
    with(|s| {
        path = s.cur().and_then(|t| Some(t.results.get(usize::try_from(i).ok()?)?.path.clone()));
    });
    path
}

fn pick_files() {
    let mut d = dialog();
    let mut many = false;
    with(|s| {
        if let Some(t) = s.cur() {
            let info = t.tool.info();
            many = info.input != InputKind::One;
            if !info.extensions.is_empty() {
                d = d.clone().add_filter("Supported files", info.extensions);
            }
        }
    });
    let files = if many { d.pick_files() } else { d.pick_file().map(|f| vec![f]) };
    if let Some(files) = files {
        with(|s| s.add_files(files));
    }
}

/// `which` picks among the kinds of data on offer, such as PNG or SVG.
fn save_output(which: i32) {
    let mut data = None;
    with(|s| {
        if let Some(t) = s.cur() {
            let id = t.tool.info().id;
            data = match t.save.get(which.max(0) as usize) {
                Some((ext, bytes)) => Some((id, *ext, bytes.clone())),
                None => t.out_text.as_ref().map(|x| (id, "txt", x.clone().into_bytes())),
            };
        }
    });
    let Some((id, ext, bytes)) = data else { return };
    let picked = dialog().add_filter(ext, &[ext]).set_file_name(format!("{id}.{ext}")).save_file();
    if let Some(path) = picked {
        let saved = std::fs::write(&path, bytes);
        with(|s| {
            if let Some(t) = s.cur() {
                match saved {
                    Ok(()) => t.note = format!("Saved {}", path.display()),
                    Err(e) => (t.status, t.status_bad) = (Error::from(e).to_string(), true),
                }
            }
            s.refresh();
        });
    }
}

fn drag_result(i: i32) {
    let Some(path) = result_path(i) else { return };
    let mut hwnd = 0;
    with(|s| hwnd = s.hwnd());
    // Leave the pointer event first: the drag runs its own loop until the button is released.
    slint::Timer::single_shot(Duration::ZERO, move || {
        if let Err(e) = win::drag_files_out(hwnd, &[path]) {
            tracing::warn!(%e, "drag out failed");
        }
        // Windows swallowed the button release, so tell the window the pointer is gone.
        let mut ui = None;
        with(|s| ui = Some(s.ui.clone_strong()));
        if let Some(ui) = ui {
            ui.window().dispatch_event(slint::platform::WindowEvent::PointerReleased {
                position: slint::LogicalPosition::new(-1.0, -1.0),
                button: slint::platform::PointerEventButton::Left,
            });
            ui.window().dispatch_event(slint::platform::WindowEvent::PointerExited);
        }
    });
}

pub fn wire(ui: &MainWindow) {
    let g = ui.global::<Tool>();
    g.on_time_text(|t| format_time(f64::from(t)).into());
    g.on_pick_files(pick_files);
    g.on_pick_folder(|| {
        if let Some(dir) = dialog().pick_folder() {
            with(|s| s.add_files(vec![dir]));
        }
    });
    g.on_remove_file(|i| {
        with(|s| {
            s.edit_files(|f| {
                if (i as usize) < f.len() {
                    f.remove(i as usize);
                }
            });
        });
    });
    g.on_clear_files(|| with(|s| s.edit_files(Vec::clear)));
    g.on_move_file(|from, to| {
        with(|s| {
            s.edit_files(|f| {
                let (from, to) = (from as usize, to as usize);
                if from < f.len() && to < f.len() {
                    let x = f.remove(from);
                    f.insert(to, x);
                }
            });
        });
    });
    g.on_set_password(|i, text| {
        with(|s| {
            if let Some(t) = s.cur()
                && let Some(f) = t.input.files.get(i as usize).cloned()
            {
                t.input.passwords.insert(f.clone(), text.clone().into());
                s.unlock(f, text.into());
            }
            s.refresh();
            s.changed();
        });
    });

    g.on_set_choice(|i, n| {
        with(|s| {
            s.set_option(i, |d, o, _| {
                if let Kind::Choice { choices, .. } = &d.kind
                    && let Some(c) = choices.get(n as usize)
                {
                    o.set(d.id, Value::Choice(c.0.clone()));
                }
            });
        });
    });
    g.on_set_number(|i, v| {
        with(|s| {
            s.set_option(i, |d, o, typed| {
                typed.remove(d.id);
                // Sliders work in f32; drop the noise.
                o.set(d.id, Value::Number((f64::from(v) * 1000.0).round() / 1000.0));
            });
        });
    });
    g.on_set_toggle(|i, on| {
        with(|s| {
            s.set_option(i, |d, o, _| {
                o.set(d.id, Value::Toggle(on));
            });
        });
    });
    g.on_set_text(|i, text| {
        with(|s| {
            s.set_option(i, |d, o, typed| {
                if matches!(d.kind, Kind::Number { .. }) {
                    match text.trim().replace(',', ".").parse::<f64>() {
                        // "1." is a number on its way to "1.5": keep what was typed.
                        Ok(v) if v.is_finite() => {
                            typed.remove(d.id);
                            o.set(d.id, Value::Number(v));
                        }
                        _ => {
                            typed.insert(d.id, text.into());
                        }
                    }
                } else {
                    o.set(d.id, Value::Text(text.into()));
                }
            });
        });
    });

    g.on_start(|| {
        with(|s| {
            if let Some(id) = s.current {
                s.start_job(id, false);
            }
        });
    });
    g.on_retry(|| with(State::retry));
    g.on_look_up(|| with(State::look_up));
    g.on_generate(|| with(State::changed));
    g.on_cancel(|| {
        with(|s| {
            if let Some(t) = s.cur() {
                t.cancel();
            }
        });
    });
    g.on_open_result(|i| {
        if let Some(p) = result_path(i) {
            win::open(p.as_os_str());
        }
    });
    g.on_show_result(|i| {
        if let Some(p) = result_path(i)
            && let Err(e) = win::show_in_folder(&p)
        {
            tracing::warn!(%e, "show in folder");
        }
    });
    g.on_copy_result(|i| {
        if let Some(p) = result_path(i) {
            copy_text(p.display().to_string());
        }
    });
    g.on_drag_result(drag_result);

    g.on_text_edited(|text| {
        with(|s| {
            if let Some(t) = s.cur() {
                t.input.text = text.into();
            }
            s.refresh();
            s.changed();
        });
    });
    g.on_copy_output(|| {
        with(|s| {
            let Some(t) = s.cur() else { return };
            if t.tool.info().preview == Preview::Qr {
                if let Some(px) = t.preview.picture.as_ref().and_then(Image::to_rgba8) {
                    let (width, height) = (px.width() as usize, px.height() as usize);
                    let bytes = px.as_bytes().to_vec().into();
                    clipboard(|c| c.set_image(arboard::ImageData { width, height, bytes }));
                }
            } else if let Some(text) = t.out_text.clone() {
                copy_text(text);
            }
        });
    });
    g.on_paste_input(|| {
        with(|s| {
            clipboard(|c| {
                let text = c.get_text()?;
                if let Some(t) = s.cur() {
                    t.input.files.clear();
                    t.input.text = text;
                }
                Ok(())
            });
            s.show_tool();
        });
    });
    g.on_clear_text(|| {
        with(|s| {
            if let Some(t) = s.cur() {
                t.input = Input::default();
                (t.status, t.status_bad) = (String::new(), false);
            }
            s.show_tool();
        });
    });
    g.on_save_output(save_output);
    g.on_open_language_settings(|| {
        win::open("ms-settings:regionlanguage".as_ref());
    });

    g.on_trim_changed(|| with(State::trim_moved));
    g.on_seek(|t| with(|s| s.seek(f64::from(t))));
    g.on_play_pause(|| with(State::play_pause));
    g.on_toggle_page(|i| with(|s| s.toggle_page(i)));
    g.on_play_compare(|after| with(|s| s.play_compare(after)));
    g.on_crop_changed(|| with(State::crop_moved));
}
