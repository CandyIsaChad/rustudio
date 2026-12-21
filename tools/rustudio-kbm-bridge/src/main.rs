mod discovery;
mod gnome_print;
mod protocol;
mod scancode;
mod sender;
mod sidecar;
mod ui;

use std::net::{IpAddr, SocketAddr};
use std::rc::Rc;
use std::time::{Duration, Instant};

use raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
use softbuffer::{Context, Surface};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{DeviceEvent, DeviceId, ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, ModifiersState, PhysicalKey};
use winit::window::{CursorGrabMode, Window, WindowAttributes, WindowId};

use discovery::discover_ipads;
use gnome_print::GnomePrintGuard;
use protocol::DEFAULT_PORT;
use scancode::{is_repeatable_edit_key, to_hid_scancode};
use sender::InputSender;
use sidecar::SidecarClient;

struct Config {
    host: Option<String>,
    port: u16,
    sens: f32,
    rate_hz: u32,
    auto_capture: bool,
    list_only: bool,
}

fn parse_args() -> Result<Config, String> {
    let mut cfg = Config {
        host: None,
        port: DEFAULT_PORT,
        sens: 1.0,
        rate_hz: 1000,
        auto_capture: true,
        list_only: false,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--host" | "-h" => {
                let v = args.next().ok_or("--host requires an IP address")?;
                cfg.host = Some(v);
            }
            "--port" | "-p" => {
                let v = args.next().ok_or("--port requires a number")?;
                cfg.port = v.parse::<u16>().map_err(|_| "invalid --port value")?;
            }
            "--sens" | "-s" => {
                let v = args.next().ok_or("--sens requires a float")?;
                cfg.sens = v
                    .parse::<f32>()
                    .map_err(|_| "invalid --sens value")?
                    .clamp(0.1, 8.0);
            }
            "--rate" | "-r" => {
                let v = args.next().ok_or("--rate requires Hz")?;
                cfg.rate_hz = v
                    .parse::<u32>()
                    .map_err(|_| "invalid --rate value")?
                    .clamp(60, 1000);
            }
            "--list" | "-l" => cfg.list_only = true,
            "--no-auto-capture" => cfg.auto_capture = false,
            "--help" => {
                println!(
                    "Usage: rustudio-kbm-bridge [--host <ip>] [--port {}] [--sens 1.0] [--rate 1000] [--no-auto-capture] [--list]",
                    DEFAULT_PORT
                );
                std::process::exit(0);
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    Ok(cfg)
}

fn new_session_id() -> u32 {
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let mix = (t.as_nanos() as u32) ^ (std::process::id().wrapping_mul(0x9E37_79B9));
    mix.max(1)
}

struct BridgeApp {
    sender: InputSender,
    sidecar: SidecarClient,
    print_guard: GnomePrintGuard,
    device_label: String,
    sens: f32,
    rate_hz: u32,
    window: Option<Rc<Window>>,
    context: Option<Context<Rc<Window>>>,
    surface: Option<Surface<Rc<Window>, Rc<Window>>>,
    captured: bool,
    window_focused: bool,
    auto_capture: bool,
    pending_auto_capture: bool,
    modifiers: ModifiersState,
    right_ctrl_held: bool,
    right_shift_held: bool,
    suppress_v_up: bool,
    pixel_scroll_accum_x: f32,
    pixel_scroll_accum_y: f32,
    last_hud_redraw: Instant,
}

impl BridgeApp {
    fn new(
        sender: InputSender,
        sidecar: SidecarClient,
        device_label: String,
        sens: f32,
        rate_hz: u32,
        auto_capture: bool,
    ) -> Self {
        Self {
            sender,
            sidecar,
            print_guard: GnomePrintGuard::new(),
            device_label,
            sens,
            rate_hz,
            window: None,
            context: None,
            surface: None,
            captured: false,
            window_focused: false,
            auto_capture,
            pending_auto_capture: false,
            modifiers: ModifiersState::empty(),
            right_ctrl_held: false,
            right_shift_held: false,
            suppress_v_up: false,
            pixel_scroll_accum_x: 0.0,
            pixel_scroll_accum_y: 0.0,
            last_hud_redraw: Instant::now(),
        }
    }

    fn enter_capture(&mut self, window: &Window) -> bool {
        if self.captured {
            self.pending_auto_capture = false;
            return true;
        }
        let grabbed = window
            .set_cursor_grab(CursorGrabMode::Locked)
            .or_else(|_| window.set_cursor_grab(CursorGrabMode::Confined))
            .is_ok();
        if !grabbed {
            return false;
        }
        window.set_cursor_visible(false);
        self.captured = true;
        self.pending_auto_capture = false;
        self.print_guard.set_suppressed(true);
        self.sender.set_captured(true);
        self.redraw_hud();
        true
    }

    fn exit_focus(&mut self, window: Option<&Window>) {
        self.captured = false;
        self.pending_auto_capture = false;
        self.right_ctrl_held = false;
        self.right_shift_held = false;
        self.suppress_v_up = false;
        self.pixel_scroll_accum_x = 0.0;
        self.pixel_scroll_accum_y = 0.0;
        self.print_guard.set_suppressed(false);
        self.sender.release_all();
        if let Some(w) = window {
            let _ = w.set_cursor_grab(CursorGrabMode::None);
            w.set_cursor_visible(true);
        }
        self.redraw_hud();
    }

    fn redraw_hud(&mut self) {
        let Some(window) = self.window.as_ref() else {
            return;
        };
        let Some(surface) = self.surface.as_mut() else {
            return;
        };
        let size = window.inner_size();
        let snap = self.sender.snapshot();
        let target = self.sender.target();
        let addr_str = target.to_string();
        let ip_str = target.ip().to_string();
        let banner = self.sidecar.active_banner();
        ui::draw_hud(
            surface,
            size.width,
            size.height,
            self.captured,
            self.auto_capture,
            self.sidecar.is_connected(),
            banner.as_deref(),
            &self.device_label,
            &addr_str,
            &ip_str,
            self.sens,
            self.rate_hz,
            snap,
        );
    }
}

impl ApplicationHandler for BridgeApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attrs = WindowAttributes::default()
            .with_title("Rustudio iOS WiFi KBM Bridge")
            .with_inner_size(LogicalSize::new(860.0, 320.0));
        let win = Rc::new(
            event_loop
                .create_window(attrs)
                .expect("create bridge window"),
        );
        if let Ok(dh) = win.display_handle() {
            if let RawDisplayHandle::Wayland(wl) = dh.as_raw() {
                unsafe {
                    self.sidecar.init_wayland_display(wl.display.as_ptr());
                }
            }
        }
        let ctx = Context::new(win.clone()).expect("create softbuffer context");
        let surf = Surface::new(&ctx, win.clone()).expect("create softbuffer surface");
        self.window = Some(win);
        self.context = Some(ctx);
        self.surface = Some(surf);
        self.redraw_hud();
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => {
                self.print_guard.set_suppressed(false);
                self.sidecar.set_focused(false);
                self.sidecar.detach_clipboard();
                self.sender.release_all();
                event_loop.exit();
            }
            WindowEvent::Focused(focused) => {
                self.window_focused = focused;
                self.sidecar.set_focused(focused);
                let win = self.window.clone();
                if focused {
                    if self.auto_capture {
                        if let Some(w) = win.as_deref() {
                            if !self.enter_capture(w) {
                                self.pending_auto_capture = true;
                            }
                        }
                    }
                } else {
                    self.exit_focus(win.as_deref());
                }
            }
            WindowEvent::ModifiersChanged(new_mods) => {
                self.modifiers = new_mods.state();
            }
            WindowEvent::RedrawRequested => {
                self.redraw_hud();
            }
            WindowEvent::MouseInput { state, button, .. } => {
                if !self.captured {
                    if state == ElementState::Pressed && button == MouseButton::Left {
                        if let Some(win) = self.window.clone() {
                            if !self.enter_capture(&win) {
                                eprintln!("[bridge] Warning: cursor grab denied by compositor; continuing anyway.");
                                win.set_cursor_visible(false);
                                self.captured = true;
                                self.print_guard.set_suppressed(true);
                                self.sender.set_captured(true);
                                self.redraw_hud();
                            }
                        }
                    }
                    return;
                }
                let btn = match button {
                    MouseButton::Left => Some(1),
                    MouseButton::Middle => Some(2),
                    MouseButton::Right => Some(3),
                    MouseButton::Back => Some(4),
                    MouseButton::Forward => Some(5),
                    _ => None,
                };
                if let Some(b) = btn {
                    self.sender
                        .set_mouse_button(b, state == ElementState::Pressed);
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                if !self.captured {
                    return;
                }
                match delta {
                    MouseScrollDelta::LineDelta(x, y) => {
                        self.sender.send_wheel(x, y);
                    }
                    MouseScrollDelta::PixelDelta(pos) => {
                        self.pixel_scroll_accum_x += pos.x as f32 / 32.0;
                        self.pixel_scroll_accum_y += pos.y as f32 / 32.0;
                        if self.pixel_scroll_accum_x.abs() >= 0.25
                            || self.pixel_scroll_accum_y.abs() >= 0.25
                        {
                            let sx = self.pixel_scroll_accum_x;
                            let sy = self.pixel_scroll_accum_y;
                            self.pixel_scroll_accum_x = 0.0;
                            self.pixel_scroll_accum_y = 0.0;
                            self.sender.send_wheel(sx, sy);
                        }
                    }
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if let PhysicalKey::Code(code) = event.physical_key {
                    let pressed = event.state == ElementState::Pressed;

                    if code == KeyCode::ControlRight {
                        self.right_ctrl_held = pressed;
                    } else if code == KeyCode::ShiftRight {
                        self.right_shift_held = pressed;
                    }

                    // Bulletproof Alt+Tab (or RightCtrl+RightShift) exit focus.
                    if self.captured
                        && pressed
                        && ((code == KeyCode::Tab && self.modifiers.alt_key())
                            || (self.right_ctrl_held && self.right_shift_held))
                    {
                        let win = self.window.clone();
                        self.exit_focus(win.as_deref());
                        return;
                    }

                    if pressed && self.modifiers.alt_key() && code == KeyCode::ArrowUp {
                        self.sens = (self.sens + 0.15).min(4.0);
                        self.redraw_hud();
                        return;
                    }
                    if pressed && self.modifiers.alt_key() && code == KeyCode::ArrowDown {
                        self.sens = (self.sens - 0.15).max(0.25);
                        self.redraw_hud();
                        return;
                    }

                    if pressed && !event.repeat && code == KeyCode::PrintScreen {
                        self.sidecar.request_screenshot();
                        self.redraw_hud();
                        return;
                    }

                    if !self.captured {
                        return;
                    }

                    // Race-free Linux -> iPad paste: if clipboard changed since last sync,
                    // send atomic SIDE_PASTE_TEXT over TCP instead of racing UDP Ctrl+V.
                    if pressed
                        && !event.repeat
                        && code == KeyCode::KeyV
                        && self.modifiers.control_key()
                        && !self.modifiers.alt_key()
                        && self.sidecar.maybe_send_paste_override(self.modifiers.shift_key())
                    {
                        self.suppress_v_up = true;
                        return;
                    }
                    if !pressed && code == KeyCode::KeyV && self.suppress_v_up {
                        self.suppress_v_up = false;
                        return;
                    }

                    if let Some(sc) = to_hid_scancode(code) {
                        if !event.repeat {
                            self.sender.set_key(sc, pressed);
                        } else if pressed && is_repeatable_edit_key(code) {
                            self.sender.repeat_key(sc);
                        }
                    }

                    if pressed
                        && !self.modifiers.control_key()
                        && !self.modifiers.alt_key()
                        && !self.modifiers.super_key()
                    {
                        if let Some(txt) = event.text.as_deref() {
                            if txt.chars().all(|c| !c.is_control()) {
                                self.sender.send_text(txt);
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn device_event(&mut self, _event_loop: &ActiveEventLoop, _id: DeviceId, event: DeviceEvent) {
        if !self.captured {
            return;
        }
        if let DeviceEvent::MouseMotion { delta: (dx, dy) } = event {
            self.sender
                .add_mouse_delta(dx * self.sens as f64, dy * self.sens as f64);
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.pending_auto_capture && self.auto_capture && self.window_focused && !self.captured {
            if let Some(win) = self.window.clone() {
                let _ = self.enter_capture(&win);
            }
        }
        let now = Instant::now();
        if now.duration_since(self.last_hud_redraw) >= Duration::from_millis(250) {
            self.last_hud_redraw = now;
            self.redraw_hud();
        }
        let wait_ms = if self.pending_auto_capture { 30 } else { 250 };
        event_loop.set_control_flow(ControlFlow::WaitUntil(now + Duration::from_millis(wait_ms)));
    }
}

fn main() {
    let cfg = match parse_args() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("Error: {e}");
            std::process::exit(2);
        }
    };

    let session_id = new_session_id();

    if cfg.list_only {
        let found = discover_ipads(cfg.port, session_id, Duration::from_millis(900));
        if found.is_empty() {
            println!("No iPads running Rustudio responded on UDP port {}.", cfg.port);
        } else {
            for d in found {
                let mcp = if d.info.mcp_port > 0 {
                    format!("  mcp=http://{}:{}/mcp", d.addr.ip(), d.info.mcp_port)
                } else {
                    String::new()
                };
                println!(
                    "{}  {}  win={}x{} px={}x{}{}",
                    d.addr, d.info.device_name, d.info.win_w, d.info.win_h, d.info.px_w, d.info.px_h, mcp
                );
            }
        }
        return;
    }

    let (target, label) = if let Some(host) = &cfg.host {
        let ip: IpAddr = host.parse().unwrap_or_else(|_| {
            eprintln!("Invalid --host IP address: {host}");
            std::process::exit(2);
        });
        (SocketAddr::new(ip, cfg.port), "Direct IP".to_string())
    } else {
        println!(
            "Searching LAN for iPad running Rustudio on UDP port {}...",
            cfg.port
        );
        let found = discover_ipads(cfg.port, session_id, Duration::from_millis(1200));
        if let Some(first) = found.into_iter().next() {
            println!(
                "Discovered {} at {} ({}x{})",
                first.info.device_name, first.addr, first.info.win_w, first.info.win_h
            );
            if first.info.mcp_port > 0 {
                println!(
                    "LAN MCP endpoint: http://{}:{}/mcp",
                    first.addr.ip(),
                    first.info.mcp_port
                );
            }
            (first.addr, first.info.device_name)
        } else {
            eprintln!(
                "No iPad auto-discovered on UDP port {}.\nPass the iPad IP shown in the bottom-right pill with: --host <ipad-ip>",
                cfg.port
            );
            std::process::exit(1);
        }
    };

    let sender = InputSender::start(target, session_id, cfg.rate_hz).unwrap_or_else(|e| {
        eprintln!("Failed to open UDP sender for {target}: {e}");
        std::process::exit(1);
    });

    let sidecar = SidecarClient::start(target);
    let event_loop = EventLoop::new().expect("create winit EventLoop");
    let mut app = BridgeApp::new(sender, sidecar, label, cfg.sens, cfg.rate_hz, cfg.auto_capture);
    event_loop.run_app(&mut app).expect("run winit event loop");
}
