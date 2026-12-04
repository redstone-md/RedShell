//! Paste Image: hands a clipboard image to a program running on another
//! machine.
//!
//! AI agents (Claude Code, Codex, Gemini CLI) read images from the system
//! clipboard on their image-paste key, which an agent on an SSH host cannot
//! reach. For such panes the image is uploaded there and its path typed into
//! the prompt, which the agents take as an attachment. Local and WSL panes,
//! and clipboards holding text, get the key itself.

use std::io::Cursor;
use std::time::Duration;

use futures::future::{Either, select};
use gpui::{AppContext as _, ClipboardEntry, Context, Image, ImageFormat, Task};
use redshell_core::LaunchProfile;
use redshell_remote::{ImageType, MuxTarget, PastedImage, shell_join, upload_image};
use redshell_ui::ToastKind;

use super::{TerminalView, TerminalViewEvent};
use crate::state::AppState;

#[cfg(any(windows, test))]
#[path = "clipboard_dib.rs"]
mod clipboard_dib;

/// Uploads taking longer than this get a progress toast.
const SLOW_UPLOAD: Duration = Duration::from_secs(1);

/// The target to upload to: panes on an SSH host, while the setting is on.
/// Local programs read the clipboard themselves, and so do agents in WSL
/// (Claude Code reaches the Windows clipboard from there).
fn upload_target(enabled: bool, target: Option<MuxTarget>) -> Option<MuxTarget> {
    target.filter(|t| enabled && matches!(t, MuxTarget::Remote(_)))
}

/// The clipboard's image, when it holds one in a format the agents can be
/// given and no text (text goes to the program as the key itself).
fn clipboard_image(entries: &[ClipboardEntry]) -> Option<Image> {
    let mut image = None;
    for entry in entries {
        match entry {
            ClipboardEntry::Image(i) if i.format != ImageFormat::Svg => image = Some(i),
            ClipboardEntry::Image(_) => {}
            ClipboardEntry::String(_) => return None,
        }
    }
    image.cloned()
}

/// The image as a file the agents accept: BMP and TIFF become PNG.
fn encode(image: Image) -> anyhow::Result<PastedImage> {
    let kind = match image.format {
        ImageFormat::Png => ImageType::Png,
        ImageFormat::Jpeg => ImageType::Jpeg,
        ImageFormat::Gif => ImageType::Gif,
        ImageFormat::Webp => ImageType::Webp,
        ImageFormat::Bmp => return to_png(&image.bytes, image::ImageFormat::Bmp),
        ImageFormat::Tiff => return to_png(&image.bytes, image::ImageFormat::Tiff),
        ImageFormat::Svg => anyhow::bail!("SVG images can't be attached"),
    };
    Ok(PastedImage { kind, bytes: image.bytes })
}

fn to_png(bytes: &[u8], format: image::ImageFormat) -> anyhow::Result<PastedImage> {
    let mut png = Cursor::new(Vec::new());
    image::load_from_memory_with_format(bytes, format)?.write_to(&mut png, image::ImageFormat::Png)?;
    Ok(PastedImage { kind: ImageType::Png, bytes: png.into_inner() })
}

/// Starts uploading the clipboard image for the pane running `profile`, or
/// returns `None` to let the key through to the program.
pub(super) fn start(profile: &LaunchProfile, cx: &mut Context<TerminalView>) -> Option<Task<()>> {
    let state = cx.global::<AppState>();
    let located = MuxTarget::of_profile(profile, &state.settings.multiplexer, &state.ssh);
    let target = upload_target(state.settings.terminal.paste_image_upload, located)?;
    let image = match cx.read_from_clipboard() {
        Some(item) => clipboard_image(item.entries())?,
        // GPUI skips bitmap-only clipboards, which PrintScreen leaves.
        #[cfg(windows)]
        None => Image::from_bytes(ImageFormat::Bmp, clipboard_dib::read()?),
        #[cfg(not(windows))]
        None => return None,
    };
    let host = target.label();
    Some(cx.spawn(async move |view, cx| {
        let upload = cx.background_spawn(async move { upload_image(&target, &encode(image)?) });
        let slow = cx.background_executor().timer(SLOW_UPLOAD);
        let result = match select(upload, slow).await {
            Either::Left((result, _)) => result,
            Either::Right(((), upload)) => {
                let title = format!("Uploading the image to {host}…");
                let _ = view.update(cx, |_, cx| cx.emit(TerminalViewEvent::Toast(ToastKind::Info, title, None)));
                upload.await
            }
        };
        let _ = view.update(cx, |view, cx| {
            // This task is finishing: detaching (rather than dropping) it does not cancel it.
            if let Some(this_task) = view.image_upload.take() {
                this_task.detach();
            }
            match result {
                Ok(path) => view.paste(&format!("{} ", shell_join(&[path]))),
                Err(err) => {
                    let title = format!("Couldn't upload the image to {host}");
                    cx.emit(TerminalViewEvent::Toast(ToastKind::Error, title, Some(format!("{err:#}"))));
                }
            }
        });
    }))
}

#[cfg(test)]
mod tests {
    use redshell_core::settings::SshHost;
    use redshell_remote::{HostOrigin, SshProfile};

    use super::*;

    fn image(format: ImageFormat) -> ClipboardEntry {
        ClipboardEntry::Image(Image::from_bytes(format, vec![1, 2, 3]))
    }

    fn text() -> ClipboardEntry {
        ClipboardEntry::from("hello".to_owned())
    }

    #[test]
    fn uploads_only_for_ssh_panes_while_enabled() {
        let ssh = SshProfile {
            host: SshHost::default(),
            program: "ssh".into(),
            keep_alive_secs: 0,
            origin: HostOrigin::Alias,
            ..Default::default()
        };
        let remote = || Some(MuxTarget::Remote(Box::new(ssh.clone())));
        let wsl = || Some(MuxTarget::Wsl { distribution: None });
        assert!(upload_target(true, remote()).is_some());
        assert!(upload_target(true, wsl()).is_none());
        assert!(upload_target(false, remote()).is_none());
        assert!(upload_target(true, Some(MuxTarget::Local)).is_none());
        assert!(upload_target(true, None).is_none());
    }

    #[test]
    fn takes_an_image_only_without_text() {
        let pick = |entries: Vec<ClipboardEntry>| clipboard_image(&entries).map(|i| i.format);
        assert_eq!(pick(vec![image(ImageFormat::Png)]), Some(ImageFormat::Png));
        assert_eq!(pick(vec![image(ImageFormat::Tiff)]), Some(ImageFormat::Tiff));
        assert_eq!(pick(vec![text()]), None);
        assert_eq!(pick(vec![image(ImageFormat::Png), text()]), None);
        assert_eq!(pick(vec![image(ImageFormat::Svg)]), None);
        assert_eq!(pick(vec![]), None);
    }

    #[test]
    fn converts_bitmaps_to_png() {
        let mut bmp = Cursor::new(Vec::new());
        image::RgbImage::new(2, 2).write_to(&mut bmp, image::ImageFormat::Bmp).unwrap();
        let pasted = encode(Image::from_bytes(ImageFormat::Bmp, bmp.into_inner())).unwrap();
        assert_eq!(pasted.kind, ImageType::Png);
        assert_eq!(image::guess_format(&pasted.bytes).unwrap(), image::ImageFormat::Png);

        let jpeg = encode(Image::from_bytes(ImageFormat::Jpeg, vec![0xff, 0xd8])).unwrap();
        assert_eq!((jpeg.kind, jpeg.bytes), (ImageType::Jpeg, vec![0xff, 0xd8]));
    }
}
