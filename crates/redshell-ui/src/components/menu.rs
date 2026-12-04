//! The popup menu behind right-click menus and [`Select`](crate::Select)
//! drop-downs.
//!
//! A menu is an entity that owns the keyboard focus while open: ↑/↓ move the
//! highlight, Enter runs it, and Esc, a click outside or focus moving
//! elsewhere dismiss it, handing focus back to where it was. Whoever opens
//! one keeps the entity, renders it (it paints above everything else) and
//! drops it on [`DismissEvent`].
//!
//! An entry may hold a submenu ([`MenuEntry::submenu`]), shown beside the
//! menu while the entry is hovered or opened with → or Enter; ← and Esc
//! close it again. Both panels belong to the one entity, so the menu keeps
//! the focus and a click in either is a click inside.

use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent, MouseButton,
    Pixels, Point, ScrollHandle, SharedString, Stateful, Subscription, Window, anchored, deferred, div, px,
};

use crate::components::icon::{Icon, IconName, IconSize};
use crate::components::kbd::Kbd;
use crate::styled::StyledExt;
use crate::theme::{ThemeExt, space};

type Handler = Rc<dyn Fn(&mut Window, &mut App)>;

/// One choice in a [`Menu`].
pub struct MenuEntry {
    label: SharedString,
    detail: Option<SharedString>,
    icon: Option<IconName>,
    keys: Option<SharedString>,
    checked: bool,
    disabled: bool,
    handler: Handler,
    submenu: Vec<MenuItem>,
}

impl MenuEntry {
    /// An entry that runs `handler` once the menu has closed.
    pub fn new(label: impl Into<SharedString>, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self {
            label: label.into(),
            detail: None,
            icon: None,
            keys: None,
            checked: false,
            disabled: false,
            handler: Rc::new(handler),
            submenu: Vec::new(),
        }
    }
    /// An entry that opens `entries` beside the menu; empty, it is disabled.
    pub fn submenu(label: impl Into<SharedString>, entries: impl IntoIterator<Item = MenuEntry>) -> Self {
        let submenu: Vec<MenuItem> = entries.into_iter().map(MenuItem::Entry).collect();
        let disabled = submenu.is_empty();
        Self { submenu, disabled, ..Self::new(label, |_, _| {}) }
    }
    /// Muted text under the label, such as a path.
    pub fn detail(mut self, detail: Option<impl Into<SharedString>>) -> Self {
        self.detail = detail.map(Into::into);
        self
    }
    pub fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }
    /// The shortcut shown on the right, as a gpui keystroke string
    /// (`ctrl-shift-r`); `None` shows nothing.
    pub fn keys(mut self, keys: Option<impl Into<SharedString>>) -> Self {
        self.keys = keys.map(Into::into);
        self
    }
    /// Marks the current choice with a check; the highlight starts on it.
    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

enum MenuItem {
    Entry(MenuEntry),
    Separator,
}

impl MenuItem {
    fn enabled(&self) -> bool {
        matches!(self, Self::Entry(e) if !e.disabled)
    }

    fn submenu(&self) -> Option<&[MenuItem]> {
        match self {
            Self::Entry(e) if !e.submenu.is_empty() => Some(&e.submenu),
            _ => None,
        }
    }
}

/// Which panel an entry is in.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Panel {
    Main,
    Sub,
}

pub struct Menu {
    /// Window position of the top-left corner; `None` opens the menu where
    /// it is rendered, moved by `offset`.
    position: Option<Point<Pixels>>,
    offset: Point<Pixels>,
    items: Vec<MenuItem>,
    /// Highlighted item: follows the pointer and the arrow keys.
    selected: Option<usize>,
    /// The item whose submenu is shown.
    open: Option<usize>,
    /// Highlighted item of the open submenu; set while the keyboard is in it.
    sub_selected: Option<usize>,
    focus: FocusHandle,
    /// Focused when the menu opened; gets the focus back.
    previous_focus: Option<FocusHandle>,
    scroll: ScrollHandle,
    _blur: Subscription,
}

impl EventEmitter<DismissEvent> for Menu {}

impl Focusable for Menu {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Menu {
    /// Creates a focused menu; `build` adds its items and placement.
    pub fn build(window: &mut Window, cx: &mut App, build: impl FnOnce(Self) -> Self) -> Entity<Self> {
        let previous_focus = window.focused(cx);
        cx.new(|cx| {
            let focus = cx.focus_handle();
            focus.focus(window);
            let blur = cx.on_blur(&focus, window, |_, _, cx| cx.emit(DismissEvent));
            let menu = build(Self {
                position: None,
                offset: Point::default(),
                items: Vec::new(),
                selected: None,
                open: None,
                sub_selected: None,
                focus,
                previous_focus,
                scroll: ScrollHandle::new(),
                _blur: blur,
            });
            menu.select_checked()
        })
    }

    /// Opens the menu at `position` (window coordinates), such as the pointer.
    pub fn at(mut self, position: Point<Pixels>) -> Self {
        self.position = Some(position);
        self
    }

    /// Moves a menu opened where it is rendered, e.g. below its button.
    pub fn offset(mut self, offset: Point<Pixels>) -> Self {
        self.offset = offset;
        self
    }

    pub fn entry(mut self, entry: MenuEntry) -> Self {
        self.items.push(MenuItem::Entry(entry));
        self
    }

    /// Adds `entries` (possibly none, from an `Option`).
    pub fn entries(mut self, entries: impl IntoIterator<Item = MenuEntry>) -> Self {
        self.items.extend(entries.into_iter().map(MenuItem::Entry));
        self
    }

    pub fn separator(mut self) -> Self {
        self.items.push(MenuItem::Separator);
        self
    }

    /// Starts the highlight on the checked entry, scrolled into view.
    fn select_checked(mut self) -> Self {
        self.selected =
            self.items.iter().position(|item| matches!(item, MenuItem::Entry(e) if e.checked && !e.disabled));
        if let Some(ix) = self.selected {
            self.scroll.scroll_to_item(ix);
        }
        self
    }

    /// The open submenu's items.
    fn sub_items(&self) -> &[MenuItem] {
        self.open.and_then(|ix| self.items.get(ix)?.submenu()).unwrap_or_default()
    }

    /// Closes the menu, returning the focus if it still has it.
    fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.focus.is_focused(window)
            && let Some(previous) = &self.previous_focus
        {
            window.focus(previous);
        }
        cx.emit(DismissEvent);
    }

    /// Runs entry `ix` of `panel` (if it is enabled): opens its submenu with
    /// the keyboard in it, or closes the menu and runs its handler.
    fn confirm(&mut self, panel: Panel, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let items = match panel {
            Panel::Main => &self.items[..],
            Panel::Sub => self.sub_items(),
        };
        let Some(MenuItem::Entry(entry)) = items.get(ix).filter(|item| item.enabled()) else { return };
        if !entry.submenu.is_empty() {
            let enabled: Vec<bool> = entry.submenu.iter().map(MenuItem::enabled).collect();
            (self.selected, self.open, self.sub_selected) = (Some(ix), Some(ix), step(&enabled, None, true));
            return cx.notify();
        }
        let handler = entry.handler.clone();
        self.dismiss(window, cx);
        // Deferred so the owner has dropped the menu before the entry opens
        // whatever it opens (and focuses it).
        window.defer(cx, move |window, cx| handler(window, cx));
    }

    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let in_sub = self.sub_selected.is_some();
        let forward = match ev.keystroke.key.as_str() {
            "down" => true,
            "up" => false,
            "enter" | "space" => {
                match (self.sub_selected, self.selected) {
                    (Some(ix), _) => self.confirm(Panel::Sub, ix, window, cx),
                    (None, Some(ix)) => self.confirm(Panel::Main, ix, window, cx),
                    (None, None) => {}
                }
                return cx.stop_propagation();
            }
            "right" if !in_sub => {
                if let Some(ix) = self.selected.filter(|&ix| self.items[ix].submenu().is_some()) {
                    self.confirm(Panel::Main, ix, window, cx);
                }
                return cx.stop_propagation();
            }
            "left" | "escape" if in_sub => {
                (self.open, self.sub_selected) = (None, None);
                cx.notify();
                return cx.stop_propagation();
            }
            "escape" => {
                self.dismiss(window, cx);
                return cx.stop_propagation();
            }
            _ => return,
        };
        if in_sub {
            let enabled: Vec<bool> = self.sub_items().iter().map(MenuItem::enabled).collect();
            self.sub_selected = step(&enabled, self.sub_selected, forward);
        } else {
            let enabled: Vec<bool> = self.items.iter().map(MenuItem::enabled).collect();
            self.selected = step(&enabled, self.selected, forward);
            self.open = None;
            if let Some(ix) = self.selected {
                self.scroll.scroll_to_item(ix);
            }
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// The pointer moved onto entry `ix` of `panel`: it is highlighted, and
    /// in the main panel its submenu (if any) opens and any other closes.
    fn hover(&mut self, panel: Panel, ix: usize, cx: &mut Context<Self>) {
        match panel {
            Panel::Main => {
                self.selected = Some(ix);
                if self.open != Some(ix) {
                    (self.open, self.sub_selected) = (self.items[ix].submenu().map(|_| ix), None);
                }
            }
            Panel::Sub => self.sub_selected = Some(ix),
        }
        cx.notify();
    }

    fn render_entry(
        &self,
        panel: Panel,
        ix: usize,
        entry: &MenuEntry,
        columns: (bool, bool),
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (icons, checks) = columns;
        let t = cx.theme();
        let ui = *t.ui();
        let highlighted = match panel {
            Panel::Main => self.selected == Some(ix) || self.open == Some(ix),
            Panel::Sub => self.sub_selected == Some(ix),
        };
        let selected = highlighted && !entry.disabled;
        let color = if entry.disabled {
            ui.muted_foreground
        } else if selected {
            ui.accent_foreground
        } else {
            ui.popover_foreground
        };
        let muted = if selected { color } else { ui.muted_foreground };
        let id = match panel {
            Panel::Main => ("menu-entry", ix),
            Panel::Sub => ("menu-sub-entry", ix),
        };
        div()
            .id(id)
            .flex()
            .flex_none()
            .items_center()
            .gap(space::S2)
            .min_h(px(28.))
            .px(space::S2)
            .py(space::S1)
            .rounded(t.radius_sm())
            .text_color(color)
            .when(entry.disabled, |d| d.opacity(0.6))
            .when(selected, |d| d.bg(ui.accent))
            .when(!entry.disabled, |d| {
                d.cursor_pointer()
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        if *hovered {
                            this.hover(panel, ix, cx);
                        }
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| this.confirm(panel, ix, window, cx)))
            })
            // Entries line up whether or not they have an icon.
            .when(icons, |d| {
                d.child(
                    div()
                        .flex_none()
                        .size(IconSize::Small.px())
                        .children(entry.icon.map(|icon| Icon::new(icon).color(muted))),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate_line().child(entry.label.clone()))
                    .children(
                        entry
                            .detail
                            .clone()
                            .map(|detail| div().text_size(t.text_xs()).text_color(muted).truncate_line().child(detail)),
                    ),
            )
            .children(entry.keys.clone().map(|keys| div().pl(space::S6).child(Kbd::new(keys))))
            .when(checks, |d| {
                d.child(
                    div()
                        .flex_none()
                        .size(IconSize::Small.px())
                        .when(entry.checked, |d| d.child(Icon::new(IconName::Check).color(color))),
                )
            })
            .when(!entry.submenu.is_empty(), |d| {
                d.child(Icon::new(IconName::ChevronRight).size(IconSize::Small).color(muted))
            })
    }

    /// One panel of `items`: the menu, or the submenu beside it.
    fn render_panel(&self, panel: Panel, items: &[MenuItem], cx: &mut Context<Self>) -> Stateful<gpui::Div> {
        let t = cx.theme().clone();
        let ui = *t.ui();
        let entries = || items.iter().filter_map(|item| if let MenuItem::Entry(e) = item { Some(e) } else { None });
        let columns = (entries().any(|e| e.icon.is_some()), entries().any(|e| e.checked));
        let rows: Vec<AnyElement> = items
            .iter()
            .enumerate()
            .map(|(ix, item)| match item {
                MenuItem::Entry(entry) => self.render_entry(panel, ix, entry, columns, cx).into_any_element(),
                MenuItem::Separator => {
                    div().flex_none().h(px(1.)).my(space::S1).mx(-space::S1).bg(ui.border).into_any_element()
                }
            })
            .collect();
        div()
            .id(if panel == Panel::Main { "menu-panel" } else { "menu-sub-panel" })
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .min_w(px(220.))
            .max_w(px(420.))
            .max_h(px(420.))
            .p(space::S1)
            .rounded(t.radius_lg())
            .border_1()
            .border_color(ui.border)
            .bg(ui.popover)
            .shadow_lg()
            .children(rows)
    }
}

/// The next enabled index after `from` (before it when `!forward`),
/// wrapping around; with nothing selected yet, the first (or last) one.
fn step(enabled: &[bool], from: Option<usize>, forward: bool) -> Option<usize> {
    let len = enabled.len();
    let start = match (from, forward) {
        (Some(i), _) => i,
        (None, true) => len.checked_sub(1)?,
        (None, false) => 0,
    };
    (1..=len).map(|n| if forward { (start + n) % len } else { (start + len - n % len) % len }).find(|&i| enabled[i])
}

impl Render for Menu {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme().clone();
        let main = self.render_panel(Panel::Main, &self.items, cx).track_scroll(&self.scroll);
        // The submenu starts level with its entry.
        let sub = self.open.filter(|_| !self.sub_items().is_empty()).map(|ix| {
            let top = self.scroll.bounds_for_item(ix).map_or(px(0.), |b| b.top() - self.scroll.bounds().top());
            self.render_panel(Panel::Sub, self.sub_items(), cx).mt(top - space::S1 - px(1.))
        });
        let anchor = anchored().snap_to_window_with_margin(space::S2);
        let anchor = match self.position {
            Some(position) => anchor.position(position),
            None => anchor.offset(self.offset),
        };
        deferred(
            anchor.child(
                div()
                    .id("menu")
                    .occlude()
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(Self::on_key))
                    .on_mouse_down_out(cx.listener(|this, _, window, cx| this.dismiss(window, cx)))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .flex()
                    .items_start()
                    .gap(space::HALF)
                    .font_family(t.ui_font.clone())
                    .text_size(t.text_sm())
                    .child(main)
                    .children(sub),
            ),
        )
        .with_priority(1)
    }
}

#[cfg(test)]
mod tests {
    use super::step;

    #[test]
    fn arrows_skip_disabled_entries_and_wrap() {
        // entry, separator, disabled entry, entry
        let enabled = [true, false, false, true];
        assert_eq!(step(&enabled, None, true), Some(0));
        assert_eq!(step(&enabled, None, false), Some(3));
        assert_eq!(step(&enabled, Some(0), true), Some(3));
        assert_eq!(step(&enabled, Some(3), true), Some(0));
        assert_eq!(step(&enabled, Some(0), false), Some(3));
        assert_eq!(step(&enabled, Some(3), false), Some(0));
    }

    #[test]
    fn nothing_to_select() {
        assert_eq!(step(&[], None, true), None);
        assert_eq!(step(&[false, false], None, false), None);
        assert_eq!(step(&[false, true], Some(1), true), Some(1));
    }
}
