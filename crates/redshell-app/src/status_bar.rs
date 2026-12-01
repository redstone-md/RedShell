//! The status bar under the panes.

use redshell_ui::StyledExt;

use super::*;

impl Workspace {
    pub(super) fn render_status_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = cx.theme().clone();
        let ui = *t.ui();
        let settings = &cx.global::<AppState>().settings;
        let surfaces = Surfaces::new(&settings.appearance);
        let keys = keymap(&settings.keybindings);
        let palette_key = key_for("palette.commands", &keys).unwrap_or_default();
        let search_key = key_for("session.search", &keys).unwrap_or_default();
        let (kind, left, size) = match self.active_view() {
            Some(v) => {
                let v = v.read(cx);
                let mut left = v.profile.name.clone();
                if let Some(cwd) = &v.cwd {
                    left.push_str(&format!("  ·  {cwd}"));
                }
                let size = v.grid_size().map(|s| format!("{} × {}", s.cols, s.rows)).unwrap_or_default();
                (Some(v.kind()), left, size)
            }
            None => (None, String::new(), String::new()),
        };
        // "Pane 2 of 3" when the tab is split.
        let pane = self.tabs.get(self.active).and_then(|tab| {
            let views = tab.views();
            let at = views.iter().position(|v| *v == tab.active)?;
            (views.len() > 1).then(|| format!("Pane {} of {}", at + 1, views.len()))
        });
        let theme_name = t.theme.name.clone();
        let _ = window;
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(14.))
            .h(px(24.))
            .px(px(12.))
            .bg(surfaces.chrome(ui.sidebar))
            .border_t_1()
            .border_color(ui.border)
            .text_size(t.text_xs())
            .text_color(ui.muted_foreground)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap(px(6.))
                    .children(kind.map(|k| Icon::new(k.into()).size(IconSize::XSmall)))
                    .child(div().min_w_0().truncate_line().child(SharedString::from(left))),
            )
            .children(pane.map(SharedString::from))
            .when(!size.is_empty(), |d| {
                d.child(
                    div()
                        .id("status-size")
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .tooltip(Tooltip::text("Terminal size in columns × rows"))
                        .child(Icon::new(IconName::Rows).size(IconSize::XSmall))
                        .child(SharedString::from(size)),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(Icon::new(IconName::Palette).size(IconSize::XSmall))
                    .child(SharedString::from(theme_name)),
            )
            .child(div().flex().gap(px(4.)).items_center().child(Kbd::new(search_key)).child("search"))
            .child(div().flex().gap(px(4.)).items_center().child(Kbd::new(palette_key)).child("commands"))
    }
}
