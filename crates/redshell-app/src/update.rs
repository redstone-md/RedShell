//! Update checks against the GitHub releases of RedShell. A background loop
//! checks shortly after start and then once a day while `updates.check` is
//! on; [`redshell_core::update`] holds the rules. A found update waits in
//! [`Updater`] until a workspace window shows it. Nothing is downloaded or
//! installed: the toast links to the release page.

use std::path::PathBuf;
use std::time::Duration;

use gpui::{App, AsyncApp, Global, Task};
use redshell_core::update::{self, Release, UpdateState};
use redshell_ui::{ToastAction, ToastKind, Toasts};
use semver::Version;

use crate::state::AppState;

/// Delay before the first background check, so it doesn't compete with startup.
const STARTUP_DELAY: Duration = Duration::from_secs(5);
/// How often the background loop asks whether a check is due.
const POLL_INTERVAL: Duration = Duration::from_secs(60 * 60);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

/// App-wide update check state (a GPUI global).
pub struct Updater {
    path: PathBuf,
    state: UpdateState,
    /// An update found in the background that no window has shown yet.
    pending: Option<Release>,
    /// The background loop, while `updates.check` is on.
    task: Option<Task<()>>,
}

impl Global for Updater {}

impl Updater {
    /// Starts or stops the background loop to match `updates.check`.
    /// Called whenever settings are applied, including at startup.
    pub fn sync(cx: &mut App) {
        if !cx.has_global::<Self>() {
            let path = cx.global::<AppState>().paths.update_state_file();
            let state = UpdateState::load(&path);
            cx.set_global(Self { path, state, pending: None, task: None });
        }
        let enabled = cx.global::<AppState>().settings.updates.check;
        if !enabled {
            cx.global_mut::<Self>().task = None;
        } else if cx.global::<Self>().task.is_none() {
            let task = cx.spawn(async move |cx| run_background_checks(cx).await);
            cx.global_mut::<Self>().task = Some(task);
        }
    }

    /// Checks right away. The caller sees any newer release, even a skipped
    /// one, and every error.
    pub fn check_now(cx: &mut App) -> Task<anyhow::Result<Option<Release>>> {
        let updater = cx.global_mut::<Self>();
        updater.state.last_check = Some(chrono::Utc::now().timestamp());
        updater.save();
        cx.background_executor().spawn(async { fetch_update() })
    }

    /// The update a background check found, once.
    pub fn take_pending(cx: &mut App) -> Option<Release> {
        cx.global_mut::<Self>().pending.take()
    }

    /// Stops background checks from announcing `version`.
    pub fn skip(version: &Version, cx: &mut App) {
        let updater = cx.global_mut::<Self>();
        updater.state.skipped = Some(version.to_string());
        updater.save();
    }

    fn save(&self) {
        if let Err(err) = self.state.save(&self.path) {
            log::warn!("cannot save {}: {err:#}", self.path.display());
        }
    }
}

/// The background loop; ends with the app or when `updates.check` is
/// turned off (dropping the task).
async fn run_background_checks(cx: &mut AsyncApp) {
    cx.background_executor().timer(STARTUP_DELAY).await;
    while background_check(cx).await.is_ok() {
        cx.background_executor().timer(POLL_INTERVAL).await;
    }
}

/// Runs a check if one is due and keeps a found update for the windows. A
/// failed check is only logged and waits for the next interval; the result
/// is an error only once the app is gone.
async fn background_check(cx: &mut AsyncApp) -> anyhow::Result<()> {
    let due = cx.update(|cx| {
        let settings = &cx.global::<AppState>().settings.updates;
        cx.global::<Updater>().state.check_due(settings, chrono::Utc::now().timestamp())
    })?;
    if !due {
        return Ok(());
    }
    match cx.update(Updater::check_now)?.await {
        Ok(Some(release)) => cx.update(|cx| {
            let updater = cx.global_mut::<Updater>();
            if updater.state.should_announce(&release) {
                updater.pending = Some(release);
            }
        }),
        Ok(None) => Ok(()),
        Err(err) => {
            log::warn!("update check failed: {err:#}");
            Ok(())
        }
    }
}

/// Asks GitHub for the newest release this build can update to. Blocks, so
/// it runs on the background executor.
fn fetch_update() -> anyhow::Result<Option<Release>> {
    let current = Version::parse(env!("CARGO_PKG_VERSION"))?;
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    let body = runtime.block_on(fetch_releases())?;
    update::newest_update(&body, &current)
}

/// The GitHub releases list, as JSON.
async fn fetch_releases() -> anyhow::Result<String> {
    let client = reqwest::Client::builder()
        .user_agent(concat!("RedShell/", env!("CARGO_PKG_VERSION")))
        .timeout(REQUEST_TIMEOUT)
        .build()?;
    let response =
        client.get(update::RELEASES_URL).header(reqwest::header::ACCEPT, "application/vnd.github+json").send().await?;
    Ok(response.error_for_status()?.text().await?)
}

/// Offers `release`: open its page, or stop announcing this version.
pub fn announce(toasts: &mut Toasts, release: Release) {
    let Release { version, url } = release;
    toasts.push_with_action(
        ToastKind::Info,
        format!("RedShell {version} is available"),
        None,
        [
            ToastAction::new("Download", move |_, cx| cx.open_url(&url)),
            ToastAction::new("Skip this version", move |_, cx| Updater::skip(&version, cx)),
        ],
    );
}

/// Shows the outcome of a check the user asked for.
pub fn report(toasts: &mut Toasts, result: anyhow::Result<Option<Release>>) {
    match result {
        Ok(Some(release)) => announce(toasts, release),
        Ok(None) => toasts.push(
            ToastKind::Success,
            "You're up to date",
            Some(format!("RedShell {}", env!("CARGO_PKG_VERSION"))),
        ),
        Err(err) => toasts.push(ToastKind::Error, "Could not check for updates", Some(format!("{err:#}"))),
    }
}
