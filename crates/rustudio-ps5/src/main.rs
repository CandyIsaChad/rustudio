//! PlayStation 5 native homebrew host for Rustudio (`PPSA98778`).
//!
//! Runs the full `rustudio::app::RustudioApp` directly on `PS5_Vulkan` RADV (Vulkan 1.4)
//! via `wgpu 30` + `egui-wgpu 0.36` (`VK_KHR_display` swapchain), with native USB KBM,
//! DualSense fallback, WiFi/LAN `rustudio-kbm-bridge`, LAN MCP server, and `ps5_dns.c` DNS.

#![cfg_attr(ps5, no_main)]

#[cfg(ps5)]
mod hid;

#[cfg(not(ps5))]
fn main() {
    eprintln!("rustudio-ps5 is only built for --target tools/ps5/x86_64-ps5-freebsd.json with --cfg ps5");
}

#[cfg(ps5)]
use std::ffi::CString;
#[cfg(ps5)]
use std::sync::Arc;
#[cfg(ps5)]
use std::time::{Duration, Instant};

#[cfg(ps5)]
use egui_wgpu::wgpu;

#[cfg(ps5)]
extern "C" {
    fn sceSystemServiceHideSplashScreen() -> i32;
    fn rustudio_ps5_stage(name: *const core::ffi::c_char);
    fn rustudio_ps5_log(text: *const core::ffi::c_char);
    fn rustudio_ps5_notify(text: *const core::ffi::c_char);
}

#[cfg(ps5)]
pub(crate) fn ps5_log(msg: &str) {
    if let Ok(c) = CString::new(msg.replace('\0', " ")) {
        unsafe { rustudio_ps5_log(c.as_ptr()) };
    }
}

#[cfg(ps5)]
fn set_stage(name: &str) {
    if let Ok(c) = CString::new(name) {
        unsafe { rustudio_ps5_stage(c.as_ptr()) };
    }
}

#[cfg(ps5)]
fn notify(msg: &str) {
    if let Ok(c) = CString::new(msg.replace('\0', " ")) {
        unsafe { rustudio_ps5_notify(c.as_ptr()) };
    }
}

#[cfg(ps5)]
#[no_mangle]
pub extern "C" fn main(_argc: i32, _argv: *const *const u8) -> i32 {
    std::panic::set_hook(Box::new(|info| {
        let msg = format!("*** Rustudio PS5 PANIC: {info}");
        ps5_log(&msg);
        notify(&msg.chars().take(180).collect::<String>());
    }));

    set_stage("rust-main");
    ps5_log("=== Starting Rustudio PS5 (Full Studio on RADV Vulkan 1.4) ===");

    unsafe {
        sceSystemServiceHideSplashScreen();
    }

    rustudio_core::diagnostics::init();

    // 1920x1080 gives crisp 1.0x desktop Studio UI and maximum GPU headroom.
    let width: u32 = 1920;
    let height: u32 = 1080;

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
                raw_window_handle: RawWindowHandle::Drm(DrmWindowHandle::new(width)),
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

    let adapter_info = adapter.get_info();
    ps5_log(&format!(
        "GPU: {} ({:?}, {:?})",
        adapter_info.name, adapter_info.backend, adapter_info.device_type
    ));

    set_stage("wgpu-device");
    let mut required_features = wgpu::Features::empty();
    let avail_features = adapter.features();
    required_features |= avail_features & wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES;
    if !rustudio_render::gpu_caps::skip_depth_clip_control(&adapter_info) {
        required_features |= avail_features & wgpu::Features::DEPTH_CLIP_CONTROL;
    }
    if !rustudio_render::gpu_caps::skip_timestamp_queries(&adapter_info) {
        required_features |= rustudio_render::gpu_timing::features(avail_features);
    }
    if !rustudio_render::gpu_caps::skip_pipeline_cache(&adapter_info, &adapter.limits()) {
        required_features |= avail_features & wgpu::Features::PIPELINE_CACHE;
    }
    let required_limits = rustudio_render::gpu_caps::required_limits(&adapter.limits());

    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("rustudio-ps5"),
        required_features,
        required_limits,
        memory_hints: wgpu::MemoryHints::MemoryUsage,
        trace: wgpu::Trace::Off,
        experimental_features: Default::default(),
    }))
    .expect("request Vulkan device on PS5");

    let caps = surface.get_capabilities(&adapter);
    let target_format = caps
        .formats
        .iter()
        .copied()
        .find(|f| *f == wgpu::TextureFormat::Bgra8Unorm || *f == wgpu::TextureFormat::Rgba8Unorm)
        .unwrap_or(caps.formats[0]);
    ps5_log(&format!(
        "Surface: {width}x{height} format={target_format:?} (avail={:?})",
        caps.formats
    ));

    let mut surf_config = surface
        .get_default_config(&adapter, width, height)
        .expect("default surface config");
    surf_config.format = target_format;
    surf_config.present_mode = wgpu::PresentMode::Fifo;
    surf_config.desired_maximum_frame_latency = 2;
    surface.configure(&device, &surf_config);

    set_stage("egui-init");
    let egui_ctx = egui::Context::default();
    let renderer = Arc::new(egui::mutex::RwLock::new(egui_wgpu::Renderer::new(
        &device,
        target_format,
        egui_wgpu::RendererOptions::default(),
    )));

    let render_state = egui_wgpu::RenderState {
        adapter: adapter.clone(),
        available_adapters: vec![adapter],
        instance,
        device: device.clone(),
        queue: queue.clone(),
        target_format,
        renderer: renderer.clone(),
        surface_config: egui_wgpu::SurfaceConfig::HIGH_THROUGHPUT,
    };

    set_stage("app-init");
    // Open with the sample scene (`demo = true`) so the 3D viewport is immediately interactive on boot!
    let mut app = rustudio::app::RustudioApp::new_ps5(&egui_ctx, render_state, None, true);
    let mut hid = hid::Ps5Input::open(width as f32, height as f32);

    let lan_ip = rustudio::kbm_bridge::local_lan_ip().unwrap_or_else(|| "LAN".into());
    notify(&format!("Rustudio PS5 Ready! KBM: {lan_ip}:27411"));
    ps5_log(&format!("Rustudio PS5 ready on {lan_ip} (KBM UDP 27411, MCP 44755)"));

    set_stage("render-loop");
    let start = Instant::now();
    let mut prev_frame = start;
    let mut frame_count: u64 = 0;

    loop {
        let now = Instant::now();
        let dt = now.duration_since(prev_frame).as_secs_f32();
        prev_frame = now;

        let mut events = Vec::new();
        hid.poll(width as f32, height as f32, dt, &mut events);

        if hid.has_native_activity {
            events.push(egui::Event::ModifiersChanged(hid.modifiers));
        }

        let mut raw_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(width as f32, height as f32),
            )),
            time: Some(start.elapsed().as_secs_f64()),
            focused: true,
            events,
            ..Default::default()
        };

        app.ps5_raw_input_hook(&egui_ctx, &mut raw_input);

        let full_output = egui_ctx.run_ui(raw_input, |ui| {
            app.ps5_frame(ui);
        });

        for cmd in &full_output.platform_output.commands {
            if let egui::OutputCommand::CopyText(text) = cmd {
                if !text.is_empty() {
                    rustudio::android_bridge::clipboard_set(text);
                    rustudio::kbm_bridge::on_local_clipboard_copy(text);
                }
            }
        }

        let paint_jobs = egui_ctx.tessellate(full_output.shapes, full_output.pixels_per_point);

        let frame = match surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(f)
            | wgpu::CurrentSurfaceTexture::Suboptimal(f) => f,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                surface.configure(&device, &surf_config);
                continue;
            }
            _ => {
                std::thread::sleep(Duration::from_millis(8));
                continue;
            }
        };

        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let screen_desc = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [width, height],
            pixels_per_point: full_output.pixels_per_point,
        };

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("rustudio-ps5-frame"),
        });

        let extra_cmds = {
            let mut r = renderer.write();
            for (id, deltas) in &full_output.textures_delta.set {
                for delta in deltas {
                    r.update_texture(&device, &queue, *id, delta);
                }
            }
            r.update_buffers(&device, &queue, &mut encoder, &paint_jobs, &screen_desc)
        };

        {
            let r = renderer.read();
            let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("rustudio-ps5-egui"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.11,
                            g: 0.11,
                            b: 0.12,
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
            r.render(&mut pass, &paint_jobs, &screen_desc);
        }

        queue.submit(extra_cmds.into_iter().chain(core::iter::once(encoder.finish())));
        queue.present(frame);

        if !full_output.textures_delta.free.is_empty() {
            let mut r = renderer.write();
            for id in &full_output.textures_delta.free {
                r.free_texture(id);
            }
        }

        frame_count += 1;
        if frame_count == 1 || frame_count == 60 {
            ps5_log(&format!("Rustudio PS5 presented frame {frame_count}!"));
        }
    }
}
