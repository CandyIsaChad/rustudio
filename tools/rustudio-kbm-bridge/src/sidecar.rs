use std::ffi::c_void;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const SIDECAR_MAGIC: [u8; 4] = *b"RSXB";
pub const SIDECAR_HEADER_LEN: usize = 9;
pub const SIDECAR_MAX_PAYLOAD: usize = 32 * 1024 * 1024;
pub const SIDE_CLIP_TEXT: u8 = 0x01;
pub const SIDE_PASTE_TEXT: u8 = 0x02;
pub const SIDE_SCREENSHOT_REQ: u8 = 0x10;
pub const SIDE_SCREENSHOT_PNG: u8 = 0x11;

const BANNER_DURATION: Duration = Duration::from_secs(5);
const CLIP_POLL_INTERVAL: Duration = Duration::from_millis(400);

/// In-process clipboard backend.
///
/// On Wayland, `wl-paste` and `wl-copy` spawn a hidden `xdg_toplevel` window on
/// compositors without `zwlr_data_control_manager_v1` (such as GNOME Mutter),
/// which steals keyboard focus from `rustudio-kbm-bridge` and triggers an
/// infinite `Focused(false)` -> `exit_focus()` -> `Focused(true)` flicker loop.
/// Using `smithay-clipboard` attached to winit's own `wl_display` reads and
/// writes the Wayland clipboard completely in-process with zero focus stealing.
enum NativeClipboard {
    Wayland(smithay_clipboard::Clipboard),
    X11,
}

impl NativeClipboard {
    fn load_text(&self) -> Option<String> {
        match self {
            Self::Wayland(cb) => cb.load().ok(),
            Self::X11 => read_x11_clipboard_text(),
        }
    }

    fn store_text(&self, text: &str) -> bool {
        match self {
            Self::Wayland(cb) => {
                cb.store(text);
                true
            }
            Self::X11 => write_x11_clipboard_text(text),
        }
    }
}

struct SidecarShared {
    addr: SocketAddr,
    stop: AtomicBool,
    connected: AtomicBool,
    focused: AtomicBool,
    last_clip: Mutex<String>,
    pending_remote_clip: Mutex<Option<String>>,
    clipboard: Mutex<Option<NativeClipboard>>,
    tx: Mutex<Option<mpsc::Sender<(u8, Vec<u8>)>>>,
    banner: Mutex<Option<(Instant, String)>>,
    poll_lock: Mutex<()>,
    poll_cv: Condvar,
}

pub struct SidecarClient {
    shared: Arc<SidecarShared>,
    net_handle: Option<JoinHandle<()>>,
    poll_handle: Option<JoinHandle<()>>,
}

impl SidecarClient {
    pub fn start(udp_target: SocketAddr) -> Self {
        let addr = SocketAddr::new(udp_target.ip(), udp_target.port().saturating_add(1));
        let initial_clipboard = if is_wayland() {
            // Wayland clipboard is attached once the winit window creates its wl_display.
            None
        } else {
            Some(NativeClipboard::X11)
        };
        let shared = Arc::new(SidecarShared {
            addr,
            stop: AtomicBool::new(false),
            connected: AtomicBool::new(false),
            focused: AtomicBool::new(false),
            last_clip: Mutex::new(String::new()),
            pending_remote_clip: Mutex::new(None),
            clipboard: Mutex::new(initial_clipboard),
            tx: Mutex::new(None),
            banner: Mutex::new(None),
            poll_lock: Mutex::new(()),
            poll_cv: Condvar::new(),
        });
        let net_worker = Arc::clone(&shared);
        let net_handle = thread::Builder::new()
            .name("rustudio-kbm-sidecar".into())
            .spawn(move || sidecar_loop(net_worker))
            .ok();
        let poll_worker = Arc::clone(&shared);
        let poll_handle = thread::Builder::new()
            .name("rustudio-kbm-clip".into())
            .spawn(move || clipboard_poll_loop(poll_worker))
            .ok();
        Self {
            shared,
            net_handle,
            poll_handle,
        }
    }

    /// Attaches winit's `wl_display` so Wayland clipboard reads/writes happen
    /// natively in-process without opening popup windows or stealing focus.
    ///
    /// # Safety
    /// `display_ptr` must remain valid until `detach_clipboard()` is called
    /// (which must happen before the winit `EventLoop` exits).
    pub unsafe fn init_wayland_display(&self, display_ptr: *mut c_void) {
        if display_ptr.is_null() {
            return;
        }
        if let Ok(mut guard) = self.shared.clipboard.lock() {
            if !matches!(guard.as_ref(), Some(NativeClipboard::Wayland(_))) {
                let cb = unsafe { smithay_clipboard::Clipboard::new(display_ptr) };
                *guard = Some(NativeClipboard::Wayland(cb));
            }
        }
    }

    /// Drops the Wayland clipboard handle before `wl_display` is destroyed.
    pub fn detach_clipboard(&self) {
        if let Ok(mut guard) = self.shared.clipboard.lock() {
            *guard = None;
        }
    }

    pub fn is_connected(&self) -> bool {
        self.shared.connected.load(Ordering::Acquire)
    }

    /// Updates focus state for the background clipboard watcher (never blocks the UI thread).
    pub fn set_focused(&self, focused: bool) {
        let prev = self.shared.focused.swap(focused, Ordering::AcqRel);
        if focused && !prev {
            let _guard = self.shared.poll_lock.lock().unwrap();
            self.shared.poll_cv.notify_one();
        }
    }

    pub fn active_banner(&self) -> Option<String> {
        let mut guard = self.shared.banner.lock().ok()?;
        if let Some((at, msg)) = guard.as_ref() {
            if at.elapsed() < BANNER_DURATION {
                return Some(msg.clone());
            }
            *guard = None;
        }
        None
    }

    fn send(&self, msg_type: u8, payload: Vec<u8>) -> bool {
        let Ok(mut guard) = self.shared.tx.lock() else {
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

    /// Called on `Ctrl+V` / `Ctrl+Shift+V`: reads the native clipboard in-process;
    /// if it changed since last sync, sends atomic `SIDE_PASTE_TEXT` over TCP so
    /// the iPad pastes the exact new text with zero race condition.
    /// Returns `true` if handled over TCP (caller should skip raw UDP `V`).
    pub fn maybe_send_paste_override(&self, shift: bool) -> bool {
        if !self.is_connected() {
            return false;
        }
        let Some(text) = read_clipboard_shared(&self.shared) else {
            return false;
        };
        if text.is_empty() {
            return false;
        }
        let changed = self.shared.last_clip.lock().ok().is_some_and(|mut last| {
            if *last == text {
                false
            } else {
                *last = text.clone();
                true
            }
        });
        if !changed {
            return false;
        }
        let mut payload = Vec::with_capacity(1 + text.len());
        payload.push(u8::from(shift));
        payload.extend_from_slice(text.as_bytes());
        self.send(SIDE_PASTE_TEXT, payload)
    }

    /// Requests a full PNG screenshot from Rustudio on the iPad.
    pub fn request_screenshot(&self) -> bool {
        if self.send(SIDE_SCREENSHOT_REQ, Vec::new()) {
            set_banner_shared(&self.shared, "REQUESTING SCREENSHOT FROM IPAD...".to_string());
            true
        } else {
            set_banner_shared(
                &self.shared,
                "SCREENSHOT FAILED: SIDECAR NOT CONNECTED".to_string(),
            );
            false
        }
    }
}

impl Drop for SidecarClient {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        {
            let _guard = self.shared.poll_lock.lock().unwrap();
            self.shared.poll_cv.notify_all();
        }
        if let Ok(mut guard) = self.shared.tx.lock() {
            *guard = None;
        }
        if let Some(h) = self.poll_handle.take() {
            let _ = h.join();
        }
        if let Some(h) = self.net_handle.take() {
            let _ = h.join();
        }
        self.detach_clipboard();
    }
}

fn read_clipboard_shared(shared: &SidecarShared) -> Option<String> {
    let guard = shared.clipboard.lock().ok()?;
    guard.as_ref()?.load_text()
}

fn send_shared(shared: &SidecarShared, msg_type: u8, payload: Vec<u8>) -> bool {
    let Ok(mut guard) = shared.tx.lock() else {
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

fn clipboard_poll_loop(shared: Arc<SidecarShared>) {
    let mut was_focused = false;
    while !shared.stop.load(Ordering::Acquire) {
        let focused = shared.focused.load(Ordering::Acquire);
        if !focused || !shared.connected.load(Ordering::Acquire) {
            was_focused = focused;
            let guard = shared.poll_lock.lock().unwrap();
            let _ = shared.poll_cv.wait_timeout(guard, CLIP_POLL_INTERVAL);
            continue;
        }

        // Wait a short beat after regaining focus so smithay-clipboard receives
        // wl_keyboard.enter and the latest selection offer cleanly.
        if !was_focused {
            was_focused = true;
            thread::sleep(Duration::from_millis(80));
            if !shared.focused.load(Ordering::Acquire) || shared.stop.load(Ordering::Acquire) {
                continue;
            }
        }

        // Flush any remote clipboard text received while unfocused BEFORE reading local
        // clipboard so we never overwrite a newer iPad copy with stale PC text.
        let pending = shared
            .pending_remote_clip
            .lock()
            .ok()
            .and_then(|mut slot| slot.take());
        if let Some(text) = pending {
            let stored = shared
                .clipboard
                .lock()
                .ok()
                .and_then(|g| g.as_ref().map(|cb| cb.store_text(&text)))
                .unwrap_or(false);
            if stored {
                set_banner_shared(
                    &shared,
                    format!("COPIED FROM IPAD ({} CHARS)", text.len()),
                );
            }
            let guard = shared.poll_lock.lock().unwrap();
            let _ = shared.poll_cv.wait_timeout(guard, CLIP_POLL_INTERVAL);
            continue;
        }

        if let Some(text) = read_clipboard_shared(&shared) {
            if !text.is_empty() {
                let changed = shared.last_clip.lock().ok().is_some_and(|mut last| {
                    if *last == text {
                        false
                    } else {
                        *last = text.clone();
                        true
                    }
                });
                if changed && send_shared(&shared, SIDE_CLIP_TEXT, text.into_bytes()) {
                    set_banner_shared(&shared, "CLIPBOARD SYNCED -> IPAD".to_string());
                }
            }
        }

        let guard = shared.poll_lock.lock().unwrap();
        let _ = shared.poll_cv.wait_timeout(guard, CLIP_POLL_INTERVAL);
    }
}

fn write_frame(stream: &mut TcpStream, msg_type: u8, payload: &[u8]) -> std::io::Result<()> {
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

fn read_frame(stream: &mut TcpStream) -> std::io::Result<(u8, Vec<u8>)> {
    let mut header = [0u8; SIDECAR_HEADER_LEN];
    stream.read_exact(&mut header)?;
    if header[0..4] != SIDECAR_MAGIC {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "bad sidecar magic",
        ));
    }
    let msg_type = header[4];
    let len = u32::from_le_bytes([header[5], header[6], header[7], header[8]]) as usize;
    if len > SIDECAR_MAX_PAYLOAD {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "sidecar payload too large",
        ));
    }
    let mut payload = vec![0u8; len];
    if len > 0 {
        stream.read_exact(&mut payload)?;
    }
    Ok((msg_type, payload))
}

fn set_banner_shared(shared: &SidecarShared, msg: String) {
    if let Ok(mut guard) = shared.banner.lock() {
        *guard = Some((Instant::now(), msg));
    }
}

fn sidecar_loop(shared: Arc<SidecarShared>) {
    while !shared.stop.load(Ordering::Acquire) {
        let stream = match TcpStream::connect_timeout(&shared.addr, Duration::from_secs(2)) {
            Ok(s) => s,
            Err(_) => {
                thread::sleep(Duration::from_secs(2));
                continue;
            }
        };
        let _ = stream.set_nodelay(true);
        let Ok(mut writer_stream) = stream.try_clone() else {
            thread::sleep(Duration::from_secs(1));
            continue;
        };
        let (tx, rx) = mpsc::channel::<(u8, Vec<u8>)>();
        if let Ok(mut guard) = shared.tx.lock() {
            *guard = Some(tx);
        }
        shared.connected.store(true, Ordering::Release);
        {
            let _guard = shared.poll_lock.lock().unwrap();
            shared.poll_cv.notify_one();
        }
        println!("[sidecar] Connected to iPad cross-input channel at {}", shared.addr);

        let writer_handle = thread::Builder::new()
            .name("rustudio-kbm-sidecar-tx".into())
            .spawn(move || {
                while let Ok((msg_type, payload)) = rx.recv() {
                    if write_frame(&mut writer_stream, msg_type, &payload).is_err() {
                        break;
                    }
                }
            })
            .ok();

        let mut reader_stream = stream;
        let _ = reader_stream.set_read_timeout(None);
        loop {
            if shared.stop.load(Ordering::Acquire) {
                break;
            }
            match read_frame(&mut reader_stream) {
                Ok((SIDE_CLIP_TEXT, payload)) => {
                    if let Ok(text) = String::from_utf8(payload) {
                        if !text.is_empty() {
                            if let Ok(mut last) = shared.last_clip.lock() {
                                *last = text.clone();
                            }
                            let stored = if shared.focused.load(Ordering::Acquire) || !is_wayland() {
                                shared
                                    .clipboard
                                    .lock()
                                    .ok()
                                    .and_then(|g| g.as_ref().map(|cb| cb.store_text(&text)))
                                    .unwrap_or(false)
                            } else {
                                if let Ok(mut pending) = shared.pending_remote_clip.lock() {
                                    *pending = Some(text.clone());
                                }
                                false
                            };
                            if stored {
                                set_banner_shared(
                                    &shared,
                                    format!("COPIED FROM IPAD ({} CHARS)", text.len()),
                                );
                            }
                        }
                    }
                }
                Ok((SIDE_SCREENSHOT_PNG, payload)) => {
                    handle_incoming_screenshot(&shared, &payload);
                }
                Ok(_) => {}
                Err(_) => break,
            }
        }

        shared.connected.store(false, Ordering::Release);
        if let Ok(mut guard) = shared.tx.lock() {
            *guard = None;
        }
        if let Some(h) = writer_handle {
            let _ = h.join();
        }
        if !shared.stop.load(Ordering::Acquire) {
            thread::sleep(Duration::from_secs(1));
        }
    }
}

fn handle_incoming_screenshot(shared: &SidecarShared, png: &[u8]) {
    if png.is_empty() {
        return;
    }
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let dir = std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join("Pictures"))
        .unwrap_or_else(|| PathBuf::from("."));
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join(format!("rustudio-ipad-{secs}.png"));
    let saved = std::fs::write(&path, png).is_ok();
    let copied = write_clipboard_png(png);
    let kb = png.len() / 1024;
    if saved {
        println!(
            "[sidecar] Screenshot saved to {} ({} KB, clipboard={})",
            path.display(),
            kb,
            copied
        );
    } else {
        eprintln!(
            "[sidecar] Failed to save screenshot to {} (clipboard={})",
            path.display(),
            copied
        );
    }
    let msg = match (saved, copied) {
        (true, true) => format!("SCREENSHOT SAVED + COPIED ({kb} KB)"),
        (true, false) => format!("SCREENSHOT SAVED ({kb} KB)"),
        (false, true) => format!("SCREENSHOT COPIED ({kb} KB)"),
        (false, false) => "SCREENSHOT SAVE FAILED".to_string(),
    };
    set_banner_shared(shared, msg);
}

fn is_wayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
}

fn read_x11_clipboard_text() -> Option<String> {
    if let Ok(out) = Command::new("xclip")
        .args(["-o", "-selection", "clipboard"])
        .stderr(Stdio::null())
        .output()
    {
        if out.status.success() {
            return String::from_utf8(out.stdout).ok();
        }
        return None;
    }
    if let Ok(out) = Command::new("xsel")
        .args(["-ob"])
        .stderr(Stdio::null())
        .output()
    {
        if out.status.success() {
            return String::from_utf8(out.stdout).ok();
        }
    }
    None
}

fn write_clipboard_bytes(program: &str, args: &[&str], bytes: &[u8]) -> bool {
    let Ok(mut child) = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    if let Some(mut stdin) = child.stdin.take() {
        if stdin.write_all(bytes).is_err() {
            return false;
        }
    }
    child.wait().is_ok_and(|s| s.success())
}

fn write_x11_clipboard_text(text: &str) -> bool {
    if write_clipboard_bytes("xclip", &["-selection", "clipboard"], text.as_bytes()) {
        return true;
    }
    write_clipboard_bytes("xsel", &["-ib"], text.as_bytes())
}

fn write_clipboard_png(png: &[u8]) -> bool {
    if is_wayland() && write_clipboard_bytes("wl-copy", &["--type", "image/png"], png) {
        return true;
    }
    write_clipboard_bytes(
        "xclip",
        &["-selection", "clipboard", "-t", "image/png"],
        png,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidecar_frame_header_matches_spec() {
        let mut buf = [0u8; SIDECAR_HEADER_LEN];
        buf[0..4].copy_from_slice(&SIDECAR_MAGIC);
        buf[4] = SIDE_CLIP_TEXT;
        buf[5..9].copy_from_slice(&5u32.to_le_bytes());
        assert_eq!(&buf[0..4], b"RSXB");
        assert_eq!(buf[4], 0x01);
        assert_eq!(u32::from_le_bytes(buf[5..9].try_into().unwrap()), 5);
    }
}
