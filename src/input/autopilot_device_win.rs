use std::collections::HashMap;
use winapi::shared::minwindef::DWORD;
use winapi::shared::windef::{HWND, POINT};
use winapi::um::winuser::*;

use tracing::{debug, trace, warn};

use crate::input::autopilot_device::{map_key, AutoPilotDevice};
use crate::input::device::{InputDevice, InputDeviceType};
use crate::protocol::{
    Button, KeyboardEvent, KeyboardEventType, PointerEvent, PointerEventType, PointerType,
    WheelEvent,
};

use crate::capturable::{Capturable, Geometry};

fn normalize_pressure_1024(p: f64) -> u32 {
    if !p.is_finite() || p <= 0.0 {
        0
    } else if p >= 1.0 {
        1024
    } else {
        (p * 1024.0).round() as u32
    }
}

fn normalize_tilt(tilt: i32) -> i32 {
    tilt.clamp(-90, 90)
}

pub struct WindowsInput {
    capturable: Box<dyn Capturable>,
    autopilot_device: AutoPilotDevice,
    pointer_device_handle: *mut HSYNTHETICPOINTERDEVICE__,
    touch_device_handle: *mut HSYNTHETICPOINTERDEVICE__,
    multitouch_map: HashMap<i64, POINTER_TYPE_INFO>,
    touch_last_seen: HashMap<i64, std::time::Instant>,
    char_mods_held: HashMap<char, Vec<i32>>,
}

impl WindowsInput {
    pub fn new(capturable: Box<dyn Capturable>) -> Self {
        unsafe {
            if InitializeTouchInjection(5, TOUCH_FEEDBACK_DEFAULT) == 0 {
                warn!("InitializeTouchInjection failed for WindowsInput");
            }
            let pointer_device_handle = CreateSyntheticPointerDevice(PT_PEN, 1, 1);
            let touch_device_handle = CreateSyntheticPointerDevice(PT_TOUCH, 5, 1);
            if pointer_device_handle.is_null() || touch_device_handle.is_null() {
                warn!("CreateSyntheticPointerDevice failed (pen or touch handle is null)");
            }
            Self {
                capturable: capturable.clone(),
                autopilot_device: AutoPilotDevice::new(capturable),
                pointer_device_handle,
                touch_device_handle,
                multitouch_map: HashMap::new(),
                touch_last_seen: HashMap::new(),
                char_mods_held: HashMap::new(),
            }
        }
    }
}

impl Drop for WindowsInput {
    fn drop(&mut self) {
        unsafe {
            for modifiers in self.char_mods_held.drain().map(|(_, m)| m) {
                for vk in modifiers.into_iter().rev() {
                    key_event(vk, false);
                }
            }
            if !self.pointer_device_handle.is_null() {
                DestroySyntheticPointerDevice(self.pointer_device_handle);
            }
            if !self.touch_device_handle.is_null() {
                DestroySyntheticPointerDevice(self.touch_device_handle);
            }
        }
    }
}

impl InputDevice for WindowsInput {
    fn send_wheel_event(&mut self, event: &WheelEvent) {
        unsafe { mouse_event(MOUSEEVENTF_WHEEL, 0, 0, event.dy as DWORD, 0) };
    }

    fn send_pointer_event(&mut self, event: &PointerEvent) {
        if let Err(err) = self.capturable.before_input() {
            warn!("Failed to activate window, sending no input ({})", err);
            return;
        }
        let Geometry::VirtualScreen(_offset_x, _offset_y, width, height, left, top) =
            (match self.capturable.geometry() {
                Ok(g) => g,
                Err(err) => {
                    warn!("Failed to get capturable geometry, skipping input: {}", err);
                    return;
                }
            })
        else {
            warn!("Expected VirtualScreen geometry on Windows, skipping input");
            return;
        };

        // InjectSyntheticPointerInput ptPixelLocation uses virtual-screen coordinates, same as SetCursorPos.
        let (x, y) = (
            (event.x * width as f64).round() as i32 + left,
            (event.y * height as f64).round() as i32 + top,
        );
        let contact_pressed = event.buttons.contains(Button::PRIMARY);
        let mut pointer_flags = match event.event_type {
            PointerEventType::DOWN => {
                POINTER_FLAG_INRANGE | POINTER_FLAG_INCONTACT | POINTER_FLAG_DOWN
            }
            PointerEventType::MOVE => {
                if contact_pressed {
                    POINTER_FLAG_INRANGE | POINTER_FLAG_UPDATE | POINTER_FLAG_INCONTACT
                } else {
                    POINTER_FLAG_INRANGE | POINTER_FLAG_UPDATE
                }
            }
            PointerEventType::OVER => POINTER_FLAG_INRANGE | POINTER_FLAG_UPDATE,
            PointerEventType::ENTER => POINTER_FLAG_INRANGE | POINTER_FLAG_NEW,
            PointerEventType::UP => POINTER_FLAG_INRANGE | POINTER_FLAG_UP,
            PointerEventType::CANCEL => POINTER_FLAG_CANCELED | POINTER_FLAG_UP,
            PointerEventType::LEAVE => {
                if contact_pressed {
                    POINTER_FLAG_CANCELED | POINTER_FLAG_UP
                } else {
                    POINTER_FLAG_NONE
                }
            }
            PointerEventType::OUT => {
                if contact_pressed {
                    POINTER_FLAG_CANCELED | POINTER_FLAG_UP
                } else {
                    POINTER_FLAG_INRANGE | POINTER_FLAG_UPDATE
                }
            }
        };
        // ButtonChangeType must report transitions only, not "down" on every pen move.
        let button_change_type = match event.event_type {
            PointerEventType::DOWN => match event.button {
                Button::PRIMARY => POINTER_CHANGE_FIRSTBUTTON_DOWN,
                Button::SECONDARY => POINTER_CHANGE_SECONDBUTTON_DOWN,
                Button::AUXILARY => POINTER_CHANGE_THIRDBUTTON_DOWN,
                _ => POINTER_CHANGE_NONE,
            },
            PointerEventType::UP => match event.button {
                Button::PRIMARY => POINTER_CHANGE_FIRSTBUTTON_UP,
                Button::SECONDARY => POINTER_CHANGE_SECONDBUTTON_UP,
                Button::AUXILARY => POINTER_CHANGE_THIRDBUTTON_UP,
                _ => POINTER_CHANGE_NONE,
            },
            _ => POINTER_CHANGE_NONE,
        };
        if event.is_primary {
            pointer_flags |= POINTER_FLAG_PRIMARY;
        }

        let pressure_1024 = normalize_pressure_1024(event.pressure);
        match event.pointer_type {
            PointerType::Pen => {
                if self.pointer_device_handle.is_null() {
                    return;
                }
                unsafe {
                    let mut pointer_type_info = POINTER_TYPE_INFO {
                        type_: PT_PEN,
                        u: std::mem::zeroed(),
                    };
                    *pointer_type_info.u.penInfo_mut() = POINTER_PEN_INFO {
                        pointerInfo: POINTER_INFO {
                            pointerType: PT_PEN,
                            pointerId: event.pointer_id as u32,
                            frameId: 0,
                            pointerFlags: pointer_flags,
                            sourceDevice: 0 as *mut winapi::ctypes::c_void,
                            hwndTarget: 0 as HWND,
                            ptPixelLocation: POINT { x, y },
                            ptHimetricLocation: POINT { x: 0, y: 0 },
                            ptPixelLocationRaw: POINT { x, y },
                            ptHimetricLocationRaw: POINT { x: 0, y: 0 },
                            dwTime: 0,
                            historyCount: 1,
                            InputData: 0,
                            dwKeyStates: 0,
                            PerformanceCount: 0,
                            ButtonChangeType: button_change_type,
                        },
                        penFlags: PEN_FLAG_NONE,
                        penMask: PEN_MASK_PRESSURE
                            | PEN_MASK_ROTATION
                            | PEN_MASK_TILT_X
                            | PEN_MASK_TILT_Y,
                        pressure: pressure_1024,
                        rotation: (event.twist as i32).clamp(0, 360) as u32,
                        tiltX: normalize_tilt(event.tilt_x),
                        tiltY: normalize_tilt(event.tilt_y),
                    };
                    static PEN_INJECT_OK: std::sync::atomic::AtomicUsize =
                        std::sync::atomic::AtomicUsize::new(0);
                    static PEN_INJECT_FAIL: std::sync::atomic::AtomicUsize =
                        std::sync::atomic::AtomicUsize::new(0);
                    if InjectSyntheticPointerInput(self.pointer_device_handle, &pointer_type_info, 1)
                        == 0
                    {
                        let err = winapi::um::errhandlingapi::GetLastError();
                        let nf = PEN_INJECT_FAIL.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
                        if nf <= 10 || nf % 30 == 0 {
                            warn!(
                                "PenInject FAIL #{} pos=({}, {}) flags=0x{:x} pressure1024={} win32_err={}",
                                nf, x, y, pointer_flags, pressure_1024, err
                            );
                        }
                    } else {
                        let no = PEN_INJECT_OK.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
                        if no <= 3 || no % 120 == 0 {
                            trace!(
                                "PenInject OK #{} pos=({}, {}) pressure1024={} tilt=({},{})",
                                no, x, y, pressure_1024, event.tilt_x, event.tilt_y
                            );
                        }
                    }
                }
            }
            PointerType::Touch => {
                if self.touch_device_handle.is_null() {
                    return;
                }
                if matches!(
                    event.event_type,
                    PointerEventType::OVER
                        | PointerEventType::ENTER
                        | PointerEventType::OUT
                        | PointerEventType::LEAVE
                ) {
                    return;
                }
                let now = std::time::Instant::now();
                // Prune contacts whose UP/CANCEL was lost so ghost fingers never persist or stall injection.
                self.touch_last_seen
                    .retain(|_, seen| now.duration_since(*seen) < std::time::Duration::from_secs(3));
                self.multitouch_map
                    .retain(|id, _| self.touch_last_seen.contains_key(id));

                if matches!(
                    event.event_type,
                    PointerEventType::UP | PointerEventType::CANCEL
                ) {
                    // Send terminal state once for this finger without re-inserting into active map.
                    unsafe {
                        let mut terminal: POINTER_TYPE_INFO = std::mem::zeroed();
                        terminal.type_ = PT_TOUCH;
                        let tflags = if event.event_type == PointerEventType::CANCEL {
                            POINTER_FLAG_CANCELED | POINTER_FLAG_UP
                        } else {
                            POINTER_FLAG_UP
                        };
                        let mut ti: POINTER_TOUCH_INFO = std::mem::zeroed();
                        ti.pointerInfo.pointerType = PT_TOUCH;
                        ti.pointerInfo.pointerFlags = tflags;
                        ti.pointerInfo.pointerId = event.pointer_id as u32;
                        ti.pointerInfo.ptPixelLocation = POINT { x, y };
                        ti.pointerInfo.ButtonChangeType = POINTER_CHANGE_NONE;
                        *terminal.u.touchInfo_mut() = ti;
                        InjectSyntheticPointerInput(
                            self.touch_device_handle,
                            &terminal,
                            1,
                        );
                    }
                    self.multitouch_map.remove(&event.pointer_id);
                    self.touch_last_seen.remove(&event.pointer_id);
                } else {
                    let tflags = if event.event_type == PointerEventType::DOWN {
                        POINTER_FLAG_INCONTACT | POINTER_FLAG_DOWN
                    } else {
                        POINTER_FLAG_INCONTACT | POINTER_FLAG_UPDATE
                    };
                    unsafe {
                        let mut entry: POINTER_TYPE_INFO = std::mem::zeroed();
                        entry.type_ = PT_TOUCH;
                        let mut ti: POINTER_TOUCH_INFO = std::mem::zeroed();
                        ti.pointerInfo.pointerType = PT_TOUCH;
                        ti.pointerInfo.pointerFlags = tflags;
                        ti.pointerInfo.pointerId = event.pointer_id as u32;
                        ti.pointerInfo.ptPixelLocation = POINT { x, y };
                        ti.pointerInfo.ButtonChangeType = POINTER_CHANGE_NONE;
                        ti.touchFlags = TOUCH_FLAG_NONE;
                        ti.touchMask = TOUCH_MASK_PRESSURE;
                        ti.pressure = pressure_1024;
                        *entry.u.touchInfo_mut() = ti;
                        self.multitouch_map.insert(event.pointer_id, entry);
                        self.touch_last_seen.insert(event.pointer_id, now);

                        let mut info_vec: Vec<POINTER_TYPE_INFO> =
                            Vec::with_capacity(self.multitouch_map.len());
                        for (id, stored) in self.multitouch_map.iter() {
                            let mut item = *stored;
                            if *id != event.pointer_id {
                                // Other stationary fingers must be reported as UPDATE, not repeated DOWN.
                                (*item.u.touchInfo_mut()).pointerInfo.pointerFlags =
                                    POINTER_FLAG_INCONTACT | POINTER_FLAG_UPDATE;
                                (*item.u.touchInfo_mut()).pointerInfo.ButtonChangeType =
                                    POINTER_CHANGE_NONE;
                            }
                            info_vec.push(item);
                        }
                        if !info_vec.is_empty() {
                            InjectSyntheticPointerInput(
                                self.touch_device_handle,
                                info_vec.as_mut_ptr(),
                                info_vec.len() as u32,
                            );
                        }
                    }
                }
            }
            PointerType::Mouse => {
                let mut dw_flags = 0;
                let (screen_x, screen_y) = (x, y);
                match event.event_type {
                    PointerEventType::DOWN => match event.button {
                        Button::PRIMARY => dw_flags |= MOUSEEVENTF_LEFTDOWN,
                        Button::SECONDARY => dw_flags |= MOUSEEVENTF_RIGHTDOWN,
                        Button::AUXILARY => dw_flags |= MOUSEEVENTF_MIDDLEDOWN,
                        _ => {}
                    },
                    PointerEventType::MOVE | PointerEventType::OVER | PointerEventType::ENTER => {
                        unsafe { SetCursorPos(screen_x, screen_y) };
                    }
                    PointerEventType::UP => match event.button {
                        Button::PRIMARY => dw_flags |= MOUSEEVENTF_LEFTUP,
                        Button::SECONDARY => dw_flags |= MOUSEEVENTF_RIGHTUP,
                        Button::AUXILARY => dw_flags |= MOUSEEVENTF_MIDDLEUP,
                        _ => {}
                    },
                    PointerEventType::CANCEL | PointerEventType::LEAVE | PointerEventType::OUT => {
                        dw_flags |= MOUSEEVENTF_LEFTUP;
                    }
                }
                if dw_flags != 0 {
                    unsafe { mouse_event(dw_flags, 0, 0, 0, 0) };
                }
            }
            PointerType::Unknown => {
                warn!("Ignoring unknown pointer type event");
            }
        }
    }

    fn send_keyboard_event(&mut self, event: &KeyboardEvent) {
        if map_key(&event.code).is_some() {
            self.autopilot_device.send_keyboard_event(event);
            return;
        }
        // Avoid autopilot's panicking Character transmute_copy path on Windows (#572).
        let down = match event.event_type {
            KeyboardEventType::DOWN => true,
            KeyboardEventType::UP => false,
            KeyboardEventType::REPEAT => return,
        };
        for c in event.key.chars() {
            type_char(
                c,
                down,
                event.ctrl,
                event.alt,
                event.meta,
                event.shift,
                &mut self.char_mods_held,
            );
        }
    }

    fn set_capturable(&mut self, capturable: Box<dyn Capturable>) {
        self.capturable = capturable;
    }

    fn device_type(&self) -> InputDeviceType {
        InputDeviceType::WindowsInput
    }
}

fn key_event(vk: i32, down: bool) {
    let flags = if down { 0 } else { KEYEVENTF_KEYUP };
    unsafe { keybd_event(vk as u8, 0, flags, 0) };
}

/// Type one character using proper INPUT sizing (never autopilot's transmute_copy), tracking the
/// exact modifier set pressed on key-down so key-up always releases it even if modifier flags differ.
fn type_char(
    c: char,
    down: bool,
    ctrl: bool,
    alt: bool,
    meta: bool,
    shift: bool,
    held_mods: &mut HashMap<char, Vec<i32>>,
) {
    let mut buf = [0u16; 2];
    let units: Vec<u16> = c.encode_utf16(&mut buf).to_vec();

    let mut base_mods: Vec<i32> = Vec::new();
    if ctrl {
        base_mods.push(VK_CONTROL);
    }
    if alt {
        base_mods.push(VK_MENU);
    }
    if meta {
        base_mods.push(VK_LWIN);
    }

    let mut vk_key: Option<i32> = None;
    let mut down_mods = base_mods.clone();
    if units.len() == 1 {
        let scan = unsafe { VkKeyScanW(units[0]) };
        if scan != -1 && (scan >> 8) & 0x06 == 0 {
            vk_key = Some((scan & 0xff) as i32);
            if shift || (scan >> 8) & 0x01 != 0 {
                down_mods.push(VK_SHIFT);
            }
        }
    }
    if vk_key.is_none() && shift {
        down_mods.push(VK_SHIFT);
    }

    if down {
        held_mods.insert(c, down_mods.clone());
        for &m in down_mods.iter() {
            key_event(m, true);
        }
        if let Some(vk) = vk_key {
            key_event(vk, true);
            debug!("typed char as virtual key 0x{:02x}", vk);
        } else {
            send_unicode_units(&units, true);
        }
        return;
    }

    // Release the primary key first, then the exact modifiers pressed on key-down.
    if let Some(vk) = vk_key {
        key_event(vk, false);
    } else {
        send_unicode_units(&units, false);
    }
    let release_mods = held_mods.remove(&c).unwrap_or(down_mods);
    for &m in release_mods.iter().rev() {
        key_event(m, false);
    }
}

fn send_unicode_units(units: &[u16], down: bool) {
    for &u in units {
        unsafe {
            let mut input: INPUT = std::mem::zeroed();
            input.type_ = INPUT_KEYBOARD;
            *input.u.ki_mut() = KEYBDINPUT {
                wVk: 0,
                wScan: u,
                dwFlags: KEYEVENTF_UNICODE | if down { 0 } else { KEYEVENTF_KEYUP },
                time: 0,
                dwExtraInfo: 0,
            };
            SendInput(1, &mut input, std::mem::size_of::<INPUT>() as i32);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pressure_and_tilt_normalization_bounds() {
        assert_eq!(normalize_pressure_1024(f64::NAN), 0);
        assert_eq!(normalize_pressure_1024(-0.5), 0);
        assert_eq!(normalize_pressure_1024(0.0), 0);
        assert_eq!(normalize_pressure_1024(0.5), 512);
        assert_eq!(normalize_pressure_1024(1.0), 1024);
        assert_eq!(normalize_pressure_1024(3.0), 1024);
        assert_eq!(normalize_tilt(-120), -90);
        assert_eq!(normalize_tilt(0), 0);
        assert_eq!(normalize_tilt(120), 90);
    }

    #[test]
    fn key_mapping_separates_named_shortcuts_from_characters() {
        assert!(map_key("ControlLeft").is_some());
        assert!(map_key("Enter").is_some());
        assert!(map_key("KeyZ").is_none());
        assert!(map_key("KeyC").is_none());
    }
}
