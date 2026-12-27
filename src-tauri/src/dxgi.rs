//! Whole-monitor screen capture with DXGI desktop duplication.
//!
//! Much faster than a GDI BitBlt of a 4K screen: the desktop image is copied
//! on the GPU and read back once. One long-lived thread owns the Direct3D
//! devices, which are made ahead of the first use. The duplication itself is
//! open only while a capture runs: an open one makes the desktop compositor
//! (dwm) process every screen update for it, even when nobody reads them.
//! Any failure falls back to GDI (`capture::grab`).

use crate::capture::{Region, Rgba};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, OnceLock};

struct Request {
    rects: Vec<Region>,
    reply: Sender<Vec<Option<Arc<Rgba>>>>,
}

static WORKER: OnceLock<Mutex<Sender<Request>>> = OnceLock::new();

/// How long after a capture the devices are made afresh (see `worker`).
const IDLE: std::time::Duration = std::time::Duration::from_secs(60);

/// Start the capture thread and make the devices ahead of the first use. No
/// duplication is opened.
pub fn warm_up() {
    let _ = worker();
}

/// Capture whole monitors (`rects` = their desktop rectangles). Each entry is
/// None where duplication could not provide that monitor.
pub fn grab_monitors(rects: &[Region]) -> Vec<Option<Arc<Rgba>>> {
    let (reply, answer) = channel();
    let sent = worker().lock().unwrap().send(Request {
        rects: rects.to_vec(),
        reply,
    });
    if sent.is_err() {
        return vec![None; rects.len()];
    }
    answer
        .recv_timeout(std::time::Duration::from_secs(2))
        .unwrap_or_else(|_| vec![None; rects.len()])
}

fn worker() -> &'static Mutex<Sender<Request>> {
    WORKER.get_or_init(|| {
        let (sender, requests) = channel::<Request>();
        std::thread::spawn(move || {
            use std::sync::mpsc::RecvTimeoutError;
            let mut outputs = imp::Outputs::open();
            let mut used = false;
            loop {
                match requests.recv_timeout(IDLE) {
                    Ok(request) => {
                        let images = outputs.grab(&request.rects);
                        let _ = request.reply.send(images);
                        used = true;
                    }
                    // Idle: give back the desktop copies (~33 MB a monitor,
                    // which the driver keeps even once released) by making the
                    // devices afresh.
                    Err(RecvTimeoutError::Timeout) if used => {
                        drop(std::mem::replace(&mut outputs, imp::Outputs::empty()));
                        outputs = imp::Outputs::open();
                        used = false;
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            }
        });
        Mutex::new(sender)
    })
}

#[cfg(windows)]
mod imp {
    use super::{Arc, Region, Rgba};
    use crate::logger;
    use windows::Win32::Foundation::HMODULE;
    use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
    use windows::Win32::Graphics::Direct3D11::{
        D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ,
        D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
        D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
    };
    use windows::Win32::Graphics::Dxgi::Common::{
        DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_MODE_ROTATION_IDENTITY, DXGI_MODE_ROTATION_UNSPECIFIED,
    };
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, DXGI_OUTDUPL_FRAME_INFO, IDXGIAdapter, IDXGIFactory1, IDXGIOutput1,
        IDXGIOutputDuplication, IDXGIResource,
    };
    use windows::core::Interface;

    struct Output {
        rect: Region,
        context: ID3D11DeviceContext,
        device: ID3D11Device,
        output: IDXGIOutput1,
    }

    pub struct Outputs {
        list: Vec<Output>,
    }

    impl Outputs {
        pub fn empty() -> Self {
            Self { list: Vec::new() }
        }

        pub fn open() -> Self {
            let started = std::time::Instant::now();
            let list = match open_all() {
                Ok(list) => list,
                Err(err) => {
                    logger::log(&format!("screen capture devices unavailable: {err}"));
                    Vec::new()
                }
            };
            logger::log(&format!(
                "screen capture ready for {} monitors in {}ms",
                list.len(),
                started.elapsed().as_millis()
            ));
            Self { list }
        }

        pub fn grab(&mut self, rects: &[Region]) -> Vec<Option<Arc<Rgba>>> {
            let images = self.grab_once(rects);
            if images.iter().all(Option::is_some) {
                return images;
            }
            // Monitors changed, or the device was lost (display mode change,
            // secure desktop): make them again once.
            *self = Self::open();
            self.grab_once(rects)
        }

        /// All duplications open together, so the wait for the compositor's
        /// next frame is shared; closed before the slower read-back.
        fn grab_once(&self, rects: &[Region]) -> Vec<Option<Arc<Rgba>>> {
            let started = std::time::Instant::now();
            let opened: Vec<_> = rects
                .iter()
                .map(|rect| {
                    let output = self.list.iter().find(|o| o.rect == *rect)?;
                    logged(output.duplicate()).map(|duplication| (output, duplication))
                })
                .collect();
            let copies: Vec<_> = opened
                .iter()
                .map(|entry| {
                    let (output, duplication) = entry.as_ref()?;
                    logged(unsafe { output.first_image(duplication) }).map(|c| (*output, c))
                })
                .collect();
            drop(opened);
            let closed = started.elapsed().as_millis();
            let images = copies
                .into_iter()
                .map(|copy| {
                    let (output, staging) = copy?;
                    logged(unsafe { output.read(&staging) }).map(Arc::new)
                })
                .collect();
            logger::log(&format!(
                "screen duplication closed after {closed}ms, read by {}ms",
                started.elapsed().as_millis()
            ));
            images
        }
    }

    fn logged<T>(result: Result<T, String>) -> Option<T> {
        result
            .map_err(|err| logger::log(&format!("screen duplication failed: {err}")))
            .ok()
    }

    fn open_all() -> windows::core::Result<Vec<Output>> {
        let mut list = Vec::new();
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
            let mut a = 0;
            while let Ok(adapter) = factory.EnumAdapters1(a) {
                a += 1;
                let mut device = None;
                let mut context = None;
                let adapter: IDXGIAdapter = adapter.cast()?;
                if D3D11CreateDevice(
                    &adapter,
                    D3D_DRIVER_TYPE_UNKNOWN,
                    HMODULE::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    Some(&mut context),
                )
                .is_err()
                {
                    continue;
                }
                let (Some(device), Some(context)) = (device, context) else {
                    continue;
                };
                let mut o = 0;
                while let Ok(output) = adapter.EnumOutputs(o) {
                    o += 1;
                    let desc = output.GetDesc()?;
                    if !desc.AttachedToDesktop.as_bool() {
                        continue;
                    }
                    // Rotated monitors come in sideways: leave them to GDI.
                    if desc.Rotation != DXGI_MODE_ROTATION_IDENTITY
                        && desc.Rotation != DXGI_MODE_ROTATION_UNSPECIFIED
                    {
                        continue;
                    }
                    let r = desc.DesktopCoordinates;
                    let output1: IDXGIOutput1 = output.cast()?;
                    list.push(Output {
                        rect: Region {
                            x: r.left,
                            y: r.top,
                            width: r.right - r.left,
                            height: r.bottom - r.top,
                        },
                        context: context.clone(),
                        device: device.clone(),
                        output: output1,
                    });
                }
            }
        }
        Ok(list)
    }

    impl Output {
        fn duplicate(&self) -> Result<IDXGIOutputDuplication, String> {
            unsafe { self.output.DuplicateOutput(&self.device) }.map_err(|err| err.to_string())
        }

        /// The first frame that carries a desktop image. A frame may bring
        /// only the pointer (no present time): its picture can be empty.
        unsafe fn first_image(
            &self,
            duplication: &IDXGIOutputDuplication,
        ) -> Result<ID3D11Texture2D, String> {
            for _ in 0..5 {
                let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
                let mut resource: Option<IDXGIResource> = None;
                unsafe {
                    duplication
                        .AcquireNextFrame(100, &mut info, &mut resource)
                        .map_err(|err| err.to_string())?;
                    let kept = (info.LastPresentTime != 0).then(|| self.keep(resource));
                    let _ = duplication.ReleaseFrame();
                    if let Some(kept) = kept {
                        return kept;
                    }
                }
            }
            Err("no desktop image".into())
        }

        /// Copy the desktop image into a CPU-readable texture.
        unsafe fn keep(&self, resource: Option<IDXGIResource>) -> Result<ID3D11Texture2D, String> {
            let e = |err: windows::core::Error| err.to_string();
            unsafe {
                let texture: ID3D11Texture2D =
                    resource.ok_or("no desktop image")?.cast().map_err(e)?;
                let mut desc = D3D11_TEXTURE2D_DESC::default();
                texture.GetDesc(&mut desc);
                if desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM {
                    return Err(format!("desktop format {:?}", desc.Format));
                }
                let staging_desc = D3D11_TEXTURE2D_DESC {
                    Width: desc.Width,
                    Height: desc.Height,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: desc.Format,
                    SampleDesc: desc.SampleDesc,
                    Usage: D3D11_USAGE_STAGING,
                    BindFlags: 0,
                    CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                    MiscFlags: 0,
                };
                let mut staging = None;
                self.device
                    .CreateTexture2D(&staging_desc, None, Some(&mut staging))
                    .map_err(e)?;
                let staging = staging.ok_or("no staging texture")?;
                self.context.CopyResource(&staging, &texture);
                // Submitted now: the duplication closes before the read.
                self.context.Flush();
                Ok(staging)
            }
        }

        /// Read the copied desktop image back as RGBA.
        unsafe fn read(&self, staging: &ID3D11Texture2D) -> Result<Rgba, String> {
            let e = |err: windows::core::Error| err.to_string();
            unsafe {
                let mut desc = D3D11_TEXTURE2D_DESC::default();
                staging.GetDesc(&mut desc);
                let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                self.context
                    .Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                    .map_err(e)?;
                let (w, h) = (desc.Width as usize, desc.Height as usize);
                let pitch = mapped.RowPitch as usize;
                let source = std::slice::from_raw_parts(mapped.pData as *const u8, pitch * h);
                let mut pixels = vec![0u8; w * h * 4];
                // BGRA rows (padded) -> RGBA, opaque; in bands, in parallel.
                let bands = 8;
                let rows_per = h.div_ceil(bands);
                std::thread::scope(|scope| {
                    for (band, out) in pixels.chunks_mut(rows_per * w * 4).enumerate() {
                        let first = band * rows_per;
                        scope.spawn(move || {
                            for (i, row) in out.chunks_exact_mut(w * 4).enumerate() {
                                let src = &source[(first + i) * pitch..][..w * 4];
                                for (d, s) in row
                                    .as_chunks_mut::<4>()
                                    .0
                                    .iter_mut()
                                    .zip(src.as_chunks::<4>().0)
                                {
                                    *d = [s[2], s[1], s[0], 255];
                                }
                            }
                        });
                    }
                });
                self.context.Unmap(staging, 0);
                Ok(Rgba {
                    width: w as u32,
                    height: h as u32,
                    pixels,
                })
            }
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::{Arc, Region, Rgba};

    pub struct Outputs;

    impl Outputs {
        pub fn empty() -> Self {
            Self
        }

        pub fn open() -> Self {
            Self
        }

        pub fn grab(&mut self, rects: &[Region]) -> Vec<Option<Arc<Rgba>>> {
            vec![None; rects.len()]
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use windows::Win32::Foundation::{LPARAM, RECT};
    use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, HDC, HMONITOR};
    use windows::core::BOOL;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn SetProcessDpiAwarenessContext(context: isize) -> isize;
    }

    unsafe extern "system" fn add(_: HMONITOR, _: HDC, r: *mut RECT, out: LPARAM) -> BOOL {
        unsafe { (*(out.0 as *mut Vec<RECT>)).push(*r) };
        BOOL::from(true)
    }

    /// Times real captures and compares each with GDI's picture of the same
    /// monitor. Needs a desktop: run by hand with --ignored --nocapture.
    #[test]
    #[ignore]
    fn captures_match_gdi() {
        let mut screens: Vec<RECT> = Vec::new();
        unsafe {
            SetProcessDpiAwarenessContext(-4); // per monitor, v2
            let out = LPARAM(&mut screens as *mut _ as isize);
            let _ = EnumDisplayMonitors(None, None, Some(add), out);
        }
        let rects: Vec<Region> = screens
            .iter()
            .map(|r| Region {
                x: r.left,
                y: r.top,
                width: r.right - r.left,
                height: r.bottom - r.top,
            })
            .collect();
        warm_up();
        std::thread::sleep(std::time::Duration::from_millis(1500));
        for round in 0..6 {
            let started = std::time::Instant::now();
            let images = grab_monitors(&rects);
            let ms = started.elapsed().as_millis();
            for (rect, image) in rects.iter().zip(images) {
                let image = image.expect("duplication failed");
                let gdi = crate::capture::grab(*rect).unwrap();
                assert_eq!((image.width, image.height), (gdi.width, gdi.height));
                let pairs = image.pixels.chunks_exact(4).zip(gdi.pixels.chunks_exact(4));
                let total = image.pixels.len() / 4;
                let same = pairs
                    .filter(|(a, b)| (0..3).all(|i| a[i].abs_diff(b[i]) <= 8))
                    .count();
                println!(
                    "round {round}: {ms}ms, monitor at {} same {:.1}%",
                    rect.x,
                    100.0 * same as f64 / total as f64
                );
                assert!(same * 10 > total * 7, "picture differs from GDI");
            }
            std::thread::sleep(std::time::Duration::from_millis(300));
        }
    }
}
