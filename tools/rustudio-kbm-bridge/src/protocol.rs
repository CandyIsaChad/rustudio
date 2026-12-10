pub const MAGIC: [u8; 2] = [b'R', b'S'];
pub const VERSION: u8 = 1;
pub const DEFAULT_PORT: u16 = 27411;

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

pub const HEADER_LEN: usize = 12;
pub const INPUT_BASE_LEN: usize = 20;
pub const EVENT_WIRE_LEN: usize = 10;
pub const MAX_FRAME_EVENTS: usize = 8;
pub const KEY_BITMAP_BYTES: usize = 32;
pub const TEXT_MAX_LEN: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WireEvent {
    pub event_id: u32,
    pub kind: u8,
    pub flags: u8,
    pub a: i16,
    pub b: i16,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscoverResponse {
    pub win_w: u16,
    pub win_h: u16,
    pub px_w: u16,
    pub px_h: u16,
    pub device_name: String,
    pub mcp_port: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PongPacket {
    pub client_us: u64,
    pub win_w: u16,
    pub win_h: u16,
    pub flags: u8,
    pub mcp_port: u16,
}

#[inline]
pub fn write_header(buf: &mut [u8], msg_type: u8, seq: u32, session_id: u32) {
    buf[0] = MAGIC[0];
    buf[1] = MAGIC[1];
    buf[2] = VERSION;
    buf[3] = msg_type;
    buf[4..8].copy_from_slice(&seq.to_le_bytes());
    buf[8..12].copy_from_slice(&session_id.to_le_bytes());
}

#[inline]
pub fn encode_simple_header(msg_type: u8, seq: u32, session_id: u32) -> [u8; HEADER_LEN] {
    let mut out = [0u8; HEADER_LEN];
    write_header(&mut out, msg_type, seq, session_id);
    out
}

#[inline]
pub fn encode_ping(seq: u32, session_id: u32, client_us: u64) -> [u8; HEADER_LEN + 8] {
    let mut out = [0u8; HEADER_LEN + 8];
    write_header(&mut out, MSG_PING, seq, session_id);
    out[12..20].copy_from_slice(&client_us.to_le_bytes());
    out
}

pub fn encode_input_frame(
    buf: &mut [u8; 256],
    seq: u32,
    session_id: u32,
    dx_fp16: i16,
    dy_fp16: i16,
    mouse_buttons: u8,
    events: &[WireEvent],
    key_bitmap: Option<&[u8; KEY_BITMAP_BYTES]>,
) -> usize {
    let ev_count = events.len().min(MAX_FRAME_EVENTS);
    write_header(buf, MSG_INPUT_FRAME, seq, session_id);
    buf[12..14].copy_from_slice(&dx_fp16.to_le_bytes());
    buf[14..16].copy_from_slice(&dy_fp16.to_le_bytes());
    buf[16] = mouse_buttons & 0x1f;
    buf[17] = ev_count as u8;
    buf[18] = if key_bitmap.is_some() { 1 } else { 0 };
    buf[19] = 0;

    let mut offset = INPUT_BASE_LEN;
    for ev in &events[..ev_count] {
        buf[offset..offset + 4].copy_from_slice(&ev.event_id.to_le_bytes());
        buf[offset + 4] = ev.kind;
        buf[offset + 5] = ev.flags;
        buf[offset + 6..offset + 8].copy_from_slice(&ev.a.to_le_bytes());
        buf[offset + 8..offset + 10].copy_from_slice(&ev.b.to_le_bytes());
        offset += EVENT_WIRE_LEN;
    }

    if let Some(bmp) = key_bitmap {
        buf[offset..offset + KEY_BITMAP_BYTES].copy_from_slice(bmp);
        offset += KEY_BITMAP_BYTES;
    }
    offset
}

pub fn encode_text_utf8(
    buf: &mut [u8; 96],
    seq: u32,
    session_id: u32,
    event_id: u32,
    text: &str,
) -> Option<usize> {
    let bytes = text.as_bytes();
    if bytes.is_empty() || bytes.len() > TEXT_MAX_LEN {
        return None;
    }
    write_header(buf, MSG_TEXT_UTF8, seq, session_id);
    buf[12..16].copy_from_slice(&event_id.to_le_bytes());
    buf[16] = bytes.len() as u8;
    buf[17..17 + bytes.len()].copy_from_slice(bytes);
    Some(17 + bytes.len())
}

pub fn decode_discover_resp(pkt: &[u8]) -> Option<DiscoverResponse> {
    if pkt.len() < 21 || pkt[0..2] != MAGIC || pkt[2] != VERSION || pkt[3] != MSG_DISCOVER_RESP {
        return None;
    }
    let win_w = u16::from_le_bytes([pkt[12], pkt[13]]);
    let win_h = u16::from_le_bytes([pkt[14], pkt[15]]);
    let px_w = u16::from_le_bytes([pkt[16], pkt[17]]);
    let px_h = u16::from_le_bytes([pkt[18], pkt[19]]);
    let name_len = pkt[20] as usize;
    if pkt.len() < 21 + name_len {
        return None;
    }
    let device_name = String::from_utf8_lossy(&pkt[21..21 + name_len]).into_owned();
    let mcp_port = if pkt.len() >= 23 + name_len {
        u16::from_le_bytes([pkt[21 + name_len], pkt[22 + name_len]])
    } else {
        0
    };
    Some(DiscoverResponse {
        win_w,
        win_h,
        px_w,
        px_h,
        device_name,
        mcp_port,
    })
}

pub fn decode_pong(pkt: &[u8]) -> Option<PongPacket> {
    if pkt.len() < 25 || pkt[0..2] != MAGIC || pkt[2] != VERSION || pkt[3] != MSG_PONG {
        return None;
    }
    let client_us = u64::from_le_bytes(pkt[12..20].try_into().ok()?);
    let win_w = u16::from_le_bytes([pkt[20], pkt[21]]);
    let win_h = u16::from_le_bytes([pkt[22], pkt[23]]);
    let flags = pkt[24];
    let mcp_port = if pkt.len() >= 27 {
        u16::from_le_bytes([pkt[25], pkt[26]])
    } else {
        0
    };
    Some(PongPacket {
        client_us,
        win_w,
        win_h,
        flags,
        mcp_port,
    })
}

#[inline]
pub fn bitmap_set(bitmap: &mut [u8; KEY_BITMAP_BYTES], scancode: u16, down: bool) {
    let idx = scancode as usize;
    if idx >= KEY_BITMAP_BYTES * 8 {
        return;
    }
    let byte = &mut bitmap[idx >> 3];
    let bit = 1u8 << (idx & 7);
    if down {
        *byte |= bit;
    } else {
        *byte &= !bit;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_frame_and_pong_roundtrip() {
        let mut buf = [0u8; 256];
        let mut bmp = [0u8; KEY_BITMAP_BYTES];
        bitmap_set(&mut bmp, 26, true);
        let events = [WireEvent {
            event_id: 1,
            kind: EV_KEY_DOWN,
            flags: EV_FLAG_REPEAT,
            a: 42,
            b: 0,
        }];
        let n = encode_input_frame(&mut buf, 10, 99, 16, -32, 0b101, &events, Some(&bmp));
        assert_eq!(n, INPUT_BASE_LEN + EVENT_WIRE_LEN + KEY_BITMAP_BYTES);
        assert_eq!(&buf[0..4], &[b'R', b'S', 1, MSG_INPUT_FRAME]);
        assert_eq!(buf[25], EV_FLAG_REPEAT);

        let mut pong = [0u8; 27];
        write_header(&mut pong, MSG_PONG, 3, 99);
        pong[12..20].copy_from_slice(&42_000u64.to_le_bytes());
        pong[20..22].copy_from_slice(&1376u16.to_le_bytes());
        pong[22..24].copy_from_slice(&1032u16.to_le_bytes());
        pong[24] = 0x03;
        pong[25..27].copy_from_slice(&44755u16.to_le_bytes());
        let parsed = decode_pong(&pong).unwrap();
        assert_eq!(parsed.mcp_port, 44755);
        assert_eq!(parsed.win_w, 1376);
    }
}
