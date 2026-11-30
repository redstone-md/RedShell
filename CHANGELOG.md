# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and versions follow
[Semantic Versioning](https://semver.org/).

## [0.0.1] - 2026-11-30

First public preview.

### Added
- GPU-rendered terminal on GPUI with alacritty's VT parser: tabs, draggable split panes,
  mouse reporting, bracketed paste, OSC 52 clipboard, in-pane find, Ctrl/⌘+click links
  (including OSC 8), IME input and prompt jumping with shell integration (OSC 7/133).
- Session history: every byte recorded to SQLite with FTS5 search across all sessions,
  read-only replay, restore as a live tab, pin/delete, asciicast export; open tabs and their
  scrollback come back after a restart or crash.
- Close protection: confirmation for tabs, panes, windows and quitting, where Enter and Esc
  cancel; optional typed confirmation word.
- SSH hosts from `~/.ssh/config` and `config.toml` through the system OpenSSH client.
- tmux and GNU screen management locally, over SSH and through WSL, plus native tmux
  control-mode attach (tmux windows as tabs, panes as splits).
- AI coding agent launcher (Claude Code, Codex CLI, Gemini CLI, Copilot CLI, opencode, Aider,
  Cursor Agent, Qwen Code, Goose, Crush, custom agents).
- Plugins: Rust trait, declarative `plugin.toml` and JSON-lines hook processes.
- shadcn/tweakcn themes with live preview, CSS import from file or clipboard, 11 built-in
  themes; settings UI for fonts, opacity, background image, cursor, safety, history and
  keybindings; hot-reloaded `config.toml`.

[0.0.1]: https://github.com/redstone-md/RedShell/releases/tag/v0.0.1
