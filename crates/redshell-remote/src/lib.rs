//! # redshell-remote
//!
//! * [`ssh`] – SSH hosts (settings + `~/.ssh/config`) as launch profiles.
//! * [`mux`] – native tmux and GNU screen management that works the same
//!   locally, over SSH, and on Windows through WSL or a native tmux build.
//! * [`tmux_control`] – tmux control mode (`tmux -C`): panes of a tmux
//!   session shown as native RedShell panes.

pub mod mux;
pub mod ssh;
pub mod ssh_config;
pub mod tmux_control;

pub use mux::{Multiplexer, MuxClient, MuxSession, MuxTarget, MuxWindow, Screen, Tmux, mux_for, shell_join};
pub use ssh::{SshProfile, SshProvider};
pub use tmux_control::{AttachMode, ControlClient, ControlEvent, ControlPane, ControlWindow, Layout, LayoutContent};
