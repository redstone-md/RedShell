//! RedShell — a fast, modular, plugin-friendly terminal workspace.

// Release builds on Windows are GUI apps: don't open a console window next to them.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod closing;
mod commands;
mod confirm;
mod editor;
mod find_bar;
mod host_editor;
mod mux_listings;
mod mux_view;
mod panes;
mod picker;
mod plugins_view;
mod restore;
mod search;
mod settings_view;
mod ssh_hosts;
mod state;
mod terminal_view;
mod update;
mod window_state;
mod workspace;

use futures::StreamExt as _;
use gpui::{App, AppContext as _, Application, Window, WindowOptions};
use redshell_app::askpass::AskpassEvent;
use redshell_core::AppEvent;
use redshell_ui::TitleBar;

use crate::state::{AppState, after_settings_change, window_background_appearance};
use crate::workspace::Workspace;

/// Opens a workspace window. The first one (`beside` is `None`) restores
/// the saved tabs and window bounds; later ones cascade from `beside`.
pub fn open_window(beside: Option<&Window>, cx: &mut App) {
    let background = window_background_appearance(cx.global::<AppState>().settings.appearance.window_background);
    let bounds = match beside {
        Some(window) => window_state::beside(window, cx),
        None => window_state::initial(cx),
    };
    let restore = beside.is_none();
    let options = WindowOptions {
        window_bounds: Some(bounds),
        titlebar: Some(TitleBar::titlebar_options("RedShell")),
        window_background: background,
        window_min_size: Some(window_state::MIN_SIZE),
        app_id: Some("dev.redshell.RedShell".into()),
        ..Default::default()
    };
    let result = cx.open_window(options, |window, cx| cx.new(|cx| Workspace::new(restore, window, cx)));
    if let Err(err) = result {
        log::error!("failed to open window: {err:#}");
    }
}

/// Questions ssh asks through RedShell (passwords, passphrases, host keys).
/// Until the dialogs exist each one is cancelled, which ssh takes as an
/// unanswered prompt.
fn answer_askpass_requests(cx: &mut App) {
    let Some(mut events) = cx.global::<AppState>().askpass.as_ref().and_then(|b| b.take_events()) else { return };
    cx.spawn(async move |_| {
        while let Some(event) = events.next().await {
            if let AskpassEvent::Request(request) = event {
                request.cancel();
            }
        }
    })
    .detach();
}

fn main() {
    // Started by ssh as its askpass helper: answer the prompt and exit
    // before the logger or GPUI start.
    if let Some(code) = redshell_remote::askpass::helper_main() {
        std::process::exit(code);
    }
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();

    Application::new().with_assets(redshell_ui::Assets).run(|cx: &mut App| {
        let mut state = AppState::load();
        state.start_askpass();
        cx.set_global(state);
        answer_askpass_requests(cx);
        after_settings_change(cx);
        cx.global_mut::<AppState>().emit(AppEvent::Started { version: env!("CARGO_PKG_VERSION").into() });

        // Closing the last window ends the app (after its own confirmation).
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        // However the app ends (Quit, the last window's close button), plugins
        // hear of it and the history is written out.
        cx.on_app_quit(|cx| {
            cx.global_mut::<AppState>().emit(AppEvent::Quitting);
            if let Some(history) = &cx.global::<AppState>().history {
                history.flush();
            }
            async {}
        })
        .detach();

        open_window(None, cx);
        cx.activate(true);
    });
}
