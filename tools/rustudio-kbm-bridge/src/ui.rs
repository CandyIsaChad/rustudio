use softbuffer::Surface;
use std::num::NonZeroU32;
use std::rc::Rc;
use winit::window::Window;

use crate::sender::BridgeSnapshot;

#[allow(clippy::too_many_arguments)]
pub fn draw_hud(
    surface: &mut Surface<Rc<Window>, Rc<Window>>,
    width: u32,
    height: u32,
    captured: bool,
    auto_capture: bool,
    sidecar_connected: bool,
    banner: Option<&str>,
    device_label: &str,
    target_addr: &str,
    target_ip: &str,
    sens: f32,
    rate_hz: u32,
    snap: BridgeSnapshot,
) {
    let Some(nz_w) = NonZeroU32::new(width.max(1)) else {
        return;
    };
    let Some(nz_h) = NonZeroU32::new(height.max(1)) else {
        return;
    };
    if surface.resize(nz_w, nz_h).is_err() {
        return;
    }
    let Ok(mut buf) = surface.buffer_mut() else {
        return;
    };

    let w = width as usize;
    let h = height as usize;
    let bg = if captured { 0x0A1612 } else { 0x0D1119 };
    buf.fill(bg);

    let border_col = if captured { 0x22C55E } else { 0x38BDF8 };
    fill_rect(&mut buf, w, h, 0, 0, w, 4, border_col);

    let badge_col = if captured {
        0x16A34A
    } else if snap.connected {
        0x0284C7
    } else {
        0xD97706
    };
    fill_rect(&mut buf, w, h, 20, 20, 175, 34, badge_col);

    let badge_text = if captured {
        "CAPTURED"
    } else if snap.connected {
        "PAUSED"
    } else {
        "WAITING"
    };
    draw_text(&mut buf, w, h, 34, 29, 2, 0xFFFFFF, badge_text);

    draw_text(
        &mut buf,
        w,
        h,
        212,
        29,
        2,
        0xE2E8F0,
        &format!("RUSTUDIO KBM BRIDGE ({})", device_label),
    );

    let link_line = if snap.connected {
        format!(
            "TARGET: {}   LINK: OK   RTT: {:.2} MS   WIN: {}X{}",
            target_addr,
            snap.rtt_us as f32 / 1000.0,
            snap.win_w,
            snap.win_h
        )
    } else {
        format!("TARGET: {}   LINK: WAITING FOR PONG...", target_addr)
    };
    draw_text(&mut buf, w, h, 22, 72, 2, 0x93C5FD, &link_line);

    let stats_line = format!(
        "SENS: {:.2}X   RATE: {} HZ   CLIP/SHOT: {}   AUTO: {}   TX: {}",
        sens,
        rate_hz,
        if sidecar_connected { "OK" } else { "WAIT" },
        if auto_capture { "ON" } else { "OFF" },
        snap.tx_packets
    );
    draw_text(&mut buf, w, h, 22, 102, 2, 0xCBD5E1, &stats_line);

    let mcp_line = if snap.mcp_port > 0 {
        format!("LAN MCP: HTTP://{}:{}/MCP", target_ip, snap.mcp_port)
    } else {
        "LAN MCP: OFF (ENABLE MCP IN RUSTUDIO TOP BAR)".to_string()
    };
    draw_text(
        &mut buf,
        w,
        h,
        22,
        132,
        2,
        if snap.mcp_port > 0 { 0x4ADE80 } else { 0x64748B },
        &mcp_line,
    );

    fill_rect(&mut buf, w, h, 20, 166, w.saturating_sub(40), 2, 0x1E293B);

    if let Some(msg) = banner {
        draw_text(&mut buf, w, h, 22, 184, 2, 0x38BDF8, msg);
    } else if captured {
        draw_text(
            &mut buf,
            w,
            h,
            22,
            184,
            2,
            0x4ADE80,
            "STUDIO FOCUS ACTIVE - RAW MOUSE + KEYBOARD STREAMING",
        );
    } else {
        draw_text(
            &mut buf,
            w,
            h,
            22,
            184,
            2,
            0xFACC15,
            "CLICK INSIDE THIS WINDOW TO CAPTURE MOUSE + KEYBOARD",
        );
    }

    draw_text(
        &mut buf,
        w,
        h,
        22,
        220,
        2,
        0x94A3B8,
        "ALT + TAB (OR RCTRL+RSHIFT) : RELEASE FOCUS",
    );
    draw_text(
        &mut buf,
        w,
        h,
        22,
        248,
        2,
        0x94A3B8,
        "PRINTSCREEN                 : IPAD SCREENSHOT -> PC + CLIP",
    );
    draw_text(
        &mut buf,
        w,
        h,
        22,
        276,
        2,
        0x94A3B8,
        "ALT + UP / DOWN             : ADJUST SENSITIVITY",
    );

    let _ = buf.present();
}

fn fill_rect(
    buf: &mut [u32],
    w: usize,
    h: usize,
    x: usize,
    y: usize,
    rw: usize,
    rh: usize,
    col: u32,
) {
    let x1 = (x + rw).min(w);
    let y1 = (y + rh).min(h);
    for row in y.min(h)..y1 {
        let base = row * w;
        for pixel in &mut buf[base + x.min(w)..base + x1] {
            *pixel = col;
        }
    }
}

fn draw_text(
    buf: &mut [u32],
    w: usize,
    h: usize,
    mut x: usize,
    y: usize,
    scale: usize,
    col: u32,
    text: &str,
) {
    for ch in text.chars() {
        let upper = ch.to_ascii_uppercase();
        let glyph = glyph_5x7(upper);
        for (row_idx, bits) in glyph.iter().enumerate() {
            for col_idx in 0..5 {
                if (bits & (1 << (4 - col_idx))) != 0 {
                    fill_rect(
                        buf,
                        w,
                        h,
                        x + col_idx * scale,
                        y + row_idx * scale,
                        scale,
                        scale,
                        col,
                    );
                }
            }
        }
        x += 6 * scale;
    }
}

fn glyph_5x7(ch: char) -> [u8; 7] {
    match ch {
        'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'D' => [0x1C, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1C],
        'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
        'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'J' => [0x07, 0x02, 0x02, 0x02, 0x12, 0x12, 0x0C],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'Q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11],
        'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        'Y' => [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
        'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1F],
        '3' => [0x1E, 0x01, 0x01, 0x0E, 0x01, 0x01, 0x1E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x10, 0x1E, 0x01, 0x01, 0x1E],
        '6' => [0x0E, 0x10, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x01, 0x0E],
        ':' => [0x00, 0x0C, 0x0C, 0x00, 0x0C, 0x0C, 0x00],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x0C, 0x0C],
        ',' => [0x00, 0x00, 0x00, 0x00, 0x0C, 0x04, 0x08],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        '>' => [0x10, 0x08, 0x04, 0x02, 0x04, 0x08, 0x10],
        '+' => [0x00, 0x04, 0x04, 0x1F, 0x04, 0x04, 0x00],
        '/' => [0x01, 0x02, 0x02, 0x04, 0x08, 0x08, 0x10],
        '(' => [0x02, 0x04, 0x08, 0x08, 0x08, 0x04, 0x02],
        ')' => [0x08, 0x04, 0x02, 0x02, 0x02, 0x04, 0x08],
        _ => [0x00; 7],
    }
}
