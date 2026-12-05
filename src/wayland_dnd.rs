//! OS drag-and-drop support and cursor-position capture across all platforms.
//!
//! - **Linux Wayland**: `winit 0.30` has no Wayland DnD implementation, so we
//!   attach a `wl_data_device` on winit's `wl_display` connection, accept
//!   `text/uri-list` / `x-special/gnome-copied-files`, capture exact surface
//!   coordinates from `Enter`/`Motion`, and automatically rebind the
//!   `wl_data_device` whenever a secondary viewport spawns `smithay-clipboard`
//!   (which otherwise steals DnD focus on Hyprland/wlroots compositors).
//! - **Linux X11 / Windows / macOS**: `winit 0.30` delivers `DroppedFile`
//!   without emitting `CursorMoved` during an OS drag, leaving egui's pointer
//!   stale. We query the live OS pointer relative to the window on drop.
//! - **Web (`wasm32`)**: `eframe`'s DOM `drop` listener does not update egui's
//!   pointer position. We attach a capture-phase `dragover`/`drop` listener on
//!   the canvas to record the exact drop coordinates.

use std::path::PathBuf;

#[cfg(all(unix, not(target_os = "macos"), not(target_os = "ios")))]
#[derive(Debug)]
struct WaylandDroppedFile(PathBuf);

#[cfg(all(unix, not(target_os = "macos"), not(target_os = "ios")))]
impl egui::DroppedFile for WaylandDroppedFile {
    fn path(&self) -> &std::path::Path {
        &self.0
    }

    fn bytes(&self) -> Result<Vec<u8>, String> {
        std::fs::read(&self.0).map_err(|e| e.to_string())
    }
}

/// Parses a `text/uri-list` or `x-special/gnome-copied-files` payload into local file paths.
pub fn parse_uri_list(raw: &[u8]) -> Vec<PathBuf> {
    let text = String::from_utf8_lossy(raw);
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line == "copy" || line == "cut" {
            continue;
        }
        let Some(rest) = line.strip_prefix("file://") else {
            continue;
        };
        let encoded_path = if let Some(after_localhost) = rest.strip_prefix("localhost/") {
            format!("/{after_localhost}")
        } else if rest.starts_with('/') {
            rest.to_string()
        } else {
            continue;
        };
        let bytes = percent_decode(encoded_path.as_bytes());
        if bytes.is_empty() {
            continue;
        }
        #[cfg(unix)]
        let path = {
            use std::ffi::OsString;
            use std::os::unix::ffi::OsStringExt;
            PathBuf::from(OsString::from_vec(bytes))
        };
        #[cfg(not(unix))]
        let path = PathBuf::from(String::from_utf8_lossy(&bytes).into_owned());
        out.push(path);
    }
    out
}

fn percent_decode(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        if input[i] == b'%' && i + 2 < input.len() {
            if let (Some(hi), Some(lo)) = (hex_val(input[i + 1]), hex_val(input[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(input[i]);
        i += 1;
    }
    out
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Synchronously binds the primary `wl_data_device` on winit's `wl_display`
/// BEFORE `eframe` / `egui-winit` spawns `smithay-clipboard`, then starts the
/// background DnD event thread.
///
/// Binding and roundtripping synchronously guarantees our `wl_data_device` is
/// registered first (`m_vDevices[0]` in Hyprland's `dataDeviceForClient`), so
/// `smithay-clipboard`'s no-op DnD handler can never win the race and swallow
/// file drops.
///
/// # Safety
/// `display` must be a valid live `wl_display` pointer owned by winit for the
/// lifetime of the process.
#[cfg(all(unix, not(target_os = "macos"), not(target_os = "ios")))]
pub unsafe fn init_wayland_display(display: *mut std::ffi::c_void) {
    imp::init(display);
}

#[cfg(not(all(unix, not(target_os = "macos"), not(target_os = "ios"))))]
pub unsafe fn init_wayland_display(_display: *mut std::ffi::c_void) {}

/// Supplies the `egui::Context` used to wake the UI when a Wayland file drop completes.
pub fn set_egui_ctx(ctx: egui::Context) {
    #[cfg(all(unix, not(target_os = "macos"), not(target_os = "ios")))]
    imp::set_ctx(ctx);
    #[cfg(not(all(unix, not(target_os = "macos"), not(target_os = "ios"))))]
    let _ = ctx;
}

/// Registers the root native window handle for live drop cursor queries on
/// X11, Windows, and macOS.
#[cfg(not(target_arch = "wasm32"))]
pub fn init_native_window(raw: eframe::egui_wgpu::wgpu::rwh::RawWindowHandle) {
    #[cfg(all(unix, not(target_os = "macos"), not(target_os = "ios")))]
    {
        use eframe::egui_wgpu::wgpu::rwh::RawWindowHandle;
        match raw {
            RawWindowHandle::Xlib(h) => x11_cursor::set_window(h.window as u32),
            RawWindowHandle::Xcb(h) => x11_cursor::set_window(h.window.get()),
            _ => {}
        }
    }
    #[cfg(windows)]
    {
        use eframe::egui_wgpu::wgpu::rwh::RawWindowHandle;
        if let RawWindowHandle::Win32(h) = raw {
            win_cursor::set_hwnd(h.hwnd.get() as *mut std::ffi::c_void);
        }
    }
    #[cfg(target_os = "macos")]
    {
        use eframe::egui_wgpu::wgpu::rwh::RawWindowHandle;
        if let RawWindowHandle::AppKit(h) = raw {
            macos_cursor::set_ns_view(h.ns_view.as_ptr());
        }
    }
    #[cfg(target_os = "ios")]
    let _ = raw;
}

/// Attaches capture-phase `dragover` / `drop` listeners to the Web canvas so
/// dropped files know the exact cursor coordinates.
#[cfg(target_arch = "wasm32")]
pub fn init_web_canvas() {
    web_cursor::install();
}

/// Drains any files dropped onto the Wayland window since the last frame and
/// appends them to `raw.dropped_files`, also updating the pointer position to
/// the Wayland drop coordinates.
pub fn drain_into_raw_input(ctx: &egui::Context, raw: &mut egui::RawInput) {
    #[cfg(all(unix, not(target_os = "macos"), not(target_os = "ios")))]
    {
        let (paths, raw_pos) = imp::take_dropped();
        if let Some((x, y)) = raw_pos {
            let zoom = ctx.zoom_factor().max(0.01);
            let p = egui::pos2(x / zoom, y / zoom);
            raw.events.push(egui::Event::PointerMoved(p));
            imp::set_last_drop_pos(Some(p));
        }
        for path in paths {
            raw.dropped_files.push(std::sync::Arc::new(WaylandDroppedFile(path)));
        }
    }
    #[cfg(not(all(unix, not(target_os = "macos"), not(target_os = "ios"))))]
    {
        let _ = (ctx, raw);
    }
}

/// Returns the best cursor position (in egui logical points) for a file drop on
/// the current platform (Wayland, X11, Windows, macOS, or Web).
pub fn drop_cursor_pos(ctx: &egui::Context) -> Option<egui::Pos2> {
    #[cfg(all(unix, not(target_os = "macos"), not(target_os = "ios")))]
    {
        if let Some(p) = imp::take_last_drop_pos() {
            return Some(p);
        }
        if let Some(p) = x11_cursor::query(ctx) {
            return Some(p);
        }
    }
    #[cfg(windows)]
    {
        if let Some(p) = win_cursor::query(ctx) {
            return Some(p);
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(p) = macos_cursor::query(ctx) {
            return Some(p);
        }
    }
    #[cfg(target_arch = "wasm32")]
    {
        if let Some(p) = web_cursor::take(ctx) {
            return Some(p);
        }
    }
    ctx.input(|i| i.pointer.hover_pos().or_else(|| i.pointer.latest_pos()))
}

// ---------------------------------------------------------------------------
// Linux X11 live pointer query on drop
// ---------------------------------------------------------------------------

#[cfg(all(unix, not(target_os = "macos"), not(target_os = "ios")))]
mod x11_cursor {
    use std::sync::atomic::{AtomicU32, Ordering};
    use x11rb::protocol::xproto::ConnectionExt as _;

    static X11_WINDOW: AtomicU32 = AtomicU32::new(0);

    pub(super) fn set_window(win: u32) {
        X11_WINDOW.store(win, Ordering::Release);
    }

    pub(super) fn query(ctx: &egui::Context) -> Option<egui::Pos2> {
        let win = X11_WINDOW.load(Ordering::Acquire);
        if win == 0 {
            return None;
        }
        let (conn, _) = x11rb::connect(None).ok()?;
        let reply = conn.query_pointer(win).ok()?.reply().ok()?;
        let ppp = ctx.pixels_per_point().max(0.01);
        Some(egui::pos2(reply.win_x as f32 / ppp, reply.win_y as f32 / ppp))
    }
}

// ---------------------------------------------------------------------------
// Windows live pointer query on drop
// ---------------------------------------------------------------------------

#[cfg(windows)]
mod win_cursor {
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicPtr, Ordering};

    static HWND: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());

    #[repr(C)]
    struct Point {
        x: i32,
        y: i32,
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetCursorPos(lp_point: *mut Point) -> i32;
        fn ScreenToClient(hwnd: *mut c_void, lp_point: *mut Point) -> i32;
    }

    pub(super) fn set_hwnd(hwnd: *mut c_void) {
        HWND.store(hwnd, Ordering::Release);
    }

    pub(super) fn query(ctx: &egui::Context) -> Option<egui::Pos2> {
        let hwnd = HWND.load(Ordering::Acquire);
        if hwnd.is_null() {
            return None;
        }
        let mut pt = Point { x: 0, y: 0 };
        // SAFETY: valid Point pointer and live root HWND.
        unsafe {
            if GetCursorPos(&mut pt) == 0 || ScreenToClient(hwnd, &mut pt) == 0 {
                return None;
            }
        }
        let ppp = ctx.pixels_per_point().max(0.01);
        Some(egui::pos2(pt.x as f32 / ppp, pt.y as f32 / ppp))
    }
}

// ---------------------------------------------------------------------------
// macOS live pointer query on drop
// ---------------------------------------------------------------------------

#[cfg(target_os = "macos")]
mod macos_cursor {
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicPtr, Ordering};

    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send, Encode, Encoding};

    static NS_VIEW: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGPoint {
        x: f64,
        y: f64,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGSize {
        width: f64,
        height: f64,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGRect {
        origin: CGPoint,
        size: CGSize,
    }

    unsafe impl Encode for CGPoint {
        const ENCODING: Encoding = Encoding::Struct("CGPoint", &[f64::ENCODING, f64::ENCODING]);
    }
    unsafe impl Encode for CGSize {
        const ENCODING: Encoding = Encoding::Struct("CGSize", &[f64::ENCODING, f64::ENCODING]);
    }
    unsafe impl Encode for CGRect {
        const ENCODING: Encoding = Encoding::Struct("CGRect", &[CGPoint::ENCODING, CGSize::ENCODING]);
    }

    pub(super) fn set_ns_view(view: *mut c_void) {
        NS_VIEW.store(view, Ordering::Release);
    }

    pub(super) fn query(ctx: &egui::Context) -> Option<egui::Pos2> {
        let view = NS_VIEW.load(Ordering::Acquire) as *const AnyObject;
        if view.is_null() {
            return None;
        }
        // SAFETY: called on the main thread with winit's live NSView.
        unsafe {
            let window: *const AnyObject = msg_send![view, window];
            if window.is_null() {
                return None;
            }
            let screen_pt: CGPoint = msg_send![class!(NSEvent), mouseLocation];
            let win_pt: CGPoint = msg_send![window, convertPointFromScreen: screen_pt];
            let nil: *const AnyObject = std::ptr::null();
            let view_pt: CGPoint = msg_send![view, convertPoint: win_pt, fromView: nil];
            let flipped: bool = msg_send![view, isFlipped];
            let y = if flipped {
                view_pt.y
            } else {
                let bounds: CGRect = msg_send![view, bounds];
                bounds.size.height - view_pt.y
            };
            let zoom = ctx.zoom_factor().max(0.01);
            Some(egui::pos2((view_pt.x as f32) / zoom, (y as f32) / zoom))
        }
    }
}

// ---------------------------------------------------------------------------
// Web (wasm32) capture-phase canvas dragover/drop pointer tracking
// ---------------------------------------------------------------------------

#[cfg(target_arch = "wasm32")]
mod web_cursor {
    use std::cell::Cell;
    use wasm_bindgen::closure::Closure;
    use wasm_bindgen::JsCast;

    thread_local! {
        static INSTALLED: Cell<bool> = const { Cell::new(false) };
        static LAST_CSS_POS: Cell<Option<(f32, f32)>> = const { Cell::new(None) };
    }

    pub(super) fn install() {
        if INSTALLED.with(|c| c.replace(true)) {
            return;
        }
        let Some(window) = web_sys::window() else { return };
        let Some(document) = window.document() else { return };
        let Some(canvas) = document.get_element_by_id("rustudio_canvas") else { return };

        for event_name in ["dragover", "drop"] {
            let canvas_el = canvas.clone();
            let cb = Closure::<dyn FnMut(web_sys::Event)>::new(move |ev: web_sys::Event| {
                let cx = js_sys::Reflect::get(&ev, &"clientX".into())
                    .ok()
                    .and_then(|v| v.as_f64());
                let cy = js_sys::Reflect::get(&ev, &"clientY".into())
                    .ok()
                    .and_then(|v| v.as_f64());
                if let (Some(cx), Some(cy)) = (cx, cy) {
                    let rect = canvas_el.get_bounding_client_rect();
                    LAST_CSS_POS.with(|c| {
                        c.set(Some(((cx - rect.left()) as f32, (cy - rect.top()) as f32)));
                    });
                }
            });
            let _ = canvas.add_event_listener_with_callback_and_bool(
                event_name,
                cb.as_ref().unchecked_ref(),
                true, // capture phase: runs before eframe's listener calls stop_propagation
            );
            cb.forget();
        }
    }

    pub(super) fn take(ctx: &egui::Context) -> Option<egui::Pos2> {
        let (x, y) = LAST_CSS_POS.with(|c| c.take())?;
        let zoom = ctx.zoom_factor().max(0.01);
        Some(egui::pos2(x / zoom, y / zoom))
    }
}

// ---------------------------------------------------------------------------
// Linux Wayland native wl_data_device DnD listener
// ---------------------------------------------------------------------------

#[cfg(all(unix, not(target_os = "macos"), not(target_os = "ios")))]
mod imp {
    use std::collections::HashMap;
    use std::ffi::c_void;
    use std::fs::File;
    use std::io::Read;
    use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd};
    use std::path::PathBuf;
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};

    use wayland_client::backend::{Backend, ObjectId};
    use wayland_client::globals::{registry_queue_init, GlobalListContents};
    use wayland_client::protocol::{
        wl_data_device::{self, WlDataDevice},
        wl_data_device_manager::{DndAction, WlDataDeviceManager},
        wl_data_offer::{self, WlDataOffer},
        wl_registry,
        wl_seat::WlSeat,
    };
    use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum};

    const URI_LIST_MIME: &str = "text/uri-list";
    const GNOME_COPIED_MIME: &str = "x-special/gnome-copied-files";
    const MAX_URI_LIST_BYTES: usize = 1024 * 1024;

    static DROPPED: OnceLock<Mutex<(Vec<PathBuf>, Option<(f32, f32)>)>> = OnceLock::new();
    static LAST_DROP_POS: OnceLock<Mutex<Option<egui::Pos2>>> = OnceLock::new();
    static EGUI_CTX: OnceLock<egui::Context> = OnceLock::new();
    static STARTED: OnceLock<()> = OnceLock::new();

    fn dropped_queue() -> &'static Mutex<(Vec<PathBuf>, Option<(f32, f32)>)> {
        DROPPED.get_or_init(|| Mutex::new((Vec::new(), None)))
    }

    pub(super) fn set_ctx(ctx: egui::Context) {
        let _ = EGUI_CTX.set(ctx);
    }

    pub(super) fn take_dropped() -> (Vec<PathBuf>, Option<(f32, f32)>) {
        let Ok(mut q) = dropped_queue().lock() else {
            return (Vec::new(), None);
        };
        let paths = std::mem::take(&mut q.0);
        let pos = q.1.take();
        (paths, pos)
    }

    pub(super) fn set_last_drop_pos(pos: Option<egui::Pos2>) {
        if let Ok(mut slot) = LAST_DROP_POS.get_or_init(|| Mutex::new(None)).lock() {
            *slot = pos;
        }
    }

    pub(super) fn take_last_drop_pos() -> Option<egui::Pos2> {
        LAST_DROP_POS
            .get_or_init(|| Mutex::new(None))
            .lock()
            .ok()
            .and_then(|mut slot| slot.take())
    }

    pub(super) fn init(foreign_display: *mut c_void) {
        if foreign_display.is_null() {
            return;
        }
        STARTED.get_or_init(|| {
            // SAFETY: `foreign_display` is winit's live `wl_display`.
            let backend = unsafe { Backend::from_foreign_display(foreign_display.cast()) };
            let conn = Connection::from_backend(backend);
            let Ok((globals, mut queue)) = registry_queue_init::<State>(&conn) else {
                log::warn!("wayland_dnd: registry_queue_init failed");
                return;
            };
            let qh = queue.handle();
            let Ok(seat) = globals.bind::<WlSeat, _, _>(&qh, 1..=9, ()) else {
                log::warn!("wayland_dnd: failed to bind wl_seat");
                return;
            };
            let Ok(manager) = globals.bind::<WlDataDeviceManager, _, _>(&qh, 1..=3, ()) else {
                log::warn!("wayland_dnd: failed to bind wl_data_device_manager");
                return;
            };
            let device = manager.get_data_device(&seat, &qh, ());
            let mut state = State {
                offers: HashMap::new(),
                active: None,
                conn: Some(conn.clone()),
            };
            // Complete the roundtrip synchronously BEFORE returning so the
            // compositor registers our `wl_data_device` ahead of `smithay-clipboard`.
            if let Err(e) = queue.roundtrip(&mut state) {
                log::warn!("wayland_dnd: initial roundtrip failed: {e}");
                return;
            }
            log::info!("wayland_dnd: bound primary wl_data_device (v{})", device.version());
            let _ = std::thread::Builder::new()
                .name("rustudio-wl-dnd".into())
                .spawn(move || run_worker(conn, queue, state, seat, manager, device));
        });
    }

    struct OfferMeta {
        mimes: Vec<String>,
        selected_action: DndAction,
    }

    struct ActiveDnd {
        offer: WlDataOffer,
        mime: Option<String>,
        serial: u32,
        /// Surface-local Wayland logical coordinates (never locks egui::Context).
        pos: Option<(f32, f32)>,
    }

    struct State {
        offers: HashMap<ObjectId, OfferMeta>,
        active: Option<ActiveDnd>,
        conn: Option<Connection>,
    }

    impl State {
        fn pick_mime(mimes: &[String]) -> Option<String> {
            if mimes.iter().any(|m| m == URI_LIST_MIME) {
                Some(URI_LIST_MIME.to_string())
            } else if mimes.iter().any(|m| m == GNOME_COPIED_MIME) {
                Some(GNOME_COPIED_MIME.to_string())
            } else {
                None
            }
        }
    }

    fn run_worker(
        conn: Connection,
        mut queue: EventQueue<State>,
        mut state: State,
        _seat: WlSeat,
        _manager: WlDataDeviceManager,
        _device: WlDataDevice,
    ) {
        loop {
            if queue.dispatch_pending(&mut state).is_err() {
                break;
            }
            if conn.flush().is_err() {
                break;
            }
            if let Some(guard) = queue.prepare_read() {
                let wl_fd = guard.connection_fd().as_raw_fd();
                let mut pfd = libc::pollfd {
                    fd: wl_fd,
                    events: libc::POLLIN,
                    revents: 0,
                };
                // SAFETY: valid single pollfd.
                let rc = unsafe { libc::poll(&mut pfd, 1, -1) };
                if rc < 0 {
                    let err = std::io::Error::last_os_error();
                    if err.kind() == std::io::ErrorKind::Interrupted {
                        continue;
                    }
                    break;
                }
                if (pfd.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL)) != 0 {
                    break;
                }
                if (pfd.revents & libc::POLLIN) != 0 {
                    if let Err(wayland_client::backend::WaylandError::Io(e)) = guard.read() {
                        if e.kind() != std::io::ErrorKind::WouldBlock {
                            break;
                        }
                    }
                } else {
                    drop(guard);
                }
            }
        }
    }

    fn make_pipe() -> Option<(OwnedFd, OwnedFd)> {
        let mut fds = [0i32; 2];
        // SAFETY: valid 2-int buffer.
        if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
            return None;
        }
        // SAFETY: newly created valid file descriptors.
        unsafe { Some((OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1]))) }
    }

    fn read_fd_with_timeout(fd: OwnedFd, timeout: Duration) -> Vec<u8> {
        let raw_fd = fd.as_raw_fd();
        let mut file = File::from(fd);
        let mut out = Vec::new();
        let mut buf = [0u8; 4096];
        let deadline = Instant::now() + timeout;
        loop {
            let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            let mut pfd = libc::pollfd {
                fd: raw_fd,
                events: libc::POLLIN,
                revents: 0,
            };
            let ms = rem.as_millis().min(i32::MAX as u128) as i32;
            // SAFETY: valid single pollfd.
            let rc = unsafe { libc::poll(&mut pfd, 1, ms) };
            if rc <= 0 {
                if rc < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                break;
            }
            match file.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    let keep = n.min(MAX_URI_LIST_BYTES.saturating_sub(out.len()));
                    out.extend_from_slice(&buf[..keep]);
                    if out.len() >= MAX_URI_LIST_BYTES {
                        break;
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
        out
    }

    impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
        fn event(
            _: &mut Self,
            _: &wl_registry::WlRegistry,
            _: wl_registry::Event,
            _: &GlobalListContents,
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    impl Dispatch<WlSeat, ()> for State {
        fn event(
            _: &mut Self,
            _: &WlSeat,
            _: <WlSeat as Proxy>::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    impl Dispatch<WlDataDeviceManager, ()> for State {
        fn event(
            _: &mut Self,
            _: &WlDataDeviceManager,
            _: <WlDataDeviceManager as Proxy>::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    impl Dispatch<WlDataDevice, ()> for State {
        fn event(
            state: &mut Self,
            _: &WlDataDevice,
            event: wl_data_device::Event,
            _: &(),
            conn: &Connection,
            _: &QueueHandle<Self>,
        ) {
            match event {
                wl_data_device::Event::DataOffer { id } => {
                    state.offers.insert(
                        id.id(),
                        OfferMeta {
                            mimes: Vec::new(),
                            selected_action: DndAction::empty(),
                        },
                    );
                }
                wl_data_device::Event::Enter { serial, x, y, id, .. } => {
                    if let Some(old) = state.active.take() {
                        state.offers.remove(&old.offer.id());
                        old.offer.destroy();
                    }
                    if let Some(offer) = id {
                        let chosen = state
                            .offers
                            .get(&offer.id())
                            .and_then(|m| Self::pick_mime(&m.mimes));
                        if offer.version() >= 3 {
                            if chosen.is_some() {
                                offer.set_actions(
                                    DndAction::Copy | DndAction::Move | DndAction::Ask,
                                    DndAction::Copy,
                                );
                            } else {
                                offer.set_actions(DndAction::empty(), DndAction::empty());
                            }
                        }
                        offer.accept(serial, chosen.clone());
                        let _ = conn.flush();
                        state.active = Some(ActiveDnd {
                            offer,
                            mime: chosen,
                            serial,
                            pos: Some((x as f32, y as f32)),
                        });
                    }
                }
                wl_data_device::Event::Motion { x, y, .. } => {
                    if let Some(active) = state.active.as_mut() {
                        active.pos = Some((x as f32, y as f32));
                        if active.mime.is_none() {
                            if let Some(chosen) = state
                                .offers
                                .get(&active.offer.id())
                                .and_then(|m| Self::pick_mime(&m.mimes))
                            {
                                if active.offer.version() >= 3 {
                                    active.offer.set_actions(
                                        DndAction::Copy | DndAction::Move | DndAction::Ask,
                                        DndAction::Copy,
                                    );
                                }
                                active.offer.accept(active.serial, Some(chosen.clone()));
                                active.mime = Some(chosen);
                                let _ = conn.flush();
                            }
                        }
                    }
                }
                wl_data_device::Event::Leave => {
                    if let Some(active) = state.active.take() {
                        state.offers.remove(&active.offer.id());
                        active.offer.destroy();
                        let _ = conn.flush();
                    }
                }
                wl_data_device::Event::Drop => {
                    let Some(active) = state.active.take() else {
                        return;
                    };
                    let meta = state.offers.remove(&active.offer.id());
                    let Some(mime) = active.mime else {
                        active.offer.destroy();
                        let _ = conn.flush();
                        return;
                    };
                    let Some((read_fd, write_fd)) = make_pipe() else {
                        active.offer.destroy();
                        let _ = conn.flush();
                        return;
                    };
                    active.offer.receive(mime, write_fd.as_fd());
                    let _ = conn.flush();
                    drop(write_fd);

                    let offer = active.offer;
                    let drop_pos = active.pos;
                    let selected_action = meta.map(|m| m.selected_action).unwrap_or(DndAction::empty());
                    let conn_clone = state.conn.clone().unwrap_or_else(|| conn.clone());
                    let _ = std::thread::Builder::new()
                        .name("rustudio-wl-dnd-read".into())
                        .spawn(move || {
                            let bytes = read_fd_with_timeout(read_fd, Duration::from_secs(3));
                            if offer.version() >= 3 && !selected_action.is_empty() {
                                offer.finish();
                            }
                            offer.destroy();
                            let _ = conn_clone.flush();

                            let paths = super::parse_uri_list(&bytes);
                            if !paths.is_empty() {
                                if let Ok(mut q) = dropped_queue().lock() {
                                    q.0.extend(paths);
                                    q.1 = drop_pos;
                                }
                                if let Some(ctx) = EGUI_CTX.get() {
                                    ctx.request_repaint();
                                }
                            }
                        });
                }
                wl_data_device::Event::Selection { id } => {
                    if let Some(offer) = id {
                        state.offers.remove(&offer.id());
                        offer.destroy();
                    }
                }
                _ => {}
            }
        }

        wayland_client::event_created_child!(State, WlDataDevice, [
            wl_data_device::EVT_DATA_OFFER_OPCODE => (WlDataOffer, ()),
        ]);
    }

    impl Dispatch<WlDataOffer, ()> for State {
        fn event(
            state: &mut Self,
            offer: &WlDataOffer,
            event: wl_data_offer::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            match event {
                wl_data_offer::Event::Offer { mime_type } => {
                    if let Some(meta) = state.offers.get_mut(&offer.id()) {
                        meta.mimes.push(mime_type);
                    }
                }
                wl_data_offer::Event::Action { dnd_action: WEnum::Value(act) } => {
                    if let Some(meta) = state.offers.get_mut(&offer.id()) {
                        meta.selected_action = act;
                    }
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_uri_list_and_gnome_copied_files() {
        let raw = b"# comment\r\nfile:///home/user/My%20Model.rbxm\r\nfile://localhost/tmp/logo%231.png\n\nhttp://example.com/skip.png\n";
        let paths = parse_uri_list(raw);
        assert_eq!(
            paths,
            vec![
                PathBuf::from("/home/user/My Model.rbxm"),
                PathBuf::from("/tmp/logo#1.png"),
            ]
        );

        let gnome = b"copy\nfile:///tmp/a%20b.glb\nfile:///tmp/c.ogg\n";
        assert_eq!(
            parse_uri_list(gnome),
            vec![PathBuf::from("/tmp/a b.glb"), PathBuf::from("/tmp/c.ogg")]
        );
    }
}
