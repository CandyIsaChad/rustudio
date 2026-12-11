use std::collections::VecDeque;
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU16, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::protocol::{
    bitmap_set, decode_pong, encode_input_frame, encode_ping, encode_simple_header,
    encode_text_utf8, WireEvent, EV_FLAG_REPEAT, EV_KEY_DOWN, EV_KEY_UP, EV_MOUSE_BTN_DOWN,
    EV_MOUSE_BTN_UP, EV_WHEEL, KEY_BITMAP_BYTES, MAX_FRAME_EVENTS, MSG_RELEASE_ALL,
};

#[derive(Clone, Copy, Debug)]
pub struct BridgeSnapshot {
    pub rtt_us: u32,
    pub connected: bool,
    pub tx_packets: u64,
    #[allow(dead_code)]
    pub tx_bytes: u64,
    pub win_w: u16,
    pub win_h: u16,
    pub mcp_port: u16,
}

struct SenderShared {
    target: SocketAddr,
    session_id: u32,
    tick_interval_us: u64,
    seq: AtomicU32,
    dx_fp16: AtomicI32,
    dy_fp16: AtomicI32,
    dirty: AtomicBool,
    captured: AtomicBool,
    connected: AtomicBool,
    rtt_us: AtomicU32,
    win_w: AtomicU32,
    win_h: AtomicU32,
    mcp_port: AtomicU16,
    tx_packets: AtomicU64,
    tx_bytes: AtomicU64,
    stop: AtomicBool,
    wake_lock: Mutex<()>,
    wake_cv: Condvar,
    state: Mutex<StateQueue>,
}

struct StateQueue {
    mouse_buttons: u8,
    key_bitmap: [u8; KEY_BITMAP_BYTES],
    next_event_id: u32,
    recent_events: VecDeque<WireEvent>,
    pending_texts: VecDeque<(u32, String)>,
}

impl StateQueue {
    fn new() -> Self {
        Self {
            mouse_buttons: 0,
            key_bitmap: [0u8; KEY_BITMAP_BYTES],
            next_event_id: 1,
            recent_events: VecDeque::with_capacity(MAX_FRAME_EVENTS),
            pending_texts: VecDeque::with_capacity(16),
        }
    }

    fn push_event(&mut self, kind: u8, flags: u8, a: i16, b: i16) {
        let id = self.next_event_id;
        self.next_event_id = self.next_event_id.wrapping_add(1).max(1);
        if self.recent_events.len() >= MAX_FRAME_EVENTS {
            self.recent_events.pop_front();
        }
        self.recent_events.push_back(WireEvent {
            event_id: id,
            kind,
            flags,
            a,
            b,
        });
    }

    fn push_text(&mut self, text: &str) {
        let id = self.next_event_id;
        self.next_event_id = self.next_event_id.wrapping_add(1).max(1);
        if self.pending_texts.len() < 32 {
            self.pending_texts.push_back((id, text.to_string()));
        }
    }
}

pub struct InputSender {
    shared: Arc<SenderShared>,
    socket: UdpSocket,
    handle: Option<JoinHandle<()>>,
}

impl InputSender {
    pub fn start(target: SocketAddr, session_id: u32, rate_hz: u32) -> std::io::Result<Self> {
        let socket = UdpSocket::bind("0.0.0.0:0")?;
        socket.set_nonblocking(true)?;
        socket.connect(target)?;
        let tx_sock = socket.try_clone()?;

        let rate = rate_hz.clamp(60, 1000) as u64;
        let shared = Arc::new(SenderShared {
            target,
            session_id,
            tick_interval_us: 1_000_000 / rate,
            seq: AtomicU32::new(1),
            dx_fp16: AtomicI32::new(0),
            dy_fp16: AtomicI32::new(0),
            dirty: AtomicBool::new(false),
            captured: AtomicBool::new(false),
            connected: AtomicBool::new(false),
            rtt_us: AtomicU32::new(0),
            win_w: AtomicU32::new(0),
            win_h: AtomicU32::new(0),
            mcp_port: AtomicU16::new(0),
            tx_packets: AtomicU64::new(0),
            tx_bytes: AtomicU64::new(0),
            stop: AtomicBool::new(false),
            wake_lock: Mutex::new(()),
            wake_cv: Condvar::new(),
            state: Mutex::new(StateQueue::new()),
        });

        let worker_shared = Arc::clone(&shared);
        let handle = thread::Builder::new()
            .name("rustudio-kbm-tx".to_string())
            .spawn(move || tx_loop(worker_shared, tx_sock))?;

        Ok(Self {
            shared,
            socket,
            handle: Some(handle),
        })
    }

    pub fn set_captured(&self, captured: bool) {
        self.shared.captured.store(captured, Ordering::Release);
        self.wake_now();
    }

    pub fn add_mouse_delta(&self, dx: f64, dy: f64) {
        let qx = (dx * 16.0).round() as i32;
        let qy = (dy * 16.0).round() as i32;
        if qx != 0 {
            self.shared.dx_fp16.fetch_add(qx, Ordering::Relaxed);
        }
        if qy != 0 {
            self.shared.dy_fp16.fetch_add(qy, Ordering::Relaxed);
        }
    }

    pub fn set_key(&self, scancode: u16, down: bool) {
        {
            let mut st = self.shared.state.lock().unwrap();
            let idx = scancode as usize;
            if idx < KEY_BITMAP_BYTES * 8 {
                let currently_down = (st.key_bitmap[idx >> 3] & (1u8 << (idx & 7))) != 0;
                if currently_down == down {
                    return;
                }
                bitmap_set(&mut st.key_bitmap, scancode, down);
                st.push_event(if down { EV_KEY_DOWN } else { EV_KEY_UP }, 0, scancode as i16, 0);
            }
        }
        self.shared.dirty.store(true, Ordering::Release);
        self.wake_now();
    }

    pub fn repeat_key(&self, scancode: u16) {
        {
            let mut st = self.shared.state.lock().unwrap();
            st.push_event(EV_KEY_DOWN, EV_FLAG_REPEAT, scancode as i16, 0);
        }
        self.shared.dirty.store(true, Ordering::Release);
        self.wake_now();
    }

    pub fn set_mouse_button(&self, button: u8, down: bool) {
        if !(1..=5).contains(&button) {
            return;
        }
        let mask = 1u8 << (button - 1);
        {
            let mut st = self.shared.state.lock().unwrap();
            let currently_down = (st.mouse_buttons & mask) != 0;
            if currently_down == down {
                return;
            }
            if down {
                st.mouse_buttons |= mask;
            } else {
                st.mouse_buttons &= !mask;
            }
            st.push_event(
                if down {
                    EV_MOUSE_BTN_DOWN
                } else {
                    EV_MOUSE_BTN_UP
                },
                0,
                button as i16,
                0,
            );
        }
        self.shared.dirty.store(true, Ordering::Release);
        self.wake_now();
    }

    pub fn send_wheel(&self, x: f32, y: f32) {
        let wx = (x * 16.0).round().clamp(i16::MIN as f32, i16::MAX as f32) as i16;
        let wy = (y * 16.0).round().clamp(i16::MIN as f32, i16::MAX as f32) as i16;
        if wx == 0 && wy == 0 {
            return;
        }
        {
            let mut st = self.shared.state.lock().unwrap();
            st.push_event(EV_WHEEL, 0, wx, wy);
        }
        self.shared.dirty.store(true, Ordering::Release);
        self.wake_now();
    }

    pub fn send_text(&self, text: &str) {
        if text.is_empty() || text.len() > crate::protocol::TEXT_MAX_LEN {
            return;
        }
        {
            let mut st = self.shared.state.lock().unwrap();
            st.push_text(text);
        }
        self.shared.dirty.store(true, Ordering::Release);
        self.wake_now();
    }

    pub fn release_all(&self) {
        self.shared.captured.store(false, Ordering::Release);
        self.shared.dx_fp16.store(0, Ordering::Relaxed);
        self.shared.dy_fp16.store(0, Ordering::Relaxed);
        {
            let mut st = self.shared.state.lock().unwrap();
            st.mouse_buttons = 0;
            st.key_bitmap = [0u8; KEY_BITMAP_BYTES];
            st.recent_events.clear();
            st.pending_texts.clear();
        }
        for _ in 0..3 {
            let seq = self.shared.seq.fetch_add(1, Ordering::Relaxed);
            let pkt = encode_simple_header(MSG_RELEASE_ALL, seq, self.shared.session_id);
            if let Ok(sent) = self.socket.send(&pkt) {
                self.shared.tx_packets.fetch_add(1, Ordering::Relaxed);
                self.shared.tx_bytes.fetch_add(sent as u64, Ordering::Relaxed);
            }
        }
        self.wake_now();
    }

    pub fn snapshot(&self) -> BridgeSnapshot {
        BridgeSnapshot {
            rtt_us: self.shared.rtt_us.load(Ordering::Relaxed),
            connected: self.shared.connected.load(Ordering::Relaxed),
            tx_packets: self.shared.tx_packets.load(Ordering::Relaxed),
            tx_bytes: self.shared.tx_bytes.load(Ordering::Relaxed),
            win_w: self.shared.win_w.load(Ordering::Relaxed) as u16,
            win_h: self.shared.win_h.load(Ordering::Relaxed) as u16,
            mcp_port: self.shared.mcp_port.load(Ordering::Relaxed),
        }
    }

    pub fn target(&self) -> SocketAddr {
        self.shared.target
    }

    fn wake_now(&self) {
        let _guard = self.shared.wake_lock.lock().unwrap();
        self.shared.wake_cv.notify_one();
    }
}

impl Drop for InputSender {
    fn drop(&mut self) {
        self.release_all();
        self.shared.stop.store(true, Ordering::Release);
        self.wake_now();
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn tx_loop(shared: Arc<SenderShared>, socket: UdpSocket) {
    let start = Instant::now();
    let tick = Duration::from_micros(shared.tick_interval_us);
    let mut last_send = Instant::now();
    let mut last_ping = Instant::now() - Duration::from_secs(2);
    let mut last_pong_rx = Instant::now();
    let mut ping_seq: u32 = 1;
    let mut frame_buf = [0u8; 256];
    let mut text_buf = [0u8; 96];
    let mut rx_buf = [0u8; 256];
    let mut events_scratch: Vec<WireEvent> = Vec::with_capacity(MAX_FRAME_EVENTS);
    let mut texts_scratch: Vec<(u32, String)> = Vec::with_capacity(8);

    while !shared.stop.load(Ordering::Acquire) {
        loop {
            match socket.recv(&mut rx_buf) {
                Ok(n) => {
                    if let Some(pong) = decode_pong(&rx_buf[..n]) {
                        let now_us = start.elapsed().as_micros() as u64;
                        let rtt = now_us.saturating_sub(pong.client_us) as u32;
                        shared.rtt_us.store(rtt, Ordering::Relaxed);
                        shared.win_w.store(pong.win_w as u32, Ordering::Relaxed);
                        shared.win_h.store(pong.win_h as u32, Ordering::Relaxed);
                        shared.mcp_port.store(pong.mcp_port, Ordering::Relaxed);
                        shared.connected.store(true, Ordering::Relaxed);
                        last_pong_rx = Instant::now();
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(_) => break,
            }
        }

        let now = Instant::now();
        if now.duration_since(last_pong_rx) > Duration::from_secs(3) {
            shared.connected.store(false, Ordering::Relaxed);
        }

        if now.duration_since(last_ping) >= Duration::from_secs(1) {
            let client_us = now.duration_since(start).as_micros() as u64;
            let ping = encode_ping(ping_seq, shared.session_id, client_us);
            ping_seq = ping_seq.wrapping_add(1);
            if let Ok(sent) = socket.send(&ping) {
                shared.tx_packets.fetch_add(1, Ordering::Relaxed);
                shared.tx_bytes.fetch_add(sent as u64, Ordering::Relaxed);
            }
            last_ping = now;
        }

        let dx_raw = shared.dx_fp16.swap(0, Ordering::AcqRel);
        let dy_raw = shared.dy_fp16.swap(0, Ordering::AcqRel);
        let dirty = shared.dirty.swap(false, Ordering::AcqRel);
        let captured = shared.captured.load(Ordering::Acquire);
        let heartbeat_due = captured && now.duration_since(last_send) >= Duration::from_millis(50);

        if dx_raw != 0 || dy_raw != 0 || dirty || heartbeat_due {
            let dx = dx_raw.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
            let dy = dy_raw.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
            let rem_x = dx_raw - dx as i32;
            let rem_y = dy_raw - dy as i32;
            if rem_x != 0 {
                shared.dx_fp16.fetch_add(rem_x, Ordering::Relaxed);
            }
            if rem_y != 0 {
                shared.dy_fp16.fetch_add(rem_y, Ordering::Relaxed);
            }

            let (mouse_buttons, key_bitmap) = {
                let mut st = shared.state.lock().unwrap();
                events_scratch.clear();
                events_scratch.extend(st.recent_events.iter().copied());
                texts_scratch.clear();
                while let Some(item) = st.pending_texts.pop_front() {
                    texts_scratch.push(item);
                }
                (st.mouse_buttons, st.key_bitmap)
            };

            let seq = shared.seq.fetch_add(1, Ordering::Relaxed);
            let n = encode_input_frame(
                &mut frame_buf,
                seq,
                shared.session_id,
                dx,
                dy,
                mouse_buttons,
                &events_scratch,
                Some(&key_bitmap),
            );
            if let Ok(sent) = socket.send(&frame_buf[..n]) {
                shared.tx_packets.fetch_add(1, Ordering::Relaxed);
                shared.tx_bytes.fetch_add(sent as u64, Ordering::Relaxed);
            }

            for (ev_id, txt) in texts_scratch.drain(..) {
                let tseq = shared.seq.fetch_add(1, Ordering::Relaxed);
                if let Some(tn) =
                    encode_text_utf8(&mut text_buf, tseq, shared.session_id, ev_id, &txt)
                {
                    if let Ok(sent) = socket.send(&text_buf[..tn]) {
                        shared.tx_packets.fetch_add(1, Ordering::Relaxed);
                        shared.tx_bytes.fetch_add(sent as u64, Ordering::Relaxed);
                    }
                }
            }

            last_send = now;
        }

        let guard = shared.wake_lock.lock().unwrap();
        let _ = shared.wake_cv.wait_timeout(guard, tick);
    }
}
