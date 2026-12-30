//! Low-latency WiFi Keyboard & Mouse UDP bridge for iOS/iPadOS.
//!
//! Lets a Linux/desktop host running `rustudio-kbm-bridge` stream raw mouse
//! motion, buttons, scroll wheel, physical scancodes, and UTF-8 text directly
//! into Rustudio on iPadOS over LAN UDP (`RSKBM v1`, default port `27411`),
//! bypassing iPadOS pointer/keyboard quirks and running Rustudio as a full
//! desktop IDE with touch disabled and a custom vector cursor.

#![allow(dead_code)]

use std::collections::VecDeque;
#[cfg(not(target_arch = "wasm32"))]
use std::io::{Read, Write};
#[cfg(not(target_arch = "wasm32"))]
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, Ordering};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::mpsc;
use std::sync::{Arc, Mutex, OnceLock};

use rustudio_core::time::{Duration, Instant};

pub const MAGIC: [u8; 2] = [b'R', b'S'];
pub const VERSION: u8 = 1;
pub const DEFAULT_PORT: u16 = 27411;
pub const DEFAULT_SIDECAR_PORT: u16 = DEFAULT_PORT + 1;

// Companion TCP sidecar framing (`RSXB`) for large/reliable payloads
// (bidirectional clipboard text & PNG screenshots).
pub const SIDECAR_MAGIC: [u8; 4] = *b"RSXB";
pub const SIDECAR_HEADER_LEN: usize = 9;
pub const SIDECAR_MAX_PAYLOAD: usize = 32 * 1024 * 1024;
pub const SIDE_CLIP_TEXT: u8 = 0x01;
pub const SIDE_PASTE_TEXT: u8 = 0x02;
pub const SIDE_SCREENSHOT_REQ: u8 = 0x10;
pub const SIDE_SCREENSHOT_PNG: u8 = 0x11;

pub const MSG_DISCOVER_REQ: u8 = 0x01;
pub const MSG_DISCOVER_RESP: u8 = 0x02;
pub const MSG_PING: u8 = 0x03;
pub const MSG_PONG: u8 = 0x04;
pub const MSG_INPUT_FRAME: u8 = 0x10;
pub const MSG_TEXT_UTF8: u8 = 0x11;
pub const MSG_RELEASE_ALL: u8 = 0x12;

pub const EV_KEY_DOWN: u8 = 1;
pub const EV_KEY_UP: u8 = 2;
pub const EV_MOUSE_BTN_DOWN: u8 = 3;
pub const EV_MOUSE_BTN_UP: u8 = 4;
pub const EV_WHEEL: u8 = 5;

pub const EV_FLAG_REPEAT: u8 = 1;

const HEADER_LEN: usize = 12;
const INPUT_BASE_LEN: usize = 20;
const EVENT_WIRE_LEN: usize = 10;
const MAX_FRAME_EVENTS: usize = 8;
const KEY_BITMAP_BYTES: usize = 32;
const KEY_COUNT: usize = 256;
const TEXT_MAX_LEN: usize = 64;
const QUEUE_CAP: usize = 512;
const WATCHDOG_TIMEOUT: Duration = Duration::from_millis(600);
const CONNECTED_TIMEOUT: Duration = Duration::from_secs(5);

// Modifier scancodes (USB HID Usage Page 0x07 / SDL3 scancodes).
const SC_LCTRL: usize = 224;
const SC_LSHIFT: usize = 225;
const SC_LALT: usize = 226;
const SC_LSUPER: usize = 227;
const SC_RCTRL: usize = 228;
const SC_RSHIFT: usize = 229;
const SC_RALT: usize = 230;
const SC_RSUPER: usize = 231;

/// Returns the device's best LAN IPv4 address (preferring `en0` on iOS/macOS,
/// otherwise the first non-loopback UP IPv4 interface).
#[cfg(all(unix, not(target_arch = "wasm32")))]
pub fn local_lan_ip() -> Option<String> {
    use std::ffi::CStr;

    unsafe {
        let mut ifaddr: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&mut ifaddr) != 0 || ifaddr.is_null() {
            return None;
        }
        let mut fallback: Option<String> = None;
        let mut preferred: Option<String> = None;

        let mut cur = ifaddr;
        while !cur.is_null() {
            let ifa = &*cur;
            if !ifa.ifa_addr.is_null()
                && (*ifa.ifa_addr).sa_family as i32 == libc::AF_INET
                && (ifa.ifa_flags as i32 & libc::IFF_UP) != 0
                && (ifa.ifa_flags as i32 & libc::IFF_LOOPBACK) == 0
            {
                let sa = &*(ifa.ifa_addr as *const libc::sockaddr_in);
                let ip = Ipv4Addr::from(u32::from_be(sa.sin_addr.s_addr));
                let ip_str = ip.to_string();
                let name = if !ifa.ifa_name.is_null() {
                    CStr::from_ptr(ifa.ifa_name).to_string_lossy()
                } else {
                    std::borrow::Cow::Borrowed("")
                };
                if name == "en0" {
                    preferred = Some(ip_str);
                    break;
                }
                if !ip.is_link_local() && fallback.is_none() {
                    fallback = Some(ip_str);
                }
            }
            cur = ifa.ifa_next;
        }
        libc::freeifaddrs(ifaddr);
        preferred.or(fallback)
    }
}

#[cfg(not(all(unix, not(target_arch = "wasm32"))))]
pub fn local_lan_ip() -> Option<String> {
    None
}

/// Returns whether the iOS Desktop KBM bridge mode is enabled on this build.
#[inline]
pub fn is_desktop_kbm_mode() -> bool {
    cfg!(any(target_os = "ios", ps5))
}

/// Returns whether UIKit touch events should be dropped in favor of the PC KBM bridge.
#[inline]
pub fn suppress_touch() -> bool {
    cfg!(target_os = "ios") && TOUCH_DISABLED.load(Ordering::Relaxed)
}

/// Returns whether the iOS on-screen soft keyboard should be suppressed.
#[inline]
pub fn suppress_soft_keyboard() -> bool {
    is_desktop_kbm_mode() && TOUCH_DISABLED.load(Ordering::Relaxed)
}

static TOUCH_DISABLED: AtomicBool = AtomicBool::new(true);

#[derive(Clone, Debug)]
enum QueuedEvent {
    Key { scancode: u16, down: bool, repeat: bool },
    MouseButton { button: u8, down: bool },
    Wheel { x: f32, y: f32 },
    Text(String),
    Paste { text: String, shift: bool },
}

struct BridgeShared {
    port: u16,
    sidecar_port: u16,
    device_name: String,
    win_w: AtomicU16,
    win_h: AtomicU16,
    px_w: AtomicU16,
    px_h: AtomicU16,
    mcp_lan_port: AtomicU16,
    rx_packets: AtomicU32,
    screenshot_requested: AtomicBool,
    wake_ctx: Mutex<Option<egui::Context>>,
    last_synced_clip: Mutex<String>,
    pending_copy_poll_at: Mutex<Option<Instant>>,
    #[cfg(not(target_arch = "wasm32"))]
    sidecar_tx: Mutex<Option<mpsc::Sender<(u8, Vec<u8>)>>>,
    rx: Mutex<RxState>,
}

struct RxState {
    active_session_id: u32,
    last_motion_seq: u32,
    last_state_seq: u32,
    last_event_id: u32,
    last_rx: Option<Instant>,
    #[cfg(not(target_arch = "wasm32"))]
    peer_ip: Option<Ipv4Addr>,
    pending_dx_fp16: i32,
    pending_dy_fp16: i32,
    pending_release_all: bool,
    target_mouse_buttons: u8,
    target_key_bitmap: [u8; KEY_BITMAP_BYTES],
    has_target_bitmap: bool,
    bitmap_dirty: bool,
    queue: VecDeque<QueuedEvent>,
}

impl Default for RxState {
    fn default() -> Self {
        Self {
            active_session_id: 0,
            last_motion_seq: 0,
            last_state_seq: 0,
            last_event_id: 0,
            last_rx: None,
            #[cfg(not(target_arch = "wasm32"))]
            peer_ip: None,
            pending_dx_fp16: 0,
            pending_dy_fp16: 0,
            pending_release_all: false,
            target_mouse_buttons: 0,
            target_key_bitmap: [0u8; KEY_BITMAP_BYTES],
            has_target_bitmap: false,
            bitmap_dirty: false,
            queue: VecDeque::with_capacity(64),
        }
    }
}

impl RxState {
    #[cfg(not(target_arch = "wasm32"))]
    fn reset_session(&mut self, session_id: u32, peer: Ipv4Addr) {
        if self.active_session_id != 0 {
            self.pending_release_all = true;
        }
        self.active_session_id = session_id;
        self.last_motion_seq = 0;
        self.last_state_seq = 0;
        self.last_event_id = 0;
        self.pending_dx_fp16 = 0;
        self.pending_dy_fp16 = 0;
        self.target_mouse_buttons = 0;
        self.target_key_bitmap = [0u8; KEY_BITMAP_BYTES];
        self.has_target_bitmap = false;
        self.bitmap_dirty = false;
        self.queue.clear();
        self.peer_ip = Some(peer);
    }

    fn enqueue(&mut self, ev: QueuedEvent) {
        if self.queue.len() >= QUEUE_CAP {
            self.queue.pop_front();
        }
        self.queue.push_back(ev);
    }
}

/// UI-thread held input state (for deduplication, reconciliation, and watchdog).
struct HeldState {
    buttons: u8,
    keys: [bool; KEY_COUNT],
    key_bitmap: [u8; KEY_BITMAP_BYTES],
    last_mods: egui::Modifiers,
    cursor_announced: bool,
}

impl Default for HeldState {
    fn default() -> Self {
        Self {
            buttons: 0,
            keys: [false; KEY_COUNT],
            key_bitmap: [0u8; KEY_BITMAP_BYTES],
            last_mods: egui::Modifiers::NONE,
            cursor_announced: false,
        }
    }
}

impl HeldState {
    fn current_modifiers(&self) -> egui::Modifiers {
        let shift = self.keys[SC_LSHIFT] || self.keys[SC_RSHIFT];
        let ctrl = self.keys[SC_LCTRL] || self.keys[SC_RCTRL];
        let alt = self.keys[SC_LALT] || self.keys[SC_RALT];
        let super_key = self.keys[SC_LSUPER] || self.keys[SC_RSUPER];
        egui::Modifiers {
            alt,
            ctrl,
            shift,
            mac_cmd: super_key,
            // Treat Linux Ctrl (and macOS Cmd) as egui's primary shortcut modifier
            // so Ctrl+C/V/X/Z/D/S/G/A/F work identically to desktop Studio.
            command: ctrl || super_key,
        }
    }

    fn has_any_held(&self) -> bool {
        self.buttons != 0 || self.key_bitmap.iter().any(|&b| b != 0)
    }

    fn set_key_bit(&mut self, sc: usize, down: bool) {
        self.keys[sc] = down;
        let byte = &mut self.key_bitmap[sc >> 3];
        let bit = 1u8 << (sc & 7);
        if down {
            *byte |= bit;
        } else {
            *byte &= !bit;
        }
    }
}

static BRIDGE: OnceLock<Arc<BridgeShared>> = OnceLock::new();
static HELD: Mutex<Option<HeldState>> = Mutex::new(None);
static CACHED_IP: Mutex<Option<(Instant, Option<String>)>> = Mutex::new(None);

fn device_name() -> String {
    #[cfg(target_os = "ios")]
    {
        let mut buf = [0u8; 64];
        let mut len = buf.len() - 1;
        let ok = unsafe {
            libc::sysctlbyname(
                c"hw.machine".as_ptr(),
                buf.as_mut_ptr().cast(),
                &mut len,
                std::ptr::null_mut(),
                0,
            ) == 0
        };
        if ok && len > 0 {
            let s = String::from_utf8_lossy(&buf[..len])
                .trim_end_matches('\0')
                .to_string();
            if !s.is_empty() {
                return s;
            }
        }
        return "iPadOS".into();
    }
    #[cfg(ps5)]
    {
        return "PlayStation 5".into();
    }
    #[cfg(not(any(target_os = "ios", ps5)))]
    {
        "Rustudio".into()
    }
}

/// Initializes desktop-style UI mode and starts the UDP listener on iOS.
pub fn init_desktop_mode() {
    #[cfg(any(target_os = "ios", ps5))]
    {
        rustudio_core::rustudio_settings::set_touch_device(false);
        if !rustudio_core::rustudio_settings::has_mobile_ui_override() {
            rustudio_core::rustudio_settings::set_mobile_ui_session(false);
        }
        ensure_started();
    }
}

/// Starts the background UDP receiver and TCP sidecar listener once (idempotent).
pub fn ensure_started() {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = BRIDGE.get_or_init(|| {
            let shared = Arc::new(BridgeShared {
                port: DEFAULT_PORT,
                sidecar_port: DEFAULT_SIDECAR_PORT,
                device_name: device_name(),
                win_w: AtomicU16::new(0),
                win_h: AtomicU16::new(0),
                px_w: AtomicU16::new(0),
                px_h: AtomicU16::new(0),
                mcp_lan_port: AtomicU16::new(0),
                rx_packets: AtomicU32::new(0),
                screenshot_requested: AtomicBool::new(false),
                wake_ctx: Mutex::new(None),
                last_synced_clip: Mutex::new(String::new()),
                pending_copy_poll_at: Mutex::new(None),
                sidecar_tx: Mutex::new(None),
                rx: Mutex::new(RxState::default()),
            });
            let worker = Arc::clone(&shared);
            let _ = std::thread::Builder::new()
                .name("kbm-bridge-rx".into())
                .spawn(move || rx_loop(worker));
            let sidecar_worker = Arc::clone(&shared);
            let _ = std::thread::Builder::new()
                .name("kbm-bridge-sidecar".into())
                .spawn(move || sidecar_accept_loop(sidecar_worker));
            shared
        });
    }
}

/// True when the PC bridge has an active TCP sidecar connected for clipboard/screenshot sync.
pub fn sidecar_connected() -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let Some(b) = BRIDGE.get() else {
            return false;
        };
        b.sidecar_tx.lock().is_ok_and(|g| g.is_some())
    }
    #[cfg(target_arch = "wasm32")]
    {
        false
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn sidecar_send(shared: &BridgeShared, msg_type: u8, payload: Vec<u8>) -> bool {
    let Ok(mut guard) = shared.sidecar_tx.lock() else {
        return false;
    };
    let Some(tx) = guard.as_ref() else {
        return false;
    };
    if tx.send((msg_type, payload)).is_err() {
        *guard = None;
        return false;
    }
    true
}

/// Mirrors a locally copied text string (from `OutputCommand::CopyText` or pasteboard polling)
/// to the connected desktop bridge over the TCP sidecar.
pub fn on_local_clipboard_copy(text: &str) {
    if !is_desktop_kbm_mode() || text.is_empty() {
        return;
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let Some(shared) = BRIDGE.get() else {
            return;
        };
        if let Ok(mut last) = shared.last_synced_clip.lock() {
            if *last == text {
                return;
            }
            *last = text.to_string();
        }
        let _ = sidecar_send(shared, SIDE_CLIP_TEXT, text.as_bytes().to_vec());
    }
}

/// Consumes a pending screenshot request triggered by the desktop bridge (e.g. `PrintScreen`).
pub fn take_screenshot_request() -> bool {
    if !is_desktop_kbm_mode() {
        return false;
    }
    BRIDGE
        .get()
        .is_some_and(|b| b.screenshot_requested.swap(false, Ordering::AcqRel))
}

/// Encodes `image` as PNG on a background thread and streams it to the connected PC bridge.
pub fn send_screenshot_png(image: &egui::ColorImage) {
    if !is_desktop_kbm_mode() {
        return;
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let Some(shared) = BRIDGE.get().cloned() else {
            return;
        };
        if !sidecar_connected() {
            return;
        }
        let [w, h] = image.size;
        if w == 0 || h == 0 {
            return;
        }
        let mut rgba = Vec::with_capacity(w * h * 4);
        for c in &image.pixels {
            rgba.extend_from_slice(&[c.r(), c.g(), c.b(), 255]);
        }
        let _ = std::thread::Builder::new()
            .name("kbm-bridge-shot".into())
            .spawn(move || {
                use image::ImageEncoder;
                let mut png_bytes = Vec::new();
                if image::codecs::png::PngEncoder::new(&mut png_bytes)
                    .write_image(&rgba, w as u32, h as u32, image::ExtendedColorType::Rgba8)
                    .is_ok()
                {
                    let _ = sidecar_send(&shared, SIDE_SCREENSHOT_PNG, png_bytes);
                }
            });
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn sidecar_write_frame(mut stream: &TcpStream, msg_type: u8, payload: &[u8]) -> std::io::Result<()> {
    let len = payload.len() as u32;
    let mut header = [0u8; SIDECAR_HEADER_LEN];
    header[0..4].copy_from_slice(&SIDECAR_MAGIC);
    header[4] = msg_type;
    header[5..9].copy_from_slice(&len.to_le_bytes());
    stream.write_all(&header)?;
    if !payload.is_empty() {
        stream.write_all(payload)?;
    }
    stream.flush()
}

#[cfg(not(target_arch = "wasm32"))]
fn sidecar_read_frame(mut stream: &TcpStream) -> std::io::Result<(u8, Vec<u8>)> {
    let mut header = [0u8; SIDECAR_HEADER_LEN];
    stream.read_exact(&mut header)?;
    if header[0..4] != SIDECAR_MAGIC {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "bad sidecar magic"));
    }
    let msg_type = header[4];
    let len = u32::from_le_bytes([header[5], header[6], header[7], header[8]]) as usize;
    if len > SIDECAR_MAX_PAYLOAD {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "sidecar payload too large"));
    }
    let mut payload = vec![0u8; len];
    if len > 0 {
        stream.read_exact(&mut payload)?;
    }
    Ok((msg_type, payload))
}

#[cfg(not(target_arch = "wasm32"))]
fn sidecar_accept_loop(shared: Arc<BridgeShared>) {
    let bind_addr = SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, shared.sidecar_port);
    let listener = match TcpListener::bind(bind_addr) {
        Ok(l) => l,
        Err(e) => {
            log::warn!(target: "rustudio::kbm_bridge", "failed to bind TCP sidecar :{}: {e}", shared.sidecar_port);
            #[cfg(ps5)]
            eprintln!("[kbm-bridge] failed to bind TCP sidecar :{}: {e}", shared.sidecar_port);
            return;
        }
    };
    log::info!(target: "rustudio::kbm_bridge", "WiFi KBM sidecar listening on TCP 0.0.0.0:{}", shared.sidecar_port);

    loop {
        let (stream, peer_sock) = match listener.accept() {
            Ok(v) => v,
            Err(e) => {
                #[cfg(ps5)]
                eprintln!("[kbm-bridge] sidecar accept error: {e}");
                std::thread::sleep(Duration::from_millis(50));
                continue;
            }
        };
        let SocketAddr::V4(peer) = peer_sock else {
            continue;
        };
        // Only accept sidecar connections from the active UDP peer IP (when known).
        let peer_allowed = shared
            .rx
            .lock()
            .is_ok_and(|rx| rx.peer_ip.is_none_or(|active| active == *peer.ip()));
        if !peer_allowed {
            log::warn!(target: "rustudio::kbm_bridge", "rejected TCP sidecar from unexpected peer {}", peer.ip());
            #[cfg(ps5)]
            eprintln!("[kbm-bridge] rejected TCP sidecar from unexpected peer {}", peer.ip());
            continue;
        }
        let _ = stream.set_nodelay(true);
        let _ = stream.set_read_timeout(None);
        let stream = Arc::new(stream);
        let writer_stream = Arc::clone(&stream);
        #[cfg(ps5)]
        eprintln!("[kbm-bridge] TCP sidecar connected from {}", peer);

        let (tx, rx) = mpsc::channel::<(u8, Vec<u8>)>();
        if let Ok(mut guard) = shared.sidecar_tx.lock() {
            *guard = Some(tx);
        }
        let _ = std::thread::Builder::new()
            .name("kbm-bridge-sidecar-tx".into())
            .spawn(move || {
                while let Ok((msg_type, payload)) = rx.recv() {
                    if sidecar_write_frame(&writer_stream, msg_type, &payload).is_err() {
                        break;
                    }
                }
            });

        loop {
            match sidecar_read_frame(&stream) {
                Ok((SIDE_CLIP_TEXT, payload)) => {
                    if let Ok(text) = String::from_utf8(payload) {
                        if !text.is_empty() {
                            #[cfg(ps5)]
                            eprintln!("[kbm-bridge] sidecar rx SIDE_CLIP_TEXT ({} bytes)", text.len());
                            if let Ok(mut last) = shared.last_synced_clip.lock() {
                                *last = text.clone();
                            }
                            #[cfg(target_os = "ios")]
                            rustudio_core::ios_ffi::clipboard_set(&text);
                            #[cfg(ps5)]
                            crate::android_bridge::clipboard_set(&text);
                        }
                    }
                }
                Ok((SIDE_PASTE_TEXT, payload)) => {
                    if let Some((&shift_byte, rest)) = payload.split_first() {
                        if let Ok(text) = String::from_utf8(rest.to_vec()) {
                            if !text.is_empty() {
                                #[cfg(ps5)]
                                eprintln!("[kbm-bridge] sidecar rx SIDE_PASTE_TEXT ({} bytes)", text.len());
                                if let Ok(mut last) = shared.last_synced_clip.lock() {
                                    *last = text.clone();
                                }
                                #[cfg(target_os = "ios")]
                                rustudio_core::ios_ffi::clipboard_set(&text);
                                #[cfg(ps5)]
                                crate::android_bridge::clipboard_set(&text);
                                if let Ok(mut rx_st) = shared.rx.lock() {
                                    rx_st.enqueue(QueuedEvent::Paste {
                                        text,
                                        shift: shift_byte != 0,
                                    });
                                }
                                if let Ok(guard) = shared.wake_ctx.lock() {
                                    if let Some(ctx) = guard.as_ref() {
                                        ctx.request_repaint();
                                    }
                                }
                            }
                        }
                    }
                }
                Ok((SIDE_SCREENSHOT_REQ, _)) => {
                    shared.screenshot_requested.store(true, Ordering::Release);
                    if let Ok(guard) = shared.wake_ctx.lock() {
                        if let Some(ctx) = guard.as_ref() {
                            ctx.request_repaint();
                        }
                    }
                }
                Ok(_) => {}
                Err(_e) => {
                    #[cfg(ps5)]
                    eprintln!("[kbm-bridge] sidecar disconnected: {_e}");
                    break;
                }
            }
        }
        if let Ok(mut guard) = shared.sidecar_tx.lock() {
            *guard = None;
        }
    }
}

/// Registers the egui `Context` so incoming UDP packets wake the UI loop immediately.
pub fn register_context(ctx: &egui::Context) {
    ensure_started();
    if let Some(b) = BRIDGE.get() {
        if let Ok(mut guard) = b.wake_ctx.lock() {
            *guard = Some(ctx.clone());
        }
    }
}

/// Updates cached window dimensions and active LAN MCP port reported in discovery/pong packets.
pub fn update_metrics(win_w: u16, win_h: u16, px_w: u16, px_h: u16, mcp_lan_port: u16) {
    if let Some(b) = BRIDGE.get() {
        if win_w > 0 && win_h > 0 {
            b.win_w.store(win_w, Ordering::Relaxed);
            b.win_h.store(win_h, Ordering::Relaxed);
        }
        if px_w > 0 && px_h > 0 {
            b.px_w.store(px_w, Ordering::Relaxed);
            b.px_h.store(px_h, Ordering::Relaxed);
        }
        b.mcp_lan_port.store(mcp_lan_port, Ordering::Relaxed);
    }
}

/// True while a desktop KBM sender has sent packets within the last few seconds.
pub fn is_connected() -> bool {
    let Some(b) = BRIDGE.get() else {
        return false;
    };
    let Ok(rx) = b.rx.lock() else {
        return false;
    };
    rx.last_rx.is_some_and(|t| t.elapsed() < CONNECTED_TIMEOUT)
}

#[cfg(not(target_arch = "wasm32"))]
fn rx_loop(shared: Arc<BridgeShared>) {
    let bind_addr = SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, shared.port);
    let sock = match UdpSocket::bind(bind_addr) {
        Ok(s) => s,
        Err(e) => {
            log::warn!(target: "rustudio::kbm_bridge", "failed to bind UDP :{}: {e}", shared.port);
            return;
        }
    };
    let _ = sock.set_broadcast(true);
    let _ = sock.set_read_timeout(Some(Duration::from_millis(250)));
    log::info!(target: "rustudio::kbm_bridge", "WiFi KBM bridge listening on UDP 0.0.0.0:{}", shared.port);

    let mut buf = [0u8; 512];
    loop {
        match sock.recv_from(&mut buf) {
            Ok((n, SocketAddr::V4(peer))) => {
                if handle_packet(&shared, &sock, &buf[..n], peer) {
                    if let Ok(guard) = shared.wake_ctx.lock() {
                        if let Some(ctx) = guard.as_ref() {
                            ctx.request_repaint();
                        }
                    }
                }
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock || e.kind() == std::io::ErrorKind::TimedOut => {}
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => {
                log::warn!(target: "rustudio::kbm_bridge", "recv_from error: {e}");
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[inline]
fn write_header(buf: &mut [u8], msg_type: u8, seq: u32, session_id: u32) {
    buf[0] = MAGIC[0];
    buf[1] = MAGIC[1];
    buf[2] = VERSION;
    buf[3] = msg_type;
    buf[4..8].copy_from_slice(&seq.to_le_bytes());
    buf[8..12].copy_from_slice(&session_id.to_le_bytes());
}

/// Processes a single UDP packet. Returns `true` when UI input state changed and a repaint should be requested.
#[cfg(not(target_arch = "wasm32"))]
fn handle_packet(shared: &BridgeShared, sock: &UdpSocket, pkt: &[u8], peer: SocketAddrV4) -> bool {
    if pkt.len() < HEADER_LEN || pkt[0..2] != MAGIC || pkt[2] != VERSION {
        return false;
    }
    let msg_type = pkt[3];
    let seq = u32::from_le_bytes([pkt[4], pkt[5], pkt[6], pkt[7]]);
    let session_id = u32::from_le_bytes([pkt[8], pkt[9], pkt[10], pkt[11]]);

    if msg_type == MSG_DISCOVER_REQ {
        let mut resp = [0u8; 100];
        let name_bytes = shared.device_name.as_bytes();
        let name_len = name_bytes.len().min(63);
        let ww = shared.win_w.load(Ordering::Relaxed);
        let wh = shared.win_h.load(Ordering::Relaxed);
        let pw = shared.px_w.load(Ordering::Relaxed);
        let ph = shared.px_h.load(Ordering::Relaxed);
        let mcp_port = shared.mcp_lan_port.load(Ordering::Relaxed);

        write_header(&mut resp, MSG_DISCOVER_RESP, seq, session_id);
        resp[12..14].copy_from_slice(&ww.to_le_bytes());
        resp[14..16].copy_from_slice(&wh.to_le_bytes());
        resp[16..18].copy_from_slice(&pw.to_le_bytes());
        resp[18..20].copy_from_slice(&ph.to_le_bytes());
        resp[20] = name_len as u8;
        resp[21..21 + name_len].copy_from_slice(&name_bytes[..name_len]);
        resp[21 + name_len..23 + name_len].copy_from_slice(&mcp_port.to_le_bytes());
        let _ = sock.send_to(&resp[..23 + name_len], peer);
        return false;
    }

    if msg_type == MSG_PING {
        if pkt.len() < HEADER_LEN + 8 {
            return false;
        }
        let client_us = u64::from_le_bytes(pkt[12..20].try_into().unwrap());
        let ww = shared.win_w.load(Ordering::Relaxed);
        let wh = shared.win_h.load(Ordering::Relaxed);
        let mcp_port = shared.mcp_lan_port.load(Ordering::Relaxed);
        let mut flags = 0u8;
        if ww > 0 && wh > 0 {
            flags |= 0x01;
        }
        if mcp_port > 0 {
            flags |= 0x02;
        }
        let mut resp = [0u8; 27];
        write_header(&mut resp, MSG_PONG, seq, session_id);
        resp[12..20].copy_from_slice(&client_us.to_le_bytes());
        resp[20..22].copy_from_slice(&ww.to_le_bytes());
        resp[22..24].copy_from_slice(&wh.to_le_bytes());
        resp[24] = flags;
        resp[25..27].copy_from_slice(&mcp_port.to_le_bytes());
        let _ = sock.send_to(&resp, peer);
        return false;
    }

    if session_id == 0 {
        return false;
    }

    let now = Instant::now();
    shared.rx_packets.fetch_add(1, Ordering::Relaxed);

    let Ok(mut rx) = shared.rx.lock() else {
        return false;
    };

    match msg_type {
        MSG_RELEASE_ALL => {
            if session_id != rx.active_session_id {
                rx.reset_session(session_id, *peer.ip());
            }
            rx.last_rx = Some(now);
            rx.last_state_seq = seq;
            rx.last_motion_seq = seq;
            rx.pending_dx_fp16 = 0;
            rx.pending_dy_fp16 = 0;
            rx.target_mouse_buttons = 0;
            rx.target_key_bitmap = [0u8; KEY_BITMAP_BYTES];
            rx.has_target_bitmap = true;
            rx.bitmap_dirty = true;
            rx.pending_release_all = true;
            true
        }
        MSG_TEXT_UTF8 => {
            if pkt.len() < HEADER_LEN + 5 {
                return false;
            }
            let event_id = u32::from_le_bytes([pkt[12], pkt[13], pkt[14], pkt[15]]);
            let text_len = pkt[16] as usize;
            if text_len == 0 || text_len > TEXT_MAX_LEN || pkt.len() < HEADER_LEN + 5 + text_len {
                return false;
            }
            if session_id != rx.active_session_id {
                rx.reset_session(session_id, *peer.ip());
            }
            rx.last_rx = Some(now);
            if event_id != 0 && event_id.wrapping_sub(rx.last_event_id) as i32 > 0 {
                if let Ok(text) = std::str::from_utf8(&pkt[17..17 + text_len]) {
                    rx.enqueue(QueuedEvent::Text(text.to_owned()));
                }
                rx.last_event_id = event_id;
                return true;
            }
            false
        }
        MSG_INPUT_FRAME => {
            if pkt.len() < INPUT_BASE_LEN {
                return false;
            }
            let dx_fp16 = i16::from_le_bytes([pkt[12], pkt[13]]);
            let dy_fp16 = i16::from_le_bytes([pkt[14], pkt[15]]);
            let mouse_buttons = pkt[16] & 0x1f;
            let ev_count = pkt[17] as usize;
            let has_bitmap = pkt[18] != 0;
            if ev_count > MAX_FRAME_EVENTS {
                return false;
            }
            let expected = INPUT_BASE_LEN
                + ev_count * EVENT_WIRE_LEN
                + if has_bitmap { KEY_BITMAP_BYTES } else { 0 };
            if pkt.len() < expected {
                return false;
            }
            if session_id != rx.active_session_id {
                rx.reset_session(session_id, *peer.ip());
            } else {
                rx.peer_ip = Some(*peer.ip());
            }
            rx.last_rx = Some(now);

            let mut changed = false;
            if seq.wrapping_sub(rx.last_motion_seq) as i32 > 0 {
                if dx_fp16 != 0 || dy_fp16 != 0 {
                    rx.pending_dx_fp16 = rx.pending_dx_fp16.saturating_add(dx_fp16 as i32);
                    rx.pending_dy_fp16 = rx.pending_dy_fp16.saturating_add(dy_fp16 as i32);
                    changed = true;
                }
                rx.last_motion_seq = seq;
            }

            let ev_base = INPUT_BASE_LEN;
            for i in 0..ev_count {
                let off = ev_base + i * EVENT_WIRE_LEN;
                let event_id = u32::from_le_bytes([pkt[off], pkt[off + 1], pkt[off + 2], pkt[off + 3]]);
                let kind = pkt[off + 4];
                let flags = pkt[off + 5];
                let a = i16::from_le_bytes([pkt[off + 6], pkt[off + 7]]);
                let b = i16::from_le_bytes([pkt[off + 8], pkt[off + 9]]);
                if event_id != 0 && event_id.wrapping_sub(rx.last_event_id) as i32 > 0 {
                    let repeat = (flags & EV_FLAG_REPEAT) != 0;
                    match kind {
                        EV_KEY_DOWN => rx.enqueue(QueuedEvent::Key {
                            scancode: a as u16,
                            down: true,
                            repeat,
                        }),
                        EV_KEY_UP => rx.enqueue(QueuedEvent::Key {
                            scancode: a as u16,
                            down: false,
                            repeat: false,
                        }),
                        EV_MOUSE_BTN_DOWN => rx.enqueue(QueuedEvent::MouseButton {
                            button: a as u8,
                            down: true,
                        }),
                        EV_MOUSE_BTN_UP => rx.enqueue(QueuedEvent::MouseButton {
                            button: a as u8,
                            down: false,
                        }),
                        EV_WHEEL => rx.enqueue(QueuedEvent::Wheel {
                            x: a as f32 / 16.0,
                            y: b as f32 / 16.0,
                        }),
                        _ => {}
                    }
                    rx.last_event_id = event_id;
                    changed = true;
                }
            }

            if seq.wrapping_sub(rx.last_state_seq) as i32 >= 0 {
                rx.last_state_seq = seq;
                if rx.target_mouse_buttons != mouse_buttons {
                    changed = true;
                }
                rx.target_mouse_buttons = mouse_buttons;
                if has_bitmap {
                    let bmp_off = ev_base + ev_count * EVENT_WIRE_LEN;
                    let bmp_slice = &pkt[bmp_off..bmp_off + KEY_BITMAP_BYTES];
                    if rx.target_key_bitmap != bmp_slice {
                        changed = true;
                    }
                    rx.target_key_bitmap.copy_from_slice(bmp_slice);
                    rx.has_target_bitmap = true;
                }
                rx.bitmap_dirty = true;
            }
            changed
        }
        _ => false,
    }
}

/// Converts a bridge mouse button bitmask (`bit0=L, bit1=M, bit2=R`) into
/// `crate::virtual_mouse` bitmask (`PRIMARY=1, SECONDARY=2, TERTIARY=4`).
#[inline]
fn to_vm_button_mask(bridge_mask: u8) -> i32 {
    let mut out = 0;
    if (bridge_mask & (1 << 0)) != 0 {
        out |= crate::virtual_mouse::BUTTON_PRIMARY;
    }
    if (bridge_mask & (1 << 1)) != 0 {
        out |= crate::virtual_mouse::BUTTON_TERTIARY;
    }
    if (bridge_mask & (1 << 2)) != 0 {
        out |= crate::virtual_mouse::BUTTON_SECONDARY;
    }
    out
}

/// Converts a bridge button number (`1=L, 2=M, 3=R`) into `crate::virtual_mouse` bit.
#[inline]
fn to_vm_button_bit(button: u8) -> i32 {
    match button {
        1 => crate::virtual_mouse::BUTTON_PRIMARY,
        2 => crate::virtual_mouse::BUTTON_TERTIARY,
        3 => crate::virtual_mouse::BUTTON_SECONDARY,
        _ => 0,
    }
}

/// Maps USB HID Usage Page 0x07 / SDL3 scancode (`4..=231`) to `egui::Key`.
pub fn scancode_to_egui_key(sc: u16) -> Option<egui::Key> {
    use egui::Key;
    Some(match sc {
        4 => Key::A, 5 => Key::B, 6 => Key::C, 7 => Key::D,
        8 => Key::E, 9 => Key::F, 10 => Key::G, 11 => Key::H,
        12 => Key::I, 13 => Key::J, 14 => Key::K, 15 => Key::L,
        16 => Key::M, 17 => Key::N, 18 => Key::O, 19 => Key::P,
        20 => Key::Q, 21 => Key::R, 22 => Key::S, 23 => Key::T,
        24 => Key::U, 25 => Key::V, 26 => Key::W, 27 => Key::X,
        28 => Key::Y, 29 => Key::Z,

        30 | 89 => Key::Num1,
        31 | 90 => Key::Num2,
        32 | 91 => Key::Num3,
        33 | 92 => Key::Num4,
        34 | 93 => Key::Num5,
        35 | 94 => Key::Num6,
        36 | 95 => Key::Num7,
        37 | 96 => Key::Num8,
        38 | 97 => Key::Num9,
        39 | 98 => Key::Num0,

        40 | 88 => Key::Enter,
        41 => Key::Escape,
        42 => Key::Backspace,
        43 => Key::Tab,
        44 => Key::Space,
        45 | 86 => Key::Minus,
        46 | 103 => Key::Equals,
        47 => Key::OpenBracket,
        48 => Key::CloseBracket,
        49 | 100 => Key::Backslash,
        51 => Key::Semicolon,
        52 => Key::Quote,
        53 => Key::Backtick,
        54 | 133 => Key::Comma,
        55 | 99 => Key::Period,
        56 | 84 => Key::Slash,

        58 => Key::F1, 59 => Key::F2, 60 => Key::F3, 61 => Key::F4,
        62 => Key::F5, 63 => Key::F6, 64 => Key::F7, 65 => Key::F8,
        66 => Key::F9, 67 => Key::F10, 68 => Key::F11, 69 => Key::F12,
        104 => Key::F13, 105 => Key::F14, 106 => Key::F15, 107 => Key::F16,
        108 => Key::F17, 109 => Key::F18, 110 => Key::F19, 111 => Key::F20,

        73 => Key::Insert,
        74 => Key::Home,
        75 => Key::PageUp,
        76 => Key::Delete,
        77 => Key::End,
        78 => Key::PageDown,
        79 => Key::ArrowRight,
        80 => Key::ArrowLeft,
        81 => Key::ArrowDown,
        82 => Key::ArrowUp,
        87 => Key::Plus,
        _ => return None,
    })
}

fn is_modifier_scancode(sc: usize) -> bool {
    matches!(
        sc,
        SC_LCTRL | SC_LSHIFT | SC_LALT | SC_LSUPER | SC_RCTRL | SC_RSHIFT | SC_RALT | SC_RSUPER
    )
}

fn push_key_transition(
    held: &mut HeldState,
    raw_events: &mut Vec<egui::Event>,
    sc: usize,
    down: bool,
    repeat: bool,
    paste_hydrated: &mut bool,
) {
    if sc == 0 || sc >= KEY_COUNT {
        return;
    }
    let currently_down = held.keys[sc];
    if !repeat && down == currently_down {
        return;
    }
    if !repeat {
        held.set_key_bit(sc, down);
    }

    let mods = held.current_modifiers();
    if mods != held.last_mods {
        held.last_mods = mods;
        raw_events.push(egui::Event::ModifiersChanged(mods));
    }

    if is_modifier_scancode(sc) {
        return;
    }

    let Some(key) = scancode_to_egui_key(sc as u16) else {
        return;
    };

    // Match desktop `egui-winit` clipboard event generation for Ctrl/Cmd + C/X/V.
    if down && !repeat && mods.command && !mods.alt {
        match key {
            egui::Key::C if !mods.shift => {
                raw_events.push(egui::Event::Copy);
                if let Some(b) = BRIDGE.get() {
                    if let Ok(mut poll) = b.pending_copy_poll_at.lock() {
                        *poll = Some(Instant::now() + Duration::from_millis(120));
                    }
                }
            }
            egui::Key::X if !mods.shift => {
                raw_events.push(egui::Event::Cut);
                if let Some(b) = BRIDGE.get() {
                    if let Ok(mut poll) = b.pending_copy_poll_at.lock() {
                        *poll = Some(Instant::now() + Duration::from_millis(120));
                    }
                }
            }
            egui::Key::V => {
                #[cfg(target_os = "ios")]
                let clip = rustudio_core::ios_ffi::clipboard_get().unwrap_or_default();
                #[cfg(ps5)]
                let clip = crate::android_bridge::clipboard_get().unwrap_or_default();
                #[cfg(not(any(target_os = "ios", ps5)))]
                let clip = String::new();
                let norm = clip.replace("\r\n", "\n").replace('\r', "\n");
                #[cfg(not(target_arch = "wasm32"))]
                crate::os_clipboard::note_paste_key(mods.shift);
                if !norm.is_empty() {
                    raw_events.push(egui::Event::Paste(norm));
                    *paste_hydrated = true;
                }
            }
            _ => {}
        }
    }

    raw_events.push(egui::Event::Key {
        key,
        physical_key: Some(key),
        pressed: down,
        repeat,
        modifiers: mods,
    });
}

fn apply_mouse_button(held: &mut HeldState, button: u8, down: bool) {
    if !(1..=5).contains(&button) {
        return;
    }
    let mask = 1u8 << (button - 1);
    let currently_down = (held.buttons & mask) != 0;
    if down == currently_down {
        return;
    }
    if down {
        held.buttons |= mask;
    } else {
        held.buttons &= !mask;
    }
    let vm_bit = to_vm_button_bit(button);
    if vm_bit != 0 {
        let action = if down {
            crate::virtual_mouse::ACTION_BUTTON_PRESS
        } else {
            crate::virtual_mouse::ACTION_BUTTON_RELEASE
        };
        crate::virtual_mouse::on_mouse_capture(
            action,
            0.0,
            0.0,
            to_vm_button_mask(held.buttons),
            vm_bit,
            0.0,
            0.0,
            -1.0,
            -1.0,
            true,
        );
    }
}

fn release_all_held(held: &mut HeldState, raw_events: &mut Vec<egui::Event>) {
    let mut paste_dummy = false;
    for b in 1..=5u8 {
        if (held.buttons & (1u8 << (b - 1))) != 0 {
            apply_mouse_button(held, b, false);
        }
    }
    for sc in 1..KEY_COUNT {
        if held.keys[sc] {
            push_key_transition(held, raw_events, sc, false, false, &mut paste_dummy);
        }
    }
    held.key_bitmap = [0u8; KEY_BITMAP_BYTES];
    let mods = held.current_modifiers();
    if mods != held.last_mods {
        held.last_mods = mods;
        raw_events.push(egui::Event::ModifiersChanged(mods));
    }
}

/// Drains incoming WiFi KBM packets into `raw.events` and `crate::virtual_mouse`.
///
/// On iOS with touch disabled, strips UIKit touch/pointer events beforehand so
/// finger touches on the screen never interfere with desktop KBM control.
/// Returns `true` if a clipboard `Event::Paste` was hydrated this frame.
pub fn drain_into_raw_input(ctx: &egui::Context, raw: &mut egui::RawInput) -> bool {
    if !is_desktop_kbm_mode() {
        return false;
    }
    ensure_started();

    if suppress_touch() {
        raw.events.retain(|ev| {
            !matches!(
                ev,
                egui::Event::Touch { .. }
                    | egui::Event::PointerMoved(_)
                    | egui::Event::PointerButton { .. }
                    | egui::Event::PointerGone
                    | egui::Event::MouseWheel { .. }
            )
        });
    }

    let Some(shared) = BRIDGE.get() else {
        return false;
    };

    // Keep cached window metrics fresh for discovery & pong packets.
    let screen = raw.screen_rect.unwrap_or_else(|| ctx.content_rect());
    if screen.is_positive() {
        let ppp = ctx.pixels_per_point().max(1.0);
        let ww = screen.width().round().clamp(1.0, u16::MAX as f32) as u16;
        let wh = screen.height().round().clamp(1.0, u16::MAX as f32) as u16;
        let pw = (screen.width() * ppp).round().clamp(1.0, u16::MAX as f32) as u16;
        let ph = (screen.height() * ppp).round().clamp(1.0, u16::MAX as f32) as u16;
        shared.win_w.store(ww, Ordering::Relaxed);
        shared.win_h.store(wh, Ordering::Relaxed);
        shared.px_w.store(pw, Ordering::Relaxed);
        shared.px_h.store(ph, Ordering::Relaxed);
    }

    let (
        release_all,
        dx_fp16,
        dy_fp16,
        target_buttons,
        do_reconcile,
        target_bitmap,
        last_rx,
        local_events,
    ) = {
        let Ok(mut rx) = shared.rx.lock() else {
            return false;
        };
        let release_all = std::mem::take(&mut rx.pending_release_all);
        let dx_fp16 = std::mem::take(&mut rx.pending_dx_fp16);
        let dy_fp16 = std::mem::take(&mut rx.pending_dy_fp16);
        let target_buttons = rx.target_mouse_buttons;
        let do_reconcile = rx.has_target_bitmap && rx.bitmap_dirty;
        rx.bitmap_dirty = false;
        let target_bitmap = rx.target_key_bitmap;
        let last_rx = rx.last_rx;
        let local_events: Vec<QueuedEvent> = rx.queue.drain(..).collect();
        (
            release_all,
            dx_fp16,
            dy_fp16,
            target_buttons,
            do_reconcile,
            target_bitmap,
            last_rx,
            local_events,
        )
    };

    let Ok(mut held_guard) = HELD.lock() else {
        return false;
    };
    let held = held_guard.get_or_insert_with(HeldState::default);

    // Ensure the desktop vector cursor is active as soon as the app boots in Desktop KBM mode.
    if !held.cursor_announced {
        held.cursor_announced = true;
        crate::virtual_mouse::on_hardware_mouse_detected(true);
        crate::virtual_mouse::on_pointer_capture_changed(true);
    }

    let mut paste_hydrated = false;

    if release_all {
        release_all_held(held, &mut raw.events);
    }

    if dx_fp16 != 0 || dy_fp16 != 0 {
        let dx = dx_fp16 as f32 / 16.0;
        let dy = dy_fp16 as f32 / 16.0;
        crate::virtual_mouse::on_mouse_capture(
            crate::virtual_mouse::ACTION_MOVE,
            dx,
            dy,
            to_vm_button_mask(held.buttons),
            0,
            0.0,
            0.0,
            -1.0,
            -1.0,
            true,
        );
    }

    for ev in local_events {
        match ev {
            QueuedEvent::Key {
                scancode,
                down,
                repeat,
            } => {
                push_key_transition(
                    held,
                    &mut raw.events,
                    scancode as usize,
                    down,
                    repeat,
                    &mut paste_hydrated,
                );
            }
            QueuedEvent::MouseButton { button, down } => {
                apply_mouse_button(held, button, down);
            }
            QueuedEvent::Wheel { x, y } => {
                crate::virtual_mouse::on_mouse_capture(
                    crate::virtual_mouse::ACTION_SCROLL,
                    0.0,
                    0.0,
                    to_vm_button_mask(held.buttons),
                    0,
                    x,
                    y,
                    -1.0,
                    -1.0,
                    true,
                );
            }
            QueuedEvent::Text(text) => {
                if !text.is_empty() {
                    raw.events.push(egui::Event::Text(text));
                }
            }
            QueuedEvent::Paste { text, shift } => {
                let norm = text.replace("\r\n", "\n").replace('\r', "\n");
                #[cfg(not(target_arch = "wasm32"))]
                crate::os_clipboard::note_paste_key(shift);
                if !norm.is_empty() {
                    raw.events.push(egui::Event::Paste(norm));
                    paste_hydrated = true;
                }
            }
        }
    }

    // After Ctrl+C / Ctrl+X, poll the iOS pasteboard once shortly after so copies
    // triggered inside plugins/TextBoxes that bypass OutputCommand::CopyText still mirror to PC.
    #[cfg(target_os = "ios")]
    {
        let poll_due = shared
            .pending_copy_poll_at
            .lock()
            .ok()
            .and_then(|mut slot| {
                if slot.is_some_and(|at| Instant::now() >= at) {
                    slot.take()
                } else {
                    None
                }
            })
            .is_some();
        if poll_due {
            if let Some(clip) = rustudio_core::ios_ffi::clipboard_get() {
                on_local_clipboard_copy(&clip);
            }
        } else if shared
            .pending_copy_poll_at
            .lock()
            .is_ok_and(|slot| slot.is_some())
        {
            ctx.request_repaint_after(Duration::from_millis(60));
        }
    }

    if let Some(last) = last_rx {
        if held.has_any_held() && last.elapsed() > WATCHDOG_TIMEOUT {
            release_all_held(held, &mut raw.events);
            return paste_hydrated;
        }
    }

    if do_reconcile {
        if target_buttons != held.buttons {
            for b in 1..=5u8 {
                let want = (target_buttons & (1u8 << (b - 1))) != 0;
                apply_mouse_button(held, b, want);
            }
        }
        for byte_idx in 0..KEY_BITMAP_BYTES {
            let diff = target_bitmap[byte_idx] ^ held.key_bitmap[byte_idx];
            if diff == 0 {
                continue;
            }
            for bit in 0..8usize {
                if (diff & (1u8 << bit)) == 0 {
                    continue;
                }
                let sc = (byte_idx << 3) + bit;
                if sc == 0 || sc >= KEY_COUNT {
                    continue;
                }
                let want = (target_bitmap[byte_idx] & (1u8 << bit)) != 0;
                push_key_transition(held, &mut raw.events, sc, want, false, &mut paste_hydrated);
            }
        }
    }

    paste_hydrated
}

fn cached_local_ip() -> String {
    if let Ok(mut guard) = CACHED_IP.lock() {
        let refresh = guard
            .as_ref()
            .is_none_or(|(at, _)| at.elapsed() > Duration::from_secs(3));
        if refresh {
            *guard = Some((Instant::now(), local_lan_ip()));
        }
        if let Some((_, Some(ip))) = guard.as_ref() {
            return ip.clone();
        }
    }
    "<check WiFi>".into()
}

/// Paints a small, non-intrusive connection pill in the bottom-right corner on
/// iOS while waiting for `rustudio-kbm-bridge` so the user can see the iPad IP,
/// UDP port, and active LAN MCP port at a glance. Once connected, collapses to
/// a tiny green indicator dot so the workspace stays uncluttered.
pub fn paint_status_overlay(ctx: &egui::Context) {
    if !is_desktop_kbm_mode() {
        return;
    }
    let Some(shared) = BRIDGE.get() else {
        return;
    };
    let connected = is_connected();
    let mcp_port = shared.mcp_lan_port.load(Ordering::Relaxed);
    let screen = ctx.content_rect();
    if !screen.is_positive() {
        return;
    }

    let layer = egui::LayerId::new(egui::Order::Foreground, egui::Id::new("kbm_bridge_status_pill"));
    let painter = ctx.layer_painter(layer);

    if connected {
        let dot_pos = egui::pos2(screen.max.x - 10.0, screen.max.y - 10.0);
        painter.circle_filled(dot_pos, 3.5, egui::Color32::from_rgba_unmultiplied(52, 199, 89, 170));
        return;
    }

    let ip = cached_local_ip();
    let label = if mcp_port > 0 {
        format!("KBM {ip}:{}  |  MCP :{mcp_port}", shared.port)
    } else {
        format!("KBM {ip}:{}", shared.port)
    };
    let font = egui::FontId::monospace(11.0);
    let galley = painter.layout_no_wrap(label, font, egui::Color32::from_rgb(230, 234, 240));
    let pad = egui::vec2(10.0, 5.0);
    let dot_space = 12.0;
    let size = egui::vec2(galley.size().x + pad.x * 2.0 + dot_space, galley.size().y + pad.y * 2.0);
    let rect = egui::Rect::from_min_size(
        egui::pos2(screen.max.x - size.x - 10.0, screen.max.y - size.y - 10.0),
        size,
    );
    painter.rect_filled(rect, 6.0, egui::Color32::from_rgba_unmultiplied(18, 20, 26, 215));
    painter.rect_stroke(
        rect,
        6.0,
        egui::Stroke::new(1.0, egui::Color32::from_rgba_unmultiplied(255, 255, 255, 36)),
        egui::StrokeKind::Inside,
    );
    painter.circle_filled(
        egui::pos2(rect.min.x + pad.x + 3.0, rect.center().y),
        3.5,
        egui::Color32::from_rgb(250, 176, 5),
    );
    painter.galley(
        egui::pos2(rect.min.x + pad.x + dot_space, rect.min.y + pad.y),
        galley,
        egui::Color32::WHITE,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scancode_mapping_covers_core_studio_keys() {
        assert_eq!(scancode_to_egui_key(4), Some(egui::Key::A));
        assert_eq!(scancode_to_egui_key(26), Some(egui::Key::W));
        assert_eq!(scancode_to_egui_key(40), Some(egui::Key::Enter));
        assert_eq!(scancode_to_egui_key(41), Some(egui::Key::Escape));
        assert_eq!(scancode_to_egui_key(42), Some(egui::Key::Backspace));
        assert_eq!(scancode_to_egui_key(43), Some(egui::Key::Tab));
        assert_eq!(scancode_to_egui_key(44), Some(egui::Key::Space));
        assert_eq!(scancode_to_egui_key(62), Some(egui::Key::F5));
        assert_eq!(scancode_to_egui_key(76), Some(egui::Key::Delete));
        assert_eq!(scancode_to_egui_key(82), Some(egui::Key::ArrowUp));
    }

    #[test]
    fn button_bitmask_maps_middle_and_right_correctly() {
        assert_eq!(to_vm_button_mask(0b001), crate::virtual_mouse::BUTTON_PRIMARY);
        assert_eq!(to_vm_button_mask(0b010), crate::virtual_mouse::BUTTON_TERTIARY);
        assert_eq!(to_vm_button_mask(0b100), crate::virtual_mouse::BUTTON_SECONDARY);
        assert_eq!(
            to_vm_button_mask(0b111),
            crate::virtual_mouse::BUTTON_PRIMARY
                | crate::virtual_mouse::BUTTON_SECONDARY
                | crate::virtual_mouse::BUTTON_TERTIARY
        );
    }

    #[test]
    fn linux_ctrl_sets_egui_command_modifier_and_copy_event() {
        let mut held = HeldState::default();
        let mut events = Vec::new();
        let mut hydrated = false;

        push_key_transition(&mut held, &mut events, SC_LCTRL, true, false, &mut hydrated);
        assert!(held.current_modifiers().ctrl);
        assert!(held.current_modifiers().command);

        push_key_transition(&mut held, &mut events, 6 /* C */, true, false, &mut hydrated);
        assert!(events.iter().any(|e| matches!(e, egui::Event::Copy)));
        assert!(events.iter().any(|e| matches!(
            e,
            egui::Event::Key {
                key: egui::Key::C,
                pressed: true,
                modifiers,
                ..
            } if modifiers.command && modifiers.ctrl
        )));
    }
}
