//! Full-text search across every recorded session.

use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, ScrollHandle, SharedString, Subscription, Window, div,
    px,
};
use redshell_core::SessionId;
use redshell_history::{HistoryStore, HitKind, SearchHit, SessionRecord};
use redshell_ui::{Badge, BadgeVariant, InputEvent, Kbd, ListItem, Modal, TextInput, ThemeExt};

#[derive(Debug, Clone, PartialEq)]
pub enum SearchEvent {
    /// Open the recording read-only.
    View(SessionId),
    /// Start a new live session with the recording as scrollback.
    Restore(SessionId),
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
    pub fn new(store: Arc<HistoryStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        store.flush();
        let input = cx.new(|cx| {
            TextInput::new(cx).placeholder("Search output, commands and titles of every session…").prefix("⌕")
        });
        let sub = cx.subscribe_in(&input, window, Self::on_input);
        input.read(cx).focus(window);
        let mut this = Self { store, input, rows: Vec::new(), selected: 0, scroll: ScrollHandle::new(), _sub: sub };
        this.run_query("");
        this
    }

    fn run_query(&mut self, query: &str) {
        self.rows = if query.trim().is_empty() {
            self.store.list_sessions(60, 0).unwrap_or_default().into_iter().map(Row::Recent).collect()
        } else {
            self.store.search(query, 80).unwrap_or_default().into_iter().map(Row::Hit).collect()
        };
        self.selected = 0;
        self.scroll.scroll_to_item(0);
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
        let rows = self.rows.iter().enumerate().map(|(i, row)| {
            let session = row.session();
            let (glyph, title, subtitle, badge) = match row {
                Row::Hit(h) => {
                    let (g, b) = match h.kind {
                        HitKind::Output => ("≡", "output"),
                        HitKind::Command => ("›", "command"),
                        HitKind::Title => ("#", "title"),
                    };
                    (g, h.snippet.clone(), format!("{} · {} · {}", h.session_title, h.profile_name, when(h.ts_ms)), b)
                }
                Row::Recent(r) => {
                    let live = if r.open_tab {
                        "open"
                    } else if r.is_live() {
                        "live"
                    } else {
                        "ended"
                    };
                    (
                        r.profile.kind.glyph(),
                        r.title.clone(),
                        format!("{} · {} · {}", r.profile.name, when(r.started_at), human_bytes(r.bytes)),
                        live,
                    )
                }
            };
            ListItem::new(("hit", i), title)
                .glyph(glyph)
                .subtitle(subtitle)
                .selected(i == self.selected)
                .end(Badge::new(badge).variant(if badge == "command" {
                    BadgeVariant::Primary
                } else {
                    BadgeVariant::Outline
                }))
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
            .child(div().p(px(10.)).child(self.input.clone()))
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
                    .child(div().flex().gap(px(6.)).items_center().child(Kbd::new("escape")).child("close")),
            )
    }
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
