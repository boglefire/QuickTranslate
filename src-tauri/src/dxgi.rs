//! Whole-monitor screen capture with DXGI desktop duplication.
//!
//! Much faster than a GDI BitBlt of a 4K screen: the desktop image is copied
//! on the GPU and read back once. One long-lived thread owns the Direct3D
//! objects; the duplication stays open between selections, so a capture is
//! only a frame copy. When nothing changed since the last capture the kept
//! copy is reused. Any failure falls back to GDI (`capture::grab`).

use crate::capture::{Region, Rgba};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, OnceLock};

struct Request {
    rects: Vec<Region>,
    reply: Sender<Vec<Option<Arc<Rgba>>>>,
}

static WORKER: OnceLock<Mutex<Sender<Request>>> = OnceLock::new();

/// How long the desktop copies are kept after a capture.
const IDLE: std::time::Duration = std::time::Duration::from_secs(60);

/// Start the capture thread and open the duplications ahead of the first use.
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
                        let images = request
                            .rects
                            .iter()
                            .map(|rect| outputs.grab(*rect))
                            .collect();
                        let _ = request.reply.send(images);
                        used = true;
                    }
                    // Idle: give back the kept desktop copies (~33 MB a
                    // monitor, which the driver keeps even once released) by
                    // opening the duplications afresh, without copies.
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
        CreateDXGIFactory1, DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO, IDXGIAdapter,
        IDXGIFactory1, IDXGIOutput1, IDXGIOutputDuplication, IDXGIResource,
    };
    use windows::core::Interface;

    struct Output {
        rect: Region,
        context: ID3D11DeviceContext,
        device: ID3D11Device,
        duplication: IDXGIOutputDuplication,
        /// The last desktop image, in a CPU-readable texture reused for every
        /// capture: still the screen while no new frame came.
        cache: Option<ID3D11Texture2D>,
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
                    logger::log(&format!("screen duplication unavailable: {err}"));
                    Vec::new()
                }
            };
            logger::log(&format!(
                "screen duplication opened for {} monitors in {}ms",
                list.len(),
                started.elapsed().as_millis()
            ));
            Self { list }
        }

        pub fn grab(&mut self, rect: Region) -> Option<Arc<Rgba>> {
            for attempt in 0..2 {
                if let Some(output) = self.list.iter_mut().find(|o| o.rect == rect) {
                    match output.frame() {
                        Ok(image) => return Some(image),
                        Err(err) => {
                            logger::log(&format!("screen duplication failed: {err}"));
                        }
                    }
                }
                // Monitors changed, or the duplication was lost (display mode
                // change, secure desktop): open again once.
                if attempt == 0 {
                    *self = Self::open();
                }
            }
            None
        }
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
                    let Ok(duplication) = output1.DuplicateOutput(&device) else {
                        continue;
                    };
                    list.push(Output {
                        rect: Region {
                            x: r.left,
                            y: r.top,
                            width: r.right - r.left,
                            height: r.bottom - r.top,
                        },
                        context: context.clone(),
                        device: device.clone(),
                        duplication,
                        cache: None,
                    });
                }
            }
        }
        Ok(list)
    }

    impl Output {
        fn frame(&mut self) -> Result<Arc<Rgba>, String> {
            unsafe {
                let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
                let mut resource: Option<IDXGIResource> = None;
                // No wait when a picture is kept: no new frame means the
                // screen is unchanged. The first frame always comes at once.
                let wait = if self.cache.is_some() { 0 } else { 200 };
                match self
                    .duplication
                    .AcquireNextFrame(wait, &mut info, &mut resource)
                {
                    Ok(()) => {
                        let kept = self.keep(resource);
                        let _ = self.duplication.ReleaseFrame();
                        kept?;
                    }
                    Err(err) if err.code() == DXGI_ERROR_WAIT_TIMEOUT && self.cache.is_some() => {}
                    Err(err) => return Err(err.to_string()),
                }
                Ok(Arc::new(self.read()?))
            }
        }

        /// Copy the new desktop image into the readable cache texture.
        unsafe fn keep(&mut self, resource: Option<IDXGIResource>) -> Result<(), String> {
            let e = |err: windows::core::Error| err.to_string();
            unsafe {
                let texture: ID3D11Texture2D =
                    resource.ok_or("no desktop image")?.cast().map_err(e)?;
                let mut desc = D3D11_TEXTURE2D_DESC::default();
                texture.GetDesc(&mut desc);
                if desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM {
                    return Err(format!("desktop format {:?}", desc.Format));
                }
                let fits = self.cache.as_ref().is_some_and(|c| {
                    let mut d = D3D11_TEXTURE2D_DESC::default();
                    c.GetDesc(&mut d);
                    d.Width == desc.Width && d.Height == desc.Height
                });
                if !fits {
                    let cache_desc = D3D11_TEXTURE2D_DESC {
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
                    let mut cache = None;
                    self.device
                        .CreateTexture2D(&cache_desc, None, Some(&mut cache))
                        .map_err(e)?;
                    self.cache = cache;
                }
                let cache = self.cache.as_ref().ok_or("no cache texture")?;
                self.context.CopyResource(cache, &texture);
                Ok(())
            }
        }

        /// Read the cached desktop image back as RGBA.
        unsafe fn read(&mut self) -> Result<Rgba, String> {
            let e = |err: windows::core::Error| err.to_string();
            unsafe {
                let staging = self.cache.clone().ok_or("no desktop image yet")?;
                let mut desc = D3D11_TEXTURE2D_DESC::default();
                staging.GetDesc(&mut desc);
                let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                self.context
                    .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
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
                self.context.Unmap(&staging, 0);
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

        pub fn grab(&mut self, _rect: Region) -> Option<Arc<Rgba>> {
            None
        }
    }
}
