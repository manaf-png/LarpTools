//! Debug builds only: `workbench --shots <folder>` saves a picture of every page and exits.
//! Give full paths: the app leaves the folder it was started from.

use std::path::{Path, PathBuf};
use std::time::Duration;

use slint::ComponentHandle;

use crate::MainWindow;
use crate::state::with;

fn save(ui: &MainWindow, path: &Path) {
    match ui.window().take_snapshot() {
        Ok(p) => {
            let done = image::save_buffer(path, p.as_bytes(), p.width(), p.height(), image::ColorType::Rgba8);
            if let Err(e) = done {
                eprintln!("{e}");
            }
        }
        Err(e) => eprintln!("{e}"),
    }
}

pub fn maybe_start(ui: &MainWindow) {
    let mut args = std::env::args_os().skip_while(|a| a != "--shots").skip(1);
    let Some(dir) = args.next().map(PathBuf::from) else { return };
    // Then any of: page or tool ids, "+<file>" to add a file, "!" to press Start, "@<ms>" to wait.
    let steps: Vec<_> = args.map(|a| a.to_string_lossy().into_owned()).collect();
    let _ = std::fs::create_dir_all(&dir);
    let weak = ui.as_weak();
    let mut todo = steps.into_iter();
    let (mut n, mut pending) = (0, None::<String>);
    let mut wait = 0;
    let timer = Box::leak(Box::new(slint::Timer::default()));
    timer.start(slint::TimerMode::Repeated, Duration::from_millis(100), move || {
        let Some(ui) = weak.upgrade() else { return };
        if wait > 0 {
            wait -= 1;
            return;
        }
        if let Some(name) = pending.take() {
            save(&ui, &dir.join(format!("{n:02}-{name}.png")));
            n += 1;
        }
        let Some(step) = todo.next() else {
            let _ = slint::quit_event_loop();
            return;
        };
        wait = 8;
        if let Some(f) = step.strip_prefix('+') {
            with(|s| s.add_files(vec![f.into()]));
            pending = Some("file".into());
        } else if let Some(ms) = step.strip_prefix('@') {
            wait = ms.parse::<u32>().unwrap_or(0) / 100;
            pending = Some("wait".into());
        } else if let Some(f) = step.strip_prefix("drop:") {
            let mut hwnd = 0;
            with(|s| hwnd = s.hwnd());
            println!("drop: {:?}", workbench_core::win::simulate_drop(hwnd, &[f.into()]));
            pending = Some("drop".into());
        } else if let Some(link) = step.strip_prefix("link:") {
            ui.global::<crate::Tool>().set_links(link.into());
            with(|s| s.look_up());
            pending = Some("link".into());
        } else if let Some(text) = step.strip_prefix("find:") {
            ui.global::<crate::App>().set_query(text.into());
            with(|s| s.search(text));
            pending = Some("find".into());
        } else if let Some(wh) = step.strip_prefix("size:") {
            if let Some((Ok(w), Ok(h))) = wh.split_once('x').map(|(w, h)| (w.parse(), h.parse())) {
                ui.window().set_size(slint::LogicalSize::new(w, h));
            }
        } else if let Some(n) = step.strip_prefix("tint:") {
            ui.global::<crate::Theme>().set_tint(n.parse().unwrap_or(0));
        } else if step == "snow" {
            ui.global::<crate::Theme>().set_snow(true);
        } else if step == "folded" {
            ui.global::<crate::Prefs>().set_sidebar_folded(true);
        } else if step == "solid" {
            ui.global::<crate::Theme>().set_see_through(false);
        } else if step == "contrast" {
            ui.global::<crate::Theme>().set_high_contrast(true);
        } else if let Some(n) = step.strip_prefix("tab:") {
            for _ in 0..n.parse().unwrap_or(1) {
                let text: slint::SharedString = slint::platform::Key::Tab.into();
                ui.window().dispatch_event(slint::platform::WindowEvent::KeyPressed { text: text.clone() });
                ui.window().dispatch_event(slint::platform::WindowEvent::KeyReleased { text });
            }
            pending = Some("tab".into());
        } else if step == "close" {
            ui.window().dispatch_event(slint::platform::WindowEvent::CloseRequested);
            pending = Some("close".into());
        } else if step == "away" {
            with(|s| s.focused = false);
        } else if step == "toasts" {
            with(|s| println!("toasts: {:?}", workbench_core::win::notification_count(&s.app_id)));
        } else if step == "!" {
            with(|s| {
                if let Some(id) = s.current {
                    s.start_job(id, true);
                }
            });
            pending = Some("start".into());
        } else if step == "dark" || step == "light" {
            ui.set_theme_mode(if step == "dark" { 2 } else { 1 });
        } else if workbench_core::tools::find(&step).is_some() {
            with(|s| s.open_tool(&step));
            pending = Some(step);
        } else {
            with(|s| s.go(&step));
            pending = Some(step);
        }
    });
}
