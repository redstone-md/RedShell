//! `redshell-server`: see `docs/REMOTE.md`.

use std::path::PathBuf;

use clap::{Parser, Subcommand};
use redshell_server::cli::{self, PasswordSource};
use redshell_server::{RunningServer, ServerConfig};

#[derive(Parser)]
#[command(
    name = "redshell-server",
    version,
    about = "Headless RedShell: terminal sessions for the desktop and RedShell Remote"
)]
struct Args {
    /// Config directory: config.toml, the database and runtime files
    /// [default: ~/.config/redshell-server]
    #[arg(long, global = true, env = "REDSHELL_SERVER_CONFIG")]
    config: Option<PathBuf>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Run the server (the default)
    Serve,
    /// Manage accounts
    #[command(subcommand)]
    User(UserCommand),
    /// Report an agent event to the server (agents run this, not people)
    #[command(subcommand, hide = true)]
    Hook(HookCommand),
}

#[derive(Subcommand)]
enum UserCommand {
    /// Add an account
    Add {
        name: String,
        /// Read the password from the first line of standard input
        #[arg(long)]
        password_stdin: bool,
    },
    /// Set an account's password and sign it out everywhere
    Passwd {
        name: String,
        #[arg(long)]
        password_stdin: bool,
        /// Remove the account's passkeys too (and turn passkey-only sign-in off)
        #[arg(long)]
        revoke_passkeys: bool,
    },
    /// Remove an account
    Remove { name: String },
    /// Remove every passkey of an account and turn passkey-only sign-in off
    ResetPasskeys { name: String },
    /// List accounts
    List,
}

#[derive(Subcommand)]
enum HookCommand {
    /// Codex's `notify` program: posts its JSON payload to the session's hook URL, then runs the user's own
    Codex {
        /// The JSON payload Codex appends
        payload: String,
    },
}

fn source(stdin: bool) -> PasswordSource {
    if stdin { PasswordSource::Stdin } else { PasswordSource::Prompt }
}

fn main() -> anyhow::Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let args = Args::parse();
    let dir = args.config.unwrap_or_else(ServerConfig::default_dir);
    match args.command.unwrap_or(Command::Serve) {
        Command::Serve => serve(dir),
        Command::User(UserCommand::Add { name, password_stdin }) => cli::add_user(&dir, &name, source(password_stdin)),
        Command::User(UserCommand::Passwd { name, password_stdin, revoke_passkeys }) => {
            cli::set_password(&dir, &name, source(password_stdin), revoke_passkeys)
        }
        Command::User(UserCommand::Remove { name }) => cli::remove_user(&dir, &name),
        Command::User(UserCommand::ResetPasskeys { name }) => cli::reset_passkeys(&dir, &name),
        Command::User(UserCommand::List) => cli::list_users(&dir),
        Command::Hook(HookCommand::Codex { payload }) => {
            let url = std::env::var(redshell_server::HOOK_URL_ENV).ok();
            runtime(1)?.block_on(redshell_server::codex_hook(url, payload))
        }
    }
}

fn runtime(workers: usize) -> anyhow::Result<tokio::runtime::Runtime> {
    Ok(tokio::runtime::Builder::new_multi_thread().worker_threads(workers).enable_all().build()?)
}

fn serve(dir: PathBuf) -> anyhow::Result<()> {
    return_large_blocks_to_the_os();
    let _ = rustls::crypto::ring::default_provider().install_default();
    let config = ServerConfig::load(&dir)?;
    log::info!("config directory: {}", dir.display());
    // Two workers are plenty for a handful of clients, and keep a Pi idle.
    runtime(2)?.block_on(async {
        let mut server = RunningServer::start(config).await?;
        tokio::select! {
            result = server.wait() => result?,
            () = stop_signal() => log::info!("stopping"),
        }
        server.shutdown().await;
        Ok(())
    })
}

/// Every password check takes 19 MiB for Argon2. glibc raises its mmap
/// threshold after the first such block is freed and keeps later ones in
/// the heap, so an idle server would hold ~20 MiB after one sign-in. A fixed
/// threshold sends blocks of 1 MiB and more back to the OS when freed.
fn return_large_blocks_to_the_os() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: only tunes the allocator, before any other thread exists.
    unsafe {
        libc::mallopt(libc::M_MMAP_THRESHOLD, 1 << 20);
    }
}

async fn stop_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut term = signal(SignalKind::terminate()).expect("installing a SIGTERM handler");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = term.recv() => {}
        }
    }
    #[cfg(not(unix))]
    let _ = tokio::signal::ctrl_c().await;
}
