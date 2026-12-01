//! The window's top strip: app content on the left, an empty area that moves
//! the window, and the platform's window controls.
//!
//! * Windows: the native title bar is hidden, so the strip draws minimise,
//!   maximise and close itself. The OS hit-tests them through
//!   [`WindowControlArea`] and runs them natively, which keeps snap layouts on
//!   the maximise button and routes close through the window's should-close
//!   handler. Dragging and double-click-to-maximise on the empty area are
//!   native too.
//! * macOS: the title bar is transparent; the native traffic lights stay in
//!   place and the strip leaves room for them.
//! * Linux: server-side decorations stay; the strip is plain app chrome.
//!
//! The OS treats a control area as such even when app content sits on top of
//! it, so only leaves are control areas: the content passed in as children
//! (tabs, buttons) keeps receiving clicks.

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Hsla, Pixels, SharedString, TitlebarOptions, Window, WindowControlArea, div, point, px, svg,
};

use crate::components::icon::{IconName, IconSize};
use crate::styled::StyledExt;
use crate::theme::{ThemeExt, space};

/// Who draws the window frame, per platform.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Chrome {
    /// The app draws the caption buttons (Windows).
    CaptionButtons,
    /// Native traffic lights over a transparent title bar (macOS).
    TrafficLights,
    /// Server-side decorations (Linux).
    Native,
}

impl Chrome {
    const CURRENT: Chrome = if cfg!(target_os = "windows") {
        Chrome::CaptionButtons
    } else if cfg!(target_os = "macos") {
        Chrome::TrafficLights
    } else {
        Chrome::Native
    };
}

/// Top-left corner of the macOS traffic lights, centring them in the strip.
const TRAFFIC_LIGHTS: gpui::Point<Pixels> = point(px(13.), px(13.));
/// Room the traffic lights take, with the same margin on their right.
const TRAFFIC_LIGHTS_INSET: Pixels = px(80.);
/// Width of a Windows caption button.
const CAPTION_BUTTON_WIDTH: Pixels = px(46.);
/// The window stays movable however much content the strip holds.
const MIN_DRAG_WIDTH: Pixels = px(48.);

/// The window's title bar. Children are laid out from the left; the rest of
/// the strip moves the window and shows the optional [`title`](Self::title).
#[derive(IntoElement, Default)]
pub struct TitleBar {
    title: Option<SharedString>,
    background: Option<Hsla>,
    children: Vec<AnyElement>,
}

impl TitleBar {
    pub const HEIGHT: Pixels = px(40.);

    pub fn new() -> Self {
        Self::default()
    }

    /// Text centred in the empty part of the strip.
    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// Fill of the strip (the theme's sidebar colour by default).
    pub fn background(mut self, color: impl Into<Hsla>) -> Self {
        self.background = Some(color.into());
        self
    }

    /// Window options that hand the title bar over to this component.
    pub fn titlebar_options(title: impl Into<SharedString>) -> TitlebarOptions {
        TitlebarOptions {
            title: Some(title.into()),
            appears_transparent: Chrome::CURRENT != Chrome::Native,
            traffic_light_position: (Chrome::CURRENT == Chrome::TrafficLights).then_some(TRAFFIC_LIGHTS),
        }
    }
}

impl ParentElement for TitleBar {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for TitleBar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = cx.theme();
        let ui = *t.ui();
        let fullscreen = window.is_fullscreen();
        let inset =
            if Chrome::CURRENT == Chrome::TrafficLights && !fullscreen { TRAFFIC_LIGHTS_INSET } else { space::S2 };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(space::S1)
            .h(Self::HEIGHT)
            .pl(inset)
            .bg(self.background.unwrap_or_else(|| ui.sidebar.into()))
            .border_b_1()
            .border_color(ui.border)
            .children(self.children)
            .child(drag_area(self.title, cx))
            .when(Chrome::CURRENT == Chrome::CaptionButtons && !fullscreen, |bar| {
                bar.child(caption_buttons(window.is_maximized(), cx))
            })
    }
}

/// The empty part of the strip, which moves the window.
fn drag_area(title: Option<SharedString>, cx: &App) -> impl IntoElement {
    let t = cx.theme();
    div()
        .id("title-bar-drag")
        .flex()
        .flex_1()
        .min_w(MIN_DRAG_WIDTH)
        .h_full()
        .items_center()
        .justify_center()
        // Keeps the root's focus handling from claiming the mouse-down: on
        // Windows a handled non-client click cancels the native drag.
        .occlude()
        .window_control_area(WindowControlArea::Drag)
        .when(Chrome::CURRENT == Chrome::TrafficLights, |area| {
            area.on_click(|event, window, _| {
                if event.click_count() == 2 {
                    window.titlebar_double_click();
                }
            })
        })
        .children(title.map(|title| {
            div()
                .min_w_0()
                .px(space::S3)
                .text_size(t.text_sm())
                .text_color(t.ui().muted_foreground)
                .truncate_line()
                .child(title)
        }))
}

/// A Windows caption button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Caption {
    Minimize,
    /// Shows the restore glyph while the window is maximised.
    Maximize {
        restore: bool,
    },
    Close,
}

impl Caption {
    fn id(self) -> &'static str {
        match self {
            Self::Minimize => "caption-min",
            Self::Maximize { .. } => "caption-max",
            Self::Close => "caption-close",
        }
    }

    fn area(self) -> WindowControlArea {
        match self {
            Self::Minimize => WindowControlArea::Min,
            Self::Maximize { .. } => WindowControlArea::Max,
            Self::Close => WindowControlArea::Close,
        }
    }

    fn icon(self) -> IconName {
        match self {
            Self::Minimize => IconName::Minus,
            Self::Maximize { restore: false } => IconName::Square,
            Self::Maximize { restore: true } => IconName::Copy,
            Self::Close => IconName::Close,
        }
    }
}

/// Minimise, maximise (or restore) and close, drawn like Windows' own.
fn caption_buttons(maximized: bool, cx: &App) -> impl IntoElement {
    div().flex().flex_none().h_full().children(
        [Caption::Minimize, Caption::Maximize { restore: maximized }, Caption::Close]
            .map(|caption| caption_button(caption, cx)),
    )
}

/// One caption button. It has no click handler on purpose: the OS runs the
/// action, and a handled click would stop it from doing so.
fn caption_button(caption: Caption, cx: &App) -> impl IntoElement {
    let ui = *cx.theme().ui();
    let (hover_bg, hover_fg): (Hsla, Hsla) = if caption == Caption::Close {
        (ui.destructive.into(), ui.destructive_foreground.into())
    } else {
        (ui.accent.into(), ui.accent_foreground.into())
    };
    let id = caption.id();
    div()
        .id(id)
        .group(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .w(CAPTION_BUTTON_WIDTH)
        .h_full()
        .occlude()
        .window_control_area(caption.area())
        .hover(move |s| s.bg(hover_bg))
        .active(move |s| s.bg(hover_bg).opacity(0.85))
        // A bare svg rather than `Icon`, so its colour can follow the hover.
        .child(
            svg()
                .flex_none()
                .size(IconSize::XSmall.px())
                .path(caption.icon().path())
                .text_color(ui.foreground)
                .group_hover(id, move |s| s.text_color(hover_fg)),
        )
}
