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

/// Build `region` from monitor pictures (`rect` = where each sits on the
/// virtual desktop). Parts no monitor covers come out black.
pub fn compose(parts: &[(Region, &Rgba)], region: Region) -> Rgba {
    let (w, h) = (region.width.max(0) as usize, region.height.max(0) as usize);
    let mut pixels = vec![0u8; w * h * 4];
    for px in pixels.as_chunks_mut::<4>().0 {
        px[3] = 255;
    }
    for (rect, image) in parts {
        let left = region.x.max(rect.x);
        let right = (region.x + region.width).min(rect.x + rect.width);
        let top = region.y.max(rect.y);
        let bottom = (region.y + region.height).min(rect.y + rect.height);
        if right <= left || bottom <= top {
            continue;
        }
        let run = (right - left) as usize * 4;
        for y in top..bottom {
            let src = ((y - rect.y) as usize * image.width as usize + (left - rect.x) as usize) * 4;
            let dst = ((y - region.y) as usize * w + (left - region.x) as usize) * 4;
            pixels[dst..dst + run].copy_from_slice(&image.pixels[src..src + run]);
        }
    }
    Rgba {
        width: w as u32,
        height: h as u32,
        pixels,
    }
}

/// A JPEG for showing a picture on screen (not for translation): a few MB
/// instead of 33 MB of BMP for a 4K monitor, so the overlay loads it fast.
#[cfg(test)]
pub fn jpeg(image: &Rgba, quality: u8) -> Result<Vec<u8>, String> {
    jpeg_rows(image, 0, image.height, quality)
}

/// A JPEG of rows `top..top + rows` only (strips are encoded in parallel).
pub fn jpeg_rows(image: &Rgba, top: u32, rows: u32, quality: u8) -> Result<Vec<u8>, String> {
    let stride = image.width as usize * 4;
    let pixels = &image.pixels[top as usize * stride..(top + rows) as usize * stride];
    let mut out = Vec::with_capacity(pixels.len() / 8);
    let encoder = jpeg_encoder::Encoder::new(&mut out, quality);
    encoder
        .encode(
            pixels,
            image.width as u16,
            rows as u16,
            jpeg_encoder::ColorType::Rgba,
        )
        .map_err(|e| e.to_string())?;
    Ok(out)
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
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC,
        DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, ROP_CODE, ReleaseDC, SRCCOPY,
        SelectObject,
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
            // No CAPTUREBLT: with DWM the screen DC already holds every
            // window as composed, and the flag makes a 4K grab much slower.
            ROP_CODE(SRCCOPY.0),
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
    fn compose_joins_monitors_and_blacks_out_gaps() {
        // Two 1x1 monitors side by side: red at (0,0), green at (1,0).
        let red = Rgba {
            width: 1,
            height: 1,
            pixels: vec![255, 0, 0, 255],
        };
        let green = Rgba {
            width: 1,
            height: 1,
            pixels: vec![0, 255, 0, 255],
        };
        let at = |x| Region {
            x,
            y: 0,
            width: 1,
            height: 1,
        };
        let out = compose(
            &[(at(0), &red), (at(1), &green)],
            Region {
                x: 0,
                y: 0,
                width: 3,
                height: 1,
            },
        );
        assert_eq!(
            out.pixels,
            vec![255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 0, 255]
        );
        let file = jpeg(&out, 90).expect("jpeg");
        assert_eq!(&file[..2], &[0xFF, 0xD8]);
    }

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
