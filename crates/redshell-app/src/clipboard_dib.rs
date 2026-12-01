//! Bitmaps on the Windows clipboard.
//!
//! PrintScreen and many screenshot tools put only a device-independent
//! bitmap (`CF_DIBV5` / `CF_DIB`) on the clipboard, which GPUI does not
//! read. A DIB is a BMP file without its 14-byte file header, so adding that
//! header lets the `image` crate decode it.

/// Size of the BMP file header (`BITMAPFILEHEADER`).
const FILE_HEADER: usize = 14;
/// `BITMAPINFOHEADER`; larger headers (V4, V5) carry their colour masks inside.
const INFO_HEADER: usize = 40;
/// `BITMAPCOREHEADER` (OS/2): 16-bit sizes and 3-byte palette entries.
const CORE_HEADER: usize = 12;
const BI_BITFIELDS: u32 = 3;
const BI_ALPHABITFIELDS: u32 = 6;

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

/// A packed DIB (header, colour masks, palette, pixels) as a BMP file, or
/// `None` when the header is malformed.
pub fn dib_to_bmp(dib: &[u8]) -> Option<Vec<u8>> {
    let header = u32_at(dib, 0)? as usize;
    let (bit_count, compression, colors_used, palette_entry) = if header == CORE_HEADER {
        (u16_at(dib, 10)?, 0, 0, 3)
    } else if header >= INFO_HEADER {
        (u16_at(dib, 14)?, u32_at(dib, 16)?, u32_at(dib, 32)? as usize, 4)
    } else {
        return None;
    };
    // A plain info header is followed by the masks when bit fields are used.
    let masks = match compression {
        BI_BITFIELDS if header == INFO_HEADER => 12,
        BI_ALPHABITFIELDS if header == INFO_HEADER => 16,
        _ => 0,
    };
    let colors = match colors_used {
        0 if bit_count <= 8 => 1 << bit_count,
        n => n,
    };
    let pixels = header + masks + colors.checked_mul(palette_entry)?;
    if pixels > dib.len() {
        return None;
    }
    let mut bmp = Vec::with_capacity(FILE_HEADER + dib.len());
    bmp.extend_from_slice(b"BM");
    bmp.extend_from_slice(&u32::try_from(FILE_HEADER + dib.len()).ok()?.to_le_bytes());
    bmp.extend_from_slice(&[0; 4]);
    bmp.extend_from_slice(&u32::try_from(FILE_HEADER + pixels).ok()?.to_le_bytes());
    bmp.extend_from_slice(dib);
    Some(bmp)
}

/// The clipboard's bitmap (`CF_DIBV5`, else `CF_DIB`) as a BMP file.
#[cfg(windows)]
pub fn read() -> Option<Vec<u8>> {
    use windows::Win32::Foundation::HGLOBAL;
    use windows::Win32::System::DataExchange::{
        CloseClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    };
    use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
    use windows::Win32::System::Ole::{CF_DIB, CF_DIBV5};

    // SAFETY: the clipboard is open while its data handle is used, and the
    // locked memory is copied before it is unlocked.
    unsafe {
        OpenClipboard(None).ok()?;
        let dib = [CF_DIBV5, CF_DIB].into_iter().find_map(|format| {
            let format = u32::from(format.0);
            IsClipboardFormatAvailable(format).ok()?;
            let memory = HGLOBAL(GetClipboardData(format).ok()?.0);
            let data = GlobalLock(memory);
            if data.is_null() {
                return None;
            }
            let dib = std::slice::from_raw_parts(data.cast::<u8>(), GlobalSize(memory)).to_vec();
            let _ = GlobalUnlock(memory);
            Some(dib)
        });
        let _ = CloseClipboard();
        dib_to_bmp(&dib?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A DIB with `header` bytes of header whose leading fields are set.
    fn dib(header: u32, width: i32, height: i32, bits: u16, compression: u32, colors_used: u32) -> Vec<u8> {
        let mut d = Vec::new();
        d.extend_from_slice(&header.to_le_bytes());
        d.extend_from_slice(&width.to_le_bytes());
        d.extend_from_slice(&height.to_le_bytes());
        d.extend_from_slice(&1u16.to_le_bytes());
        d.extend_from_slice(&bits.to_le_bytes());
        d.extend_from_slice(&compression.to_le_bytes());
        d.extend_from_slice(&[0; 12]); // image size, resolution
        d.extend_from_slice(&colors_used.to_le_bytes());
        d.extend_from_slice(&[0; 4]); // important colours
        d.resize(header as usize, 0);
        d
    }

    fn masks(d: &mut [u8], at: usize, masks: &[u32]) {
        for (i, mask) in masks.iter().enumerate() {
            d[at + i * 4..at + i * 4 + 4].copy_from_slice(&mask.to_le_bytes());
        }
    }

    fn decode(dib: &[u8]) -> image::RgbaImage {
        image::load_from_memory_with_format(&dib_to_bmp(dib).unwrap(), image::ImageFormat::Bmp).unwrap().to_rgba8()
    }

    const RED: [u8; 4] = [255, 0, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];

    /// 2×2 BGRA pixels: red row first in memory, then blue.
    fn bgra_rows(d: &mut Vec<u8>) {
        d.extend_from_slice(&[0, 0, 255, 255, 0, 0, 255, 255, 255, 0, 0, 255, 255, 0, 0, 255]);
    }

    #[test]
    fn v5_bitfields_screenshots_both_row_orders() {
        for (height, top) in [(-2, RED), (2, BLUE)] {
            let mut d = dib(124, 2, height, 32, BI_BITFIELDS, 0);
            masks(&mut d, 40, &[0x00ff_0000, 0x0000_ff00, 0x0000_00ff, 0xff00_0000]);
            bgra_rows(&mut d);
            let image = decode(&d);
            assert_eq!(image.get_pixel(0, 0).0, top, "height {height}");
            assert_eq!(image.dimensions(), (2, 2));
        }
    }

    #[test]
    fn info_header_bitfields_skip_the_masks() {
        let mut d = dib(40, 2, -2, 32, BI_BITFIELDS, 0);
        d.extend_from_slice(&[0; 12]);
        masks(&mut d, 40, &[0x00ff_0000, 0x0000_ff00, 0x0000_00ff]);
        bgra_rows(&mut d);
        assert_eq!(&dib_to_bmp(&d).unwrap()[10..14], &(14u32 + 52).to_le_bytes());
        assert_eq!(decode(&d).get_pixel(1, 1).0, BLUE);
    }

    #[test]
    fn rgb24_rows_are_padded() {
        let mut d = dib(40, 1, 2, 24, 0, 0);
        // Bottom-up: the last row in the image comes first. 3 bytes + 1 pad each.
        d.extend_from_slice(&[255, 0, 0, 0, 0, 0, 255, 0]);
        let image = decode(&d);
        assert_eq!(image.get_pixel(0, 0).0, RED);
        assert_eq!(image.get_pixel(0, 1).0, BLUE);
    }

    #[test]
    fn palette_images_skip_the_palette() {
        let mut d = dib(40, 2, -1, 8, 0, 2);
        d.extend_from_slice(&[255, 0, 0, 0, 0, 0, 255, 0]); // blue, red (BGRx)
        d.extend_from_slice(&[1, 0, 0, 0]);
        assert_eq!(&dib_to_bmp(&d).unwrap()[10..14], &(14u32 + 40 + 8).to_le_bytes());
        let image = decode(&d);
        assert_eq!((image.get_pixel(0, 0).0, image.get_pixel(1, 0).0), (RED, BLUE));
    }

    #[test]
    fn rejects_truncated_headers() {
        assert_eq!(dib_to_bmp(&[]), None);
        assert_eq!(dib_to_bmp(&dib(40, 1, 1, 8, 0, 0)), None, "the 256-colour palette is missing");
        assert_eq!(dib_to_bmp(&20u32.to_le_bytes()), None);
    }
}
