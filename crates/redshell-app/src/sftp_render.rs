//! How the file browser looks: the toolbar with the location, the sortable
//! listing or what stands in for it, the transfers and the actions.
//!
//! A child module of `sftp_view`, so it reads the browser's state directly.

use super::*;

impl FileBrowser {
    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme().clone();
        let ui = *t.ui();
        let ready = self.sftp().is_some();
        let tool = |id: &'static str, icon: IconName, tip: &'static str| {
            Button::new(id)
                .icon(icon)
                .size(ButtonSize::Icon)
                .variant(ButtonVariant::Ghost)
                .tooltip(tip)
                .disabled(!ready)
        };
        let location: AnyElement = match &self.path_input {
            Some((input, _)) => div().flex_1().min_w_0().child(input.clone()).into_any_element(),
            None => self.render_crumbs(cx).into_any_element(),
        };
        div()
            .flex()
            .items_center()
            .gap(px(4.))
            .px(px(12.))
            .py(px(10.))
            .border_b_1()
            .border_color(ui.border)
            .child(
                tool("files-up", IconName::CornerLeftUp, "Up (Backspace)")
                    .disabled(!ready || sftp::parent(&self.cwd).is_none())
                    .on_click(cx.listener(|this, _, _, cx| this.go_up(cx))),
            )
            .child(
                tool("files-home", IconName::House, "Home folder")
                    .on_click(cx.listener(|this, _, _, cx| this.go_home(cx))),
            )
            .child(
                Button::new("files-refresh")
                    .icon(IconName::Refresh)
                    .size(ButtonSize::Icon)
                    .variant(ButtonVariant::Ghost)
                    .tooltip("Refresh (F5)")
                    .disabled(matches!(self.link, Link::Connecting { .. }))
                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
            )
            .child(location)
            .child(
                tool(
                    "files-hidden",
                    if self.show_hidden { IconName::Eye } else { IconName::EyeOff },
                    if self.show_hidden { "Hide hidden files" } else { "Show hidden files" },
                )
                .selected(self.show_hidden)
                .on_click(cx.listener(|this, _, _, cx| this.toggle_hidden(cx))),
            )
            .child(
                tool("files-new-folder", IconName::FolderPlus, "New folder")
                    .on_click(cx.listener(|this, _, window, cx| this.start_edit(None, window, cx))),
            )
            .child(
                Button::new("files-upload")
                    .label("Upload")
                    .icon(IconName::Upload)
                    .size(ButtonSize::Sm)
                    .variant(ButtonVariant::Outline)
                    .tooltip("Upload files, or drop them here")
                    .disabled(!ready)
                    .on_click(cx.listener(|this, _, _, cx| this.pick_uploads(cx))),
            )
    }

    /// The location as clickable folders; clicking past them edits it.
    fn render_crumbs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme().clone();
        let ui = *t.ui();
        let crumbs = sftp::crumbs(&self.cwd);
        let last = crumbs.len().saturating_sub(1);
        // Going up to a folder highlights the one on the way back down.
        let below: Vec<Option<String>> =
            crumbs.iter().skip(1).map(|(_, path)| Some(path.clone())).chain([None]).collect();
        let parts = crumbs.into_iter().zip(below).enumerate().map(|(i, ((name, path), below))| {
            let current = i == last;
            div()
                .flex()
                .flex_none()
                .items_center()
                .when(i > 1, |d| {
                    d.child(Icon::new(IconName::ChevronRight).size(IconSize::XSmall).color(ui.muted_foreground))
                })
                .child(
                    div()
                        .id(("crumb", i))
                        .px(px(6.))
                        .py(px(2.))
                        .rounded(t.radius_sm())
                        .cursor_pointer()
                        .text_color(if current { ui.foreground } else { ui.muted_foreground })
                        .when(current, |d| d.font_weight(FontWeight::MEDIUM))
                        .hover(|s| s.bg(alpha(ui.accent, 0.6)).text_color(ui.foreground))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.navigate(path.clone(), below.clone(), cx);
                        }))
                        .child(SharedString::from(name)),
                )
        });
        div()
            .id("files-crumbs")
            .flex()
            .flex_1()
            .min_w_0()
            .h(px(36.))
            .items_center()
            .mx(px(6.))
            .px(px(4.))
            .rounded(t.radius_md())
            .border_1()
            .border_color(ui.border)
            .bg(alpha(ui.muted, 0.3))
            .overflow_x_scroll()
            .cursor_text()
            .text_size(t.text_sm())
            .on_click(cx.listener(|this, _, window, cx| this.edit_path(window, cx)))
            .when(!self.cwd.is_empty(), |d| d.children(parts))
    }

    fn render_columns(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme().clone();
        let ui = *t.ui();
        let column = |id: &'static str, label: &'static str, key: SortKey| {
            let arrow = (self.sort.key == key).then(|| {
                let icon = if self.sort.ascending { IconName::ArrowUp } else { IconName::ArrowDown };
                Icon::new(icon).size(IconSize::XSmall).color(ui.muted_foreground)
            });
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(4.))
                .cursor_pointer()
                .hover(|s| s.text_color(ui.foreground))
                .when(self.sort.key == key, |d| d.text_color(ui.foreground))
                .on_click(cx.listener(move |this, _, _, cx| this.sort_by(key, cx)))
                .child(label)
                .children(arrow)
        };
        div()
            .flex()
            .items_center()
            .gap(px(10.))
            .h(px(30.))
            .px(px(16.))
            .border_b_1()
            .border_color(ui.border)
            .text_size(t.text_xs())
            .font_weight(FontWeight::MEDIUM)
            .text_color(ui.muted_foreground)
            .child(div().flex_1().pl(px(34.)).child(column("sort-name", "Name", SortKey::Name)))
            .child(div().w(SIZE_COLUMN).flex().justify_end().child(column("sort-size", "Size", SortKey::Size)))
            .child(div().w(DATE_COLUMN).flex().justify_end().child(column("sort-date", "Modified", SortKey::Modified)))
    }

    /// One listing row: a [`ListItem`], or the rename field.
    fn render_row(&self, ix: usize, now: SystemTime, cx: &mut Context<Self>) -> AnyElement {
        let entry = &self.rows[ix];
        let t = cx.theme().clone();
        let ui = *t.ui();
        let icon = entry_icon(entry);
        if let Some(edit) = self.edit.as_ref().filter(|e| e.renaming.as_ref().is_some_and(|r| r.path == entry.path)) {
            return inline_field(icon, edit.input.clone(), &t).into_any_element();
        }
        let size = if entry.is_dir() { String::new() } else { human_bytes(entry.size) };
        let modified = entry.modified.map(|m| relative_time(m, now)).unwrap_or_default();
        let cell = |width, text: String| {
            div()
                .w(width)
                .flex_none()
                .text_right()
                .text_size(t.text_xs())
                .text_color(ui.muted_foreground)
                .child(SharedString::from(text))
        };
        let (open, menu) = (entry.clone(), entry.clone());
        let path = entry.path.clone();
        ListItem::new(("file", ix), entry.name.clone())
            .icon(icon)
            .accent_icon(entry.is_dir())
            .selected(self.selected.as_deref() == Some(entry.path.as_str()))
            .dimmed(entry.is_hidden())
            .end(cell(SIZE_COLUMN, size))
            .end(cell(DATE_COLUMN, modified))
            .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                this.focus.focus(window);
                this.select_path(Some(path.clone()));
                if ev.click_count() >= 2 {
                    this.open_entry(open.clone(), cx);
                }
                cx.notify();
            }))
            .on_right_click(cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                this.select_path(Some(menu.path.clone()));
                this.open_menu(menu.clone(), ev.position, window, cx);
            }))
            .into_any_element()
    }

    /// The list, or what stands in for it: connecting, loading, empty or why
    /// the folder can't be shown.
    fn render_body(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.theme().clone();
        let ui = *t.ui();
        let lost = match &self.link {
            Link::Connecting { .. } => {
                return placeholder(IconName::Server, format!("Connecting to {}…", self.host), None, &t)
                    .into_any_element();
            }
            Link::Lost(err) => Some(err),
            Link::Ready(_) => None,
        };
        let failed = lost.or(match &self.listing {
            Listing::Failed(err) => Some(err),
            _ => None,
        });
        if let Some(err) = failed {
            return self.render_error(err, cx);
        }
        if matches!(self.listing, Listing::Loading) {
            return placeholder(IconName::FolderOpen, "Loading…".into(), None, &t).into_any_element();
        }
        if self.rows.is_empty() && self.edit.as_ref().is_none_or(|e| e.renaming.is_some()) {
            let hidden = matches!(&self.listing, Listing::Ready(entries) if !entries.is_empty());
            let (title, detail) = if hidden {
                ("Only hidden files here", "Show them with the eye button, or drop files to upload them.")
            } else {
                ("This folder is empty", "Drop files here, or use Upload, to copy them to this folder.")
            };
            return placeholder(IconName::Folder, title.into(), Some(detail.into()), &t).into_any_element();
        }
        let now = SystemTime::now();
        let new_folder = self
            .edit
            .as_ref()
            .filter(|e| e.renaming.is_none())
            .map(|e| div().px(px(6.)).pt(px(4.)).child(inline_field(IconName::Folder, e.input.clone(), &t)));
        div()
            .flex()
            .flex_col()
            .size_full()
            .children(new_folder)
            .child(
                uniform_list(
                    "files-list",
                    self.rows.len(),
                    cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                        range.map(|ix| this.render_row(ix, now, cx)).collect::<Vec<_>>()
                    }),
                )
                .track_scroll(self.scroll.clone())
                .flex_1()
                .px(px(6.))
                .py(px(4.)),
            )
            .text_color(ui.foreground)
            .into_any_element()
    }

    fn render_error(&self, err: &SftpError, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.theme().clone();
        let lost = matches!(self.link, Link::Lost(_));
        let said = capitalized(&err.to_string());
        let (title, detail) = match err {
            // No home folder yet: it never got in.
            _ if lost && self.home.is_empty() => (format!("Couldn't connect to {}", self.host), said),
            _ if lost => ("The connection was lost".to_owned(), said),
            SftpError::PermissionDenied => ("You can't open this folder".to_owned(), "Permission denied.".to_owned()),
            SftpError::NotFound => ("This folder doesn't exist".to_owned(), self.cwd.clone()),
            SftpError::Timeout => {
                ("The host is slow to answer".to_owned(), "It may be busy sending a transfer.".to_owned())
            }
            _ => ("Couldn't open this folder".to_owned(), said),
        };
        let button = |id: &'static str, label: &'static str, icon| {
            Button::new(id).label(label).icon(icon).variant(ButtonVariant::Secondary)
        };
        let action = match err {
            _ if lost => button("files-reconnect", "Reconnect", IconName::Refresh)
                .on_click(cx.listener(|this, _, _, cx| this.connect(cx))),
            SftpError::Timeout => button("files-retry", "Try Again", IconName::Refresh)
                .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
            _ => button("files-back-home", "Go to home folder", IconName::House)
                .on_click(cx.listener(|this, _, _, cx| this.go_home(cx))),
        };
        placeholder(IconName::CircleAlert, title, Some(detail), &t)
            .child(div().pt(px(6.)).child(action))
            .into_any_element()
    }

    fn render_transfers(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.transfers.is_empty() {
            return None;
        }
        let t = cx.theme().clone();
        let ui = *t.ui();
        let rows = self.transfers.iter().map(|tr| {
            let moved = tr.moved.load(Ordering::Relaxed);
            let fraction =
                tr.total.filter(|&total| total > 0).map_or(0., |total| (moved as f32 / total as f32).min(1.));
            let (status, color) = match &tr.state {
                TransferState::Running => match tr.total {
                    Some(total) => (format!("{} of {}", human_bytes(moved), human_bytes(total)), ui.primary),
                    None => ("Counting…".to_owned(), ui.primary),
                },
                TransferState::Done => ("Done".to_owned(), ui.primary),
                TransferState::Failed(reason) => (capitalized(reason), ui.destructive),
            };
            let fraction = if tr.state == TransferState::Done { 1. } else { fraction };
            let id = tr.id;
            let running = tr.state == TransferState::Running;
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .h(px(30.))
                .child(
                    Icon::new(if tr.upload { IconName::Upload } else { IconName::Download })
                        .size(IconSize::Small)
                        .color(ui.muted_foreground),
                )
                .child(div().w(px(200.)).flex_none().text_size(t.text_sm()).truncate_line().child(tr.name.clone()))
                .child(
                    div()
                        .flex_1()
                        .h(px(4.))
                        .rounded_full()
                        .bg(alpha(ui.muted, 0.9))
                        .child(div().h_full().w(relative(fraction)).rounded_full().bg(color)),
                )
                .child(
                    div()
                        .w(px(200.))
                        .flex_none()
                        .text_size(t.text_xs())
                        .text_color(if matches!(tr.state, TransferState::Failed(_)) {
                            ui.destructive
                        } else {
                            ui.muted_foreground
                        })
                        .truncate_line()
                        .child(status),
                )
                .child(
                    Button::new(("transfer-stop", id))
                        .icon(IconName::Close)
                        .size(ButtonSize::Xs)
                        .variant(ButtonVariant::Ghost)
                        .tooltip(if running { "Cancel" } else { "Dismiss" })
                        .on_click(cx.listener(move |this, _, _, cx| this.dismiss_transfer(id, cx))),
                )
        });
        Some(
            div()
                .id("files-transfers")
                .flex()
                .flex_col()
                .max_h(px(140.))
                .overflow_y_scroll()
                .px(px(16.))
                .py(px(6.))
                .border_t_1()
                .border_color(ui.border)
                .children(rows)
                .into_any_element(),
        )
    }

    /// What is highlighted, and the actions on it and on the folder.
    fn render_footer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme().clone();
        let ui = *t.ui();
        let entry = self.selected_entry().cloned();
        let summary = match (&entry, &self.listing) {
            (Some(e), _) => {
                let mut parts = vec![e.name.clone()];
                if !e.is_dir() {
                    parts.push(human_bytes(e.size));
                }
                parts.extend(e.permissions.map(permission_string));
                parts.extend(e.link_target.as_ref().map(|target| format!("→ {target}")));
                parts.join(" · ")
            }
            (None, Listing::Ready(entries)) if !entries.is_empty() => plural(entries.len() as u64, "item"),
            _ => String::new(),
        };
        let action = |id: &'static str, icon: IconName, tip: &'static str| {
            Button::new(id)
                .icon(icon)
                .size(ButtonSize::Icon)
                .variant(ButtonVariant::Ghost)
                .tooltip(tip)
                .disabled(entry.is_none())
        };
        let on_entry = |f: fn(&mut Self, Entry, &mut Window, &mut Context<Self>)| {
            let entry = entry.clone();
            cx.listener(move |this: &mut Self, _: &ClickEvent, window, cx| {
                if let Some(e) = entry.clone() {
                    f(this, e, window, cx);
                }
            })
        };
        let here = self.cwd.clone();
        div()
            .flex()
            .items_center()
            .gap(px(4.))
            .px(px(16.))
            .py(px(10.))
            .border_t_1()
            .border_color(ui.border)
            .bg(alpha(ui.muted, 0.35))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(t.text_xs())
                    .text_color(ui.muted_foreground)
                    .truncate_line()
                    .child(summary),
            )
            .child(
                action("files-copy-path", IconName::Copy, "Copy path")
                    .on_click(on_entry(|this, e, _, cx| this.copy_path(e.path, cx))),
            )
            .child(
                action("files-rename", IconName::Pencil, "Rename (F2)")
                    .on_click(on_entry(|this, e, window, cx| this.start_edit(Some(e), window, cx))),
            )
            .child(
                Button::new("files-delete")
                    .icon(IconName::Trash)
                    .size(ButtonSize::Icon)
                    .variant(ButtonVariant::GhostDestructive)
                    .tooltip("Delete (Del)")
                    .disabled(entry.is_none())
                    .on_click(on_entry(|this, e, _, cx| this.request_delete(e, cx))),
            )
            .child(
                Button::new("files-terminal")
                    .label("Terminal Here")
                    .icon(IconName::Terminal)
                    .size(ButtonSize::Sm)
                    .variant(ButtonVariant::Outline)
                    .tooltip("Open a tab on this host in this folder")
                    .disabled(self.sftp().is_none())
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(FilesEvent::OpenTerminal { dir: here.clone() }))),
            )
            .child(
                Button::new("files-download")
                    .label("Download")
                    .icon(IconName::Download)
                    .size(ButtonSize::Sm)
                    .tooltip("Save to your Downloads folder (Enter on a file)")
                    .disabled(entry.is_none())
                    .on_click(on_entry(|this, e, _, cx| this.download(e, None, cx))),
            )
    }
}

/// Width of the size column.
const SIZE_COLUMN: Pixels = px(90.);
/// Width of the modified column.
const DATE_COLUMN: Pixels = px(130.);

fn entry_icon(entry: &Entry) -> IconName {
    match entry.kind {
        EntryKind::Dir => IconName::Folder,
        EntryKind::Link { to_dir: true } => IconName::FolderSymlink,
        EntryKind::Link { to_dir: false } => IconName::FileSymlink,
        EntryKind::File | EntryKind::Other => IconName::File,
    }
}

/// A row with `icon` and a text field, the height of a listing row.
fn inline_field(icon: IconName, input: Entity<TextInput>, t: &ActiveTheme) -> impl IntoElement {
    let ui = *t.ui();
    div()
        .flex()
        .w_full()
        .items_center()
        .gap(px(10.))
        .h(ROW_HEIGHT)
        .px(px(10.))
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(24.))
                .rounded(t.radius_sm())
                .bg(alpha(ui.muted, 0.8))
                .child(Icon::new(icon).color(ui.primary)),
        )
        .child(div().flex_1().child(input))
}

/// A centred icon, title and detail standing in for the list.
fn placeholder(icon: IconName, title: String, detail: Option<String>, t: &ActiveTheme) -> gpui::Div {
    let ui = *t.ui();
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .p(px(24.))
        .child(Icon::new(icon).size(IconSize::Medium).color(ui.muted_foreground))
        .child(div().font_weight(FontWeight::MEDIUM).child(title))
        .children(detail.map(|d| {
            div().max_w(px(460.)).text_center().text_size(t.text_sm()).text_color(ui.muted_foreground).child(d)
        }))
}

/// `text` with its first letter in upper case, for messages shown on their
/// own; a program's own message (`ssh: connect to host…`) stays as it is.
fn capitalized(text: &str) -> String {
    if text.split_whitespace().next().is_some_and(|word| word.ends_with(':')) {
        return text.to_owned();
    }
    let mut chars = text.chars();
    chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

impl Render for FileBrowser {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme().clone();
        let ui = *t.ui();
        let close = cx.entity().downgrade();
        let title = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(16.))
            .pt(px(14.))
            .pb(px(4.))
            .child(Icon::new(IconName::Server).color(ui.muted_foreground))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(format!("Files on {}", self.host)))
            .child(div().flex_1())
            .child(
                Button::new("files-close")
                    .icon(IconName::Close)
                    .size(ButtonSize::Icon)
                    .variant(ButtonVariant::Ghost)
                    .tooltip("Close (Esc)")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(FilesEvent::Close))),
            );
        let ready = self.sftp().is_some();
        Modal::new("files")
            .width(px(960.))
            .on_backdrop_click(move |_, cx| {
                close.update(cx, |_, cx| cx.emit(FilesEvent::Close)).ok();
            })
            .child(
                div()
                    .id("files-dialog")
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(Self::on_key))
                    .flex()
                    .flex_col()
                    .h(px(640.))
                    .max_h_full()
                    .child(title)
                    .child(self.render_toolbar(cx))
                    .child(self.render_columns(cx))
                    .child(
                        div()
                            .id("files-drop")
                            .flex_1()
                            .min_h_0()
                            .when(ready, |d| {
                                d.drag_over::<ExternalPaths>(move |style, _, _, _| style.bg(alpha(ui.primary, 0.08)))
                                    .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                                        this.upload(paths.paths().to_vec(), cx)
                                    }))
                            })
                            .child(self.render_body(cx)),
                    )
                    .children(self.render_transfers(cx))
                    .child(self.render_footer(cx))
                    .children(self.menu.as_ref().map(|(menu, _)| menu.clone())),
            )
    }
}
