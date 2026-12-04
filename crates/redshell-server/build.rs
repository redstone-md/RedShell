//! Picks the folder the PWA is embedded from: `web/dist` when it has been
//! built (`npm ci && npm run build` in `web/`), else a placeholder page
//! that says so, so `cargo build` works without Node.

use std::path::PathBuf;

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("set by cargo"));
    let dist = manifest.join("../../web/dist");
    let placeholder = manifest.join("placeholder");
    let folder = if dist.join("index.html").is_file() { &dist } else { &placeholder };
    println!("cargo:rustc-env=REDSHELL_WEB_DIST={}", folder.display());
    println!("cargo:rerun-if-changed={}", placeholder.display());
    // A missing path counts as changed, so a PWA built later is picked up.
    println!("cargo:rerun-if-changed={}", dist.display());
}
