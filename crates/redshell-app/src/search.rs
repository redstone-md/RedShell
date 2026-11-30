//! Full-text search across every recorded session.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, ScrollHandle, SharedString, Subscription, Window, div,
    px,
};
use redshell_core::SessionId;
use redshell_history::{HistoryStore, HitKind, SearchHit, SessionRecord};
use redshell_ui::{Badge, BadgeVariant, IconName, InputEvent, Kbd, ListItem, Modal, TextInput, ThemeExt};

use crate::picker::ItemAction;

#[derive(Debug, Clone, PartialEq)]
pub enum SearchEvent {
    /// Open the recording read-only.
    View(SessionId),
    /// Start a new live session with the recording as scrollback.
    Restore(SessionId),
    /// Delete a recording (the owner confirms first); carries the query so
    /// the search can be reopened where it was.
    Delete {
        session: SessionId,
        query: String,
    },
    OpenInNewWindow(SessionId),
    Dismissed,
}

enum Row {
    Hit(SearchHit),
    Recent(SessionRecord),
}

impl Row {
    fn session(&self) -> SessionId {
        match self {
            Row::Hit(h) => h.session,
            Row::Recent(r) => r.id,
        }
    }
}

pub struct SessionSearch {
    store: Arc<HistoryStore>,
    input: Entity<TextInput>,
    rows: Vec<Row>,
    /// Session records of the rows (search hits only carry the id).
    records: HashMap<SessionId, SessionRecord>,
    /// Sessions running in an open tab right now.
    live: HashSet<SessionId>,
    selected: usize,
    scroll: ScrollHandle,
    _sub: Subscription,
}

impl EventEmitter<SearchEvent> for SessionSearch {}

impl Focusable for SessionSearch {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.focus_handle(cx)
    }
}

fn when(ms: i64) -> String {
    let dt = chrono::DateTime::from_timestamp_millis(ms).unwrap_or_default().with_timezone(&chrono::Local);
    let now = chrono::Local::now();
    if dt.date_naive() == now.date_naive() {
        dt.format("today %H:%M").to_string()
    } else {
        dt.format("%b %d %H:%M").to_string()
    }
}

impl SessionSearch {
    /// `live`: sessions currently open in a tab; `query`: initial search.
    pub fn new(
        store: Arc<HistoryStore>,
        live: HashSet<SessionId>,
        query: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        store.flush();
        let input = cx.new(|cx| {
            TextInput::new(cx).placeholder("Search output, commands and titles of every session…").prefix("⌕")
        });
        input.update(cx, |i, cx| i.set_value(query, cx));
        let sub = cx.subscribe_in(&input, window, Self::on_input);
        input.read(cx).focus(window);
        let mut this = Self {
            store,
            input,
            rows: Vec::new(),
            records: HashMap::new(),
            live,
            selected: 0,
            scroll: ScrollHandle::new(),
            _sub: sub,
        };
        this.run_query(query);
        this
    }

    fn run_query(&mut self, query: &str) {
        self.rows = if query.trim().is_empty() {
            self.store.list_sessions(60, 0).unwrap_or_default().into_iter().map(Row::Recent).collect()
        } else {
            self.store.search(query, 80).unwrap_or_default().into_iter().map(Row::Hit).collect()
        };
        self.records.clear();
        for row in &self.rows {
            match row {
                Row::Recent(r) => {
                    self.records.insert(r.id, r.clone());
                }
                Row::Hit(h) if !self.records.contains_key(&h.session) => {
                    if let Ok(Some(r)) = self.store.session(h.session) {
                        self.records.insert(r.id, r);
                    }
                }
                Row::Hit(_) => {}
            }
        }
        self.selected = 0;
        self.scroll.scroll_to_item(0);
    }

    fn query(&self, cx: &App) -> String {
        self.input.read(cx).value().to_owned()
    }

    fn act(&mut self, session: SessionId, action: ItemAction, cx: &mut Context<Self>) {
        match action {
            ItemAction::TogglePin => {
                let pinned = self.records.get(&session).is_some_and(|r| r.pinned);
                if let Err(err) = self.store.set_pinned(session, !pinned) {
                    log::error!("pinning session: {err:#}");
                }
                // Re-run so pinned sessions move up; keep the selection.
                let query = self.query(cx);
                self.run_query(&query);
                if let Some(pos) = self.rows.iter().position(|r| r.session() == session) {
                    self.selected = pos;
                    self.scroll.scroll_to_item(pos);
                }
                cx.notify();
            }
            ItemAction::Delete => cx.emit(SearchEvent::Delete { session, query: self.query(cx) }),
            ItemAction::OpenInNewWindow => cx.emit(SearchEvent::OpenInNewWindow(session)),
        }
    }

    fn on_capture_key(&mut self, ev: &gpui::KeyDownEvent, _w: &mut Window, cx: &mut Context<Self>) {
        if let (Some(action), Some(row)) = (ItemAction::from_keystroke(&ev.keystroke), self.rows.get(self.selected)) {
            let session = row.session();
            self.act(session, action, cx);
            cx.stop_propagation();
        }
    }

    fn on_input(&mut self, _i: &Entity<TextInput>, ev: &InputEvent, _w: &mut Window, cx: &mut Context<Self>) {
        match ev {
            InputEvent::Changed(q) => {
                let q = q.clone();
                self.run_query(&q);
            }
            InputEvent::Up => self.selected = self.selected.saturating_sub(1),
            InputEvent::Down | InputEvent::Tab => {
                self.selected = (self.selected + 1).min(self.rows.len().saturating_sub(1))
            }
            InputEvent::Submit => {
                if let Some(r) = self.rows.get(self.selected) {
                    cx.emit(SearchEvent::View(r.session()));
                }
            }
            InputEvent::SubmitStrong => {
                if let Some(r) = self.rows.get(self.selected) {
                    cx.emit(SearchEvent::Restore(r.session()));
                }
            }
            InputEvent::Cancel => cx.emit(SearchEvent::Dismissed),
        }
        self.scroll.scroll_to_item(self.selected);
        cx.notify();
    }
}

impl Render for SessionSearch {
    fn render(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme().clone();
        let ui = *t.ui();
        let searching = !self.input.read(cx).value().trim().is_empty();
        let this = cx.entity().downgrade();
        let rows = self.rows.iter().enumerate().map(|(i, row)| {
            let session = row.session();
            let record = self.records.get(&session);
            let pinned = record.is_some_and(|r| r.pinned);
            let status = if self.live.contains(&session) { "live" } else { "ended" };
            let (glyph, title, subtitle, badge) = match row {
                Row::Hit(h) => {
                    let (g, b) = match h.kind {
                        HitKind::Output => (IconName::FileText, "output"),
                        HitKind::Command => (IconName::Terminal, "command"),
                        HitKind::Title => (IconName::Hash, "title"),
                    };
                    (g, h.snippet.clone(), format!("{} · {} · {}", h.session_title, h.profile_name, when(h.ts_ms)), b)
                }
                Row::Recent(r) => (
                    r.profile.kind.into(),
                    r.title.clone(),
                    format!("{} · {} · {}", r.profile.name, when(r.started_at), human_bytes(r.bytes)),
                    "",
                ),
            };
            let this = this.clone();
            let (title, marks) = match row {
                Row::Hit(_) => parse_snippet(&title),
                Row::Recent(_) => (title, Vec::new()),
            };
            ListItem::new(("hit", i), title)
                .title_highlights(marks)
                .icon(glyph)
                .subtitle(subtitle)
                .selected(i == self.selected)
                .when(!badge.is_empty(), |l| {
                    l.end(Badge::new(badge).variant(if badge == "command" {
                        BadgeVariant::Primary
                    } else {
                        BadgeVariant::Outline
                    }))
                })
                .when(pinned, |l| l.end(Badge::new("pinned").variant(BadgeVariant::Primary)))
                .end(Badge::new(status).variant(if status == "live" {
                    BadgeVariant::Success
                } else {
                    BadgeVariant::Secondary
                }))
                .when(i == self.selected, |l| {
                    l.end(ItemAction::row_buttons("search-act", pinned, move |action, _, cx| {
                        this.update(cx, |this, cx| this.act(session, action, cx)).ok();
                    }))
                })
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(SearchEvent::View(session))))
        });
        let empty = self.rows.is_empty().then(|| {
            div()
                .p(px(28.))
                .flex()
                .justify_center()
                .text_color(ui.muted_foreground)
                .text_size(t.text_sm())
                .child(if searching { "Nothing found in any session" } else { "No recorded sessions yet" })
        });
        let this = cx.entity().downgrade();
        Modal::new("session-search")
            .top()
            .width(px(760.))
            .on_backdrop_click(move |_, cx| {
                this.update(cx, |_, cx| cx.emit(SearchEvent::Dismissed)).ok();
            })
            .child(div().px(px(16.)).pt(px(12.)).text_size(t.text_xs()).text_color(ui.muted_foreground).child(
                SharedString::from(if searching {
                    format!("{} matches across all sessions", self.rows.len())
                } else {
                    "Recent sessions".to_owned()
                }),
            ))
            .child(div().p(px(10.)).capture_key_down(cx.listener(Self::on_capture_key)).child(self.input.clone()))
            .child(
                div()
                    .id("search-results")
                    .track_scroll(&self.scroll)
                    .overflow_y_scroll()
                    .max_h(px(460.))
                    .px(px(6.))
                    .pb(px(6.))
                    .children(rows)
                    .children(empty),
            )
            .child(
                div()
                    .flex()
                    .gap(px(14.))
                    .items_center()
                    .px(px(16.))
                    .py(px(8.))
                    .border_t_1()
                    .border_color(ui.border)
                    .text_size(t.text_xs())
                    .text_color(ui.muted_foreground)
                    .child(div().flex().gap(px(6.)).items_center().child(Kbd::new("enter")).child("view recording"))
                    .child(
                        div()
                            .flex()
                            .gap(px(6.))
                            .items_center()
                            .child(Kbd::new(if cfg!(target_os = "macos") { "cmd-enter" } else { "ctrl-enter" }))
                            .child("restore as live session"),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(6.))
                            .items_center()
                            .child(Kbd::new(ItemAction::TogglePin.key()))
                            .child("pin"),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(6.))
                            .items_center()
                            .child(Kbd::new(ItemAction::OpenInNewWindow.key()))
                            .child("new window"),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(6.))
                            .items_center()
                            .child(Kbd::new(ItemAction::Delete.key()))
                            .child("delete"),
                    )
                    .child(div().flex().gap(px(6.)).items_center().child(Kbd::new("escape")).child("close")),
            )
    }
}

/// Splits an FTS snippet with `[match]` markers into plain text plus the
/// byte ranges of the matches.
pub fn parse_snippet(snippet: &str) -> (String, Vec<std::ops::Range<usize>>) {
    let mut text = String::with_capacity(snippet.len());
    let mut ranges = Vec::new();
    let mut start = None;
    for ch in snippet.chars() {
        match ch {
            '[' if start.is_none() => start = Some(text.len()),
            ']' if start.is_some() => {
                let s = start.take().unwrap();
                if s < text.len() {
                    ranges.push(s..text.len());
                }
            }
            _ => text.push(ch),
        }
    }
    (text, ranges)
}

pub fn human_bytes(b: i64) -> String {
    let b = b as f64;
    if b < 1024.0 {
        format!("{b} B")
    } else if b < 1024.0 * 1024.0 {
        format!("{:.1} KB", b / 1024.0)
    } else {
        format!("{:.1} MB", b / 1024.0 / 1024.0)
    }
}

#[cfg(test)]
mod tests {
    use super::parse_snippet;

    #[test]
    fn snippet_markers_become_ranges() {
        let (text, ranges) = parse_snippet("…cargo [build] --release [ok]");
        assert_eq!(text, "…cargo build --release ok");
        assert_eq!(ranges.iter().map(|r| &text[r.clone()]).collect::<Vec<_>>(), ["build", "ok"]);
        let (text, ranges) = parse_snippet("no markers");
        assert_eq!((text.as_str(), ranges.len()), ("no markers", 0));
    }
}
