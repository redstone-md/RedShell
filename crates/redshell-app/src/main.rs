//! RedShell — a fast, modular, plugin-friendly terminal workspace.

// Release builds on Windows are GUI apps: don't open a console window next to them.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod commands;
mod confirm;
mod find_bar;
mod mux_view;
mod panes;
mod picker;
mod search;
mod settings_view;
mod state;
mod terminal_view;
mod workspace;

use gpui::{
    App, AppContext as _, Application, Bounds, TitlebarOptions, WindowBackgroundAppearance, WindowBounds,
    WindowOptions, px, size,
};
use redshell_core::AppEvent;
use redshell_core::settings::WindowBackground;

use crate::state::{AppState, after_settings_change};
use crate::workspace::Workspace;

/// Opens a workspace window. Only the first window restores saved tabs.
pub fn open_window(restore: bool, cx: &mut App) {
    let appearance = &cx.global::<AppState>().settings.appearance;
    let background = match appearance.window_background {
        WindowBackground::Opaque => WindowBackgroundAppearance::Opaque,
        WindowBackground::Transparent => WindowBackgroundAppearance::Transparent,
        WindowBackground::Blurred => WindowBackgroundAppearance::Blurred,
    };
    let bounds = Bounds::centered(None, size(px(1280.), px(800.)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions { title: Some("RedShell".into()), ..Default::default() }),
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
