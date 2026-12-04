//! Agent awareness through the agents' own extension points.
//!
//! * Claude Code starts with `--settings <file>`, a private file that adds
//!   HTTP hooks posting to the hook listener ([`claude`]).
//! * Codex starts with `-c notify=[…]`, which runs `redshell-server hook
//!   codex` after each turn ([`codex`]).
//!
//! The hook listener ([`hooks`]) is bound to 127.0.0.1 on a random port and
//! is never part of the public router. A reverse proxy makes every request
//! look local, so being on loopback proves nothing: each URL carries the
//! session id and a random per-session token.

mod approvals;
mod claude;
mod codex;
pub mod hooks;

use std::path::Path;

pub use approvals::{Answer, Approvals};
pub use codex::{URL_ENV as HOOK_URL_ENV, hook as codex_hook};

use crate::auth::secret;
use crate::sessions::launch::Launch;
use crate::sessions::{AgentHook, Ctx};

/// Wires `launch` up to report to the hook listener when it starts an
/// agent RedShell understands.
pub fn prepare(launch: &mut Launch, session: &str, ctx: &Ctx) -> anyhow::Result<Option<AgentHook>> {
    let token = secret::new_token();
    let url = |agent: &str| format!("http://{}/{agent}/{session}/{token}", ctx.hook_addr);
    let files = match launch.agent.as_deref() {
        Some("claude") => {
            let file = ctx.runtime_dir.join(format!("claude-{session}.json"));
            write_private(&file, &claude::settings(&url("claude"), ctx.approval_timeout))?;
            launch.spec.args.extend(["--settings".to_owned(), file.display().to_string()]);
            vec![file]
        }
        Some("codex") => {
            let notify = codex::notify_override(&std::env::current_exe()?);
            launch.spec.args.splice(0..0, ["-c".to_owned(), notify]);
            launch.spec.env.insert(codex::URL_ENV.into(), url("codex"));
            Vec::new()
        }
        _ => return Ok(None),
    };
    Ok(Some(AgentHook { token, files }))
}

/// Writes a file only the server's user can read.
fn write_private(path: &Path, contents: &str) -> anyhow::Result<()> {
    use std::io::Write as _;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(path)?;
    file.write_all(contents.as_bytes())?;
    Ok(())
}
