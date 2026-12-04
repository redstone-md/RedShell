//! A host's files over SFTP: listing, transfers and file operations.
//!
//! The transport is the system ssh running the host's `sftp` subsystem
//! ([`SshProfile::sftp`]), so logins, keys and `~/.ssh/config` work as in
//! a tab; `russh-sftp` speaks the protocol over the process's stdin and
//! stdout. Each [`Sftp`] connection has a thread with a single-threaded
//! tokio runtime of its own: every call runs there as a task, so a transfer
//! never holds up a listing, and the returned futures can be awaited from
//! any executor. Dropping the last handle stops the thread and the process.
//!
//! Requests time out ([`REQUEST_TIMEOUT`]) and ssh sends keep-alives, so a
//! dead connection fails calls instead of hanging them.

use std::collections::VecDeque;
use std::future::Future;
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use redshell_core::CommandSpec;
use russh_sftp::client::SftpSession;
use russh_sftp::client::error::Error as ProtocolError;
use russh_sftp::protocol::{FileType, OpenFlags, StatusCode};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStderr};
use tokio::sync::{oneshot, watch};
use tokio::task::JoinSet;

use crate::askpass::CHANNEL_ENV;
use crate::process::{batch_command, failure_reason, login_denied};
use crate::ssh::SshProfile;

/// How long a request may go unanswered once sent.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// How long the first request may wait: ssh may be logging in behind it,
/// with a password dialog open. ssh's `ConnectTimeout` bounds the network
/// side, and a failed login ends the process, which fails the request.
const LOGIN_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// Bytes moved between progress reports and cancellation checks.
const CHUNK: usize = 256 * 1024;

/// Lines of ssh's stderr kept to explain how the connection ended.
const STDERR_LINES: usize = 20;

/// Why an SFTP call failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SftpError {
    #[error("permission denied")]
    PermissionDenied,
    #[error("no such file or folder")]
    NotFound,
    /// The ssh process ended (or never logged in); why, in its words.
    #[error("{0}")]
    Disconnected(String),
    #[error("the host stopped answering")]
    Timeout,
    #[error("cancelled")]
    Cancelled,
    /// A file on this computer could not be read or written.
    #[error("{0}")]
    Local(String),
    /// Anything else the server refused, in its words.
    #[error("{0}")]
    Remote(String),
}

impl SftpError {
    /// Whether the connection is unusable and needs to be opened again.
    pub fn is_connection_lost(&self) -> bool {
        matches!(self, Self::Disconnected(_) | Self::Timeout)
    }

    fn local(path: &Path, err: std::io::Error) -> Self {
        Self::Local(format!("{}: {err}", path.display()))
    }
}

impl From<ProtocolError> for SftpError {
    fn from(err: ProtocolError) -> Self {
        match err {
            ProtocolError::Status(status) => match status.status_code {
                StatusCode::PermissionDenied => Self::PermissionDenied,
                StatusCode::NoSuchFile => Self::NotFound,
                StatusCode::ConnectionLost | StatusCode::NoConnection => Self::Disconnected(status.error_message),
                _ if status.error_message.is_empty() => Self::Remote(status.status_code.to_string()),
                _ => Self::Remote(status.error_message),
            },
            ProtocolError::Timeout => Self::Timeout,
            // The transport stopped: the reply will never come.
            ProtocolError::IO(_) | ProtocolError::UnexpectedBehavior(_) => Self::Disconnected(err.to_string()),
            ProtocolError::Limited(message) => Self::Remote(message),
            ProtocolError::UnexpectedPacket => Self::Remote(err.to_string()),
        }
    }
}

/// A remote file's data as read or written through `std::io` traits: the
/// protocol's own error when it carries one (a stopped transport is a lost
/// connection, not a refusal).
fn remote_io(err: std::io::Error) -> SftpError {
    if let Some(protocol) = err.get_ref().and_then(|e| e.downcast_ref::<ProtocolError>()) {
        return protocol.clone().into();
    }
    match err.kind() {
        std::io::ErrorKind::TimedOut => SftpError::Timeout,
        _ => SftpError::Remote(err.to_string()),
    }
}

/// What a directory entry is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    Dir,
    File,
    /// A symbolic link; `to_dir` when it leads to a folder.
    Link {
        to_dir: bool,
    },
    /// A device, socket or pipe.
    Other,
}

/// One file or folder as a listing shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    /// Absolute remote path.
    pub path: String,
    pub kind: EntryKind,
    pub size: u64,
    pub modified: Option<SystemTime>,
    /// Unix permission bits (`0o755`), when the server sends them.
    pub permissions: Option<u32>,
    /// Where a symbolic link points, when it can be read.
    pub link_target: Option<String>,
}

impl Entry {
    /// A folder, or a link that leads to one: it opens rather than downloads.
    pub fn is_dir(&self) -> bool {
        matches!(self.kind, EntryKind::Dir | EntryKind::Link { to_dir: true })
    }

    /// Dot files, which listings hide unless asked.
    pub fn is_hidden(&self) -> bool {
        self.name.starts_with('.')
    }
}

/// How much a set of files and folders holds (folders counted through,
/// links not followed).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Usage {
    pub files: u64,
    pub dirs: u64,
    pub bytes: u64,
}

impl std::ops::AddAssign for Usage {
    fn add_assign(&mut self, other: Self) {
        self.files += other.files;
        self.dirs += other.dirs;
        self.bytes += other.bytes;
    }
}

/// Stops a transfer at its next chunk. Clones share the flag.
#[derive(Debug, Clone, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }

    fn check(&self) -> Result<(), SftpError> {
        if self.is_cancelled() { Err(SftpError::Cancelled) } else { Ok(()) }
    }
}

/// Hears how many more bytes a transfer has moved.
pub type Progress = Arc<dyn Fn(u64) + Send + Sync>;

/// An open SFTP connection. Clones share it; it closes with the last one.
#[derive(Clone)]
pub struct Sftp {
    inner: Arc<Inner>,
}

struct Inner {
    session: SftpSession,
    runtime: tokio::runtime::Handle,
    /// Why the process ended, once it has.
    ended: watch::Receiver<Option<String>>,
    /// Dropping it stops the process and the runtime's thread.
    _stop: oneshot::Sender<()>,
}

impl Sftp {
    /// Connects to `ssh`'s host; its questions go to RedShell's dialogs.
    pub async fn connect(ssh: &SshProfile) -> Result<Self, SftpError> {
        let spec = ssh.sftp();
        let asked = spec.env.contains_key(CHANNEL_ENV);
        let (ssh, finished) = (ssh.clone(), spec.clone());
        Self::start(&spec, move |stderr| {
            let denied = login_denied(stderr);
            ssh.finished(&finished, denied);
            ended_reason(stderr, denied, asked)
        })
        .await
    }

    /// Speaks SFTP with the process `spec` starts: ssh's subsystem, or an
    /// `sftp-server` itself. `ended` gets its stderr once it exits and says
    /// why the connection is gone.
    pub async fn start(
        spec: &CommandSpec,
        ended: impl FnOnce(&str) -> String + Send + 'static,
    ) -> Result<Self, SftpError> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|err| SftpError::Local(format!("couldn't start a runtime: {err}")))?;
        let handle = runtime.handle().clone();
        let mut child = {
            let _context = handle.enter();
            tokio::process::Command::from(batch_command(spec))
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true)
                .spawn()
                .map_err(|err| SftpError::Local(format!("couldn't start `{}`: {err}", spec.program)))?
        };
        let (Some(stdin), Some(stdout), Some(stderr)) = (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            return Err(SftpError::Local("the process has no pipes".into()));
        };
        let (stop, stopped) = oneshot::channel();
        let (ended_tx, ended_rx) = watch::channel(None);
        std::thread::Builder::new()
            .name("redshell-sftp".into())
            .spawn(move || runtime.block_on(watch_process(child, stderr, stopped, ended, ended_tx)))
            .map_err(|err| SftpError::Local(format!("couldn't start a thread: {err}")))?;

        let config = russh_sftp::client::Config { request_timeout_secs: LOGIN_TIMEOUT.as_secs(), ..Default::default() };
        let opened = handle.spawn(SftpSession::new_with_config(tokio::io::join(stdout, stdin), config)).await;
        match opened {
            Ok(Ok(session)) => {
                session.set_timeout(REQUEST_TIMEOUT.as_secs());
                Ok(Self { inner: Arc::new(Inner { session, runtime: handle, ended: ended_rx, _stop: stop }) })
            }
            Ok(Err(err)) => Err(Self::explain(&handle, ended_rx, err.into()).await),
            Err(_) => Err(Self::explain(&handle, ended_rx, SftpError::Disconnected("ssh ended".into())).await),
        }
    }

    /// `err`, or why the process ended when the connection is what failed.
    async fn explain(
        runtime: &tokio::runtime::Handle,
        ended: watch::Receiver<Option<String>>,
        err: SftpError,
    ) -> SftpError {
        if !matches!(err, SftpError::Disconnected(_)) {
            return err;
        }
        // The process may still be on its way out, its last words in flight;
        // once its runtime is gone, they are in already.
        let mut waiting = ended.clone();
        let wait = runtime.spawn(async move {
            let _ = tokio::time::timeout(Duration::from_secs(3), waiting.wait_for(Option::is_some)).await;
        });
        let _ = wait.await;
        let reason = ended.borrow().clone();
        reason.map_or(err, SftpError::Disconnected)
    }

    /// Runs `op` as a task on the connection's runtime.
    async fn call<T, F>(&self, op: impl FnOnce(Self) -> F) -> Result<T, SftpError>
    where
        T: Send + 'static,
        F: Future<Output = Result<T, SftpError>> + Send + 'static,
    {
        let inner = &self.inner;
        let result = match inner.runtime.spawn(op(self.clone())).await {
            Ok(result) => result,
            Err(_) => Err(SftpError::Disconnected("the connection closed".into())),
        };
        match result {
            Err(err) => Err(Self::explain(&inner.runtime, inner.ended.clone(), err).await),
            ok => ok,
        }
    }

    /// Why the connection ended, if it has.
    pub fn ended(&self) -> Option<String> {
        self.inner.ended.borrow().clone()
    }

    fn session(&self) -> &SftpSession {
        &self.inner.session
    }

    /// The absolute form of `path`, with `.` the login's home folder.
    pub async fn realpath(&self, path: &str) -> Result<String, SftpError> {
        let path = path.to_owned();
        self.call(|sftp| async move { Ok(sftp.session().canonicalize(path).await?) }).await
    }

    /// The folder `path`'s entries, without `.` and `..`; links are
    /// resolved to what they lead to.
    pub async fn list(&self, path: &str) -> Result<Vec<Entry>, SftpError> {
        let path = path.to_owned();
        self.call(|sftp| async move { sftp.list_here(&path).await }).await
    }

    async fn list_here(&self, dir: &str) -> Result<Vec<Entry>, SftpError> {
        let mut entries: Vec<Entry> = self
            .session()
            .read_dir(dir)
            .await?
            .map(|e| entry(e.file_name(), join(dir, &e.file_name()), &e.metadata()))
            .collect();
        let mut links = JoinSet::new();
        for (i, e) in entries.iter().enumerate().filter(|(_, e)| matches!(e.kind, EntryKind::Link { .. })) {
            let (sftp, path) = (self.clone(), e.path.clone());
            links.spawn(async move {
                let target = sftp.session().read_link(path.as_str()).await.ok();
                let to_dir = sftp.session().metadata(path.as_str()).await.is_ok_and(|m| m.is_dir());
                (i, target, to_dir)
            });
        }
        while let Some(Ok((i, target, to_dir))) = links.join_next().await {
            entries[i].link_target = target;
            entries[i].kind = EntryKind::Link { to_dir };
        }
        Ok(entries)
    }

    /// The entry at `path`, a link as itself.
    pub async fn stat(&self, path: &str) -> Result<Entry, SftpError> {
        let path = path.to_owned();
        self.call(|sftp| async move { sftp.lstat_here(&path).await }).await
    }

    async fn lstat_here(&self, path: &str) -> Result<Entry, SftpError> {
        let attrs = self.session().symlink_metadata(path).await?;
        Ok(entry(file_name(path).to_owned(), path.to_owned(), &attrs))
    }

    pub async fn mkdir(&self, path: &str) -> Result<(), SftpError> {
        let path = path.to_owned();
        self.call(|sftp| async move { Ok(sftp.session().create_dir(path).await?) }).await
    }

    pub async fn rename(&self, from: &str, to: &str) -> Result<(), SftpError> {
        let (from, to) = (from.to_owned(), to.to_owned());
        self.call(|sftp| async move { Ok(sftp.session().rename(from, to).await?) }).await
    }

    /// Removes `paths`, folders with everything in them. Links are removed,
    /// never followed.
    pub async fn remove(&self, paths: Vec<String>) -> Result<(), SftpError> {
        self.call(|sftp| async move {
            for path in &paths {
                let entry = sftp.lstat_here(path).await?;
                if entry.kind == EntryKind::Dir {
                    Box::pin(sftp.remove_tree(path)).await?;
                } else {
                    sftp.session().remove_file(path.as_str()).await?;
                }
            }
            Ok(())
        })
        .await
    }

    async fn remove_tree(&self, dir: &str) -> Result<(), SftpError> {
        for child in self.list_entries(dir).await? {
            if child.kind == EntryKind::Dir {
                Box::pin(self.remove_tree(&child.path)).await?;
            } else {
                self.session().remove_file(child.path.as_str()).await?;
            }
        }
        Ok(self.session().remove_dir(dir).await?)
    }

    /// `dir`'s entries as the server lists them, links unresolved.
    async fn list_entries(&self, dir: &str) -> Result<Vec<Entry>, SftpError> {
        let listing = self.session().read_dir(dir).await?;
        Ok(listing.map(|e| entry(e.file_name(), join(dir, &e.file_name()), &e.metadata())).collect())
    }

    /// What `paths` hold, counted through folders (links not followed).
    pub async fn usage(&self, paths: Vec<String>) -> Result<Usage, SftpError> {
        self.call(|sftp| async move {
            let mut usage = Usage::default();
            for path in &paths {
                let entry = sftp.lstat_here(path).await?;
                usage += Box::pin(sftp.usage_of(&entry)).await?;
            }
            Ok(usage)
        })
        .await
    }

    async fn usage_of(&self, entry: &Entry) -> Result<Usage, SftpError> {
        if entry.kind != EntryKind::Dir {
            return Ok(Usage { files: 1, dirs: 0, bytes: entry.size });
        }
        let mut usage = Usage { dirs: 1, ..Usage::default() };
        for child in self.list_entries(&entry.path).await? {
            usage += Box::pin(self.usage_of(&child)).await?;
        }
        Ok(usage)
    }

    /// Copies the remote file or folder `remote` to `local` (which must not
    /// exist yet), reporting each chunk to `progress`. A link at `remote`
    /// is followed; links inside a folder are copied as the files they lead
    /// to, while links to folders are left out (they may loop). Entries in
    /// a folder whose names can't be saved safely here (see [`local_name`])
    /// are skipped: their remote paths are returned. What a failed or
    /// cancelled copy left of the file it was on is removed.
    pub async fn download(
        &self,
        remote: &str,
        local: &Path,
        cancel: Cancel,
        progress: Progress,
    ) -> Result<Vec<String>, SftpError> {
        let (remote, local) = (remote.to_owned(), local.to_owned());
        self.call(|sftp| async move {
            let attrs = sftp.session().metadata(remote.as_str()).await?;
            let mut skipped = Vec::new();
            if attrs.is_dir() {
                Box::pin(sftp.download_tree(&remote, &local, &cancel, &progress, &mut skipped)).await?;
            } else {
                sftp.download_file(&remote, &local, &cancel, &progress).await?;
            }
            Ok(skipped)
        })
        .await
    }

    async fn download_tree(
        &self,
        remote: &str,
        local: &Path,
        cancel: &Cancel,
        progress: &Progress,
        skipped: &mut Vec<String>,
    ) -> SftpResult {
        cancel.check()?;
        tokio::fs::create_dir(local).await.map_err(|err| SftpError::local(local, err))?;
        for child in self.list_here(remote).await? {
            // The server names these files: nothing it sends may land outside `local`.
            let target = local_name(&child.name).map(|name| local.join(name));
            let Some(target) = target.filter(|t| t.parent() == Some(local)) else {
                skipped.push(child.path);
                continue;
            };
            match child.kind {
                EntryKind::Dir => Box::pin(self.download_tree(&child.path, &target, cancel, progress, skipped)).await?,
                EntryKind::File | EntryKind::Link { to_dir: false } => {
                    self.download_file(&child.path, &target, cancel, progress).await?
                }
                EntryKind::Link { to_dir: true } | EntryKind::Other => {}
            }
        }
        Ok(())
    }

    async fn download_file(&self, remote: &str, local: &Path, cancel: &Cancel, progress: &Progress) -> SftpResult {
        cancel.check()?;
        let from = self.session().open(remote).await?;
        let to = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(local)
            .await
            .map_err(|err| SftpError::local(local, err))?;
        let copied = pump(from, to, cancel, progress, remote_io, |err| SftpError::local(local, err)).await;
        if copied.is_err() {
            let _ = tokio::fs::remove_file(local).await;
        }
        copied
    }

    /// Copies the local file or folder `local` to `remote`, reporting each
    /// chunk to `progress`. Nothing already at `remote` is replaced: the
    /// upload fails instead. Links are followed. What a failed or cancelled
    /// copy left of the file it was on is removed.
    pub async fn upload(&self, local: &Path, remote: &str, cancel: Cancel, progress: Progress) -> SftpResult {
        let (local, remote) = (local.to_owned(), remote.to_owned());
        self.call(|sftp| async move {
            let meta = tokio::fs::metadata(&local).await.map_err(|err| SftpError::local(&local, err))?;
            if meta.is_dir() {
                Box::pin(sftp.upload_tree(&local, &remote, &cancel, &progress)).await
            } else {
                sftp.upload_file(&local, &remote, &cancel, &progress).await
            }
        })
        .await
    }

    async fn upload_tree(&self, local: &Path, remote: &str, cancel: &Cancel, progress: &Progress) -> SftpResult {
        cancel.check()?;
        self.session().create_dir(remote).await?;
        let mut children = tokio::fs::read_dir(local).await.map_err(|err| SftpError::local(local, err))?;
        while let Some(child) = children.next_entry().await.map_err(|err| SftpError::local(local, err))? {
            let path = child.path();
            let target = join(remote, &child.file_name().to_string_lossy());
            let meta = tokio::fs::metadata(&path).await.map_err(|err| SftpError::local(&path, err))?;
            if meta.is_dir() {
                Box::pin(self.upload_tree(&path, &target, cancel, progress)).await?;
            } else if meta.is_file() {
                self.upload_file(&path, &target, cancel, progress).await?;
            }
        }
        Ok(())
    }

    async fn upload_file(&self, local: &Path, remote: &str, cancel: &Cancel, progress: &Progress) -> SftpResult {
        cancel.check()?;
        let from = tokio::fs::File::open(local).await.map_err(|err| SftpError::local(local, err))?;
        // Never over a file that is there: only what this upload created is removed if it fails.
        let flags = OpenFlags::CREATE | OpenFlags::EXCLUDE | OpenFlags::WRITE | OpenFlags::TRUNCATE;
        let to = match self.session().open_with_flags(remote, flags).await {
            Ok(file) => file,
            Err(_) if self.session().try_exists(remote).await.unwrap_or(false) => {
                return Err(SftpError::Remote(format!("{} is already there", file_name(remote))));
            }
            Err(err) => return Err(err.into()),
        };
        let copied = pump(from, to, cancel, progress, |err| SftpError::local(local, err), remote_io).await;
        if copied.is_err() {
            let _ = self.session().remove_file(remote).await;
        }
        copied
    }
}

type SftpResult<T = ()> = Result<T, SftpError>;

/// Copies `from` to `to` a chunk at a time until the end, `progress`
/// hearing each one, then closes `to`. Errors on each side go through
/// their own mapping.
async fn pump(
    mut from: impl AsyncRead + Unpin,
    mut to: impl AsyncWrite + Unpin,
    cancel: &Cancel,
    progress: &Progress,
    read_error: impl Fn(std::io::Error) -> SftpError,
    write_error: impl Fn(std::io::Error) -> SftpError,
) -> SftpResult {
    let mut buf = vec![0; CHUNK];
    loop {
        cancel.check()?;
        let n = from.read(&mut buf).await.map_err(&read_error)?;
        if n == 0 {
            break;
        }
        to.write_all(&buf[..n]).await.map_err(&write_error)?;
        progress(n as u64);
    }
    to.shutdown().await.map_err(write_error)
}

/// Watches the process until it exits or the connection is dropped, then
/// tells `ended` what it said and publishes why it ended. Returning ends
/// the runtime, so a process that died first keeps it until the connection
/// is dropped: calls under way still clean up after themselves.
async fn watch_process(
    mut child: Child,
    stderr: ChildStderr,
    mut stop: oneshot::Receiver<()>,
    ended: impl FnOnce(&str) -> String,
    reason: watch::Sender<Option<String>>,
) {
    let tail = tokio::spawn(read_tail(stderr));
    let stopped = tokio::select! {
        _ = child.wait() => false,
        _ = &mut stop => {
            let _ = child.kill().await;
            true
        }
    };
    // A process ssh started (ProxyCommand) may hold stderr open: wait a little only.
    let stderr = tokio::time::timeout(Duration::from_secs(1), tail).await.ok().and_then(Result::ok);
    let _ = reason.send(Some(ended(&stderr.unwrap_or_default())));
    if !stopped {
        let _ = stop.await;
    }
}

/// The last lines `stderr` says before it closes.
async fn read_tail(stderr: ChildStderr) -> String {
    let mut lines = BufReader::new(stderr).lines();
    let mut tail = VecDeque::new();
    while let Ok(Some(line)) = lines.next_line().await {
        if tail.len() == STDERR_LINES {
            tail.pop_front();
        }
        tail.push_back(line);
    }
    Vec::from(tail).join("\n")
}

/// Why ssh's connection ended, from its `stderr`.
fn ended_reason(stderr: &str, denied: bool, asked: bool) -> String {
    let said = stderr.lines().filter(|l| !l.starts_with("Warning: Permanently added")).collect::<Vec<_>>().join("\n");
    match (denied, asked) {
        (true, true) => "the host refused the login".into(),
        (true, false) => "the host refused the login; files sign in with a key, the agent or a saved password unless \
                          RedShell can ask (ssh.askpass, OpenSSH 8.4 or newer)"
            .into(),
        _ => failure_reason(&said, "the connection closed"),
    }
}

/// The listing entry for `name` at `path` with attributes `attrs`.
fn entry(name: String, path: String, attrs: &russh_sftp::protocol::FileAttributes) -> Entry {
    let kind = match attrs.file_type() {
        FileType::Dir => EntryKind::Dir,
        FileType::File => EntryKind::File,
        FileType::Symlink => EntryKind::Link { to_dir: false },
        FileType::Other => EntryKind::Other,
    };
    Entry {
        name,
        path,
        kind,
        size: attrs.len(),
        modified: attrs.modified().ok(),
        permissions: attrs.permissions.map(|p| p & 0o7777),
        link_target: None,
    }
}

/// The server-sent `name` as a local file name, or `None` when saving it
/// could reach outside its folder or mean something else on some system:
/// anything but one plain path component, separators and drive or stream
/// colons (`C:x`, `file:stream`), control characters, the trailing dots and
/// spaces Windows drops, and Windows device names (`NUL`, `com1.txt`). The
/// rule is the same on every platform, so a download behaves alike
/// everywhere.
pub fn local_name(name: &str) -> Option<&str> {
    let mut parts = Path::new(name).components();
    let one_part = matches!((parts.next(), parts.next()), (Some(Component::Normal(_)), None));
    let odd_chars = name.chars().any(|c| c.is_control() || matches!(c, ':' | '/' | '\\'));
    let trailing = name.ends_with(['.', ' ']);
    (one_part && !odd_chars && !trailing && !is_device_name(name)).then_some(name)
}

/// Whether Windows takes `name` for a device, whatever its extension.
fn is_device_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim_end_matches(' ').to_ascii_uppercase();
    matches!(
        stem.as_bytes(),
        b"CON" | b"PRN" | b"AUX" | b"NUL" | [b'C', b'O', b'M', b'1'..=b'9'] | [b'L', b'P', b'T', b'1'..=b'9']
    )
}

/// `name` inside the remote folder `dir`.
pub fn join(dir: &str, name: &str) -> String {
    if dir.ends_with('/') { format!("{dir}{name}") } else { format!("{dir}/{name}") }
}

/// The folder holding the remote `path`; `None` for the root.
pub fn parent(path: &str) -> Option<&str> {
    let trimmed = path.trim_end_matches('/');
    match trimmed.rfind('/')? {
        0 if trimmed.len() > 1 => Some("/"),
        0 => None,
        i => Some(&trimmed[..i]),
    }
}

/// The last component of the remote `path`.
pub fn file_name(path: &str) -> &str {
    let trimmed = path.trim_end_matches('/');
    trimmed.rsplit('/').next().filter(|n| !n.is_empty()).unwrap_or("/")
}

/// Each folder on the way to the absolute remote `path`, from the root:
/// `(name, path)`, the root named `/`.
pub fn crumbs(path: &str) -> Vec<(String, String)> {
    let mut out = vec![("/".to_owned(), "/".to_owned())];
    let mut at = String::new();
    for part in path.split('/').filter(|p| !p.is_empty()) {
        at = format!("{at}/{part}");
        out.push((part.to_owned(), at.clone()));
    }
    out
}

/// The path typed into a location field, absolute: `~` is `home`, and a
/// relative path starts at `cwd`.
pub fn resolve(typed: &str, cwd: &str, home: &str) -> String {
    let typed = typed.trim();
    match typed.strip_prefix('~') {
        Some("") => home.to_owned(),
        Some(rest) if rest.starts_with('/') => join(home, rest.trim_start_matches('/')),
        _ if typed.starts_with('/') => typed.to_owned(),
        _ if typed.is_empty() => cwd.to_owned(),
        _ => join(cwd, typed),
    }
}

/// What local `paths` hold, counted through folders. Blocking.
pub fn local_usage(paths: &[PathBuf]) -> std::io::Result<Usage> {
    let mut usage = Usage::default();
    for path in paths {
        let meta = std::fs::metadata(path)?;
        if meta.is_dir() {
            usage.dirs += 1;
            let children: Vec<PathBuf> =
                std::fs::read_dir(path)?.map(|e| e.map(|e| e.path())).collect::<Result<_, _>>()?;
            usage += local_usage(&children)?;
        } else if meta.is_file() {
            usage.files += 1;
            usage.bytes += meta.len();
        }
    }
    Ok(usage)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicU64;

    use super::*;

    #[test]
    fn remote_paths() {
        assert_eq!(join("/", "etc"), "/etc");
        assert_eq!(join("/home/me", "a b"), "/home/me/a b");
        assert_eq!(parent("/home/me"), Some("/home"));
        assert_eq!(parent("/home/"), Some("/"));
        assert_eq!(parent("/"), None);
        assert_eq!(file_name("/home/me/"), "me");
        assert_eq!(file_name("/"), "/");
        let crumbs = crumbs("/home/me");
        assert_eq!(crumbs.last(), Some(&("me".to_owned(), "/home/me".to_owned())));
        assert_eq!(crumbs.len(), 3);
        assert_eq!(resolve("~", "/tmp", "/home/me"), "/home/me");
        assert_eq!(resolve("~/src", "/tmp", "/home/me"), "/home/me/src");
        assert_eq!(resolve("logs", "/var", "/home/me"), "/var/logs");
        assert_eq!(resolve(" /etc ", "/var", "/home/me"), "/etc");
    }

    #[test]
    fn remote_names_never_leave_the_download_folder() {
        let refused = [
            "",
            ".",
            "..",
            "a/b",
            "/etc",
            r"..\x",
            r"C:\x",
            "C:x",
            "file:stream",
            "tab\there",
            "dots.",
            "space ",
            "CON",
            "nul",
            "Aux.txt",
            "com1",
            "LPT9.tar.gz",
            "prn .log",
        ];
        for name in refused {
            assert_eq!(local_name(name), None, "{name:?}");
        }
        for name in ["..hidden", ".bashrc", "report.pdf", "CONSOLE", "com10", "lpt0", "Notes 2024", "nul_device"] {
            assert_eq!(local_name(name), Some(name));
        }
    }

    #[test]
    fn ended_reasons() {
        let denied = "me@b: Permission denied (publickey,password).";
        assert_eq!(ended_reason(denied, true, true), "the host refused the login");
        assert!(ended_reason(denied, true, false).contains("ssh.askpass"));
        let refused = "Warning: Permanently added 'b' (ED25519) to the list of known hosts.\n\
                       ssh: connect to host b port 22: Connection refused";
        assert_eq!(ended_reason(refused, false, true), "ssh: connect to host b port 22: Connection refused");
        assert_eq!(ended_reason("", false, true), "the connection closed");
    }

    /// OpenSSH's server binary, run directly over pipes.
    fn sftp_server() -> Option<&'static str> {
        let candidates = [
            "/usr/lib/openssh/sftp-server",
            "/usr/libexec/sftp-server",
            "/usr/libexec/openssh/sftp-server",
            "/usr/lib/ssh/sftp-server",
        ];
        candidates.into_iter().find(|p| Path::new(p).exists())
    }

    /// A connection to a local `sftp-server` started in a temporary folder
    /// holding `a.txt`, `sub/b.bin` and a link `to-sub`; `None` (the test is
    /// skipped) without OpenSSH's server.
    async fn fixture() -> Option<(Sftp, tempfile::TempDir)> {
        let Some(server) = sftp_server() else {
            eprintln!("skipped: no sftp-server");
            return None;
        };
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "hello").unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        std::fs::write(dir.path().join("sub/b.bin"), vec![7u8; 300_000]).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("sub", dir.path().join("to-sub")).unwrap();
        let spec = CommandSpec::new(server).args(["-d".to_owned(), dir.path().display().to_string()]);
        let sftp = Sftp::start(&spec, |stderr| failure_reason(stderr, "the server ended")).await.unwrap();
        Some((sftp, dir))
    }

    fn root(dir: &tempfile::TempDir) -> String {
        dir.path().display().to_string()
    }

    fn counter() -> (Arc<AtomicU64>, Progress) {
        let moved = Arc::new(AtomicU64::new(0));
        let sink = moved.clone();
        (moved, Arc::new(move |n| _ = sink.fetch_add(n, Ordering::Relaxed)))
    }

    #[tokio::test]
    async fn lists_a_folder_with_kinds_sizes_and_links() {
        let Some((sftp, dir)) = fixture().await else { return };
        assert_eq!(sftp.realpath(".").await.unwrap(), std::fs::canonicalize(dir.path()).unwrap().display().to_string());
        let mut entries = sftp.list(&root(&dir)).await.unwrap();
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        let kinds: Vec<_> = entries.iter().map(|e| (e.name.as_str(), e.kind)).collect();
        assert_eq!(
            kinds,
            [("a.txt", EntryKind::File), ("sub", EntryKind::Dir), ("to-sub", EntryKind::Link { to_dir: true })]
        );
        assert_eq!(entries[0].size, 5);
        assert!(entries[0].modified.is_some());
        assert_eq!(entries[0].permissions.map(|p| p & 0o600), Some(0o600));
        assert_eq!(entries[2].link_target.as_deref(), Some("sub"));
        assert!(entries[2].is_dir());
        let missing = sftp.list(&format!("{}/nope", root(&dir))).await.unwrap_err();
        assert_eq!(missing, SftpError::NotFound);
    }

    #[tokio::test]
    async fn uploads_and_downloads_files_and_folders() {
        let Some((sftp, dir)) = fixture().await else { return };
        let local = tempfile::tempdir().unwrap();
        let (moved, progress) = counter();
        let copy = local.path().join("sub");
        // Names Windows would read as a stream or a device are left behind and reported.
        let refused = ["notes:secret", "NUL.txt"];
        for name in refused {
            std::fs::write(dir.path().join("sub").join(name), "").unwrap();
        }
        let skipped =
            sftp.download(&format!("{}/sub", root(&dir)), &copy, Cancel::default(), progress.clone()).await.unwrap();
        let mut skipped: Vec<_> = skipped.iter().map(|p| file_name(p)).collect();
        skipped.sort();
        assert_eq!(skipped, ["NUL.txt", "notes:secret"]);
        assert_eq!(std::fs::read_dir(&copy).unwrap().count(), 1);
        for name in refused {
            std::fs::remove_file(dir.path().join("sub").join(name)).unwrap();
        }
        assert_eq!(std::fs::read(copy.join("b.bin")).unwrap(), vec![7u8; 300_000]);
        assert_eq!(moved.load(Ordering::Relaxed), 300_000);

        let back = format!("{}/up", root(&dir));
        sftp.upload(&copy, &back, Cancel::default(), progress.clone()).await.unwrap();
        assert_eq!(std::fs::read(dir.path().join("up/b.bin")).unwrap(), vec![7u8; 300_000]);
        let file = format!("{}/a-copy.txt", root(&dir));
        sftp.upload(&dir.path().join("a.txt"), &file, Cancel::default(), progress).await.unwrap();
        assert_eq!(std::fs::read_to_string(dir.path().join("a-copy.txt")).unwrap(), "hello");
        assert_eq!(moved.load(Ordering::Relaxed), 600_005);
        let usage = local_usage(&[copy]).unwrap();
        assert_eq!(usage, Usage { files: 1, dirs: 1, bytes: 300_000 });
    }

    #[tokio::test]
    async fn makes_renames_and_removes_trees() {
        let Some((sftp, dir)) = fixture().await else { return };
        let base = root(&dir);
        sftp.mkdir(&format!("{base}/new")).await.unwrap();
        assert!(dir.path().join("new").is_dir());
        sftp.rename(&format!("{base}/a.txt"), &format!("{base}/new/a.txt")).await.unwrap();
        assert!(dir.path().join("new/a.txt").is_file());

        let doomed = vec![format!("{base}/new"), format!("{base}/sub"), format!("{base}/to-sub")];
        // The link counts as a file of its own (3 bytes: "sub"), not as the folder it leads to.
        let usage = sftp.usage(doomed.clone()).await.unwrap();
        assert_eq!(usage, Usage { files: 3, dirs: 2, bytes: 300_008 });
        sftp.remove(doomed).await.unwrap();
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    /// Deleting a link, or a folder holding a link to another folder,
    /// leaves the folder the link leads to alone.
    #[cfg(unix)]
    #[tokio::test]
    async fn deletes_never_follow_links() {
        let Some((sftp, dir)) = fixture().await else { return };
        let base = root(&dir);
        sftp.remove(vec![format!("{base}/to-sub")]).await.unwrap();
        assert!(dir.path().join("sub/b.bin").is_file());

        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("keep.txt"), "keep").unwrap();
        std::fs::create_dir(dir.path().join("doomed")).unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.path().join("doomed/away")).unwrap();
        sftp.remove(vec![format!("{base}/doomed")]).await.unwrap();
        assert!(!dir.path().join("doomed").exists());
        assert_eq!(std::fs::read_to_string(outside.path().join("keep.txt")).unwrap(), "keep");
    }

    #[tokio::test]
    async fn uploads_never_replace_what_is_there() {
        let Some((sftp, dir)) = fixture().await else { return };
        let (_, progress) = counter();
        let target = format!("{}/a.txt", root(&dir));
        let err = sftp.upload(&dir.path().join("sub/b.bin"), &target, Cancel::default(), progress).await.unwrap_err();
        assert_eq!(err, SftpError::Remote("a.txt is already there".into()));
        assert_eq!(std::fs::read_to_string(dir.path().join("a.txt")).unwrap(), "hello");
    }

    /// The server going away during a download fails it as a lost
    /// connection, with the process's last words, and removes the part.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_transfer_cut_off_says_the_connection_was_lost() {
        let Some(server) = sftp_server() else { return };
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("big.bin"), vec![1u8; 8 * 1024 * 1024]).unwrap();
        // The server is killed once the first chunk is through, as a dropped link would end ssh.
        let script = format!(
            "exec 3<&0; {server} <&3 & pid=$!; echo $pid > {0}/pid; wait $pid; echo 'Broken pipe' >&2",
            dir.path().display()
        );
        let spec = CommandSpec::new("sh").args(["-c".to_owned(), script]);
        let sftp = Sftp::start(&spec, |stderr| failure_reason(stderr, "ended")).await.unwrap();
        let pid = std::fs::read_to_string(dir.path().join("pid")).unwrap().trim().to_owned();
        let killed = std::sync::Once::new();
        let progress: Progress = Arc::new(move |_| {
            killed.call_once(|| _ = std::process::Command::new("kill").arg(&pid).status());
        });
        let local = tempfile::tempdir().unwrap();
        let target = local.path().join("big.bin");
        let remote = format!("{}/big.bin", dir.path().display());
        let err = sftp.download(&remote, &target, Cancel::default(), progress).await.unwrap_err();
        assert_eq!(err, SftpError::Disconnected("Broken pipe".into()));
        assert!(!target.exists());
    }

    #[tokio::test]
    async fn a_cancelled_transfer_stops_and_leaves_nothing_behind() {
        let Some((sftp, dir)) = fixture().await else { return };
        let local = tempfile::tempdir().unwrap();
        let cancel = Cancel::default();
        let stop = cancel.clone();
        let progress: Progress = Arc::new(move |_| stop.cancel());
        let target = local.path().join("b.bin");
        let result = sftp.download(&format!("{}/sub/b.bin", root(&dir)), &target, cancel, progress).await;
        assert_eq!(result, Err(SftpError::Cancelled));
        assert!(!target.exists());

        let cancel = Cancel::default();
        cancel.cancel();
        let (_, progress) = counter();
        let remote = format!("{}/c.bin", root(&dir));
        let result = sftp.upload(&dir.path().join("sub/b.bin"), &remote, cancel, progress).await;
        assert_eq!(result, Err(SftpError::Cancelled));
        assert!(!dir.path().join("c.bin").exists());
    }

    /// A process that ends before speaking SFTP, as ssh does when it can't
    /// log in, fails the connection with what it said.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_process_that_ends_fails_with_its_reason() {
        let spec = CommandSpec::new("sh").args(["-c", "echo 'No route to host' >&2; exit 255"]);
        let err = Sftp::start(&spec, |stderr| failure_reason(stderr, "ended")).await.err().unwrap();
        assert_eq!(err, SftpError::Disconnected("No route to host".into()));
        assert!(err.is_connection_lost());
    }

    #[tokio::test]
    async fn calls_after_the_server_is_gone_say_so() {
        let Some((sftp, dir)) = fixture().await else { return };
        // The server exits once its stdin closes, which ends the session.
        sftp.session().close().await.unwrap();
        let err = sftp.list(&root(&dir)).await.unwrap_err();
        assert!(err.is_connection_lost(), "{err:?}");
        assert!(sftp.ended().is_some());
    }
}
