//! # redshell-core
//!
//! The domain layer shared by every RedShell crate. It has no UI or platform
//! dependencies, which keeps it cheap to compile and trivial to test.
//!
//! * [`settings`] – the strongly typed, hot-reloadable configuration.
//! * [`launch`] – [`launch::Launchable`], the single abstraction every
//!   "thing you can open in a tab" implements (shells, SSH hosts, AI agents,
//!   multiplexer sessions, plugin profiles).
//! * [`command`] – the command registry that powers keybindings and the palette.
//! * [`event`] – lifecycle events broadcast to plugins.
//! * [`fuzzy`] – a small fuzzy matcher with match ranges for highlighting.
//! * [`display_path`] – paths as the UI shows them (`~`, last components).
//! * [`update`] – which GitHub release counts as an update, and when to check.

pub mod command;
pub mod display_path;
pub mod event;
pub mod fuzzy;
pub mod launch;
pub mod observer;
pub mod paths;
pub mod settings;
pub mod shell;
pub mod shell_integration;
pub mod update;

pub use command::{CommandDescriptor, CommandId, CommandRegistry};
pub use event::AppEvent;
pub use launch::{CommandSpec, LaunchKind, LaunchProfile, LaunchProvider, Launchable};
pub use observer::{ObserverSet, SessionObserver};
pub use paths::AppPaths;
pub use settings::Settings;

/// Stable identifier of a terminal session (persisted in the history database).
pub type SessionId = uuid::Uuid;

/// Creates a fresh random [`SessionId`].
pub fn new_session_id() -> SessionId {
    uuid::Uuid::new_v4()
}
