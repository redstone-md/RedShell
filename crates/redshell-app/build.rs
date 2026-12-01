//! Embeds the app icon and version information into the Windows executable.
//!
//! GPUI loads the window class icon from resource id 1 of the running module, so the icon
//! group must use that id for the title bar, taskbar and Alt+Tab to show it.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_windows_resources();
    }
}

fn embed_windows_resources() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR is set by cargo"));
    let icon = manifest_dir.join("../../assets/icon/redshell.ico");
    println!("cargo:rerun-if-changed={}", icon.display());

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR is set by cargo"));
    let rc = out_dir.join("redshell.rc");
    fs::write(&rc, resource_script(&icon)).expect("write redshell.rc");
    embed_resource::compile(&rc, embed_resource::NONE)
        .manifest_required()
        .unwrap_or_else(|err| panic!("embedding Windows resources failed: {err}"));
}

/// Builds the `.rc` script: icon group 1 plus a VERSIONINFO block with the crate version.
fn resource_script(icon: &Path) -> String {
    let version = env!("CARGO_PKG_VERSION");
    let file_version =
        [env!("CARGO_PKG_VERSION_MAJOR"), env!("CARGO_PKG_VERSION_MINOR"), env!("CARGO_PKG_VERSION_PATCH"), "0"]
            .join(",");
    let icon = icon.display().to_string().replace('\\', "\\\\");
    format!(
        r#"1 ICON "{icon}"

1 VERSIONINFO
FILEVERSION {file_version}
PRODUCTVERSION {file_version}
FILEOS 0x40004
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "FileDescription", "RedShell"
      VALUE "FileVersion", "{version}"
      VALUE "OriginalFilename", "redshell.exe"
      VALUE "ProductName", "RedShell"
      VALUE "ProductVersion", "{version}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#
    )
}
