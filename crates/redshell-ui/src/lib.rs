//! # redshell-ui
//!
//! A small, dependency-free component kit for GPUI modelled on shadcn/ui:
//! every component reads its colours, radii and fonts from the
//! [`ActiveTheme`] global, so a tweakcn theme restyles the whole app.

pub mod components;
pub mod styled;
pub mod theme;

pub use components::badge::{Badge, BadgeVariant};
pub use components::button::{Button, ButtonSize, ButtonVariant};
pub use components::controls::{
    Segmented, Select, SelectOption, Stepper, Switch, section_label, separator, setting_row,
};
pub use components::icon::{Assets, Icon, IconName, IconSize};
pub use components::kbd::{Kbd, key_hints, pretty_keys};
pub use components::list_item::ListItem;
pub use components::menu::{Menu, MenuEntry};
pub use components::modal::{Modal, modal_footer, modal_header};
pub use components::text_input::{InputEvent, TextInput};
pub use components::title_bar::TitleBar;
pub use components::toast::{Toast, ToastAction, ToastKind, Toasts};
pub use components::tooltip::Tooltip;
pub use styled::StyledExt;
pub use theme::{ActiveTheme, ThemeExt, alpha, space};
