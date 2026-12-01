//! Where windows open: the last closed window's size, position and state
//! are kept in `window.json` in the data directory and restored on the next
//! start; further windows cascade from the one they were opened from.

use std::path::PathBuf;

use gpui::{App, Bounds, Pixels, Size, Window, WindowBounds, point, px, size};
use serde::{Deserialize, Serialize};

use crate::state::AppState;

/// Size of the first window when nothing usable was saved.
pub const DEFAULT_SIZE: Size<Pixels> = size(px(1280.), px(800.));
/// Smallest size a window can be resized to.
pub const MIN_SIZE: Size<Pixels> = size(px(480.), px(320.));
/// How far a new window is moved down and right from the one it opened from.
const CASCADE_OFFSET: Pixels = px(32.);
/// How much of a restored window must be on a display to be reachable.
const MIN_VISIBLE: Size<Pixels> = size(px(100.), px(50.));
const FILE: &str = "window.json";

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Mode {
    Windowed,
    Maximized,
    Fullscreen,
}

/// The contents of `window.json`: the windowed bounds (the ones a maximised
/// or fullscreen window returns to) and the mode.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
struct SavedWindow {
    mode: Mode,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
}

impl SavedWindow {
    /// `fullscreen` overrides the mode, since X11 reports a fullscreen
    /// window as windowed.
    fn new(bounds: WindowBounds, fullscreen: bool) -> Self {
        let (mode, b) = match bounds {
            _ if fullscreen => (Mode::Fullscreen, bounds.get_bounds()),
            WindowBounds::Windowed(b) => (Mode::Windowed, b),
            WindowBounds::Maximized(b) => (Mode::Maximized, b),
            WindowBounds::Fullscreen(b) => (Mode::Fullscreen, b),
        };
        Self {
            mode,
            x: b.origin.x.into(),
            y: b.origin.y.into(),
            width: b.size.width.into(),
            height: b.size.height.into(),
        }
    }

    /// How to reopen the window, or `None` when it would not be reachable
    /// on any of `displays` (a monitor was unplugged, the layout changed)
    /// or the file holds nonsense. With no displays known, it is trusted.
    fn restore(&self, displays: &[Bounds<Pixels>]) -> Option<WindowBounds> {
        if ![self.x, self.y, self.width, self.height].iter().all(|v| v.is_finite()) {
            return None;
        }
        let bounds = Bounds::new(
            point(px(self.x), px(self.y)),
            size(px(self.width).max(MIN_SIZE.width), px(self.height).max(MIN_SIZE.height)),
        );
        let reachable = displays.is_empty()
            || displays.iter().any(|display| {
                let visible = bounds.intersect(display).size;
                visible.width >= MIN_VISIBLE.width && visible.height >= MIN_VISIBLE.height
            });
        reachable.then_some(match self.mode {
            Mode::Windowed => WindowBounds::Windowed(bounds),
            Mode::Maximized => WindowBounds::Maximized(bounds),
            Mode::Fullscreen => WindowBounds::Fullscreen(bounds),
        })
    }
}

/// Remembers `window`'s bounds and state for the next start.
pub fn save(window: &Window, cx: &App) {
    let saved = SavedWindow::new(window.window_bounds(), window.is_fullscreen());
    let result =
        serde_json::to_vec_pretty(&saved).map_err(std::io::Error::from).and_then(|json| std::fs::write(file(cx), json));
    if let Err(err) = result {
        log::warn!("saving the window position: {err}");
    }
}

/// Bounds of the first window: the saved ones while they still fit the
/// connected displays, else the default size centred on the main display.
pub fn initial(cx: &App) -> WindowBounds {
    std::fs::read(file(cx))
        .ok()
        .and_then(|json| serde_json::from_slice::<SavedWindow>(&json).ok())
        .and_then(|mut saved| {
            // gpui's X11 backend opens windows 2 px right of the requested
            // position (`X11Window::new` in gpui 0.2.2), which would make a
            // restored window creep right on every start. Wayland ignores
            // the position anyway.
            if cfg!(any(target_os = "linux", target_os = "freebsd")) {
                saved.x -= 2.;
            }
            saved.restore(&displays(cx))
        })
        .unwrap_or_else(|| WindowBounds::Windowed(Bounds::centered(None, DEFAULT_SIZE, cx)))
}

/// Bounds of a window opened from `window`: the same size, cascaded.
pub fn beside(window: &Window, cx: &App) -> WindowBounds {
    WindowBounds::Windowed(cascade(window.window_bounds().get_bounds(), &displays(cx)))
}

/// `from` moved down and right by [`CASCADE_OFFSET`]; when that leaves the
/// display `from` is on, it starts over at that display's corner.
fn cascade(from: Bounds<Pixels>, displays: &[Bounds<Pixels>]) -> Bounds<Pixels> {
    let next = Bounds::new(from.origin + point(CASCADE_OFFSET, CASCADE_OFFSET), from.size);
    match displays.iter().find(|d| d.contains(&from.origin)).or(displays.first()) {
        Some(display) if !display.contains(&next.bottom_right()) => Bounds::new(display.origin, from.size),
        _ => next,
    }
}

fn displays(cx: &App) -> Vec<Bounds<Pixels>> {
    cx.displays().iter().map(|d| d.bounds()).collect()
}

fn file(cx: &App) -> PathBuf {
    cx.global::<AppState>().paths.data_dir.join(FILE)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    fn saved(mode: Mode, b: Bounds<Pixels>) -> SavedWindow {
        SavedWindow::new(
            match mode {
                Mode::Windowed => WindowBounds::Windowed(b),
                Mode::Maximized => WindowBounds::Maximized(b),
                Mode::Fullscreen => WindowBounds::Fullscreen(b),
            },
            false,
        )
    }

    /// A 1920×1080 main display with a 1280×1024 one to its right.
    const fn two_displays() -> [Bounds<Pixels>; 2] {
        [
            Bounds { origin: point(px(0.), px(0.)), size: size(px(1920.), px(1080.)) },
            Bounds { origin: point(px(1920.), px(0.)), size: size(px(1280.), px(1024.)) },
        ]
    }

    #[test]
    fn restores_bounds_and_mode_on_a_connected_display() {
        let b = rect(2000., 100., 900., 600.);
        assert_eq!(saved(Mode::Windowed, b).restore(&two_displays()), Some(WindowBounds::Windowed(b)));
        assert_eq!(saved(Mode::Maximized, b).restore(&two_displays()), Some(WindowBounds::Maximized(b)));
        assert_eq!(saved(Mode::Fullscreen, b).restore(&two_displays()), Some(WindowBounds::Fullscreen(b)));
    }

    #[test]
    fn fullscreen_flag_wins_over_the_reported_mode() {
        let b = rect(10., 10., 800., 600.);
        assert_eq!(SavedWindow::new(WindowBounds::Windowed(b), true).mode, Mode::Fullscreen);
    }

    #[test]
    fn a_window_off_every_display_is_not_restored() {
        let unplugged = rect(3400., 200., 900., 600.);
        assert_eq!(saved(Mode::Maximized, unplugged).restore(&two_displays()), None);
        // Only a sliver left on screen counts as off screen too.
        let sliver = rect(-880., 100., 900., 600.);
        assert_eq!(saved(Mode::Windowed, sliver).restore(&two_displays()), None);
    }

    #[test]
    fn a_partly_visible_window_is_kept() {
        let b = rect(-400., -20., 900., 600.);
        assert_eq!(saved(Mode::Windowed, b).restore(&two_displays()), Some(WindowBounds::Windowed(b)));
    }

    #[test]
    fn nonsense_is_rejected_and_tiny_sizes_grow() {
        let mut bad = saved(Mode::Windowed, rect(0., 0., 800., 600.));
        bad.x = f32::NAN;
        assert_eq!(bad.restore(&two_displays()), None);
        let tiny = saved(Mode::Windowed, rect(50., 50., 10., 10.));
        assert_eq!(
            tiny.restore(&two_displays()),
            Some(WindowBounds::Windowed(Bounds::new(point(px(50.), px(50.)), MIN_SIZE)))
        );
    }

    #[test]
    fn without_known_displays_the_saved_bounds_are_trusted() {
        let b = rect(5000., 5000., 900., 600.);
        assert_eq!(saved(Mode::Windowed, b).restore(&[]), Some(WindowBounds::Windowed(b)));
    }

    #[test]
    fn the_file_format_round_trips() {
        let s = saved(Mode::Maximized, rect(12., 34., 1000., 700.));
        let json = serde_json::to_string(&s).unwrap();
        assert!(json.contains("\"maximized\""), "{json}");
        assert_eq!(serde_json::from_str::<SavedWindow>(&json).unwrap(), s);
    }

    #[test]
    fn new_windows_cascade_and_wrap_at_the_display_edge() {
        let displays = two_displays();
        assert_eq!(cascade(rect(100., 100., 800., 600.), &displays), rect(132., 132., 800., 600.));
        // On the second display, past its bottom edge: back to its corner.
        assert_eq!(cascade(rect(2000., 400., 900., 600.), &displays), rect(1920., 0., 900., 600.));
        assert_eq!(cascade(rect(0., 0., 800., 600.), &[]), rect(32., 32., 800., 600.));
    }
}
