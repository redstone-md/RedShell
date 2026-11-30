//! # redshell-theme
//!
//! Themes are plain data: a shadcn/ui token palette for the chrome and an
//! ANSI palette for the terminal grid. Any CSS theme exported from
//! [tweakcn](https://tweakcn.com) or `shadcn` can be dropped into the user's
//! `themes/` directory and is picked up live.

pub mod color;
pub mod css;
pub mod registry;
pub mod theme;

pub use color::Rgba;
pub use css::import_css;
pub use registry::{FALLBACK_THEME, ThemeRegistry};
pub use theme::{Appearance, TerminalPalette, Theme, UiPalette};
