//! One fuzzy picker for everything: commands, profiles, themes, snippets,
//! history. Owners supply items and react to [`PickerEvent`]s.

use gpui::prelude::*;
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, ScrollHandle, SharedString, Subscription, Window, div,
    px,
};
use redshell_core::fuzzy;
use redshell_ui::{
    Badge, BadgeVariant, Button, ButtonSize, ButtonVariant, IconName, InputEvent, Kbd, ListItem, Modal, TextInput,
    ThemeExt, key_hints,
};

/// What a picker is choosing (tells the owner how to interpret ids).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickerKind {
    Commands,
    Launch,
    Themes,
    Snippets,
    History,
    /// tmux sessions to attach natively (control mode).
    NativeMux,
    /// Installed font families (owned by the settings panel).
    Fonts,
    /// SSH hosts to connect to; each can be edited or browsed.
    SshHosts,
    /// SSH hosts to edit.
    EditHost,
    /// SSH hosts whose files to browse.
    FileHosts,
    /// Every port forward of every host; Enter starts or stops its tunnel.
    Tunnels,
    /// What a RedShell server can start a session from.
    ServerProfiles,
}

#[derive(Debug, Clone, Default)]
pub struct PickerItem {
    pub id: String,
    pub icon: Option<IconName>,
    pub title: String,
    pub subtitle: String,
    pub kbd: Option<String>,
    pub dimmed: bool,
    /// Extra text matched by the filter but not shown.
    pub keywords: String,
    /// Small status label at the end of the row (e.g. "live").
    pub badge: Option<(String, BadgeVariant)>,
    /// Shown as pinned (only meaningful with [`Picker::with_item_actions`]).
    pub pinned: bool,
}

/// Per-item actions some pickers offer besides "open" (session history).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemAction {
    TogglePin,
    Delete,
    OpenInNewWindow,
}

impl ItemAction {
    /// Keystroke (in gpui notation) that triggers the action in a list.
    pub fn key(self) -> &'static str {
        match self {
            ItemAction::TogglePin => "alt-p",
            ItemAction::Delete => "shift-delete",
            ItemAction::OpenInNewWindow => "alt-enter",
        }
    }

    /// Maps a key press to an action.
    pub fn from_keystroke(k: &gpui::Keystroke) -> Option<Self> {
        let m = k.modifiers;
        match k.key.as_str() {
            "p" if m.alt && !m.control && !m.platform => Some(ItemAction::TogglePin),
            "delete" if m.shift => Some(ItemAction::Delete),
            "enter" if m.alt => Some(ItemAction::OpenInNewWindow),
            _ => None,
        }
    }

    /// Small ghost buttons for the selected row (pin, new window, delete).
    pub fn row_buttons(
        id_prefix: &str,
        pinned: bool,
        on: impl Fn(ItemAction, &mut Window, &mut App) + 'static,
    ) -> gpui::AnyElement {
        let on = std::rc::Rc::new(on);
        let button = |action: ItemAction, icon: IconName, tip: &'static str| {
            let on = on.clone();
            Button::new(SharedString::from(format!("{id_prefix}-{action:?}")))
                .icon(icon)
                .size(ButtonSize::Xs)
                .variant(ButtonVariant::Ghost)
                .tooltip(format!("{tip} ({})", redshell_ui::pretty_keys(action.key())))
                .on_click(move |_, w, cx| on(action, w, cx))
        };
        div()
            .flex()
            .gap(px(2.))
            .child(button(
                ItemAction::TogglePin,
                if pinned { IconName::StarFilled } else { IconName::Star },
                if pinned { "Unpin" } else { "Pin" },
            ))
            .child(button(ItemAction::OpenInNewWindow, IconName::ExternalLink, "Open in new window"))
            .child(button(ItemAction::Delete, IconName::Trash, "Delete recording"))
            .into_any_element()
    }
}

/// What a button on the selected row does besides Enter's action (only with
/// [`Picker::with_tools`]); each has a key too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowTool {
    BrowseFiles,
    Edit,
}

impl RowTool {
    /// Keystroke (in gpui notation) that runs the tool on the selected item.
    fn key(self) -> &'static str {
        match self {
            Self::BrowseFiles => "alt-f",
            Self::Edit => "alt-e",
        }
    }

    /// Its name in the footer's key hints.
    fn hint(self) -> &'static str {
        match self {
            Self::BrowseFiles => "browse files",
            Self::Edit => "edit",
        }
    }

    fn tooltip(self) -> String {
        let label = match self {
            Self::BrowseFiles => "Browse files",
            Self::Edit => "Edit",
        };
        format!("{label} ({})", redshell_ui::pretty_keys(self.key()))
    }

    fn icon(self) -> IconName {
        match self {
            Self::BrowseFiles => IconName::Folder,
            Self::Edit => IconName::Pencil,
        }
    }

    fn pressed(self, k: &gpui::Keystroke) -> bool {
        let m = k.modifiers;
        m.alt && !m.control && !m.platform && self.key().strip_prefix("alt-") == Some(k.key.as_str())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum PickerEvent {
    Confirmed {
        kind: PickerKind,
        id: String,
        strong: bool,
    },
    Highlighted {
        kind: PickerKind,
        id: String,
    },
    Dismissed {
        kind: PickerKind,
    },
    /// An [`ItemAction`] on an item (only with [`Picker::with_item_actions`]).
    Action {
        kind: PickerKind,
        id: String,
        action: ItemAction,
    },
    /// A [`RowTool`] on an item (only with [`Picker::with_tools`]).
    Tool {
        kind: PickerKind,
        id: String,
        tool: RowTool,
    },
}

pub struct Picker {
    pub kind: PickerKind,
    title: SharedString,
    input: Entity<TextInput>,
    items: Vec<PickerItem>,
    filtered: Vec<usize>,
    /// Byte ranges of each filtered item's title that matched the query.
    marks: Vec<Vec<std::ops::Range<usize>>>,
    selected: usize,
    /// Footer key hints: (keystroke, label).
    hints: Vec<(&'static str, &'static str)>,
    scroll: ScrollHandle,
    item_actions: bool,
    tools: &'static [RowTool],
    _sub: Subscription,
}

impl EventEmitter<PickerEvent> for Picker {}

impl Focusable for Picker {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.focus_handle(cx)
    }
}

impl Picker {
    pub fn new(
        kind: PickerKind,
        title: impl Into<SharedString>,
        placeholder: &str,
        items: Vec<PickerItem>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let placeholder = placeholder.to_owned();
        let input = cx.new(|cx| TextInput::new(cx).placeholder(placeholder).prefix(IconName::Search));
        let sub = cx.subscribe_in(&input, window, Self::on_input);
        input.read(cx).focus(window);
        let filtered = (0..items.len()).collect();
        Self {
            kind,
            title: title.into(),
            input,
            items,
            filtered,
            marks: Vec::new(),
            selected: 0,
            hints: vec![("up down", "navigate"), ("enter", "select"), ("escape", "close")],
            scroll: ScrollHandle::new(),
            item_actions: false,
            tools: &[],
            _sub: sub,
        }
    }

    /// Enables pin / delete / open-in-new-window on items (keys and buttons).
    pub fn with_item_actions(mut self) -> Self {
        self.item_actions = true;
        self.hints = vec![
            ("enter", "view"),
            (if cfg!(target_os = "macos") { "cmd-enter" } else { "ctrl-enter" }, "restore live"),
            (ItemAction::TogglePin.key(), "pin"),
            (ItemAction::OpenInNewWindow.key(), "new window"),
            (ItemAction::Delete.key(), "delete"),
        ];
        self
    }

    /// Offers `tools` on the selected item: a button each on its row, and
    /// their keys.
    pub fn with_tools(mut self, confirm_label: &'static str, tools: &'static [RowTool]) -> Self {
        self.tools = tools;
        self.hints = [("up down", "navigate"), ("enter", confirm_label)]
            .into_iter()
            .chain(tools.iter().map(|tool| (tool.key(), tool.hint())))
            .chain([("escape", "close")])
            .collect();
        self
    }

    /// Names what Enter does in the footer.
    pub fn with_confirm(mut self, confirm_label: &'static str) -> Self {
        self.hints = vec![("up down", "navigate"), ("enter", confirm_label), ("escape", "close")];
        self
    }

    fn on_capture_key(&mut self, ev: &gpui::KeyDownEvent, _w: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.current() else { return };
        let k = &ev.keystroke;
        let event = if self.item_actions
            && let Some(action) = ItemAction::from_keystroke(k)
        {
            PickerEvent::Action { kind: self.kind, id: item.id.clone(), action }
        } else if let Some(&tool) = self.tools.iter().find(|tool| tool.pressed(k)) {
            PickerEvent::Tool { kind: self.kind, id: item.id.clone(), tool }
        } else {
            return;
        };
        cx.emit(event);
        cx.stop_propagation();
    }

    /// Starts with `id` highlighted (e.g. the current theme).
    pub fn select_id(&mut self, id: &str) {
        if let Some(pos) = self.filtered.iter().position(|&i| self.items[i].id == id) {
            self.selected = pos;
            self.scroll.scroll_to_item(pos);
        }
    }

    /// Replaces the items (for lists that load in the background), keeping
    /// the query.
    pub fn set_items(&mut self, items: Vec<PickerItem>, cx: &mut Context<Self>) {
        let selected = self.current().map(|i| i.id.clone());
        self.items = items;
        let query = self.input.read(cx).value().to_owned();
        self.refilter(&query);
        if let Some(id) = selected {
            self.select_id(&id);
        }
        cx.notify();
    }

    fn refilter(&mut self, query: &str) {
        let indexed: Vec<(usize, &PickerItem)> = self.items.iter().enumerate().collect();
        let scored = fuzzy::filter(query, indexed.iter(), |(_, item)| {
            format!("{} {} {}", item.title, item.subtitle, item.keywords)
        });
        self.filtered = scored.into_iter().map(|(i, _)| *i).collect();
        self.marks = self
            .filtered
            .iter()
            .map(|&i| fuzzy::match_ranges(query, &self.items[i].title).map(|(_, r)| r).unwrap_or_default())
            .collect();
        self.selected = 0;
        self.scroll.scroll_to_item(0);
    }

    fn current(&self) -> Option<&PickerItem> {
        self.filtered.get(self.selected).map(|&i| &self.items[i])
    }

    fn move_by(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.filtered.is_empty() {
            return;
        }
        let len = self.filtered.len() as isize;
        self.selected = ((self.selected as isize + delta).rem_euclid(len)) as usize;
        self.scroll.scroll_to_item(self.selected);
        if let Some(item) = self.current() {
            cx.emit(PickerEvent::Highlighted { kind: self.kind, id: item.id.clone() });
        }
        cx.notify();
    }

    fn confirm(&mut self, strong: bool, cx: &mut Context<Self>) {
        if let Some(item) = self.current() {
            cx.emit(PickerEvent::Confirmed { kind: self.kind, id: item.id.clone(), strong });
        }
    }

    fn on_input(&mut self, _input: &Entity<TextInput>, ev: &InputEvent, _w: &mut Window, cx: &mut Context<Self>) {
        match ev {
            InputEvent::Changed(q) => {
                let q = q.clone();
                self.refilter(&q);
                if let Some(item) = self.current() {
                    cx.emit(PickerEvent::Highlighted { kind: self.kind, id: item.id.clone() });
                }
                cx.notify();
            }
            InputEvent::Up | InputEvent::BackTab => self.move_by(-1, cx),
            InputEvent::Down | InputEvent::Tab => self.move_by(1, cx),
            InputEvent::Submit => self.confirm(false, cx),
            InputEvent::SubmitStrong => self.confirm(true, cx),
            InputEvent::Cancel => cx.emit(PickerEvent::Dismissed { kind: self.kind }),
        }
    }
}

impl Render for Picker {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme().clone();
        let ui = *t.ui();
        let kind = self.kind;
        let actions = self.item_actions;
        let tools = self.tools;
        let this = cx.entity().downgrade();
        let rows = self.filtered.iter().enumerate().map(|(pos, &i)| {
            let item = &self.items[i];
            let id = item.id.clone();
            let action_id = item.id.clone();
            let this = this.clone();
            let mut row = ListItem::new(("pick", pos), item.title.clone())
                .title_highlights(self.marks.get(pos).cloned().unwrap_or_default())
                .when_some(item.icon, |row, icon| row.icon(icon))
                .subtitle(item.subtitle.clone())
                .selected(pos == self.selected)
                .dimmed(item.dimmed)
                .on_click(cx.listener(move |_this, _, _w, cx| {
                    cx.emit(PickerEvent::Confirmed { kind, id: id.clone(), strong: false });
                }));
            if let Some(k) = &item.kbd {
                row = row.end(Kbd::new(k.clone()));
            }
            if item.pinned {
                row = row.end(Badge::new("pinned").variant(BadgeVariant::Primary));
            }
            if let Some((label, variant)) = &item.badge {
                row = row.end(Badge::new(label.clone()).variant(*variant));
            }
            if actions && pos == self.selected {
                let this = this.clone();
                let id = action_id.clone();
                row = row.end(ItemAction::row_buttons("pick-act", item.pinned, move |action, _, cx| {
                    let id = id.clone();
                    this.update(cx, |_, cx| cx.emit(PickerEvent::Action { kind, id, action })).ok();
                }));
            }
            if pos == self.selected {
                for &tool in tools {
                    let (this, id) = (this.clone(), action_id.clone());
                    row = row.end(
                        Button::new(SharedString::from(format!("pick-{tool:?}")))
                            .icon(tool.icon())
                            .size(ButtonSize::Xs)
                            .variant(ButtonVariant::Ghost)
                            .tooltip(tool.tooltip())
                            .on_click(move |_, _, cx| {
                                let id = id.clone();
                                this.update(cx, |_, cx| cx.emit(PickerEvent::Tool { kind, id, tool })).ok();
                            }),
                    );
                }
            }
            row
        });
        let empty = self.filtered.is_empty().then(|| {
            div()
                .p(px(24.))
                .flex()
                .justify_center()
                .text_color(ui.muted_foreground)
                .text_size(t.text_sm())
                .child("No matches")
        });

        let list_height =
            ListItem::fit_rows(self.filtered.iter().map(|&i| !self.items[i].subtitle.is_empty()), false, px(432.))
                + px(6.);
        Modal::new("picker")
            .top()
            .width(px(640.))
            .on_backdrop_click({
                let this = cx.entity().downgrade();
                move |_w, cx| {
                    this.update(cx, |_, cx| cx.emit(PickerEvent::Dismissed { kind })).ok();
                }
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(16.))
                    .pt(px(12.))
                    .text_size(t.text_xs())
                    .text_color(ui.muted_foreground)
                    .child(self.title.clone())
                    .child(SharedString::from(format!("{} / {}", self.filtered.len(), self.items.len()))),
            )
            .child(div().p(px(10.)).capture_key_down(cx.listener(Self::on_capture_key)).child(self.input.clone()))
            .child(
                div()
                    .id("picker-list")
                    .track_scroll(&self.scroll)
                    .overflow_y_scroll()
                    .max_h(list_height)
                    .px(px(6.))
                    .pb(px(6.))
                    .children(rows)
                    .children(empty),
            )
            .child(
                div()
                    .px(px(16.))
                    .py(px(8.))
                    .border_t_1()
                    .border_color(ui.border)
                    .child(key_hints(self.hints.iter().copied(), cx)),
            )
    }
}
