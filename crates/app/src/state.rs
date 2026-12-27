//! App-wide state. Lives on the interface thread; workers post closures to it.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::time::Duration;

use slint::winit_030::{WinitWindowAccessor, winit};
use slint::{ComponentHandle, Model, ModelRc, VecModel};
use winit::platform::windows::{BackdropType, WindowExtWindows};
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use workbench_core::ctx::{Bins, Ctx};
use workbench_core::jobs::JobQueue;
use workbench_core::output::OutputDir;
use workbench_core::portable::Pack;
use workbench_core::settings::{Settings, Theme as ThemeChoice, Tint, Window};
use workbench_core::tool::{Category, InputKind, Tool as CoreTool};
use workbench_core::{APP_NAME, process, tools, win};

use crate::toolpage::ToolState;
use crate::{App, Card, Component, MainWindow, Nav, Prefs, Section, Theme};

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

pub fn install(state: State) {
    STATE.set(Some(state));
}

/// Runs `f` on the state. Interface thread only.
pub fn with(f: impl FnOnce(&mut State)) {
    STATE.with(|s| match s.try_borrow_mut() {
        Ok(mut s) => {
            if let Some(s) = s.as_mut() {
                f(s);
            }
        }
        // Only possible while a drag runs its own event loop.
        Err(_) => tracing::warn!("an event arrived while the state was busy"),
    });
}

/// Runs `f` on the state, from any thread.
pub fn post(f: impl FnOnce(&mut State) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || with(f));
}

enum Ask {
    Close,
    Start(&'static str),
}

pub struct State {
    pub ui: MainWindow,
    pub settings: Settings,
    pub bins: Bins,
    pub queue: JobQueue,
    pub focused: bool,
    pub tools: HashMap<&'static str, ToolState>,
    pub current: Option<&'static str>,
    pub app_id: String,
    data_dir: PathBuf,
    page: String,
    back: String,
    /// Files dropped outside a tool, waiting for one to be picked.
    held: Vec<PathBuf>,
    dropped: Vec<PathBuf>,
    ask: Option<Ask>,
    close_anyway: bool,
    dialog_open: bool,
}

impl State {
    pub fn new(ui: MainWindow, settings: Settings, data_dir: PathBuf, app_id: String) -> Self {
        let queue = JobQueue::new(settings.jobs);
        Self {
            ui,
            settings,
            bins: Bins::locate(),
            queue,
            focused: true,
            tools: HashMap::new(),
            current: None,
            app_id,
            data_dir,
            page: "home".into(),
            back: "home".into(),
            held: Vec::new(),
            dropped: Vec::new(),
            ask: None,
            close_anyway: false,
            dialog_open: false,
        }
    }

    pub fn start(&mut self) {
        let win11 = Path::new(r"C:\Windows\Fonts\SegoeIcons.ttf").exists();
        let theme = self.ui.global::<Theme>();
        theme.set_icon_font(if win11 { "Segoe Fluent Icons" } else { "Segoe MDL2 Assets" }.into());

        let app = self.ui.global::<App>();
        app.set_app_name(APP_NAME.into());
        app.set_version(env!("CARGO_PKG_VERSION").into());
        let nav: Vec<_> = Category::ALL
            .iter()
            .filter(|c| tools::TOOLS.iter().any(|t| t.info().category == **c))
            .map(|c| Nav { id: c.name().into(), name: c.name().into(), icon: c.icon().into() })
            .collect();
        app.set_categories(ModelRc::new(VecModel::from(nav)));

        let prefs = self.ui.global::<Prefs>();
        prefs.set_licences(include_str!("../../../tools/third-party-head.md").into());
        self.show_prefs();
        self.apply_theme();
        self.go("home");
        self.unpack_portable();
    }

    /// The portable exe brings its programs along and unpacks them on the first start.
    fn unpack_portable(&mut self) {
        let Some(pack) = std::env::current_exe().ok().and_then(|e| Pack::find(&e)) else {
            self.check_components();
            return;
        };
        let ready = pack.folder(&self.data_dir);
        if ready.is_dir() {
            self.bins = Bins::in_dir(&ready);
            self.check_components();
            return;
        }
        let app = self.ui.global::<App>();
        app.set_busy_text("Getting ready. This happens only on the first start.".into());
        let data = self.data_dir.clone();
        std::thread::spawn(move || {
            let done = pack.unpack(&data);
            post(move |s| {
                let text = match done {
                    Ok(dir) => {
                        s.bins = Bins::in_dir(&dir);
                        s.check_components();
                        String::new()
                    }
                    Err(e) => {
                        tracing::error!(%e, details = e.details(), "first start failed");
                        s.ui.global::<App>().set_busy_failed(true);
                        e.to_string()
                    }
                };
                s.ui.global::<App>().set_busy_text(text.into());
            });
        });
    }

    pub fn hwnd(&self) -> isize {
        let handle = |w: &winit::window::Window| match w.window_handle().ok()?.as_raw() {
            RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
            _ => None,
        };
        self.ui.window().with_winit_window(handle).flatten().unwrap_or(0)
    }

    // ---- Navigation ----

    pub fn go(&mut self, id: &str) {
        let id = if id == "back" { self.back.clone() } else { id.to_string() };
        self.leave_tool();
        self.page.clone_from(&id);
        let app = self.ui.global::<App>();
        app.set_query("".into());
        app.set_page(if id == "settings" { "settings" } else { "home" }.into());
        self.ui.set_category(id.as_str().into());
        self.show_cards();
    }

    fn cards(list: impl IntoIterator<Item = &'static dyn CoreTool>) -> ModelRc<Card> {
        let card = |t: &'static dyn CoreTool| {
            let i = t.info();
            Card {
                id: i.id.into(),
                name: i.name.into(),
                description: i.description.into(),
                icon: i.icon.into(),
            }
        };
        ModelRc::new(VecModel::from(list.into_iter().map(card).collect::<Vec<_>>()))
    }

    fn show_cards(&mut self) {
        let app = self.ui.global::<App>();
        let query = app.get_query();
        let one = |title: &str, cards| vec![Section { title: title.into(), icon: "".into(), cards }];
        let mut note = String::new();
        let (title, sections) = if !query.trim().is_empty() {
            ("Search".to_string(), one("", Self::cards(tools::search(&query))))
        } else if let Some(first) = self.held.first() {
            let name = first.file_name().unwrap_or_default().to_string_lossy();
            note = match self.held.len() {
                1 => format!("Tools that open {name}"),
                n => format!("Tools that open {name} and {} more", n - 1),
            };
            let fits = tools::TOOLS
                .iter()
                .copied()
                .filter(|t| self.held.iter().any(|f| f.is_dir() || t.info().accepts(f)));
            ("Home".to_string(), one("", Self::cards(fits)))
        } else {
            let of = |c: Category| tools::TOOLS.iter().copied().filter(move |t| t.info().category == c);
            match Category::ALL.into_iter().find(|c| c.name() == self.page) {
                Some(c) => (c.name().to_string(), one("", Self::cards(of(c)))),
                None => {
                    let all = Category::ALL.into_iter().filter(|c| of(*c).next().is_some());
                    let section = |c: Category| Section {
                        title: c.name().into(),
                        icon: c.icon().into(),
                        cards: Self::cards(of(c)),
                    };
                    ("Home".to_string(), all.map(section).collect())
                }
            }
        };
        let sections: Vec<_> = sections.into_iter().filter(|s| s.cards.row_count() > 0).collect();
        app.set_selected(if query.trim().is_empty() || sections.is_empty() { -1 } else { 0 });
        app.set_sections(ModelRc::new(VecModel::from(sections)));
        app.set_filter_note(note.into());
        self.ui.set_page_title(title.into());
    }

    pub fn search(&mut self, _query: &str) {
        self.leave_tool();
        self.ui.global::<App>().set_page("home".into());
        self.show_cards();
    }

    pub fn move_selection(&mut self, by: i32) {
        let app = self.ui.global::<App>();
        let Some(section) = app.get_sections().row_data(0) else { return };
        if app.get_sections().row_count() == 1 && app.get_page() == "home" {
            let last = section.cards.row_count() as i32 - 1;
            app.set_selected((app.get_selected() + by).clamp(0, last));
        }
    }

    pub fn open_selected(&mut self) {
        let app = self.ui.global::<App>();
        let card = usize::try_from(app.get_selected())
            .ok()
            .and_then(|i| app.get_sections().row_data(0)?.cards.row_data(i));
        if let Some(card) = card {
            self.open_tool(&card.id);
        }
    }

    pub fn clear_filter(&mut self) {
        self.held.clear();
        self.show_cards();
    }

    pub fn open_tool(&mut self, id: &str) {
        let Some(tool) = tools::find(id) else { return };
        let info = tool.info();
        self.leave_tool();
        self.back.clone_from(&self.page);
        self.ui.set_category(info.category.name().into());
        self.ui.global::<App>().set_query("".into());
        let saved = self.settings.options.get(info.id);
        self.tools.entry(info.id).or_insert_with(|| ToolState::new(tool, saved));
        self.current = Some(info.id);
        self.show_tool();
        self.ui.global::<App>().set_page("tool".into());
        let files = std::mem::take(&mut self.held);
        if !files.is_empty() {
            self.add_files(files);
        }
    }

    fn leave_tool(&mut self) {
        if let Some(t) = self.current.take().and_then(|id| self.tools.get_mut(id)) {
            t.stop_player();
        }
    }

    pub fn open_running_tool(&mut self) {
        let running = self.tools.values().find(|t| t.job.is_some()).map(|t| t.tool.info().id);
        if let Some(id) = running {
            self.open_tool(id);
        }
    }

    // ---- Drag and drop ----

    pub fn hover(&mut self, path: &Path) {
        let app = self.ui.global::<App>();
        if app.get_drop_hint().is_empty() {
            let text = match self.current.and_then(tools::find) {
                Some(t) if path.is_dir() || t.info().accepts(path) => format!("Add to {}", t.info().name),
                _ => "Drop to see the tools for this file".to_string(),
            };
            app.set_drop_hint(text.into());
        }
    }

    pub fn hover_end(&mut self) {
        self.ui.global::<App>().set_drop_hint("".into());
    }

    /// Windows sends one event per file; they are handled together a moment later.
    pub fn add_dropped(&mut self, path: &Path) {
        if self.dropped.is_empty() {
            slint::Timer::single_shot(Duration::from_millis(30), || with(State::take_drop));
        }
        self.dropped.push(path.to_path_buf());
        self.hover_end();
    }

    fn take_drop(&mut self) {
        let files = std::mem::take(&mut self.dropped);
        let fits = self.current.and_then(tools::find).is_some_and(|t| {
            let text = t.info().input == InputKind::Text { files: false };
            text || files.iter().any(|f| f.is_dir() || t.info().accepts(f))
        });
        if fits {
            self.add_files(files);
        } else {
            self.go("home");
            self.held = files;
            self.show_cards();
        }
    }

    // ---- Questions and closing ----

    fn show_ask(&mut self, ask: Ask, title: &str, text: &str, yes: &str) {
        self.ask = Some(ask);
        let app = self.ui.global::<App>();
        app.set_ask_text(text.into());
        app.set_ask_yes(yes.into());
        app.set_ask_title(title.into());
    }

    pub fn ask_start(&mut self, id: &'static str, text: &str) {
        self.show_ask(Ask::Start(id), "Start anyway?", text, "Start");
    }

    pub fn answer(&mut self, yes: bool) {
        self.ui.global::<App>().set_ask_title("".into());
        match self.ask.take() {
            Some(Ask::Close) if yes => {
                for t in self.tools.values() {
                    t.cancel();
                }
                self.close_anyway = true;
                // Give the jobs a moment to kill their programs and delete temp files.
                slint::Timer::single_shot(Duration::from_millis(800), || {
                    let _ = slint::quit_event_loop();
                });
            }
            Some(Ask::Start(id)) if yes => self.start_job(id, true),
            _ => {}
        }
    }

    pub fn may_close(&mut self) -> bool {
        if self.close_anyway || self.tools.values().all(|t| t.job.is_none()) {
            return true;
        }
        self.show_ask(
            Ask::Close,
            "A job is still running",
            "Closing now stops it. Unfinished files are deleted and your originals stay as they are.",
            "Stop and close",
        );
        false
    }

    // ---- Settings ----

    pub fn save_settings(&mut self) {
        let window = self.ui.window();
        if !window.is_minimized() && !window.is_maximized() {
            let size = window.size().to_logical(window.scale_factor());
            let pos = window.position();
            let (width, height) = (size.width as u32, size.height as u32);
            if width > 0 {
                self.settings.window = Some(Window { x: pos.x, y: pos.y, width, height });
            }
        }
        self.write_settings();
    }

    pub fn write_settings(&self) {
        if let Err(e) = self.settings.save(&self.data_dir.join("settings.json")) {
            tracing::warn!(%e, "settings were not saved");
        }
    }

    fn show_prefs(&self) {
        let prefs = self.ui.global::<Prefs>();
        let s = &self.settings;
        prefs.set_theme(s.theme as i32);
        prefs.set_tint(s.tint as i32);
        prefs.set_see_through(s.see_through);
        prefs.set_can_see_through(win::has_backdrop());
        prefs.set_snow(s.snow);
        prefs.set_sidebar_folded(s.sidebar_folded);
        let (mode, folder) = match &s.output {
            OutputDir::Dated => {
                let base = win::downloads_dir().unwrap_or_default().join(APP_NAME);
                (0, format!("{}\\(date)", base.display()))
            }
            OutputDir::Fixed(dir) => (1, dir.display().to_string()),
            OutputDir::NextToOriginal => (2, "In the same folder as each input file".into()),
        };
        prefs.set_output_mode(mode);
        prefs.set_output_folder(folder.into());
        prefs.set_open_when_done(s.open_folder_when_done);
        prefs.set_notifications(s.notifications);
        prefs.set_jobs(s.jobs as i32);
    }

    pub fn prefs_changed(&mut self) {
        let prefs = self.ui.global::<Prefs>();
        self.settings.theme = match prefs.get_theme() {
            1 => ThemeChoice::Light,
            2 => ThemeChoice::Dark,
            _ => ThemeChoice::System,
        };
        self.settings.tint = match prefs.get_tint() {
            1 => Tint::Midnight,
            2 => Tint::Forest,
            3 => Tint::Rose,
            _ => Tint::Grey,
        };
        self.settings.see_through = prefs.get_see_through();
        self.settings.snow = prefs.get_snow();
        self.settings.sidebar_folded = prefs.get_sidebar_folded();
        match prefs.get_output_mode() {
            0 => self.settings.output = OutputDir::Dated,
            2 => self.settings.output = OutputDir::NextToOriginal,
            _ => {}
        }
        self.settings.open_folder_when_done = prefs.get_open_when_done();
        self.settings.notifications = prefs.get_notifications();
        self.settings.jobs = prefs.get_jobs().clamp(1, 4) as usize;
        self.queue.set_limit(self.settings.jobs);
        self.apply_theme();
        self.show_prefs();
        self.write_settings();
    }

    pub fn apply_theme(&self) {
        let contrast = win::high_contrast();
        let glass = self.settings.see_through && !contrast && win::has_backdrop();
        let theme = self.ui.global::<Theme>();
        theme.set_high_contrast(contrast);
        theme.set_tint(self.settings.tint as i32);
        theme.set_see_through(glass);
        theme.set_snow(self.settings.snow);
        // Our high contrast colours are light on black, so the built-in controls must be dark too.
        let mode = if contrast { ThemeChoice::Dark } else { self.settings.theme };
        self.ui.set_theme_mode(mode as i32);
        self.ui.window().with_winit_window(|w: &winit::window::Window| {
            // The blur behind the window follows the window's own light or dark setting.
            w.set_theme(match mode {
                ThemeChoice::System => None,
                ThemeChoice::Light => Some(winit::window::Theme::Light),
                ThemeChoice::Dark => Some(winit::window::Theme::Dark),
            });
            w.set_system_backdrop(if glass { BackdropType::TransientWindow } else { BackdropType::None });
        });
    }

    /// Asks each bundled program for its version, off the interface thread.
    fn check_components(&self) {
        let bins = self.bins.clone();
        std::thread::spawn(move || {
            let list = component_versions(&bins);
            post(move |s| {
                let rows = list.into_iter().map(|(name, version, ok)| Component {
                    name: name.into(),
                    updatable: name == "yt-dlp",
                    version: version.into(),
                    ok,
                });
                let rows: Vec<_> = rows.collect();
                s.ui.global::<Prefs>().set_components(ModelRc::from(Rc::new(VecModel::from(rows))));
            });
        });
    }

    pub fn update_ytdlp(&mut self) {
        let prefs = self.ui.global::<Prefs>();
        prefs.set_updating(true);
        prefs.set_update_status("Checking for a new yt-dlp...".into());
        let bins = self.bins.clone();
        std::thread::spawn(move || {
            let ctx = Ctx::quiet(bins);
            let run = process::run(
                &ctx,
                Command::new(&ctx.bins.ytdlp).args(["--ignore-config", "--no-plugin-dirs", "-U"]),
                None,
            );
            let text = match run {
                Ok(o) if o.ok() => o.text().lines().last().unwrap_or("yt-dlp is up to date.").to_string(),
                Ok(_) => "yt-dlp could not be updated. Check the internet connection and try again.".into(),
                Err(e) => e.to_string(),
            };
            post(move |s| {
                let prefs = s.ui.global::<Prefs>();
                prefs.set_updating(false);
                prefs.set_update_status(text.into());
                s.check_components();
            });
        });
    }
}

fn component_versions(bins: &Bins) -> Vec<(&'static str, String, bool)> {
    let ctx = Ctx::quiet(bins.clone());
    let list = [
        ("FFmpeg", &bins.ffmpeg, "-version"),
        ("yt-dlp", &bins.ytdlp, "--version"),
        ("Deno", &bins.deno, "--version"),
        ("qpdf", &bins.qpdf, "--version"),
        ("ImageMagick", &bins.magick, "-version"),
    ];
    let mut rows: Vec<_> = list
        .into_iter()
        .map(|(name, exe, arg)| {
            let text = match process::run(&ctx, Command::new(exe).arg(arg), None) {
                Ok(out) if out.ok() => out.text().lines().next().map(str::to_string),
                _ => None,
            };
            let ok = text.is_some();
            let short = |t: String| t.split(" Copyright").next().unwrap_or_default().to_string();
            (name, text.map_or("Missing or damaged. Reinstall the app to repair it.".into(), short), ok)
        })
        .collect();
    let ok = bins.pdfium.exists();
    rows.push((
        "PDFium",
        if ok { "Installed" } else { "Missing. Reinstall the app to repair it." }.into(),
        ok,
    ));
    rows
}

/// Shows a file dialog on its own thread, then hands the answer to the state.
/// On the interface thread it would run inside winit's event handler, where the window can no longer
/// paint: both freeze as soon as the window needs a redraw.
pub fn dialog<T: Send + 'static>(
    ask: impl FnOnce(rfd::FileDialog) -> Option<T> + Send + 'static,
    done: impl FnOnce(&mut State, T) + Send + 'static,
) {
    with(|s| {
        // The window is only blocked once the dialog is up, so a quick second click could open two.
        if std::mem::replace(&mut s.dialog_open, true) {
            return;
        }
        let d = rfd::FileDialog::new().set_parent(&s.ui.window().window_handle());
        std::thread::spawn(move || {
            let answer = ask(d);
            post(move |s| {
                s.dialog_open = false;
                if let Some(answer) = answer {
                    done(s, answer);
                }
            });
        });
    });
}

pub fn pick_output_folder() {
    // Puts the old choice back if the dialog is cancelled.
    with(|s| s.show_prefs());
    dialog(
        |d| d.set_title("Save results in").pick_folder(),
        |s, dir| {
            s.settings.output = OutputDir::Fixed(dir);
            s.show_prefs();
            s.write_settings();
        },
    );
}
