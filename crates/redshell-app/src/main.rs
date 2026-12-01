//! RedShell — a fast, modular, plugin-friendly terminal workspace.

// Release builds on Windows are GUI apps: don't open a console window next to them.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod commands;
mod confirm;
mod find_bar;
mod mux_view;
mod panes;
mod picker;
mod restore;
mod search;
mod settings_view;
mod state;
mod terminal_view;
mod update;
mod workspace;

use gpui::{App, AppContext as _, Application, Bounds, WindowBounds, WindowOptions, px, size};
use redshell_core::AppEvent;
use redshell_ui::TitleBar;

use crate::state::{AppState, after_settings_change, window_background_appearance};
use crate::workspace::Workspace;

/// Opens a workspace window. Only the first window restores saved tabs.
pub fn open_window(restore: bool, cx: &mut App) {
    let background = window_background_appearance(cx.global::<AppState>().settings.appearance.window_background);
    let bounds = Bounds::centered(None, size(px(1280.), px(800.)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitleBar::titlebar_options("RedShell")),
        window_background: background,
        window_min_size: Some(size(px(480.), px(320.))),
        app_id: Some("dev.redshell.RedShell".into()),
        ..Default::default()
    };
    let result = cx.open_window(options, |window, cx| cx.new(|cx| Workspace::new(restore, window, cx)));
    if let Err(err) = result {
        log::error!("failed to open window: {err:#}");
    }
}

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();

    Application::new().with_assets(redshell_ui::Assets).run(|cx: &mut App| {
        let state = AppState::load();
        cx.set_global(state);
        after_settings_change(cx);
        cx.global_mut::<AppState>().emit(AppEvent::Started { version: env!("CARGO_PKG_VERSION").into() });

        // Closing the last window ends the app (after its own confirmation).
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();

        open_window(true, cx);
        cx.activate(true);
    });
}
