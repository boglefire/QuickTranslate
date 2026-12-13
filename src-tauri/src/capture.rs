//! Screen region capture and PNG encoding for image translation.
//!
//! Images always go to the AI model as images; nothing here reads text.

use base64::Engine as _;

/// A screen rectangle in physical (device) pixels, virtual-desktop coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Region {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Region {
    /// Rectangle spanned by two corner points, in any drag direction.
    pub fn from_corners(x1: i32, y1: i32, x2: i32, y2: i32) -> Self {
        Self {
            x: x1.min(x2),
            y: y1.min(y2),
            width: (x1 - x2).abs(),
            height: (y1 - y2).abs(),
        }
    }
}

/// RGBA pixels, row-major, no padding.
pub struct Rgba {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// A PNG ready to send, with a stable fingerprint for the result cache.
#[derive(Clone)]
pub struct PngImage {
    pub width: u32,
    pub height: u32,
    pub base64: String,
    pub fingerprint: u64,
}

pub fn encode(image: &Rgba) -> Result<PngImage, String> {
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, image.width, image.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        // Fast compression: this runs while the user waits.
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
        writer
            .write_image_data(&image.pixels)
            .map_err(|e| e.to_string())?;
    }
    Ok(PngImage {
        width: image.width,
        height: image.height,
        base64: base64::engine::general_purpose::STANDARD.encode(&bytes),
        fingerprint: fingerprint(&image.pixels, image.width, image.height),
    })
}

fn fingerprint(pixels: &[u8], width: u32, height: u32) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (width, height).hash(&mut hasher);
    pixels.hash(&mut hasher);
    hasher.finish()
}

/// Copy a screen region at its native resolution.
#[cfg(windows)]
pub fn grab(region: Region) -> Result<Rgba, String> {
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleBitmap,
        CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, ROP_CODE,
        ReleaseDC, SRCCOPY, SelectObject,
    };
    if region.width <= 0 || region.height <= 0 {
        return Err("empty region".into());
    }
    let (w, h) = (region.width, region.height);
    unsafe {
        let screen = GetDC(None);
        if screen.is_invalid() {
            return Err("GetDC failed".into());
        }
        let memory = CreateCompatibleDC(Some(screen));
        let bitmap = CreateCompatibleBitmap(screen, w, h);
        let previous = SelectObject(memory, bitmap.into());
        let copied = BitBlt(
            memory,
            0,
            0,
            w,
            h,
            Some(screen),
            region.x,
            region.y,
            ROP_CODE(SRCCOPY.0 | CAPTUREBLT.0),
        );
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                // Negative height: rows top to bottom.
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut pixels = vec![0u8; (w * h * 4) as usize];
        let lines = GetDIBits(
            memory,
            bitmap,
            0,
            h as u32,
            Some(pixels.as_mut_ptr() as *mut _),
            &mut info,
            DIB_RGB_COLORS,
        );
        SelectObject(memory, previous);
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(memory);
        ReleaseDC(None, screen);
        copied.map_err(|e| format!("BitBlt failed: {e}"))?;
        if lines != h {
            return Err(format!("GetDIBits returned {lines} of {h} lines"));
        }
        // BGRA -> RGBA, opaque.
        for px in pixels.as_chunks_mut::<4>().0 {
            px.swap(0, 2);
            px[3] = 255;
        }
        Ok(Rgba {
            width: w as u32,
            height: h as u32,
            pixels,
        })
    }
}

#[cfg(not(windows))]
pub fn grab(_region: Region) -> Result<Rgba, String> {
    Err("screen capture is only supported on Windows".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn region_from_any_drag_direction() {
        let a = Region::from_corners(10, 20, 110, 70);
        let b = Region::from_corners(110, 70, 10, 20);
        assert_eq!(a, b);
        assert_eq!(
            a,
            Region {
                x: 10,
                y: 20,
                width: 100,
                height: 50
            }
        );
    }

    #[test]
    fn encodes_png_and_fingerprints_by_content() {
        let red = Rgba {
            width: 2,
            height: 1,
            pixels: vec![255, 0, 0, 255, 255, 0, 0, 255],
        };
        let blue = Rgba {
            width: 2,
            height: 1,
            pixels: vec![0, 0, 255, 255, 0, 0, 255, 255],
        };
        let a = encode(&red).unwrap();
        assert!(a.base64.starts_with("iVBORw0KGgo"), "PNG signature");
        assert_eq!(a.fingerprint, encode(&red).unwrap().fingerprint);
        assert_ne!(a.fingerprint, encode(&blue).unwrap().fingerprint);
    }
}
