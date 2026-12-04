//! # redshell-terminal
//!
//! The terminal engine, independent of any UI toolkit:
//!
//! * [`Terminal`] owns a PTY (ConPTY on Windows), runs an I/O thread that
//!   feeds alacritty's VT parser, and reports [`TerminalEvent`]s. A
//!   terminal can also be [`Terminal::external`]: fed by another byte
//!   source (tmux control mode) instead of a PTY.
//! * [`snapshot`] turns the grid into colour-resolved segments for painting.
//! * [`search`] finds text in the scrollback (literal or regex).
//! * [`links`] finds OSC 8 hyperlinks and URLs under the mouse.
//! * [`input`] encodes keys and pastes into xterm byte sequences.
//! * [`mouse`] encodes mouse reports in the protocol a program enabled.
//! * [`osc`] picks up shell integration marks (OSC 7 / OSC 9;9 / OSC 133);
//!   prompt positions are kept in the grid for prompt-to-prompt navigation.
//!   Notifications (OSC 9 / OSC 777) and the bell go to the observer.
//! * [`replay`] serializes the screen and its modes as ANSI, for a client
//!   joining a running session.

pub mod engine;
mod exit_status;
pub mod input;
pub mod links;
pub mod mouse;
pub mod osc;
mod output;
#[cfg(any(windows, test))]
mod process_tree;
pub mod replay;
pub mod search;
mod selection_guard;
pub mod snapshot;

pub use engine::{ExternalFeed, ExternalIo, GridSize, Terminal, TerminalEvent, TerminalOptions, strip_prompt};
pub use input::{InputModes, KeyMods, encode_key, encode_paste};
pub use links::Link;
pub use mouse::{MouseAction, MouseButton, MouseEncoding, MouseProtocol, MouseReport, MouseTracking};
pub use replay::{Replay, ScreenModes};
pub use search::{SearchDirection, SearchQuery, SearchStatus};
pub use snapshot::{BgSpan, CursorShape, CursorState, MatchSpan, Segment, Snapshot, SnapshotOptions};

/// Terminal mode flags (DECSET state) reported by [`Terminal::mode`].
pub use alacritty_terminal::term::TermMode;
