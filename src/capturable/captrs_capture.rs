use crate::capturable::{Capturable, Recorder};
use captrs::{CaptureError, Capturer};
use std::boxed::Box;
use std::error::Error;
use std::time::Duration;
use tracing::{debug, info, warn};
use winapi::shared::windef::RECT;

use super::Geometry;

/// Fallback legacy threshold kept for the legacy captrs wrapper.
const MAX_CONSECUTIVE_TIMEOUTS: u32 = 250;
const WIDE_COLOUR_BYTES_PER_PIXEL: usize = 8;
const OPEN_ATTEMPTS: u32 = 16;
const OPEN_RETRY_DELAY: Duration = Duration::from_millis(250);

#[derive(Clone)]
pub struct CaptrsCapturable {
    id: u8,
    name: String,
    screen: RECT,
    virtual_screen: RECT,
}

impl CaptrsCapturable {
    pub fn new(id: u8, name: String, screen: RECT, virtual_screen: RECT) -> CaptrsCapturable {
        CaptrsCapturable {
            id,
            name,
            screen,
            virtual_screen,
        }
    }
}

impl Capturable for CaptrsCapturable {
    fn name(&self) -> String {
        format!("Desktop {} (captrs)", self.name)
    }
    fn before_input(&mut self) -> Result<(), Box<dyn Error>> {
        Ok(())
    }
    fn recorder(&self, _capture_cursor: bool) -> Result<Box<dyn Recorder>, Box<dyn Error>> {
        Ok(Box::new(CaptrsRecorder::new(self.id)?))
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
}

#[derive(Debug)]
pub struct CaptrsError {
    message: String,
    is_timeout: bool,
}

impl CaptrsError {
    fn new(message: String, is_timeout: bool) -> Self {
        Self {
            message,
            is_timeout,
        }
    }

    pub fn is_timeout(&self) -> bool {
        self.is_timeout
    }
}

impl std::fmt::Display for CaptrsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl Error for CaptrsError {}

pub fn is_captrs_timeout_error(err: &(dyn Error + 'static)) -> bool {
    err.downcast_ref::<CaptrsError>()
        .map(|e| e.is_timeout())
        .unwrap_or(false)
}

fn open_capturer_with_retry(id: u8) -> Result<Capturer, Box<dyn Error>> {
    for attempt in 1..=OPEN_ATTEMPTS {
        match Capturer::new(id.into()) {
            Ok(capturer) => {
                if attempt > 1 {
                    info!(display = id, attempt, "Screen capture ready after retrying.");
                }
                return Ok(capturer);
            }
            Err(err) if attempt < OPEN_ATTEMPTS => {
                debug!(display = id, attempt, "Screen capture not ready ({}), retrying.", err);
                std::thread::sleep(OPEN_RETRY_DELAY);
            }
            Err(err) => {
                warn!(display = id, attempt, "Screen capture failed: {}", err);
                return Err(err.into());
            }
        }
    }
    unreachable!()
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

pub struct CaptrsRecorder {
    id: u8,
    capturer: Capturer,
    consecutive_timeouts: u32,
    converted: Vec<u8>,
    srgb_lut: Vec<u8>,
}

impl CaptrsRecorder {
    pub fn new(id: u8) -> Result<CaptrsRecorder, Box<dyn Error>> {
        Ok(CaptrsRecorder {
            id,
            capturer: open_capturer_with_retry(id)?,
            consecutive_timeouts: 0,
            converted: Vec::new(),
            srgb_lut: wide_colour_to_srgb_lut(),
        })
    }
}

impl Recorder for CaptrsRecorder {
    fn capture(&mut self) -> Result<crate::video::PixelProvider, Box<dyn Error>> {
        match self.capturer.capture_store_frame() {
            Ok(()) => self.consecutive_timeouts = 0,
            Err(e) => {
                let is_timeout = matches!(e, CaptureError::Timeout);
                if is_timeout {
                    self.consecutive_timeouts += 1;
                } else {
                    self.consecutive_timeouts = 0;
                }
                return Err(Box::new(CaptrsError::new(
                    format!("Captrs failed to capture frame: {e:?}"),
                    is_timeout,
                )));
            }
        }
        let (width, height) = self.capturer.geometry();
        let frame = self
            .capturer
            .get_stored_frame()
            .ok_or_else(|| Box::new(CaptrsError::new("Captrs has no stored frame".into(), false)))?;
        let data: &[u8] = unsafe {
            std::slice::from_raw_parts(
                frame.as_ptr() as *const u8,
                frame.len() * std::mem::size_of::<captrs::Bgr8>(),
            )
        };

        let (width, height) = (width as usize, height as usize);
        if height == 0 || data.len() % height != 0 {
            return Err(Box::new(CaptrsError::new(
                format!(
                    "Captrs frame of {} bytes does not fit into {} rows",
                    data.len(),
                    height
                ),
                false,
            )));
        }
        let stride = data.len() / height;

        if stride == width * WIDE_COLOUR_BYTES_PER_PIXEL {
            let mut converted = std::mem::take(&mut self.converted);
            converted.clear();
            converted.reserve(width * height * 4);
            let lut = &self.srgb_lut;
            for row in data.chunks_exact(stride).take(height) {
                for pixel in row[..width * WIDE_COLOUR_BYTES_PER_PIXEL].chunks_exact(8) {
                    let r = u16::from_le_bytes([pixel[0], pixel[1]]) as usize;
                    let g = u16::from_le_bytes([pixel[2], pixel[3]]) as usize;
                    let b = u16::from_le_bytes([pixel[4], pixel[5]]) as usize;
                    converted.extend_from_slice(&[lut[b], lut[g], lut[r], 255]);
                }
            }
            self.converted = converted;
            return Ok(crate::video::PixelProvider::BGR0(
                width,
                height,
                &self.converted,
            ));
        }
        if stride < width * 4 {
            return Err(Box::new(CaptrsError::new(
                format!("Captrs frame stride {} is smaller than {}", stride, width * 4),
                false,
            )));
        }
        if stride == width * 4 {
            Ok(crate::video::PixelProvider::BGR0(width, height, data))
        } else {
            Ok(crate::video::PixelProvider::BGR0S(
                width, height, stride, data,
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
    fn timeout_error_tag_is_structured() {
        let err: Box<dyn Error> = Box::new(CaptrsError::new("timeout".into(), true));
        assert!(is_captrs_timeout_error(err.as_ref()));
        assert!(!is_captrs_timeout_error("other".into()));
    }
}
