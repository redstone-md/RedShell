//! A small embedded icon set (Lucide, ISC licensed; see `icons/LICENSE`)
//! and the [`Icon`] element that draws one at a consistent size.
//!
//! Text glyphs (`⌕`, `⚙`, `⇄`…) render at whatever size and baseline the
//! fallback font gives them, so icons are SVGs painted as a mask in the
//! current text colour instead. The SVGs are compiled into the binary and
//! served through [`Assets`], which the app installs with
//! `Application::with_assets`.

use std::borrow::Cow;

use gpui::prelude::*;
use gpui::{App, AssetSource, Hsla, Pixels, SharedString, Window, px, svg};

use crate::theme::ThemeExt;

macro_rules! icons {
    ($($name:ident => $file:literal,)*) => {
        /// Every icon RedShell ships.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum IconName {
            $($name,)*
        }

        impl IconName {
            pub const ALL: &[IconName] = &[$(IconName::$name,)*];

            /// Asset path passed to `svg().path(..)`.
            pub fn path(self) -> &'static str {
                match self {
                    $(Self::$name => concat!("icons/", $file, ".svg"),)*
                }
            }

            fn bytes(self) -> &'static [u8] {
                match self {
                    $(Self::$name => include_bytes!(concat!("../../icons/", $file, ".svg")),)*
                }
            }
        }
    };
}

icons! {
    ExternalLink => "external-link",
    ArrowDown => "arrow-down",
    ArrowUp => "arrow-up",
    ArrowRightLeft => "arrow-right-left",
    CaseSensitive => "case-sensitive",
    Check => "check",
    ChevronDown => "chevron-down",
    ChevronRight => "chevron-right",
    CircleAlert => "circle-alert",
    ClipboardPaste => "clipboard-paste",
    Close => "x",
    Cloud => "cloud",
    Columns2 => "columns-2",
    Command => "command",
    Copy => "copy",
    CornerLeftUp => "corner-left-up",
    Download => "download",
    Ellipsis => "ellipsis",
    Eye => "eye",
    EyeOff => "eye-off",
    File => "file",
    FileSymlink => "file-symlink",
    FileText => "file-text",
    Folder => "folder",
    FolderOpen => "folder-open",
    FolderPlus => "folder-plus",
    FolderSymlink => "folder-symlink",
    Hash => "hash",
    History => "history",
    House => "house",
    Info => "info",
    Keyboard => "keyboard",
    KeyRound => "key-round",
    LayoutGrid => "layout-grid",
    Minus => "minus",
    Monitor => "monitor",
    Moon => "moon",
    Palette => "palette",
    PanelLeft => "panel-left",
    Pencil => "pencil",
    Plus => "plus",
    Puzzle => "puzzle",
    Refresh => "refresh-cw",
    Regex => "regex",
    Reset => "rotate-ccw",
    Rows => "rows-3",
    Rows2 => "rows-2",
    Scissors => "scissors",
    Search => "search",
    Server => "server",
    Settings => "settings",
    Shield => "shield",
    Sparkles => "sparkles",
    Square => "square",
    Star => "star",
    StarFilled => "star-filled",
    Sun => "sun",
    Terminal => "terminal",
    Trash => "trash-2",
    Type => "type",
    Upload => "upload",
}

impl From<redshell_core::LaunchKind> for IconName {
    fn from(kind: redshell_core::LaunchKind) -> Self {
        use redshell_core::LaunchKind;
        match kind {
            LaunchKind::Shell => Self::Terminal,
            LaunchKind::Ssh => Self::Server,
            LaunchKind::Agent => Self::Sparkles,
            LaunchKind::Multiplexer => Self::LayoutGrid,
            LaunchKind::Plugin => Self::Puzzle,
            LaunchKind::Remote => Self::Cloud,
        }
    }
}

/// Serves the embedded icons to gpui's SVG renderer.
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        Ok(IconName::ALL.iter().find(|i| i.path() == path).map(|i| Cow::Borrowed(i.bytes())))
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(IconName::ALL.iter().map(|i| i.path()).filter(|p| p.starts_with(path)).map(Into::into).collect())
    }
}

/// Icon sizes, matched to the type scale so icons sit optically level with
/// adjacent text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum IconSize {
    /// 12 px: inside small badges and dense hints.
    XSmall,
    /// 14 px: buttons, rows and inline with UI text.
    #[default]
    Small,
    /// 16 px: standalone icon buttons and headers.
    Medium,
}

impl IconSize {
    pub fn px(self) -> Pixels {
        match self {
            Self::XSmall => px(12.),
            Self::Small => px(14.),
            Self::Medium => px(16.),
        }
    }
}

/// An icon painted in a single colour (the muted foreground by default).
#[derive(IntoElement)]
pub struct Icon {
    name: IconName,
    size: IconSize,
    color: Option<Hsla>,
}

impl Icon {
    pub fn new(name: IconName) -> Self {
        Self { name, size: IconSize::default(), color: None }
    }
    pub fn size(mut self, size: IconSize) -> Self {
        self.size = size;
        self
    }
    pub fn color(mut self, color: impl Into<Hsla>) -> Self {
        self.color = Some(color.into());
        self
    }
}

impl RenderOnce for Icon {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let color = self.color.unwrap_or_else(|| cx.theme().ui().muted_foreground.into());
        svg().flex_none().size(self.size.px()).path(self.name.path()).text_color(color)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_is_a_loadable_svg() {
        for icon in IconName::ALL {
            let bytes = Assets.load(icon.path()).unwrap().expect("embedded");
            let text = std::str::from_utf8(&bytes).unwrap();
            assert!(text.starts_with("<svg") && text.contains("viewBox=\"0 0 24 24\""), "{icon:?}");
        }
        assert!(Assets.load("icons/missing.svg").unwrap().is_none());
    }
}
