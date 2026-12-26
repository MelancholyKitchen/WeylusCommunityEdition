use crate::capturable::{Capturable, Geometry, Recorder};
use std::error::Error;
use std::mem::zeroed;
use std::ptr;
use std::slice;
use std::time::{Duration, Instant};
use tracing::{debug, info, warn};
use winapi::um::d3dcommon::{D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_9_1};
use winapi::shared::dxgiformat::{
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_B8G8R8X8_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT,
    DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB,
};
use winapi::shared::dxgi1_2::{
    DXGI_OUTDUPL_FRAME_INFO, IDXGIOutput1, IDXGIOutputDuplication,
};
use winapi::shared::dxgi::{
    CreateDXGIFactory1, IDXGIAdapter, IDXGIAdapter1, IDXGIFactory1, IDXGISurface, IID_IDXGIFactory1,
    DXGI_MAP_READ, DXGI_MAPPED_RECT, DXGI_OUTPUT_DESC,
};
use winapi::shared::windef::RECT;
use winapi::shared::winerror::*;
use winapi::um::d3d11::*;
use winapi::um::unknwnbase::IUnknown;
use wio::com::ComPtr;

const WIDE_COLOUR_BYTES_PER_PIXEL: usize = 8;
const CAPTURE_TIMEOUT_MS: u32 = 30;
const INITIAL_OPEN_ATTEMPTS: u32 = 16;
const RECOVERY_OPEN_ATTEMPTS: u32 = 8;
const OPEN_RETRY_DELAY: Duration = Duration::from_millis(200);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DxgiErrorKind {
    Timeout,
    Transient,
}

#[derive(Debug)]
pub struct DxgiCaptureError {
    message: String,
    kind: DxgiErrorKind,
}

impl DxgiCaptureError {
    fn timeout(message: String) -> Self {
        Self {
            message,
            kind: DxgiErrorKind::Timeout,
        }
    }

    fn transient(message: String) -> Self {
        Self {
            message,
            kind: DxgiErrorKind::Transient,
        }
    }
}

impl std::fmt::Display for DxgiCaptureError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl Error for DxgiCaptureError {}

pub fn is_dxgi_timeout_error(err: &(dyn Error + 'static)) -> bool {
    err.downcast_ref::<DxgiCaptureError>()
        .map(|e| e.kind == DxgiErrorKind::Timeout)
        .unwrap_or(false)
}

struct FrameReleaseGuard {
    duplication: *mut IDXGIOutputDuplication,
    active: bool,
}

impl FrameReleaseGuard {
    fn release(mut self) {
        self.release_inner();
    }

    fn release_inner(&mut self) {
        if self.active && !self.duplication.is_null() {
            unsafe {
                (*self.duplication).ReleaseFrame();
            }
            self.active = false;
        }
    }
}

impl Drop for FrameReleaseGuard {
    fn drop(&mut self) {
        self.release_inner();
    }
}

struct MapGuard {
    surface: *mut IDXGISurface,
    active: bool,
}

impl Drop for MapGuard {
    fn drop(&mut self) {
        if self.active && !self.surface.is_null() {
            unsafe {
                (*self.surface).Unmap();
            }
        }
    }
}

struct DuplicationContext {
    device: ComPtr<ID3D11Device>,
    context: ComPtr<ID3D11DeviceContext>,
    duplication: ComPtr<IDXGIOutputDuplication>,
}

fn utf16_name_lossy(name: &[u16]) -> String {
    let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
    String::from_utf16_lossy(&name[..end])
}

fn create_dxgi_factory_1() -> Result<ComPtr<IDXGIFactory1>, String> {
    unsafe {
        let mut factory = ptr::null_mut();
        let hr = CreateDXGIFactory1(&IID_IDXGIFactory1, &mut factory);
        if hr < 0 || factory.is_null() {
            Err(format!("CreateDXGIFactory1 failed: HRESULT 0x{:08x}", hr as u32))
        } else {
            Ok(ComPtr::from_raw(factory as *mut IDXGIFactory1))
        }
    }
}

fn create_d3d11_device(adapter: &ComPtr<IDXGIAdapter1>) -> Result<(ComPtr<ID3D11Device>, ComPtr<ID3D11DeviceContext>), String> {
    unsafe {
        let mut device = ptr::null_mut();
        let mut context = ptr::null_mut();
        let mut feature_level = D3D_FEATURE_LEVEL_9_1;
        let base_adapter = adapter.clone().up::<IDXGIAdapter>();
        let hr = D3D11CreateDevice(
            base_adapter.as_raw(),
            D3D_DRIVER_TYPE_UNKNOWN,
            ptr::null_mut(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            ptr::null(),
            0,
            D3D11_SDK_VERSION,
            &mut device,
            &mut feature_level,
            &mut context,
        );
        if hr < 0 || device.is_null() || context.is_null() {
            Err(format!("D3D11CreateDevice failed: HRESULT 0x{:08x}", hr as u32))
        } else {
            Ok((ComPtr::from_raw(device), ComPtr::from_raw(context)))
        }
    }
}

fn rects_equal(a: &RECT, b: &RECT) -> bool {
    a.left == b.left && a.top == b.top && a.right == b.right && a.bottom == b.bottom
}

fn open_duplication_once(
    target_monitor: isize,
    fallback_rect: &RECT,
    device_name_hint: &str,
) -> Result<(DuplicationContext, isize), String> {
    unsafe {
        let factory = create_dxgi_factory_1()?;
        for adapter_index in 0.. {
            let mut adapter_raw = ptr::null_mut();
            let hr = factory.EnumAdapters1(adapter_index, &mut adapter_raw);
            if hr == DXGI_ERROR_NOT_FOUND || adapter_raw.is_null() {
                break;
            }
            if hr < 0 {
                continue;
            }
            let adapter = ComPtr::from_raw(adapter_raw as *mut IDXGIAdapter1);

            let mut candidates = Vec::new();
            for output_index in 0.. {
                let mut output_raw = ptr::null_mut();
                if (*adapter).EnumOutputs(output_index, &mut output_raw) < 0 || output_raw.is_null() {
                    break;
                }
                let mut desc: DXGI_OUTPUT_DESC = zeroed();
                if (*output_raw).GetDesc(&mut desc) < 0 || desc.AttachedToDesktop == 0 {
                    (*output_raw).Release();
                    continue;
                }
                let output_base = ComPtr::from_raw(output_raw);
                match output_base.cast::<IDXGIOutput1>() {
                    Ok(output1) => candidates.push((output1, desc)),
                    Err(_) => {
                        // Release the original IDXGIOutput reference owned by output_base.
                        drop(output_base);
                    }
                }
            }

            let mut chosen: Option<usize> = None;
            for (i, (_, desc)) in candidates.iter().enumerate() {
                if desc.Monitor as isize == target_monitor && target_monitor != 0 {
                    chosen = Some(i);
                    break;
                }
            }
            if chosen.is_none() {
                for (i, (_, desc)) in candidates.iter().enumerate() {
                    if rects_equal(&desc.DesktopCoordinates, fallback_rect)
                        || utf16_name_lossy(&desc.DeviceName) == device_name_hint
                    {
                        chosen = Some(i);
                        break;
                    }
                }
            }
            let Some(idx) = chosen else { continue };
            let (output1, desc) = candidates.swap_remove(idx);
            let (device, context) = create_d3d11_device(&adapter)?;
            let device_unk = device.clone().up::<IUnknown>();
            let mut duplication_raw = ptr::null_mut();
            let hr = output1.DuplicateOutput(device_unk.as_raw(), &mut duplication_raw);
            if hr < 0 || duplication_raw.is_null() {
                return Err(format!(
                    "DuplicateOutput on {} failed: HRESULT 0x{:08x}",
                    utf16_name_lossy(&desc.DeviceName),
                    hr as u32
                ));
            }
            let duplication = ComPtr::from_raw(duplication_raw);
            info!(
                "DXGI duplication opened on monitor {}",
                utf16_name_lossy(&desc.DeviceName)
            );
            return Ok((
                DuplicationContext {
                    device,
                    context,
                    duplication,
                },
                desc.Monitor as isize,
            ));
        }
        Err("Target monitor not found among attached DXGI outputs".into())
    }
}

fn open_duplication_with_retry(
    target_monitor: isize,
    fallback_rect: &RECT,
    device_name_hint: &str,
    attempts: u32,
) -> Result<(DuplicationContext, isize), String> {
    for attempt in 1..=attempts {
        match open_duplication_once(target_monitor, fallback_rect, device_name_hint) {
            Ok(ctx) => return Ok(ctx),
            Err(err) if attempt < attempts => {
                debug!("DXGI open attempt {}/{} failed: {} (retrying)", attempt, attempts, err);
                std::thread::sleep(OPEN_RETRY_DELAY);
            }
            Err(err) => {
                warn!("DXGI open failed after {} attempts: {}", attempts, err);
                return Err(err);
            }
        }
    }
    Err("DXGI open exhausted attempts".into())
}

fn half_to_f32(h: u16) -> f32 {
    let sign = (h >> 15) & 1;
    let exponent = (h >> 10) & 0x1f;
    let mantissa = (h & 0x03ff) as f32;
    let value = match exponent {
        0 => mantissa * 2f32.powi(-24),
        0x1f => {
            if mantissa == 0.0 {
                f32::INFINITY
            } else {
                f32::NAN
            }
        }
        e => (1.0 + mantissa / 1024.0) * 2f32.powi(e as i32 - 15),
    };
    if sign == 1 {
        -value
    } else {
        value
    }
}

fn linear_to_srgb_u8(value: f32) -> u8 {
    if value.is_nan() {
        return 0;
    }
    let value = value.clamp(0.0, 1.0);
    let srgb = if value <= 0.003_130_8 {
        12.92 * value
    } else {
        1.055 * value.powf(1.0 / 2.4) - 0.055
    };
    (srgb * 255.0 + 0.5) as u8
}

fn wide_colour_to_srgb_lut() -> Vec<u8> {
    (0..=u16::MAX)
        .map(|h| linear_to_srgb_u8(half_to_f32(h)))
        .collect()
}

fn convert_scrgb_frame(
    source: &[u8],
    width: usize,
    height: usize,
    stride: usize,
    srgb_lut: &[u8],
    converted: &mut Vec<u8>,
) {
    converted.resize(width * height * 4, 0);
    for (y, row) in source.chunks_exact(stride).take(height).enumerate() {
        let dst_row = &mut converted[y * width * 4..(y + 1) * width * 4];
        for (pixel, out) in row[..width * WIDE_COLOUR_BYTES_PER_PIXEL]
            .chunks_exact(WIDE_COLOUR_BYTES_PER_PIXEL)
            .zip(dst_row.chunks_exact_mut(4))
        {
            let r = u16::from_le_bytes([pixel[0], pixel[1]]) as usize;
            let g = u16::from_le_bytes([pixel[2], pixel[3]]) as usize;
            let b = u16::from_le_bytes([pixel[4], pixel[5]]) as usize;
            out[0] = srgb_lut[b];
            out[1] = srgb_lut[g];
            out[2] = srgb_lut[r];
            out[3] = 255;
        }
    }
}

fn convert_rgba8_rows(
    source: &[u8],
    width: usize,
    height: usize,
    stride: usize,
    dst: &mut Vec<u8>,
) {
    let row_bytes = width * 4;
    dst.resize(row_bytes * height, 0);
    for (y, row) in source.chunks_exact(stride).take(height).enumerate() {
        let dst_row = &mut dst[y * row_bytes..(y + 1) * row_bytes];
        for (pixel, out) in row[..row_bytes].chunks_exact(4).zip(dst_row.chunks_exact_mut(4)) {
            out[0] = pixel[2];
            out[1] = pixel[1];
            out[2] = pixel[0];
            out[3] = 255;
        }
    }
}

fn copy_packed_bgra_rows(
    source: &[u8],
    width: usize,
    height: usize,
    stride: usize,
    dst: &mut Vec<u8>,
) {
    let row_bytes = width * 4;
    dst.resize(row_bytes * height, 0);
    if stride == row_bytes {
        dst.copy_from_slice(&source[..row_bytes * height]);
    } else {
        for (y, row) in source.chunks_exact(stride).take(height).enumerate() {
            dst[y * row_bytes..(y + 1) * row_bytes].copy_from_slice(&row[..row_bytes]);
        }
    }
}

#[derive(Clone)]
pub struct WinDxgiCapturable {
    monitor: isize,
    name: String,
    screen: RECT,
    virtual_screen: RECT,
}

impl WinDxgiCapturable {
    pub fn new(monitor: isize, name: String, screen: RECT, virtual_screen: RECT) -> Self {
        Self {
            monitor,
            name,
            screen,
            virtual_screen,
        }
    }
}

impl Capturable for WinDxgiCapturable {
    fn name(&self) -> String {
        format!("Desktop {} (DXGI)", self.name)
    }

    fn geometry(&self) -> Result<Geometry, Box<dyn Error>> {
        Ok(Geometry::VirtualScreen(
            self.screen.left - self.virtual_screen.left,
            self.screen.top - self.virtual_screen.top,
            (self.screen.right - self.screen.left) as u32,
            (self.screen.bottom - self.screen.top) as u32,
            self.screen.left,
            self.screen.top,
        ))
    }

    fn before_input(&mut self) -> Result<(), Box<dyn Error>> {
        Ok(())
    }

    fn recorder(&self, _capture_cursor: bool) -> Result<Box<dyn Recorder>, Box<dyn Error>> {
        Ok(Box::new(WinDxgiRecorder::new(self)?))
    }
}

pub struct WinDxgiRecorder {
    monitor: isize,
    fallback_rect: RECT,
    device_name: String,
    ctx: DuplicationContext,
    staging: Option<ComPtr<ID3D11Texture2D>>,
    frame_bytes: Vec<u8>,
    srgb_lut: Vec<u8>,
    next_recovery: Instant,
    consecutive_non_timeout_errors: u32,
    last_format: u32,
}

impl WinDxgiRecorder {
    fn new(cap: &WinDxgiCapturable) -> Result<Self, Box<dyn Error>> {
        let (ctx, actual_monitor) = open_duplication_with_retry(
            cap.monitor,
            &cap.screen,
            &cap.name,
            INITIAL_OPEN_ATTEMPTS,
        )
        .map_err(|e| Box::new(DxgiCaptureError::transient(e)) as Box<dyn Error>)?;
        Ok(Self {
            monitor: actual_monitor,
            fallback_rect: cap.screen,
            device_name: cap.name.clone(),
            ctx,
            staging: None,
            frame_bytes: Vec::new(),
            srgb_lut: wide_colour_to_srgb_lut(),
            next_recovery: Instant::now(),
            consecutive_non_timeout_errors: 0,
            last_format: u32::MAX,
        })
    }

    fn recover(&mut self, cooldown_ms: u64) -> Result<(), String> {
        self.staging = None;
        let (ctx, monitor) = open_duplication_with_retry(
            self.monitor,
            &self.fallback_rect,
            &self.device_name,
            RECOVERY_OPEN_ATTEMPTS,
        )?;
        self.ctx = ctx;
        self.monitor = monitor;
        self.consecutive_non_timeout_errors = 0;
        self.next_recovery = Instant::now() + Duration::from_millis(cooldown_ms);
        info!("DXGI capture session recovered successfully");
        Ok(())
    }

    fn try_recover(&mut self, reason: &str) -> Result<(), String> {
        if Instant::now() < self.next_recovery {
            return Err(format!("DXGI recovery throttled ({})", reason));
        }
        match self.recover(750) {
            Ok(()) => Ok(()),
            Err(err) => {
                self.next_recovery = Instant::now() + Duration::from_millis(2000);
                warn!("DXGI recovery failed after {}: {}", reason, err);
                Err(err)
            }
        }
    }

    fn ensure_staging(&mut self, texture_desc: &D3D11_TEXTURE2D_DESC) -> Result<(), Box<dyn Error>> {
        let needed = match &self.staging {
            Some(existing) => {
                let mut existing_desc: D3D11_TEXTURE2D_DESC = unsafe { zeroed() };
                unsafe { existing.GetDesc(&mut existing_desc) };
                existing_desc.Width != texture_desc.Width
                    || existing_desc.Height != texture_desc.Height
                    || existing_desc.Format != texture_desc.Format
            }
            None => true,
        };
        if needed {
            let mut desc = *texture_desc;
            desc.Usage = D3D11_USAGE_STAGING;
            desc.BindFlags = 0;
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
            desc.MiscFlags = 0;
            let mut staging_raw = ptr::null_mut();
            let hr = unsafe { self.ctx.device.CreateTexture2D(&desc, ptr::null(), &mut staging_raw) };
            if hr < 0 || staging_raw.is_null() {
                return Err(Box::new(DxgiCaptureError::transient(format!(
                    "CreateTexture2D staging failed: HRESULT 0x{:08x}",
                    hr as u32
                ))));
            }
            self.staging = Some(unsafe { ComPtr::from_raw(staging_raw) });
        }
        Ok(())
    }
}

impl Recorder for WinDxgiRecorder {
    fn capture(&mut self) -> Result<crate::video::PixelProvider<'_>, Box<dyn Error>> {
        unsafe {
            let mut frame_info: DXGI_OUTDUPL_FRAME_INFO = zeroed();
            let mut resource_raw = ptr::null_mut();
            let dup_raw = self.ctx.duplication.as_raw();
            let hr = (*dup_raw).AcquireNextFrame(CAPTURE_TIMEOUT_MS, &mut frame_info, &mut resource_raw);
            if hr == DXGI_ERROR_WAIT_TIMEOUT {
                return Err(Box::new(DxgiCaptureError::timeout(
                    "DXGI AcquireNextFrame timed out (idle screen)".into(),
                )));
            }
            if hr == DXGI_ERROR_ACCESS_LOST
                || hr == DXGI_ERROR_MODE_CHANGE_IN_PROGRESS
                || hr == DXGI_ERROR_INVALID_CALL
            {
                let reason = format!("HRESULT 0x{:08x}", hr as u32);
                match self.try_recover(&reason) {
                    Ok(()) => {
                        return Err(Box::new(DxgiCaptureError::timeout(
                            "DXGI output recreated after mode/access change".into(),
                        )))
                    }
                    Err(err) => return Err(Box::new(DxgiCaptureError::transient(err))),
                }
            }
            if hr < 0 {
                self.consecutive_non_timeout_errors += 1;
                if hr == E_ACCESSDENIED || hr == DXGI_ERROR_ACCESS_DENIED {
                    if self.consecutive_non_timeout_errors >= 8 {
                        self.consecutive_non_timeout_errors = 0;
                        let _ = self.try_recover("access denied repeated");
                    }
                    return Err(Box::new(DxgiCaptureError::transient(
                        "DXGI access denied (protected/fullscreen desktop?)".into(),
                    )));
                }
                if self.consecutive_non_timeout_errors >= 4
                    || hr == DXGI_ERROR_DEVICE_REMOVED
                    || hr == DXGI_ERROR_DEVICE_RESET
                {
                    self.consecutive_non_timeout_errors = 0;
                    let _ = self.try_recover(&format!("HRESULT 0x{:08x}", hr as u32));
                }
                return Err(Box::new(DxgiCaptureError::transient(format!(
                    "DXGI AcquireNextFrame failed: HRESULT 0x{:08x}",
                    hr as u32
                ))));
            }
            if resource_raw.is_null() {
                return Err(Box::new(DxgiCaptureError::transient(
                    "DXGI returned null frame resource".into(),
                )));
            }

            // From here every early return releases the acquired frame exactly once via RAII.
            let frame_guard = FrameReleaseGuard {
                duplication: dup_raw,
                active: true,
            };
            let resource = ComPtr::from_raw(resource_raw);
            let frame_tex = resource
                .cast::<ID3D11Texture2D>()
                .map_err(|e| DxgiCaptureError::transient(format!("Frame is not a D3D11 texture: {e}")))?;
            let mut texture_desc: D3D11_TEXTURE2D_DESC = zeroed();
            frame_tex.GetDesc(&mut texture_desc);
            self.ensure_staging(&texture_desc)?;

            let staging_tex = self.staging.as_ref().unwrap().clone();
            let staging_res = staging_tex.clone().up::<ID3D11Resource>();
            let frame_res = frame_tex.clone().up::<ID3D11Resource>();
            self.ctx
                .context
                .CopyResource(staging_res.as_raw(), frame_res.as_raw());
            // Frame contents are now in our staging texture; release desktop frame before mapping.
            frame_guard.release();

            let width = texture_desc.Width as usize;
            let height = texture_desc.Height as usize;
            if width == 0 || height == 0 {
                return Err(Box::new(DxgiCaptureError::transient("Zero-size DXGI frame".into())));
            }

            let format = texture_desc.Format;
            let bpp = if format == DXGI_FORMAT_R16G16B16A16_FLOAT {
                WIDE_COLOUR_BYTES_PER_PIXEL
            } else {
                4
            };
            let min_stride = width * bpp;

            let surface: ComPtr<IDXGISurface> = staging_tex
                .cast::<IDXGISurface>()
                .map_err(|e| DxgiCaptureError::transient(format!("Staging is not a DXGI surface: {e}")))?;
            let mut mapped: DXGI_MAPPED_RECT = zeroed();
            let hr = surface.Map(&mut mapped, DXGI_MAP_READ as u32);
            if hr < 0 || mapped.pBits.is_null() {
                return Err(Box::new(DxgiCaptureError::transient(format!(
                    "Map staging failed: HRESULT 0x{:08x}",
                    hr as u32
                ))));
            }
            let map_guard = MapGuard {
                surface: surface.as_raw(),
                active: true,
            };
            let stride = mapped.Pitch as usize;
            if stride < min_stride || stride.checked_mul(height).is_none() {
                return Err(Box::new(DxgiCaptureError::transient(format!(
                    "Invalid mapped stride {} for {}x{} (min {})",
                    stride, width, height, min_stride
                ))));
            }
            let total_bytes = stride * height;
            let source = slice::from_raw_parts(mapped.pBits as *const u8, total_bytes);

            if format == DXGI_FORMAT_R16G16B16A16_FLOAT {
                convert_scrgb_frame(source, width, height, stride, &self.srgb_lut, &mut self.frame_bytes);
            } else if format == DXGI_FORMAT_R8G8B8A8_UNORM || format == DXGI_FORMAT_R8G8B8A8_UNORM_SRGB {
                convert_rgba8_rows(source, width, height, stride, &mut self.frame_bytes);
            } else if format == DXGI_FORMAT_B8G8R8A8_UNORM || format == DXGI_FORMAT_B8G8R8X8_UNORM {
                copy_packed_bgra_rows(source, width, height, stride, &mut self.frame_bytes);
            } else {
                return Err(Box::new(DxgiCaptureError::transient(format!(
                    "Unsupported DXGI format {}",
                    format
                ))));
            }

            drop(map_guard);
            self.consecutive_non_timeout_errors = 0;
            if self.last_format != format {
                info!(
                    "DXGI capturing {}x{} format={} (converted to tight BGRA8, rotation={})",
                    width, height, format, self.fallback_rect.right
                );
                self.last_format = format;
            }
            Ok(crate::video::PixelProvider::BGR0(
                width,
                height,
                &self.frame_bytes,
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_floats_are_decoded() {
        assert_eq!(half_to_f32(0x0000), 0.0);
        assert_eq!(half_to_f32(0x3c00), 1.0);
        assert_eq!(half_to_f32(0xbc00), -1.0);
        assert_eq!(half_to_f32(0x3800), 0.5);
        assert_eq!(half_to_f32(0x3400), 0.25);
        assert!((half_to_f32(0x0001) - 5.960_464_5e-8).abs() < 1e-12);
        assert!(half_to_f32(0x7c00).is_infinite());
        assert!(half_to_f32(0x7e00).is_nan());
    }

    #[test]
    fn linear_values_become_srgb() {
        assert_eq!(linear_to_srgb_u8(0.0), 0);
        assert_eq!(linear_to_srgb_u8(1.0), 255);
        assert_eq!(linear_to_srgb_u8(2.0), 255);
        assert_eq!(linear_to_srgb_u8(-1.0), 0);
        assert_eq!(linear_to_srgb_u8(0.18), 118);
        assert_eq!(linear_to_srgb_u8(0.25), 137);
        assert_eq!(linear_to_srgb_u8(0.5), 188);
    }

    #[test]
    fn wide_colour_conversion_respects_row_pitch() {
        let lut = wide_colour_to_srgb_lut();
        // 1 pixel row + 4 bytes row padding (12 bytes stride), 2 rows.
        let mut src = vec![0u8; 24];
        // Row 0: one pixel (R=1,G=0,B=0) at bytes 0..8, padding 8..12.
        src[0..2].copy_from_slice(&0x3c00u16.to_le_bytes());
        // Row 1: one pixel (R=0,G=0,B=1) at bytes 12..20, blue half at bytes 16..18.
        src[16..18].copy_from_slice(&0x3c00u16.to_le_bytes());
        let mut dst = Vec::new();
        convert_scrgb_frame(&src, 1, 2, 12, &lut, &mut dst);
        assert_eq!(dst, vec![0, 0, 255, 255, 255, 0, 0, 255]);
    }

    #[test]
    fn rgba_and_bgra_rows_become_tight_bgra() {
        let rgba = vec![
            1, 2, 3, 255, 9, 9, 9, 9, // row 0 pixel + padding
            10, 20, 30, 128, 8, 8, 8, 8, // row 1 pixel + padding
        ];
        let mut dst = Vec::new();
        convert_rgba8_rows(&rgba, 1, 2, 8, &mut dst);
        assert_eq!(dst, vec![3, 2, 1, 255, 30, 20, 10, 255]);

        let mut packed = Vec::new();
        copy_packed_bgra_rows(&dst, 1, 2, 4, &mut packed);
        assert_eq!(packed, dst);
    }

    #[test]
    fn timeout_kind_is_detectable() {
        let err: Box<dyn Error> = Box::new(DxgiCaptureError::timeout("idle".into()));
        assert!(is_dxgi_timeout_error(err.as_ref()));
    }

    #[test]
    fn native_dxgi_live_smoke() {
        let caps = crate::capturable::get_capturables();
        let dxgi_caps: Vec<_> = caps
            .iter()
            .filter(|c| c.name().contains("(DXGI)"))
            .collect();
        assert!(!dxgi_caps.is_empty(), "expected at least one DXGI monitor capturable");
        match dxgi_caps[0].recorder(false) {
            Ok(mut recorder) => {
                let mut verified_frame = false;
                for _ in 0..30 {
                    match recorder.capture() {
                        Ok(pixels) => {
                            let (w, h) = pixels.size();
                            assert!(w > 0 && h > 0);
                            match pixels {
                                crate::video::PixelProvider::BGR0(bw, bh, data) => {
                                    assert_eq!(bw, w);
                                    assert_eq!(bh, h);
                                    assert_eq!(data.len(), w * h * 4);
                                }
                                _ => panic!("native DXGI recorder must return tight BGR0"),
                            }
                            verified_frame = true;
                            break;
                        }
                        Err(err) if is_dxgi_timeout_error(err.as_ref()) => {
                            std::thread::sleep(Duration::from_millis(25));
                        }
                        Err(err) => {
                            eprintln!("Transient capture result in smoke test: {}", err);
                            std::thread::sleep(Duration::from_millis(25));
                        }
                    }
                }
                assert!(verified_frame, "native DXGI did not produce a valid frame in 30 attempts");
            }
            Err(err) => {
                eprintln!("Desktop duplication unavailable in current session, skipping live frame assertion: {}", err);
            }
        }
    }
}
