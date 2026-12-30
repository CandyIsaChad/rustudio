//! PS5 USB Keyboard (`libSceKeyboard`), USB Mouse (`libSceMouse`), and DualSense (`libScePad`)
//! input driver mapped directly into `egui::Event`s.

#![cfg(ps5)]

use std::time::{Duration, Instant};

const KEYBOARD: i32 = 0;
const MOUSE: i32 = 1;
const MAX_INDEXES: i32 = 4;
const REPEAT_AFTER: Duration = Duration::from_millis(450);
const REPEAT_EVERY: Duration = Duration::from_millis(35);

extern "C" {
    fn rustudio_ps5_hid_load(which: i32) -> i32;
    fn rustudio_ps5_hid_init(which: i32) -> i32;
    fn rustudio_ps5_hid_open(which: i32, user: i32, index: i32, param: *const u8) -> i32;
    fn rustudio_ps5_hid_read(which: i32, handle: i32, data: *mut u8, count: i32) -> i32;
    fn sceUserServiceInitialize(param: *const core::ffi::c_void) -> i32;
    fn sceUserServiceGetInitialUser(user_id: *mut i32) -> i32;
    fn scePadInit() -> i32;
    fn scePadOpen(user_id: i32, pad_type: i32, index: i32, param: *const core::ffi::c_void) -> i32;
    fn scePadReadState(handle: i32, data: *mut ScePadData) -> i32;
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct KeyboardData {
    timestamp: u64,
    intercepted: u8,
    _r0: [u8; 7],
    connected: u8,
    _r1: [u8; 3],
    length: i32,
    leds: u32,
    modifiers: u32,
    keycodes: [u16; 16],
    _r2: [u8; 32],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct MouseData {
    timestamp: u64,
    connected: u8,
    _r0: [u8; 3],
    buttons: u32,
    x: i32,
    y: i32,
    wheel: i32,
    tilt: i32,
    _r1: [u8; 8],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct ScePadData {
    buttons: u32,
    left_stick_x: u8,
    left_stick_y: u8,
    right_stick_x: u8,
    right_stick_y: u8,
    l2_analog: u8,
    r2_analog: u8,
    _pad: [u8; 118],
}

impl Default for ScePadData {
    fn default() -> Self {
        Self {
            buttons: 0,
            left_stick_x: 128,
            left_stick_y: 128,
            right_stick_x: 128,
            right_stick_y: 128,
            l2_analog: 0,
            r2_analog: 0,
            _pad: [0; 118],
        }
    }
}

const _: () = assert!(core::mem::size_of::<KeyboardData>() == 96);
const _: () = assert!(core::mem::size_of::<MouseData>() == 40);

const PAD_CROSS: u32 = 0x4000;
const PAD_CIRCLE: u32 = 0x2000;
const PAD_SQUARE: u32 = 0x8000;
const PAD_TRIANGLE: u32 = 0x1000;
const PAD_L1: u32 = 0x0400;
const PAD_R1: u32 = 0x0800;

struct KbPort {
    handle: i32,
    held: Vec<u16>,
}

struct MousePort {
    handle: i32,
    buttons: u32,
}

pub struct Ps5Input {
    keyboards: Vec<KbPort>,
    mice: Vec<MousePort>,
    pad_handle: i32,
    pad_prev_buttons: u32,
    pub cursor: egui::Pos2,
    pub modifiers: egui::Modifiers,
    caps_lock: bool,
    repeat: Option<(u16, Instant)>,
    pub has_native_activity: bool,
}

impl Ps5Input {
    pub fn open(width: f32, height: f32) -> Self {
        let mut user_id: i32 = -1;
        let mut keyboards = Vec::new();
        let mut mice = Vec::new();
        let mut pad_handle: i32 = -1;

        unsafe {
            let _ = sceUserServiceInitialize(core::ptr::null());
            if sceUserServiceGetInitialUser(&mut user_id) == 0 && user_id >= 0 {
                if rustudio_ps5_hid_load(KEYBOARD) == 0 {
                    let _ = rustudio_ps5_hid_init(KEYBOARD);
                    for idx in 0..MAX_INDEXES {
                        let param = [0u8; 8];
                        let h = rustudio_ps5_hid_open(KEYBOARD, user_id, idx, param.as_ptr());
                        if h >= 0 {
                            keyboards.push(KbPort { handle: h, held: Vec::new() });
                        } else if idx > 1 {
                            break;
                        }
                    }
                }
                if rustudio_ps5_hid_load(MOUSE) == 0 {
                    let _ = rustudio_ps5_hid_init(MOUSE);
                    for idx in 0..MAX_INDEXES {
                        let param = [0u8; 8];
                        let h = rustudio_ps5_hid_open(MOUSE, user_id, idx, param.as_ptr());
                        if h >= 0 {
                            mice.push(MousePort { handle: h, buttons: 0 });
                        } else if idx > 1 {
                            break;
                        }
                    }
                }
                let _ = scePadInit();
                pad_handle = scePadOpen(user_id, 0, 0, core::ptr::null());
            }
        }

        crate::ps5_log(&format!(
            "[HID] user={user_id} keyboards={} mice={} pad={pad_handle}",
            keyboards.len(),
            mice.len()
        ));

        Self {
            keyboards,
            mice,
            pad_handle,
            pad_prev_buttons: 0,
            cursor: egui::pos2(width * 0.5, height * 0.5),
            modifiers: egui::Modifiers::NONE,
            caps_lock: false,
            repeat: None,
            has_native_activity: false,
        }
    }

    pub fn poll(&mut self, width: f32, height: f32, dt_secs: f32, events: &mut Vec<egui::Event>) {
        self.has_native_activity = false;
        let mut cursor_moved = false;

        // 1. USB Mice
        for port in &mut self.mice {
            let mut records = [MouseData::default(); 16];
            let count = unsafe {
                rustudio_ps5_hid_read(MOUSE, port.handle, records.as_mut_ptr() as *mut u8, 16)
            };
            if count <= 0 {
                continue;
            }
            for rec in &records[..(count as usize).min(16)] {
                if rec.connected == 0 || (rec.buttons & (1 << 31)) != 0 {
                    continue;
                }
                if rec.x != 0 || rec.y != 0 {
                    self.cursor.x = (self.cursor.x + rec.x as f32).clamp(0.0, width);
                    self.cursor.y = (self.cursor.y + rec.y as f32).clamp(0.0, height);
                    cursor_moved = true;
                    self.has_native_activity = true;
                }
                if rec.wheel != 0 {
                    events.push(egui::Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Line,
                        delta: egui::vec2(0.0, rec.wheel as f32 * 3.0),
                        modifiers: self.modifiers,
                        phase: egui::TouchPhase::Move,
                    });
                    self.has_native_activity = true;
                }
                let mask = rec.buttons & 0x07;
                if mask != port.buttons {
                    for (bit, btn) in [
                        (1u32, egui::PointerButton::Primary),
                        (2u32, egui::PointerButton::Secondary),
                        (4u32, egui::PointerButton::Middle),
                    ] {
                        let was = (port.buttons & bit) != 0;
                        let now = (mask & bit) != 0;
                        if was != now {
                            events.push(egui::Event::PointerButton {
                                pos: self.cursor,
                                button: btn,
                                pressed: now,
                                modifiers: self.modifiers,
                            });
                            self.has_native_activity = true;
                        }
                    }
                    port.buttons = mask;
                }
            }
        }

        // 2. DualSense fallback cursor & clicks (when left stick is moved or X/O pressed)
        if self.pad_handle >= 0 {
            let mut pad = ScePadData::default();
            if unsafe { scePadReadState(self.pad_handle, &mut pad) } == 0 {
                let lx = (pad.left_stick_x as f32 - 128.0) / 128.0;
                let ly = (pad.left_stick_y as f32 - 128.0) / 128.0;
                if lx.abs() > 0.16 || ly.abs() > 0.16 {
                    let speed = 780.0 * dt_secs.clamp(0.001, 0.05);
                    self.cursor.x = (self.cursor.x + lx * speed).clamp(0.0, width);
                    self.cursor.y = (self.cursor.y + ly * speed).clamp(0.0, height);
                    cursor_moved = true;
                    self.has_native_activity = true;
                }
                let ry = (pad.right_stick_y as f32 - 128.0) / 128.0;
                if ry.abs() > 0.25 {
                    events.push(egui::Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: egui::vec2(0.0, -ry * 18.0),
                        modifiers: self.modifiers,
                        phase: egui::TouchPhase::Move,
                    });
                    self.has_native_activity = true;
                }
                for (bit, btn) in [
                    (PAD_CROSS, egui::PointerButton::Primary),
                    (PAD_CIRCLE, egui::PointerButton::Secondary),
                    (PAD_SQUARE, egui::PointerButton::Middle),
                ] {
                    let was = (self.pad_prev_buttons & bit) != 0;
                    let now = (pad.buttons & bit) != 0;
                    if was != now {
                        events.push(egui::Event::PointerButton {
                            pos: self.cursor,
                            button: btn,
                            pressed: now,
                            modifiers: self.modifiers,
                        });
                        self.has_native_activity = true;
                    }
                }
                // Triangle = Escape, L1 = Ctrl+Z (Undo), R1 = F5 (Play)
                let edge = pad.buttons & !self.pad_prev_buttons;
                if (edge & PAD_TRIANGLE) != 0 {
                    events.push(egui::Event::Key {
                        key: egui::Key::Escape,
                        physical_key: Some(egui::Key::Escape),
                        pressed: true,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    });
                    self.has_native_activity = true;
                }
                if (edge & PAD_L1) != 0 {
                    let ctrl = egui::Modifiers { ctrl: true, command: true, ..Default::default() };
                    events.push(egui::Event::Key {
                        key: egui::Key::Z,
                        physical_key: Some(egui::Key::Z),
                        pressed: true,
                        repeat: false,
                        modifiers: ctrl,
                    });
                    self.has_native_activity = true;
                }
                if (edge & PAD_R1) != 0 {
                    events.push(egui::Event::Key {
                        key: egui::Key::F5,
                        physical_key: Some(egui::Key::F5),
                        pressed: true,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    });
                    self.has_native_activity = true;
                }
                self.pad_prev_buttons = pad.buttons;
            }
        }

        if cursor_moved {
            events.push(egui::Event::PointerMoved(self.cursor));
        }

        // 3. USB Keyboards
        let now = Instant::now();
        for port in &mut self.keyboards {
            let mut records = [KeyboardData::default(); 16];
            let count = unsafe {
                rustudio_ps5_hid_read(KEYBOARD, port.handle, records.as_mut_ptr() as *mut u8, 16)
            };
            if count <= 0 {
                continue;
            }
            for rec in &records[..(count as usize).min(16)] {
                if rec.connected == 0 || rec.intercepted != 0 {
                    continue;
                }
                self.caps_lock = (rec.leds & 0x02) != 0;
                let ctrl = (rec.modifiers & 0x11) != 0;
                let shift = (rec.modifiers & 0x22) != 0;
                let alt = (rec.modifiers & 0x44) != 0;
                let super_k = (rec.modifiers & 0x88) != 0;
                self.modifiers = egui::Modifiers {
                    alt,
                    ctrl,
                    shift,
                    mac_cmd: false,
                    command: ctrl || super_k,
                };

                let len = (rec.length.clamp(0, 16)) as usize;
                let cur: Vec<u16> = rec.keycodes[..len]
                    .iter()
                    .copied()
                    .filter(|&k| k != 0)
                    .collect();

                // Released keys
                for &old_k in &port.held {
                    if !cur.contains(&old_k) {
                        if let Some(key) = hid_to_egui_key(old_k) {
                            events.push(egui::Event::Key {
                                key,
                                physical_key: Some(key),
                                pressed: false,
                                repeat: false,
                                modifiers: self.modifiers,
                            });
                        }
                        if self.repeat.is_some_and(|(rk, _)| rk == old_k) {
                            self.repeat = None;
                        }
                        self.has_native_activity = true;
                    }
                }
                // Newly pressed keys
                for &new_k in &cur {
                    if !port.held.contains(&new_k) {
                        emit_hid_press(new_k, self.modifiers, self.caps_lock, false, events);
                        self.repeat = Some((new_k, now + REPEAT_AFTER));
                        self.has_native_activity = true;
                    }
                }
                port.held = cur;
            }
        }

        // Key auto-repeat
        if let Some((usage, next_at)) = self.repeat {
            if now >= next_at {
                emit_hid_press(usage, self.modifiers, self.caps_lock, true, events);
                self.repeat = Some((usage, now + REPEAT_EVERY));
                self.has_native_activity = true;
            }
        }
    }
}

fn emit_hid_press(
    usage: u16,
    modifiers: egui::Modifiers,
    caps: bool,
    repeat: bool,
    events: &mut Vec<egui::Event>,
) {
    if let Some(key) = hid_to_egui_key(usage) {
        if !repeat && modifiers.command && !modifiers.alt {
            match key {
                egui::Key::C if !modifiers.shift => events.push(egui::Event::Copy),
                egui::Key::X if !modifiers.shift => events.push(egui::Event::Cut),
                egui::Key::V => {
                    rustudio::os_clipboard::note_paste_key(modifiers.shift);
                    if let Some(clip) = rustudio::android_bridge::clipboard_get() {
                        let norm = clip.replace("\r\n", "\n").replace('\r', "\n");
                        if !norm.is_empty() {
                            events.push(egui::Event::Paste(norm));
                        }
                    }
                }
                _ => {}
            }
        }
        events.push(egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat,
            modifiers,
        });
    }
    if !modifiers.ctrl && !modifiers.alt && !modifiers.command {
        if let Some(ch) = hid_to_char(usage, modifiers.shift, caps) {
            events.push(egui::Event::Text(ch.to_string()));
        }
    }
}

fn hid_to_egui_key(usage: u16) -> Option<egui::Key> {
    use egui::Key;
    Some(match usage {
        0x04 => Key::A, 0x05 => Key::B, 0x06 => Key::C, 0x07 => Key::D,
        0x08 => Key::E, 0x09 => Key::F, 0x0A => Key::G, 0x0B => Key::H,
        0x0C => Key::I, 0x0D => Key::J, 0x0E => Key::K, 0x0F => Key::L,
        0x10 => Key::M, 0x11 => Key::N, 0x12 => Key::O, 0x13 => Key::P,
        0x14 => Key::Q, 0x15 => Key::R, 0x16 => Key::S, 0x17 => Key::T,
        0x18 => Key::U, 0x19 => Key::V, 0x1A => Key::W, 0x1B => Key::X,
        0x1C => Key::Y, 0x1D => Key::Z,
        0x1E => Key::Num1, 0x1F => Key::Num2, 0x20 => Key::Num3, 0x21 => Key::Num4,
        0x22 => Key::Num5, 0x23 => Key::Num6, 0x24 => Key::Num7, 0x25 => Key::Num8,
        0x26 => Key::Num9, 0x27 => Key::Num0,
        0x28 => Key::Enter, 0x29 => Key::Escape, 0x2A => Key::Backspace,
        0x2B => Key::Tab, 0x2C => Key::Space,
        0x2D => Key::Minus, 0x2E => Key::Equals,
        0x2F => Key::OpenBracket, 0x30 => Key::CloseBracket, 0x31 => Key::Backslash,
        0x33 => Key::Semicolon, 0x34 => Key::Quote, 0x35 => Key::Backtick,
        0x36 => Key::Comma, 0x37 => Key::Period, 0x38 => Key::Slash,
        0x3A => Key::F1, 0x3B => Key::F2, 0x3C => Key::F3, 0x3D => Key::F4,
        0x3E => Key::F5, 0x3F => Key::F6, 0x40 => Key::F7, 0x41 => Key::F8,
        0x42 => Key::F9, 0x43 => Key::F10, 0x44 => Key::F11, 0x45 => Key::F12,
        0x49 => Key::Insert, 0x4A => Key::Home, 0x4B => Key::PageUp,
        0x4C => Key::Delete, 0x4D => Key::End, 0x4E => Key::PageDown,
        0x4F => Key::ArrowRight, 0x50 => Key::ArrowLeft,
        0x51 => Key::ArrowDown, 0x52 => Key::ArrowUp,
        _ => return None,
    })
}

fn hid_to_char(usage: u16, shift: bool, caps: bool) -> Option<char> {
    let upper = shift ^ caps;
    Some(match usage {
        0x04..=0x1D => {
            let base = if upper { b'A' } else { b'a' };
            (base + (usage - 0x04) as u8) as char
        }
        0x1E => if shift { '!' } else { '1' },
        0x1F => if shift { '@' } else { '2' },
        0x20 => if shift { '#' } else { '3' },
        0x21 => if shift { '$' } else { '4' },
        0x22 => if shift { '%' } else { '5' },
        0x23 => if shift { '^' } else { '6' },
        0x24 => if shift { '&' } else { '7' },
        0x25 => if shift { '*' } else { '8' },
        0x26 => if shift { '(' } else { '9' },
        0x27 => if shift { ')' } else { '0' },
        0x2C => ' ',
        0x2D => if shift { '_' } else { '-' },
        0x2E => if shift { '+' } else { '=' },
        0x2F => if shift { '{' } else { '[' },
        0x30 => if shift { '}' } else { ']' },
        0x31 => if shift { '|' } else { '\\' },
        0x33 => if shift { ':' } else { ';' },
        0x34 => if shift { '"' } else { '\'' },
        0x35 => if shift { '~' } else { '`' },
        0x36 => if shift { '<' } else { ',' },
        0x37 => if shift { '>' } else { '.' },
        0x38 => if shift { '?' } else { '/' },
        _ => return None,
    })
}
