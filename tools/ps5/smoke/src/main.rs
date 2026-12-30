#![no_main]

use std::ffi::CString;
use std::net::UdpSocket;
use std::time::{Duration, Instant};

use egui_wgpu::wgpu;

extern "C" {
    fn sceSystemServiceHideSplashScreen() -> i32;
    fn rustudio_ps5_stage(name: *const core::ffi::c_char);
    fn rustudio_ps5_log(text: *const core::ffi::c_char);
    fn rustudio_ps5_notify(text: *const core::ffi::c_char);
    fn rustudio_ps5_hid_load(which: i32) -> i32;
    fn rustudio_ps5_hid_init(which: i32) -> i32;
    fn rustudio_ps5_hid_open(which: i32, user: i32, index: i32, param: *const u8) -> i32;
    fn rustudio_ps5_hid_read(which: i32, handle: i32, data: *mut u8, count: i32) -> i32;
    fn sceUserServiceInitialize(param: *const core::ffi::c_void) -> i32;
    fn sceUserServiceGetInitialUser(user_id: *mut i32) -> i32;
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

fn log_line(msg: &str) {
    if let Ok(c) = CString::new(msg.replace('\0', " ")) {
        unsafe { rustudio_ps5_log(c.as_ptr()) };
    }
}

fn set_stage(name: &str) {
    if let Ok(c) = CString::new(name) {
        unsafe { rustudio_ps5_stage(c.as_ptr()) };
    }
}

fn notify(msg: &str) {
    if let Ok(c) = CString::new(msg) {
        unsafe { rustudio_ps5_notify(c.as_ptr()) };
    }
}

#[no_mangle]
pub extern "C" fn main(_argc: i32, _argv: *const *const u8) -> i32 {
    set_stage("rust-main");
    log_line("=== Rustudio PS5 Smoke Test (wgpu 30 + egui 0.36 + RADV) ===");

    unsafe {
        sceSystemServiceHideSplashScreen();
    }

    set_stage("wgpu-instance");
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::VULKAN,
        flags: wgpu::InstanceFlags::empty(),
        memory_budget_thresholds: Default::default(),
        backend_options: Default::default(),
        display: None,
    });

    set_stage("wgpu-surface");
    let surface = unsafe {
        use wgpu::rwh::{DrmDisplayHandle, DrmWindowHandle, RawDisplayHandle, RawWindowHandle};
        instance
            .create_surface_unsafe(wgpu::SurfaceTargetUnsafe::RawHandle {
                raw_display_handle: Some(RawDisplayHandle::Drm(DrmDisplayHandle::new(-1))),
                // Request 1920x1080 display mode on VideoOut
                raw_window_handle: RawWindowHandle::Drm(DrmWindowHandle::new(1920)),
            })
            .expect("create PS5 VK_KHR_display surface")
    };

    set_stage("wgpu-adapter");
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        compatible_surface: Some(&surface),
        force_fallback_adapter: false,
        apply_limit_buckets: false,
    }))
    .expect("request Vulkan adapter on PS5");

    let info = adapter.get_info();
    let gpu_name = format!("{} ({:?}, {:?})", info.name, info.backend, info.device_type);
    log_line(&format!("Adapter: {gpu_name}"));

    set_stage("wgpu-device");
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("rustudio-ps5-smoke"),
        required_features: wgpu::Features::empty(),
        required_limits: wgpu::Limits::default(),
        memory_hints: Default::default(),
        trace: wgpu::Trace::Off,
        experimental_features: Default::default(),
    }))
    .expect("request Vulkan device on PS5");

    let caps = surface.get_capabilities(&adapter);
    log_line(&format!(
        "Surface formats={:?} present_modes={:?}",
        caps.formats, caps.present_modes
    ));
    let format = caps
        .formats
        .iter()
        .copied()
        .find(|f| *f == wgpu::TextureFormat::Bgra8Unorm || *f == wgpu::TextureFormat::Rgba8Unorm)
        .unwrap_or(caps.formats[0]);

    let width: u32 = 1920;
    let height: u32 = 1080;
    let mut config = surface
        .get_default_config(&adapter, width, height)
        .expect("default surface config");
    config.format = format;
    config.present_mode = wgpu::PresentMode::Fifo;
    config.desired_maximum_frame_latency = 2;
    surface.configure(&device, &config);

    set_stage("egui-init");
    let egui_ctx = egui::Context::default();
    let mut egui_renderer =
        egui_wgpu::Renderer::new(&device, format, egui_wgpu::RendererOptions::default());

    // Optional USB mouse + UDP 27411 bridge socket check
    let mut user_id: i32 = -1;
    let mut mouse_handle: i32 = -1;
    unsafe {
        let _ = sceUserServiceInitialize(core::ptr::null());
        if sceUserServiceGetInitialUser(&mut user_id) == 0 && user_id >= 0 {
            if rustudio_ps5_hid_load(1) == 0 {
                let _ = rustudio_ps5_hid_init(1);
                let param = [0u8; 8];
                mouse_handle = rustudio_ps5_hid_open(1, user_id, 0, param.as_ptr());
            }
        }
    }
    log_line(&format!("User={user_id} MouseHandle={mouse_handle}"));

    let udp = UdpSocket::bind("0.0.0.0:27411").ok();
    let mut udp_nb = false;
    if let Some(ref s) = udp {
        udp_nb = s.set_nonblocking(true).is_ok();
    }
    let udp_ok = udp.is_some();
    log_line(&format!("UDP 27411 bind={udp_ok} nonblocking={udp_nb}"));

    notify(&format!("Rustudio PS5 Smoke OK: {}", info.name));
    set_stage("render-loop");

    let start = Instant::now();
    let mut last_fps_tick = start;
    let mut fps_frames: u32 = 0;
    let mut fps_display: f32 = 0.0;
    let mut total_frames: u64 = 0;
    let mut udp_packets: u64 = 0;
    let mut cursor = egui::pos2(960.0, 540.0);
    let mut clicks: u32 = 0;
    let mut prev_left = false;
    let mut udp_buf = [0u8; 256];

    loop {
        let trace = total_frames < 2;
        if trace { log_line(&format!("[f{total_frames}] start")); }
        if udp_nb {
            if let Some(ref s) = udp {
                while let Ok((n, _)) = s.recv_from(&mut udp_buf) {
                    if n > 0 {
                        udp_packets += 1;
                    }
                }
            }
        }
        if trace { log_line(&format!("[f{total_frames}] udp done")); }

        let mut left_down = prev_left;
        if mouse_handle >= 0 {
            let mut records = [MouseData::default(); 8];
            let count = unsafe {
                rustudio_ps5_hid_read(1, mouse_handle, records.as_mut_ptr() as *mut u8, 8)
            };
            if count > 0 {
                for rec in &records[..(count as usize).min(8)] {
                    if rec.connected != 0 {
                        cursor.x = (cursor.x + rec.x as f32).clamp(0.0, width as f32);
                        cursor.y = (cursor.y + rec.y as f32).clamp(0.0, height as f32);
                        left_down = (rec.buttons & 1) != 0;
                    }
                }
            }
        }
        if trace { log_line(&format!("[f{total_frames}] hid done")); }

        let mut events = vec![egui::Event::PointerMoved(cursor)];
        if left_down != prev_left {
            events.push(egui::Event::PointerButton {
                pos: cursor,
                button: egui::PointerButton::Primary,
                pressed: left_down,
                modifiers: egui::Modifiers::NONE,
            });
            prev_left = left_down;
        }

        let raw_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(width as f32, height as f32),
            )),
            time: Some(start.elapsed().as_secs_f64()),
            events,
            ..Default::default()
        };

        let t = start.elapsed().as_secs_f32();
        let full_output = egui_ctx.run_ui(raw_input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                ui.heading("Rustudio PS5 — Native RADV Vulkan 1.4 + wgpu 30 + egui 0.36");
                ui.separator();
                ui.label(format!("GPU: {gpu_name}"));
                ui.label(format!("Surface: {width}x{height} ({format:?})"));
                ui.label(format!("FPS: {fps_display:.1}  |  Frame: {total_frames}"));
                ui.label(format!(
                    "USB Mouse handle: {mouse_handle}  |  Cursor: ({:.0}, {:.0})  |  UDP 27411 ok={udp_ok} pkts={udp_packets}",
                    cursor.x, cursor.y
                ));
                ui.add_space(16.0);
                if ui.button(format!("Test Button (clicks: {clicks})")).clicked() {
                    clicks += 1;
                }
                ui.add_space(16.0);
                let (rect, _) = ui.allocate_exact_size(egui::vec2(320.0, 120.0), egui::Sense::hover());
                let r = ((t * 2.0).sin() * 0.5 + 0.5) * 255.0;
                let g = ((t * 2.0 + 2.09).sin() * 0.5 + 0.5) * 255.0;
                let b = ((t * 2.0 + 4.18).sin() * 0.5 + 0.5) * 255.0;
                ui.painter().rect_filled(
                    rect,
                    12.0,
                    egui::Color32::from_rgb(r as u8, g as u8, b as u8),
                );
                ui.painter().circle_filled(cursor, 8.0, egui::Color32::WHITE);
                ui.painter().circle_stroke(cursor, 8.0, egui::Stroke::new(2.0, egui::Color32::BLACK));
            });
        });

        if trace { log_line(&format!("[f{total_frames}] run_ui done, tessellating")); }
        let paint_jobs = egui_ctx.tessellate(full_output.shapes, full_output.pixels_per_point);
        for (id, deltas) in &full_output.textures_delta.set {
            for delta in deltas {
                egui_renderer.update_texture(&device, &queue, *id, delta);
            }
        }
        if trace { log_line(&format!("[f{total_frames}] textures updated, acquiring surface")); }

        let frame = match surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(f)
            | wgpu::CurrentSurfaceTexture::Suboptimal(f) => f,
            other => {
                log_line(&format!("[f{total_frames}] get_current_texture non-ok: {other:?}"));
                std::thread::sleep(Duration::from_millis(50));
                continue;
            }
        };
        if trace { log_line(&format!("[f{total_frames}] surface acquired, encoding")); }
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let screen_desc = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [width, height],
            pixels_per_point: full_output.pixels_per_point,
        };

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("smoke-encoder"),
        });
        let extra_cmds =
            egui_renderer.update_buffers(&device, &queue, &mut encoder, &paint_jobs, &screen_desc);
        {
            let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("smoke-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.08,
                            g: 0.10,
                            b: 0.14,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                occlusion_query_set: None,
                timestamp_writes: None,
                multiview_mask: None,
            });
            let mut pass = pass.forget_lifetime();
            egui_renderer.render(&mut pass, &paint_jobs, &screen_desc);
        }

        if trace { log_line(&format!("[f{total_frames}] submitting")); }
        queue.submit(extra_cmds.into_iter().chain(core::iter::once(encoder.finish())));
        if trace { log_line(&format!("[f{total_frames}] presenting")); }
        queue.present(frame);
        if trace { log_line(&format!("[f{total_frames}] presented!")); }

        for id in &full_output.textures_delta.free {
            egui_renderer.free_texture(id);
        }

        total_frames += 1;
        fps_frames += 1;
        if total_frames == 1 || total_frames == 60 {
            log_line(&format!("Presented frame {total_frames} successfully!"));
        }
        let dt = last_fps_tick.elapsed();
        if dt >= Duration::from_secs(1) {
            fps_display = fps_frames as f32 / dt.as_secs_f32();
            fps_frames = 0;
            last_fps_tick = Instant::now();
        }
    }
}
