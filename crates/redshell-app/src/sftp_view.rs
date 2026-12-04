//! "Browse Files…": an SSH host's files in a dialog, over one SFTP
//! connection of its own (see [`redshell_remote::sftp`]).
//!
//! The dialog lists a folder (folders first, sortable by name, size or
//! date), moves around it with the mouse or the keyboard, and transfers
//! files both ways with progress that keeps going while another folder is
//! shown. The workspace owns the browser: it asks before deleting, turns
//! [`FilesEvent::Notify`] into toasts, and keeps a closed browser (with its
//! connection) only while transfers are running.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClickEvent, ClipboardItem, Context, Entity, EventEmitter, ExternalPaths, FocusHandle, Focusable,
    FontWeight, KeyDownEvent, MouseDownEvent, PathPromptOptions, Pixels, Point, ScrollStrategy, SharedString,
    Subscription, Task, UniformListScrollHandle, Window, div, px, relative, uniform_list,
};
use redshell_remote::SshProfile;
use redshell_remote::sftp::{self, Cancel, Entry, EntryKind, Sftp, SftpError};
use redshell_ui::{
    ActiveTheme, Button, ButtonSize, ButtonVariant, Icon, IconName, IconSize, InputEvent, ListItem, Menu, MenuEntry,
    Modal, StyledExt, TextInput, ThemeExt, ToastKind, alpha,
};

use crate::file_rows::{Sort, SortKey, arrange, free_name, permission_string, relative_time};
use crate::search::human_bytes;

#[path = "sftp_render.rs"]
mod render;

/// What the browser asks of the workspace.
#[derive(Debug, Clone, PartialEq)]
pub enum FilesEvent {
    Close,
    /// Ask before deleting `paths` (then [`FileBrowser::delete`] them).
    ConfirmDelete {
        paths: Vec<String>,
        title: String,
        body: String,
    },
    /// Open a tab on the host that starts in the folder `dir`.
    OpenTerminal {
        dir: String,
    },
    /// Something to tell the user; `reveal` offers to show a downloaded file.
    Notify {
        kind: ToastKind,
        title: String,
        body: Option<String>,
        reveal: Option<PathBuf>,
    },
    /// The last running transfer ended.
    Idle,
}

/// The connection's state.
enum Link {
    /// Dropping the task (closing the browser) stops the attempt and its ssh.
    Connecting {
        _attempt: Task<()>,
    },
    Ready(Sftp),
    Lost(SftpError),
}

/// The shown folder's contents.
enum Listing {
    Loading,
    Ready(Vec<Entry>),
    Failed(SftpError),
}

/// A file being copied to or from the host.
struct Transfer {
    id: u64,
    upload: bool,
    name: String,
    /// Bytes to move; `None` while a folder is being counted.
    total: Option<u64>,
    moved: Arc<AtomicU64>,
    cancel: Cancel,
    state: TransferState,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TransferState {
    Running,
    Done,
    Failed(String),
}

/// What a finished transfer leads to.
enum Finished {
    /// The file or folder saved here.
    Downloaded(PathBuf),
    /// A new entry in the remote folder `dir`.
    Uploaded { dir: String },
}

/// A name being typed in place: a new name for an entry, or a new folder's.
struct InlineEdit {
    renaming: Option<Entry>,
    input: Entity<TextInput>,
    _sub: Subscription,
}

/// Height of one listing row (a [`ListItem`] without subtitle, or the
/// text input of a rename).
const ROW_HEIGHT: Pixels = px(36.);
/// How long typed letters keep adding up to one name to jump to.
const TYPE_AHEAD: Duration = Duration::from_millis(900);
/// How often running transfers redraw their progress.
const PROGRESS_TICK: Duration = Duration::from_millis(150);
/// How long a finished transfer stays in the strip.
const DONE_LINGER: Duration = Duration::from_secs(4);

pub struct FileBrowser {
    pub host: String,
    ssh: SshProfile,
    focus: FocusHandle,
    link: Link,
    home: String,
    cwd: String,
    listing: Listing,
    /// What the list shows, from `listing` through [`arrange`].
    rows: Vec<Entry>,
    /// Path of the highlighted entry.
    selected: Option<String>,
    sort: Sort,
    show_hidden: bool,
    typed: (String, Instant),
    path_input: Option<(Entity<TextInput>, Subscription)>,
    edit: Option<InlineEdit>,
    transfers: Vec<Transfer>,
    next_transfer: u64,
    ticker: Option<Task<()>>,
    menu: Option<(Entity<Menu>, Subscription)>,
    scroll: UniformListScrollHandle,
}

impl EventEmitter<FilesEvent> for FileBrowser {}

/// The workspace keeps a browser while it transfers, so one dropped with
/// transfers running goes with its window: they stop, and the connection
/// closes as their tasks let go of it.
impl Drop for FileBrowser {
    fn drop(&mut self) {
        for transfer in &self.transfers {
            transfer.cancel.cancel();
        }
    }
}

impl Focusable for FileBrowser {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match (&self.edit, &self.path_input) {
            (Some(edit), _) => edit.input.focus_handle(cx),
            (None, Some((input, _))) => input.focus_handle(cx),
            (None, None) => self.focus.clone(),
        }
    }
}

impl FileBrowser {
    /// Opens a browser of `ssh`'s host and connects.
    pub fn new(ssh: SshProfile, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window);
        let mut this = Self {
            host: ssh.host.name.clone(),
            ssh,
            focus,
            link: Link::Lost(SftpError::Disconnected(String::new())),
            home: String::new(),
            cwd: String::new(),
            listing: Listing::Loading,
            rows: Vec::new(),
            selected: None,
            sort: Sort { key: SortKey::Name, ascending: true },
            show_hidden: false,
            typed: (String::new(), Instant::now()),
            path_input: None,
            edit: None,
            transfers: Vec::new(),
            next_transfer: 0,
            ticker: None,
            menu: None,
            scroll: UniformListScrollHandle::new(),
        };
        this.connect(cx);
        this
    }

    /// Whether a transfer is still running.
    pub fn busy(&self) -> bool {
        self.transfers.iter().any(|t| t.state == TransferState::Running)
    }

    fn sftp(&self) -> Option<Sftp> {
        match &self.link {
            Link::Ready(sftp) => Some(sftp.clone()),
            _ => None,
        }
    }

    /// Opens the connection (again), then the folder shown before or the
    /// home folder.
    fn connect(&mut self, cx: &mut Context<Self>) {
        self.listing = Listing::Loading;
        let ssh = self.ssh.clone();
        let attempt = cx.spawn(async move |this, cx| {
            let connected = async {
                let sftp = Sftp::connect(&ssh).await?;
                let home = sftp.realpath(".").await?;
                Ok::<_, SftpError>((sftp, home))
            }
            .await;
            this.update(cx, |this, cx| {
                match connected {
                    Ok((sftp, home)) => {
                        this.link = Link::Ready(sftp);
                        let start = if this.cwd.is_empty() { home.clone() } else { this.cwd.clone() };
                        this.home = home;
                        this.navigate(start, None, cx);
                    }
                    Err(err) => this.link = Link::Lost(err),
                }
                cx.notify();
            })
            .ok();
        });
        self.link = Link::Connecting { _attempt: attempt };
        cx.notify();
    }

    /// Shows the folder `dir`, highlighting `select` (or the first entry).
    fn navigate(&mut self, dir: String, select: Option<String>, cx: &mut Context<Self>) {
        let Some(sftp) = self.sftp() else { return };
        let refresh = dir == self.cwd;
        self.cwd = dir.clone();
        // A refresh (after an upload, say) leaves a name being typed alone.
        if !refresh {
            self.path_input = None;
            self.edit = None;
            self.listing = Listing::Loading;
            self.rows.clear();
            self.selected = None;
        }
        let select = select.or_else(|| self.selected.clone().filter(|_| refresh));
        cx.spawn(async move |this, cx| {
            let listed = sftp.list(&dir).await;
            this.update(cx, |this, cx| {
                // A later navigation won.
                if this.cwd != dir {
                    return;
                }
                match listed {
                    Ok(entries) => this.listing = Listing::Ready(entries),
                    // A slow answer on a live connection (behind a transfer, say) can be tried again.
                    Err(err) if matches!(err, SftpError::Disconnected(_)) || sftp.ended().is_some() => {
                        this.listing = Listing::Failed(err.clone());
                        this.link = Link::Lost(err);
                    }
                    Err(err) => this.listing = Listing::Failed(err),
                }
                this.arrange();
                match select.filter(|path| this.rows.iter().any(|e| &e.path == path)) {
                    Some(path) => this.select_path(Some(path)),
                    None => this.select_index(0),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        match self.link {
            Link::Lost(_) => self.connect(cx),
            _ => self.navigate(self.cwd.clone(), None, cx),
        }
    }

    /// The parent folder, with the folder left highlighted.
    fn go_up(&mut self, cx: &mut Context<Self>) {
        if let Some(parent) = sftp::parent(&self.cwd) {
            let from = self.cwd.clone();
            self.navigate(parent.to_owned(), Some(from), cx);
        }
    }

    fn go_home(&mut self, cx: &mut Context<Self>) {
        self.navigate(self.home.clone(), None, cx);
    }

    /// Recomputes the shown rows after the listing, the order or the
    /// hidden files toggle changed.
    fn arrange(&mut self) {
        self.rows = match &self.listing {
            Listing::Ready(entries) => arrange(entries, self.sort, self.show_hidden),
            _ => Vec::new(),
        };
        if self.selected_index().is_none() {
            self.select_index(0);
        }
    }

    fn sort_by(&mut self, key: SortKey, cx: &mut Context<Self>) {
        self.sort = self.sort.toggled(key);
        self.arrange();
        self.reveal_selection();
        cx.notify();
    }

    fn toggle_hidden(&mut self, cx: &mut Context<Self>) {
        self.show_hidden = !self.show_hidden;
        self.arrange();
        self.reveal_selection();
        cx.notify();
    }

    fn selected_index(&self) -> Option<usize> {
        let path = self.selected.as_ref()?;
        self.rows.iter().position(|e| &e.path == path)
    }

    fn selected_entry(&self) -> Option<&Entry> {
        self.selected_index().map(|i| &self.rows[i])
    }

    fn select_index(&mut self, index: usize) {
        self.selected = self.rows.get(index).map(|e| e.path.clone());
        self.reveal_selection();
    }

    fn select_path(&mut self, path: Option<String>) {
        self.selected = path;
        self.reveal_selection();
    }

    fn reveal_selection(&self) {
        if let Some(index) = self.selected_index() {
            self.scroll.scroll_to_item(index, ScrollStrategy::Center);
        }
    }

    fn move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.rows.is_empty() {
            return;
        }
        let last = self.rows.len() as isize - 1;
        let at = self.selected_index().map_or(0, |i| (i as isize + delta).clamp(0, last));
        self.select_index(at as usize);
        cx.notify();
    }

    /// Jumps to the first entry whose name starts with what was typed in
    /// quick succession.
    fn type_ahead(&mut self, text: &str, cx: &mut Context<Self>) {
        let (typed, at) = &mut self.typed;
        if at.elapsed() > TYPE_AHEAD {
            typed.clear();
        }
        typed.push_str(&text.to_lowercase());
        *at = Instant::now();
        let typed = typed.clone();
        if let Some(index) = self.rows.iter().position(|e| e.name.to_lowercase().starts_with(&typed)) {
            self.select_index(index);
            cx.notify();
        }
    }

    /// A folder opens, a file downloads.
    fn open_entry(&mut self, entry: Entry, cx: &mut Context<Self>) {
        if entry.is_dir() {
            self.navigate(entry.path, None, cx);
        } else {
            self.download(entry, None, cx);
        }
    }

    /// Starts a transfer row; returns its id, cancel flag and progress sink.
    fn begin_transfer(&mut self, upload: bool, name: String, cx: &mut Context<Self>) -> (u64, Cancel, sftp::Progress) {
        let id = self.next_transfer;
        self.next_transfer += 1;
        let (moved, cancel) = (Arc::new(AtomicU64::new(0)), Cancel::default());
        let sink = moved.clone();
        let progress: sftp::Progress = Arc::new(move |n| _ = sink.fetch_add(n, Ordering::Relaxed));
        self.transfers.push(Transfer {
            id,
            upload,
            name,
            total: None,
            moved,
            cancel: cancel.clone(),
            state: TransferState::Running,
        });
        self.tick(cx);
        (id, cancel, progress)
    }

    /// Redraws the progress while transfers run.
    fn tick(&mut self, cx: &mut Context<Self>) {
        if self.ticker.is_some() {
            return;
        }
        self.ticker = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(PROGRESS_TICK).await;
                let running = this.update(cx, |this, cx| {
                    cx.notify();
                    this.busy()
                });
                if !running.unwrap_or(false) {
                    break;
                }
            }
            this.update(cx, |this, _| this.ticker = None).ok();
        }));
    }

    fn set_total(&mut self, id: u64, total: u64) {
        if let Some(t) = self.transfers.iter_mut().find(|t| t.id == id) {
            t.total = Some(total);
        }
    }

    /// Records how transfer `id` ended and tells the user; a cancelled one
    /// just goes away.
    /// `result` holds the remote paths a download skipped.
    fn finish_transfer(
        &mut self,
        id: u64,
        result: Result<Vec<String>, SftpError>,
        then: Finished,
        cx: &mut Context<Self>,
    ) {
        let Some(t) = self.transfers.iter_mut().find(|t| t.id == id) else { return };
        let name = t.name.clone();
        let notify =
            |kind, title: String, body: Option<String>, reveal| FilesEvent::Notify { kind, title, body, reveal };
        match result {
            Ok(skipped) => {
                t.state = TransferState::Done;
                match then {
                    Finished::Downloaded(path) => {
                        let mut body = path.parent().map(|p| p.display().to_string()).unwrap_or_default();
                        let kind = if skipped.is_empty() { ToastKind::Success } else { ToastKind::Info };
                        if !skipped.is_empty() {
                            let names: Vec<&str> = skipped.iter().map(|p| sftp::file_name(p)).collect();
                            body = format!(
                                "{body}\nLeft out {}, named in a way files here can't be: {}",
                                plural(skipped.len() as u64, "item"),
                                names.join(", ")
                            );
                        }
                        cx.emit(notify(kind, format!("Downloaded {name}"), Some(body), Some(path)));
                    }
                    Finished::Uploaded { dir } => {
                        cx.emit(notify(ToastKind::Success, format!("Uploaded {name}"), Some(dir.clone()), None));
                        if dir == self.cwd {
                            self.navigate(dir, None, cx);
                        }
                    }
                }
                self.forget_later(id, cx);
            }
            Err(SftpError::Cancelled) => {
                self.transfers.retain(|t| t.id != id);
                if let Finished::Uploaded { dir } = then
                    && dir == self.cwd
                {
                    self.navigate(dir, None, cx);
                }
            }
            Err(err) => {
                let verb = if t.upload { "upload" } else { "download" };
                t.state = TransferState::Failed(err.to_string());
                cx.emit(notify(ToastKind::Error, format!("Couldn't {verb} {name}"), Some(err.to_string()), None));
                if matches!(err, SftpError::Disconnected(_)) {
                    self.listing = Listing::Failed(err.clone());
                    self.link = Link::Lost(err);
                    self.arrange();
                }
            }
        }
        if !self.busy() {
            cx.emit(FilesEvent::Idle);
        }
        cx.notify();
    }

    /// Takes a finished transfer off the strip after a moment.
    fn forget_later(&mut self, id: u64, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DONE_LINGER).await;
            this.update(cx, |this, cx| {
                this.transfers.retain(|t| t.id != id || t.state == TransferState::Running);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn dismiss_transfer(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(t) = self.transfers.iter().find(|t| t.id == id) {
            t.cancel.cancel();
            if t.state != TransferState::Running {
                self.transfers.retain(|t| t.id != id);
            }
        }
        cx.notify();
    }

    /// Downloads `entry` into `folder`, by default the Downloads folder,
    /// beside what is there already.
    fn download(&mut self, entry: Entry, folder: Option<PathBuf>, cx: &mut Context<Self>) {
        let Some(sftp) = self.sftp() else { return };
        let Some(folder) = folder.or_else(dirs::download_dir).or_else(dirs::home_dir) else { return };
        let Some(name) = sftp::local_name(&entry.name) else {
            let title = format!("Couldn't download {}", entry.name);
            let body = Some("Files on this computer can't have that name.".to_owned());
            return cx.emit(FilesEvent::Notify { kind: ToastKind::Error, title, body, reveal: None });
        };
        let target = folder.join(free_name(name, |n| folder.join(n).exists()));
        let (id, cancel, progress) = self.begin_transfer(false, entry.name.clone(), cx);
        cx.spawn(async move |this, cx| {
            let total = match entry.is_dir() {
                true => sftp.usage(vec![entry.path.clone()]).await.map(|u| u.bytes).unwrap_or(0),
                false => entry.size,
            };
            this.update(cx, |this, cx| {
                this.set_total(id, total);
                cx.notify();
            })
            .ok();
            let result = sftp.download(&entry.path, &target, cancel, progress).await;
            this.update(cx, |this, cx| this.finish_transfer(id, result, Finished::Downloaded(target), cx)).ok();
        })
        .detach();
        cx.notify();
    }

    /// Asks for a folder to download `entry` into.
    fn download_to(&mut self, entry: Entry, cx: &mut Context<Self>) {
        let options = PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Download Here".into()),
        };
        let picked = cx.prompt_for_paths(options);
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(mut folders))) = picked.await
                && let Some(folder) = folders.pop()
            {
                this.update(cx, |this, cx| this.download(entry, Some(folder), cx)).ok();
            }
        })
        .detach();
    }

    /// Asks for files to upload into the shown folder.
    fn pick_uploads(&mut self, cx: &mut Context<Self>) {
        let options =
            PathPromptOptions { files: true, directories: false, multiple: true, prompt: Some("Upload".into()) };
        let picked = cx.prompt_for_paths(options);
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await {
                this.update(cx, |this, cx| this.upload(paths, cx)).ok();
            }
        })
        .detach();
    }

    /// Uploads local files and folders into the shown folder, beside what
    /// is there already.
    fn upload(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let Some(sftp) = self.sftp() else { return };
        let mut taken: Vec<String> = match &self.listing {
            Listing::Ready(entries) => entries.iter().map(|e| e.name.clone()).collect(),
            _ => Vec::new(),
        };
        for local in paths {
            let Some(name) = local.file_name().map(|n| n.to_string_lossy().into_owned()) else { continue };
            let name = free_name(&name, |n| taken.iter().any(|t| t == n));
            taken.push(name.clone());
            let (dir, remote) = (self.cwd.clone(), sftp::join(&self.cwd, &name));
            let (id, cancel, progress) = self.begin_transfer(true, name, cx);
            let sftp = sftp.clone();
            let size = {
                let local = local.clone();
                cx.background_spawn(async move { sftp::local_usage(&[local]).map(|u| u.bytes).unwrap_or(0) })
            };
            cx.spawn(async move |this, cx| {
                let total = size.await;
                this.update(cx, |this, cx| {
                    this.set_total(id, total);
                    cx.notify();
                })
                .ok();
                let result = sftp.upload(&local, &remote, cancel, progress).await.map(|()| Vec::new());
                this.update(cx, |this, cx| this.finish_transfer(id, result, Finished::Uploaded { dir }, cx)).ok();
            })
            .detach();
        }
        cx.notify();
    }

    /// Counts what deleting `entry` removes, then asks the workspace to
    /// confirm it.
    fn request_delete(&mut self, entry: Entry, cx: &mut Context<Self>) {
        let Some(sftp) = self.sftp() else { return };
        let host = self.host.clone();
        cx.spawn(async move |this, cx| {
            let usage =
                if entry.kind == EntryKind::Dir { sftp.usage(vec![entry.path.clone()]).await.ok() } else { None };
            let name = &entry.name;
            let body = match usage {
                Some(u) if u.files == 0 && u.dirs <= 1 => {
                    format!("The empty folder is deleted from {host}. This can't be undone.")
                }
                Some(u) => {
                    let mut contents: Vec<String> = Vec::new();
                    contents.extend((u.files > 0).then(|| plural(u.files, "file")));
                    contents.extend((u.dirs > 1).then(|| plural(u.dirs - 1, "folder")));
                    format!(
                        "The folder and everything in it ({}, {}) are deleted from {host}. This can't be undone.",
                        contents.join(" and "),
                        human_bytes(u.bytes)
                    )
                }
                None if entry.kind == EntryKind::Dir => {
                    format!("The folder and everything in it are deleted from {host}. This can't be undone.")
                }
                None => format!("The file ({}) is deleted from {host}. This can't be undone.", human_bytes(entry.size)),
            };
            let title = format!("Delete “{name}”?");
            this.update(cx, |_, cx| {
                cx.emit(FilesEvent::ConfirmDelete { paths: vec![entry.path.clone()], title, body })
            })
            .ok();
        })
        .detach();
    }

    /// Deletes `paths` (confirmed by the user), folders with their contents.
    pub fn delete(&mut self, paths: Vec<String>, cx: &mut Context<Self>) {
        let Some(sftp) = self.sftp() else { return };
        cx.spawn(async move |this, cx| {
            let names: Vec<String> = paths.iter().map(|p| sftp::file_name(p).to_owned()).collect();
            let result = sftp.remove(paths).await;
            this.update(cx, |this, cx| {
                if let Err(err) = result {
                    let title = format!("Couldn't delete {}", names.join(", "));
                    cx.emit(FilesEvent::Notify {
                        kind: ToastKind::Error,
                        title,
                        body: Some(err.to_string()),
                        reveal: None,
                    });
                }
                this.refresh(cx);
            })
            .ok();
        })
        .detach();
    }

    /// Types a new name for `entry` in its row (or a new folder's above
    /// the list when `None`).
    fn start_edit(&mut self, renaming: Option<Entry>, window: &mut Window, cx: &mut Context<Self>) {
        if self.sftp().is_none() {
            return;
        }
        let name = renaming.as_ref().map(|e| e.name.clone()).unwrap_or_default();
        let input = cx.new(|cx| {
            let mut input = TextInput::new(cx).placeholder(if renaming.is_some() { "New name" } else { "Folder name" });
            input.set_value(name, cx);
            input.select_all(cx);
            input
        });
        input.read(cx).focus(window);
        let sub = cx.subscribe_in(&input, window, |this, input, ev: &InputEvent, window, cx| match ev {
            InputEvent::Submit => {
                let name = input.read(cx).value().trim().to_owned();
                this.commit_edit(name, window, cx);
            }
            InputEvent::Cancel => this.end_edit(window, cx),
            _ => {}
        });
        self.edit = Some(InlineEdit { renaming, input, _sub: sub });
        cx.notify();
    }

    fn end_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.edit = None;
        self.focus.focus(window);
        cx.notify();
    }

    /// Renames the entry or makes the folder being typed.
    fn commit_edit(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(edit), Some(sftp)) = (self.edit.as_ref(), self.sftp()) else { return };
        let renaming = edit.renaming.clone();
        if name.is_empty() || name.contains('/') || renaming.as_ref().is_some_and(|e| e.name == name) {
            return self.end_edit(window, cx);
        }
        let target = sftp::join(&self.cwd, &name);
        self.end_edit(window, cx);
        let dir = self.cwd.clone();
        cx.spawn(async move |this, cx| {
            let result = match &renaming {
                Some(entry) => sftp.rename(&entry.path, &target).await,
                None => sftp.mkdir(&target).await,
            };
            this.update(cx, |this, cx| {
                if let Err(err) = result {
                    let title = match &renaming {
                        Some(entry) => format!("Couldn't rename {}", entry.name),
                        None => format!("Couldn't create {name}"),
                    };
                    cx.emit(FilesEvent::Notify {
                        kind: ToastKind::Error,
                        title,
                        body: Some(err.to_string()),
                        reveal: None,
                    });
                }
                if this.cwd == dir {
                    this.navigate(dir, Some(target), cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn copy_path(&mut self, path: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(path.clone()));
        cx.emit(FilesEvent::Notify {
            kind: ToastKind::Info,
            title: "Path copied".into(),
            body: Some(path),
            reveal: None,
        });
    }

    /// Makes the location editable (it shows as breadcrumbs otherwise).
    fn edit_path(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sftp().is_none() {
            return;
        }
        let cwd = self.cwd.clone();
        let input = cx.new(|cx| {
            let mut input = TextInput::new(cx).placeholder("Go to folder…");
            input.set_value(cwd, cx);
            input.select_all(cx);
            input
        });
        input.read(cx).focus(window);
        let sub = cx.subscribe_in(&input, window, |this, input, ev: &InputEvent, window, cx| match ev {
            InputEvent::Submit => {
                let path = sftp::resolve(input.read(cx).value(), &this.cwd, &this.home);
                this.path_input = None;
                this.focus.focus(window);
                this.navigate(path, None, cx);
            }
            InputEvent::Cancel => {
                this.path_input = None;
                this.focus.focus(window);
                cx.notify();
            }
            _ => {}
        });
        self.path_input = Some((input, sub));
        cx.notify();
    }

    fn open_menu(&mut self, entry: Entry, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        let on = |f: fn(&mut Self, Entry, &mut Window, &mut Context<Self>)| {
            let (this, entry) = (this.clone(), entry.clone());
            move |window: &mut Window, cx: &mut App| {
                this.update(cx, |this, cx| f(this, entry.clone(), window, cx)).ok();
            }
        };
        let dir = entry.is_dir();
        let menu = Menu::build(window, cx, |menu| {
            let menu = menu.at(position);
            let menu = if dir {
                menu.entry(
                    MenuEntry::new("Open", on(|this, e, _, cx| this.open_entry(e, cx))).icon(IconName::FolderOpen),
                )
            } else {
                menu
            };
            menu.entry(
                MenuEntry::new("Download", on(|this, e, _, cx| this.download(e, None, cx))).icon(IconName::Download),
            )
            .entry(MenuEntry::new("Download To…", on(|this, e, _, cx| this.download_to(e, cx))))
            .separator()
            .entry(
                MenuEntry::new("Rename", on(|this, e, window, cx| this.start_edit(Some(e), window, cx)))
                    .icon(IconName::Pencil)
                    .keys(Some("f2")),
            )
            .entry(MenuEntry::new("Copy Path", on(|this, e, _, cx| this.copy_path(e.path, cx))).icon(IconName::Copy))
            .entries(dir.then(|| {
                MenuEntry::new(
                    "Open Terminal Here",
                    on(|_, e, _, cx| cx.emit(FilesEvent::OpenTerminal { dir: e.path })),
                )
                .icon(IconName::Terminal)
            }))
            .separator()
            .entry(
                MenuEntry::new("Delete…", on(|this, e, _, cx| this.request_delete(e, cx)))
                    .icon(IconName::Trash)
                    .keys(Some("delete")),
            )
        });
        let sub = cx.subscribe(&menu, |this, _, _: &gpui::DismissEvent, cx| {
            this.menu = None;
            cx.notify();
        });
        self.menu = Some((menu, sub));
        cx.notify();
    }

    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        let m = k.modifiers;
        let command = m.control || m.platform;
        // Keys typed into a name or the location field are theirs.
        if !self.focus.is_focused(window) {
            return;
        }
        match k.key.as_str() {
            "escape" => cx.emit(FilesEvent::Close),
            "up" => self.move_selection(-1, cx),
            "down" => self.move_selection(1, cx),
            "pageup" => self.move_selection(-10, cx),
            "pagedown" => self.move_selection(10, cx),
            "home" => self.move_selection(isize::MIN / 2, cx),
            "end" => self.move_selection(isize::MAX / 2, cx),
            "enter" => {
                if let Some(entry) = self.selected_entry().cloned() {
                    self.open_entry(entry, cx);
                }
            }
            "backspace" => self.go_up(cx),
            "delete" => {
                if let Some(entry) = self.selected_entry().cloned() {
                    self.request_delete(entry, cx);
                }
            }
            "f2" => {
                if let Some(entry) = self.selected_entry().cloned() {
                    self.start_edit(Some(entry), window, cx);
                }
            }
            "f5" => self.refresh(cx),
            "r" if command => self.refresh(cx),
            "l" if command => self.edit_path(window, cx),
            "." if command && m.shift => self.toggle_hidden(cx),
            _ => match k.key_char.as_deref().filter(|c| !command && !m.alt && !c.chars().any(char::is_control)) {
                Some(text) => self.type_ahead(text, cx),
                None => return,
            },
        }
        cx.stop_propagation();
    }
}

fn plural(n: u64, noun: &str) -> String {
    if n == 1 { format!("1 {noun}") } else { format!("{n} {noun}s") }
}
