//! The popup menu behind right-click menus and [`Select`](crate::Select)
//! drop-downs.
//!
//! A menu is an entity that owns the keyboard focus while open: ↑/↓ move the
//! highlight, Enter runs it, and Esc, a click outside or focus moving
//! elsewhere dismiss it, handing focus back to where it was. Whoever opens
//! one keeps the entity, renders it (it paints above everything else) and
//! drops it on [`DismissEvent`].

use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent, MouseButton, Pixels, Point,
    ScrollHandle, SharedString, Subscription, Window, anchored, deferred, div, px,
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
        }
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
}

pub struct Menu {
    /// Window position of the top-left corner; `None` opens the menu where
    /// it is rendered, moved by `offset`.
    position: Option<Point<Pixels>>,
    offset: Point<Pixels>,
    items: Vec<MenuItem>,
    /// Highlighted item: follows the pointer and the arrow keys.
    selected: Option<usize>,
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

    /// Closes the menu, returning the focus if it still has it.
    fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.focus.is_focused(window)
            && let Some(previous) = &self.previous_focus
        {
            window.focus(previous);
        }
        cx.emit(DismissEvent);
    }

    /// Closes the menu, then runs entry `ix` (if it is enabled).
    fn confirm(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(MenuItem::Entry(entry)) = self.items.get(ix).filter(|item| item.enabled()) else { return };
        let handler = entry.handler.clone();
        self.dismiss(window, cx);
        // Deferred so the owner has dropped the menu before the entry opens
        // whatever it opens (and focuses it).
        window.defer(cx, move |window, cx| handler(window, cx));
    }

    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let enabled: Vec<bool> = self.items.iter().map(MenuItem::enabled).collect();
        let forward = match ev.keystroke.key.as_str() {
            "down" => true,
            "up" => false,
            "enter" | "space" => {
                if let Some(ix) = self.selected {
                    self.confirm(ix, window, cx);
                }
                return cx.stop_propagation();
            }
            "escape" => {
                self.dismiss(window, cx);
                return cx.stop_propagation();
            }
            _ => return,
        };
        self.selected = step(&enabled, self.selected, forward);
        if let Some(ix) = self.selected {
            self.scroll.scroll_to_item(ix);
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn render_entry(
        &self,
        ix: usize,
        entry: &MenuEntry,
        icons: bool,
        checks: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = cx.theme();
        let ui = *t.ui();
        let selected = self.selected == Some(ix) && !entry.disabled;
        let color = if entry.disabled {
            ui.muted_foreground
        } else if selected {
            ui.accent_foreground
        } else {
            ui.popover_foreground
        };
        let muted = if selected { color } else { ui.muted_foreground };
        div()
            .id(("menu-entry", ix))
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
                            this.selected = Some(ix);
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| this.confirm(ix, window, cx)))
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
        let ui = *t.ui();
        let entries =
            || self.items.iter().filter_map(|item| if let MenuItem::Entry(e) = item { Some(e) } else { None });
        let icons = entries().any(|e| e.icon.is_some());
        let checks = entries().any(|e| e.checked);
        let rows: Vec<_> = self
            .items
            .iter()
            .enumerate()
            .map(|(ix, item)| match item {
                MenuItem::Entry(entry) => self.render_entry(ix, entry, icons, checks, cx).into_any_element(),
                MenuItem::Separator => {
                    div().flex_none().h(px(1.)).my(space::S1).mx(-space::S1).bg(ui.border).into_any_element()
                }
            })
            .collect();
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
                    .track_scroll(&self.scroll)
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
                    .font_family(t.ui_font.clone())
                    .text_size(t.text_sm())
                    .children(rows),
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
