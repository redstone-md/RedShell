//! The tab bar: one chip per tab plus the new-tab buttons.

use super::*;

/// Drag payload of a tab in the tab bar; also renders the drag preview.
#[derive(Debug, Clone)]
struct DraggedTab {
    id: usize,
    icon: IconName,
    title: SharedString,
}

impl Render for DraggedTab {
    fn render(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme().clone();
        let ui = *t.ui();
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .h(px(30.))
            .max_w(px(240.))
            .px(px(10.))
            .rounded(t.radius_md())
            .border_1()
            .border_color(ui.ring)
            .bg(ui.background)
            .shadow_lg()
            .opacity(0.9)
            .font_family(t.ui_font.clone())
            .text_size(t.text_sm())
            .text_color(ui.foreground)
            .child(Icon::new(self.icon).color(ui.primary))
            .child(div().whitespace_nowrap().text_ellipsis().child(self.title.clone()))
    }
}

impl Workspace {
    pub(super) fn render_tab_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = cx.theme().clone();
        let ui = *t.ui();
        let titles: Vec<String> = self.tabs.iter().map(|tab| tab.active.read(cx).title()).collect();
        let tabs = self.tabs.iter().enumerate().map(|(i, tab)| {
            let active = i == self.active;
            let view = tab.active.read(cx);
            let title = view.title();
            // Tabs with the same title get their position (the Alt+N
            // shortcut) as a quiet suffix so they can be told apart.
            let duplicate = titles.iter().filter(|t| **t == title).count() > 1;
            let kind = view.kind();
            let activity = tab.views().iter().any(|v| v.read(cx).has_activity);
            let exited = view.exited.is_some() && !view.read_only;
            let panes = tab.views().len();
            let tab_id = tab.id;
            let tip_meta = [view.cwd.clone(), Some(view.profile.name.clone())]
                .into_iter()
                .flatten()
                .filter(|s| !s.is_empty() && *s != title)
                .collect::<Vec<_>>()
                .join(" · ");
            let tooltip = Tooltip::with_meta(title.clone(), Some(tip_meta));
            let dragged = DraggedTab { id: tab_id, icon: kind.into(), title: title.clone().into() };
            div()
                .id(("tab", tab.id))
                .group("tab")
                .relative()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(8.))
                .h(px(30.))
                .max_w(px(240.))
                .pl(px(10.))
                .pr(px(6.))
                .rounded(t.radius_md())
                .cursor_pointer()
                .text_size(t.text_sm())
                .when(active, |d| d.bg(ui.background).shadow_sm().border_1().border_color(ui.border))
                .when(!active, |d| {
                    d.border_1()
                        .border_color(alpha(ui.border, 0.5))
                        .bg(alpha(ui.muted, 0.35))
                        .text_color(ui.muted_foreground)
                        .hover(|s| s.bg(alpha(ui.accent, 0.6)).text_color(ui.foreground))
                })
                .tooltip(tooltip)
                .on_drag(dragged, |tab, _, _, cx| cx.new(|_| tab.clone()))
                .drag_over::<DraggedTab>(move |s, _, _, _| s.bg(alpha(ui.primary, 0.12)).border_color(ui.ring))
                .on_drop(cx.listener(move |this, dragged: &DraggedTab, window, cx| {
                    this.move_tab(dragged.id, tab_id, window, cx)
                }))
                .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                    this.activate_tab_id(tab_id, window, cx);
                    if ev.click_count() >= 2 {
                        this.run_command("tab.rename", window, cx);
                    }
                }))
                .on_mouse_down(
                    MouseButton::Middle,
                    cx.listener(move |this, _, window, cx| {
                        // Keep the root from taking focus away from the
                        // confirmation that is about to open.
                        window.prevent_default();
                        if let Some(i) = this.tab_index(tab_id) {
                            this.request_close_tab(i, window, cx)
                        }
                    }),
                )
                .child(Icon::new(kind.into()).color(if active { ui.primary } else { ui.muted_foreground }))
                .child(div().flex_1().min_w_0().whitespace_nowrap().text_ellipsis().child(SharedString::from(title)))
                .when(duplicate, |d| {
                    d.child(
                        div()
                            .flex_none()
                            .text_size(t.text_xs())
                            .text_color(ui.muted_foreground)
                            .child(SharedString::from(format!("{}", i + 1))),
                    )
                })
                .when(active, |d| {
                    d.child(
                        div()
                            .absolute()
                            .bottom(px(-1.))
                            .left(px(10.))
                            .right(px(10.))
                            .h(px(2.))
                            .rounded_full()
                            .bg(ui.primary),
                    )
                })
                .when(panes > 1, |d| {
                    d.child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(3.))
                            .text_size(t.text_xs())
                            .text_color(ui.muted_foreground)
                            .child(Icon::new(IconName::LayoutGrid).size(IconSize::XSmall))
                            .child(SharedString::from(format!("{panes}"))),
                    )
                })
                .when(activity && !active, |d| d.child(div().size(px(6.)).rounded_full().bg(ui.primary)))
                .when(exited, |d| d.child(div().size(px(6.)).rounded_full().bg(ui.muted_foreground)))
                .child(
                    div()
                        .id(("close", tab.id))
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(18.))
                        .rounded(t.radius_sm())
                        .text_color(ui.muted_foreground)
                        .invisible()
                        .when(active, |d| d.visible())
                        .group_hover("tab", |s| s.visible())
                        .hover(|s| s.bg(ui.accent).text_color(ui.foreground))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            if let Some(i) = this.tab_index(tab_id) {
                                this.request_close_tab(i, window, cx)
                            }
                        }))
                        .child(Icon::new(IconName::Close).size(IconSize::XSmall)),
                )
        });
        div()
            .id("tab-bar")
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.))
            .h(px(40.))
            .px(px(8.))
            .bg(ui.sidebar)
            .border_b_1()
            .border_color(ui.border)
            .overflow_x_scroll()
            .children(tabs)
            .child(
                Button::new("new-tab")
                    .icon(IconName::Plus)
                    .size(ButtonSize::Icon)
                    .variant(ButtonVariant::Ghost)
                    .on_click(cx.listener(|this, _, w, cx| this.run_command("tab.new", w, cx))),
            )
            .child(
                Button::new("launch")
                    .icon(IconName::ChevronDown)
                    .size(ButtonSize::Icon)
                    .variant(ButtonVariant::Ghost)
                    .on_click(cx.listener(|this, _, w, cx| this.run_command("palette.launch", w, cx))),
            )
    }
}
