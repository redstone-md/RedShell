//! Picks the folder the PWA is embedded from: `web/dist` when it has been
//! built (`npm ci && npm run build` in `web/`), else a placeholder page
//! that says so, so `cargo build` works without Node.
//!
//! Cargo reruns a build script whose watched path is missing on every
//! build, so a missing `web/dist` is not watched: after the first PWA build,
//! `cargo clean -p redshell-server` makes the server pick it up. Changes to
//! an existing `web/dist` are picked up by themselves.

use std::path::PathBuf;

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("set by cargo"));
    let dist = manifest.join("../../web/dist");
    let placeholder = manifest.join("placeholder");
    let built = dist.join("index.html").is_file();
    let folder = if built { &dist } else { &placeholder };
    println!("cargo:rustc-env=REDSHELL_WEB_DIST={}", folder.display());
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={}", folder.display());
}
