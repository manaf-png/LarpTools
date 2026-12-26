#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod player;
#[cfg(debug_assertions)]
mod shots;
mod state;
mod toolpage;

use std::path::Path;

use anyhow::Context as _;
use slint::winit_030::winit::event::WindowEvent;
use slint::winit_030::{EventResult, WinitWindowAccessor, winit};
use slint::{CloseRequestResponse, ComponentHandle, Model};
use state::{State, with};
use workbench_core::settings::{Settings, Window, data_dir};
use workbench_core::{APP_NAME, win};

slint::include_modules!();

fn main() -> anyhow::Result<()> {
    let dir = data_dir();
    start_log(&dir.join("logs"));
    let app_id = format!("{APP_NAME}.App");
    if let Err(e) = win::register_app_id(&app_id, APP_NAME) {
        tracing::warn!(%e, "notifications may not work");
    }

    slint::BackendSelector::new().backend_name("winit".into()).select()?;
    let ui = MainWindow::new().context("the window could not be created")?;
    let settings = Settings::load(&dir.join("settings.json"));
    restore_window(&ui, settings.window);
    state::install(State::new(ui.clone_strong(), settings, dir, app_id));
    wire(&ui);
    with(|s| s.start());

    #[cfg(debug_assertions)]
    shots::maybe_start(&ui);

    ui.run()?;
    with(|s| s.save_settings());
    Ok(())
}

/// One log file per day, the last few kept. No paths or passwords are logged.
fn start_log(dir: &Path) {
    let _ = std::fs::create_dir_all(dir);
    if let Ok(files) = std::fs::read_dir(dir) {
        let mut old: Vec<_> = files.flatten().map(|f| f.path()).collect();
        old.sort();
        for f in old.iter().rev().skip(7) {
            let _ = std::fs::remove_file(f);
        }
    }
    let path = dir.join(format!("{}.log", win::local_date()));
    if let Ok(file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let log = tracing_subscriber::fmt().with_ansi(false).with_max_level(tracing::Level::INFO);
        log.with_writer(std::sync::Mutex::new(file)).init();
        std::panic::set_hook(Box::new(|info| tracing::error!("panic: {info}")));
    }
}

fn restore_window(ui: &MainWindow, saved: Option<Window>) {
    let Some(w) = saved else { return };
    let size = slint::LogicalSize::new(w.width.max(900) as f32, w.height.max(600) as f32);
    ui.window().set_size(size);
    ui.window().set_position(slint::PhysicalPosition::new(w.x, w.y));
}

/// After the window exists: a saved spot on a screen that is gone would hide the app.
fn keep_on_screen(w: &winit::window::Window) {
    let Ok(pos) = w.outer_position() else { return };
    let visible = w.available_monitors().any(|m| {
        let (p, s) = (m.position(), m.size());
        pos.x + 100 > p.x
            && pos.x + 100 < p.x + s.width as i32
            && pos.y + 10 >= p.y
            && pos.y + 40 < p.y + s.height as i32
    });
    if !visible && let Some(m) = w.primary_monitor() {
        let p = m.position();
        w.set_outer_position(winit::dpi::PhysicalPosition::new(p.x + 60, p.y + 60));
    }
}

fn wire(ui: &MainWindow) {
    let app = ui.global::<App>();
    app.on_go(|id| with(|s| s.go(&id)));
    app.on_open_tool(|id| with(|s| s.open_tool(&id)));
    app.on_search(|q| with(|s| s.search(&q)));
    app.on_move_selection(|by| with(|s| s.move_selection(by)));
    app.on_open_selected(|| with(|s| s.open_selected()));
    app.on_clear_filter(|| with(|s| s.clear_filter()));
    app.on_open_jobs(|| with(|s| s.open_running_tool()));
    app.on_answer(|yes| with(|s| s.answer(yes)));

    let prefs = ui.global::<Prefs>();
    prefs.on_changed_any(|| with(|s| s.prefs_changed()));
    prefs.on_pick_output(state::pick_output_folder);
    prefs.on_open_logs(|| {
        win::open(data_dir().join("logs").as_os_str());
    });
    prefs.on_update_ytdlp(|| with(|s| s.update_ytdlp()));
    toolpage::wire(ui);

    ui.window().on_close_requested(|| {
        let mut close = true;
        with(|s| close = s.may_close());
        if close { CloseRequestResponse::HideWindow } else { CloseRequestResponse::KeepWindowShown }
    });

    let mut shown = false;
    ui.window().on_winit_window_event(move |window, event| {
        if !shown {
            shown = true;
            window.with_winit_window(keep_on_screen);
        }
        match event {
            WindowEvent::Focused(on) => {
                let on = *on;
                with(|s| s.focused = on);
            }
            WindowEvent::ThemeChanged(_) => with(|s| s.apply_theme()),
            WindowEvent::HoveredFile(path) => with(|s| s.hover(path)),
            WindowEvent::HoveredFileCancelled => with(|s| s.hover_end()),
            WindowEvent::DroppedFile(path) => with(|s| s.add_dropped(path)),
            _ => {}
        }
        EventResult::Propagate
    });
}

/// Updates a list in place, so controls keep focus and scroll position.
fn sync<T: Clone + PartialEq + 'static>(model: &slint::VecModel<T>, rows: Vec<T>) {
    while model.row_count() > rows.len() {
        model.remove(model.row_count() - 1);
    }
    for (i, row) in rows.into_iter().enumerate() {
        match model.row_data(i) {
            Some(old) if old == row => {}
            Some(_) => model.set_row_data(i, row),
            None => model.push(row),
        }
    }
}
