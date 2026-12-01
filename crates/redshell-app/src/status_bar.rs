//! The status bar under the panes: the active profile and directory, the
//! pane position in a split, and the grid size while it changes.

use redshell_ui::StyledExt;

use super::*;

/// Shows the grid size for a moment after it changes, the way Windows
/// Terminal and iTerm2 do while a window or split is resized.
#[derive(Default)]
struct SizeFlash {
    /// The pane and its (columns, rows) seen last.
    last: Option<(u64, (u16, u16))>,
    visible: bool,
    /// Hides the size again; replaced (and so cancelled) by each change.
    hide: Option<Task<()>>,
}

impl SizeFlash {
    const SHOW_FOR: Duration = Duration::from_secs(1);

    /// Records the active pane's size. Returns whether the same pane changed
    /// size; switching panes or the first sighting does not count.
    fn observe(&mut self, pane: u64, size: (u16, u16)) -> bool {
        let changed = matches!(self.last, Some((p, s)) if p == pane && s != size);
        self.last = Some((pane, size));
        changed
    }

    /// Notes the current size; returns whether it should be on screen now.
    fn update(&mut self, pane: u64, size: (u16, u16), cx: &mut Context<Self>) -> bool {
        if self.observe(pane, size) {
            self.visible = true;
            self.hide = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Self::SHOW_FOR).await;
                this.update(cx, |flash, cx| {
                    flash.visible = false;
                    cx.notify();
                })
                .ok();
            }));
        }
        self.visible
    }
}

impl Workspace {
    pub(super) fn render_status_bar(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = cx.theme().clone();
        let ui = *t.ui();
        let surfaces = Surfaces::new(&cx.global::<AppState>().settings.appearance);
        let flash = window.use_keyed_state("status-size", cx, |_, _| SizeFlash::default());
        let (kind, left, size) = match self.active_view() {
            Some(view) => {
                let v = view.read(cx);
                let mut left = v.profile.name.clone();
                if let Some(cwd) = &v.cwd {
                    left.push_str(&format!("  ·  {}", PathDisplay::user().tilde(cwd)));
                }
                let (kind, grid, pane) = (v.kind(), v.grid_size(), view.entity_id().as_u64());
                let size = grid.and_then(|g| {
                    let shown = flash.update(cx, |f, cx| f.update(pane, (g.cols, g.rows), cx));
                    shown.then(|| format!("{} × {}", g.cols, g.rows))
                });
                (Some(kind), left, size)
            }
            None => (None, String::new(), None),
        };
        // "Pane 2 of 3" when the tab is split.
        let pane = self.tabs.get(self.active).and_then(|tab| {
            let views = tab.views();
            let at = views.iter().position(|v| *v == tab.active)?;
            (views.len() > 1).then(|| format!("Pane {} of {}", at + 1, views.len()))
        });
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
            .children(size.map(|size| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(Icon::new(IconName::Rows).size(IconSize::XSmall))
                    .child(SharedString::from(size))
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::SizeFlash;

    #[test]
    fn size_shows_only_when_the_same_pane_changes() {
        let mut flash = SizeFlash::default();
        assert!(!flash.observe(1, (80, 24)), "first sighting");
        assert!(!flash.observe(1, (80, 24)), "unchanged");
        assert!(flash.observe(1, (100, 30)), "resized");
        assert!(!flash.observe(2, (40, 30)), "switched to another pane");
        assert!(flash.observe(2, (41, 30)));
    }
}
