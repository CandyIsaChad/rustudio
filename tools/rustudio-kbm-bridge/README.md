# rustudio-kbm-bridge (Linux WiFi KBM Client)

Ultra-low-latency native Linux UDP keyboard and mouse sender for **Rustudio iOS/iPadOS** (protocol `RSKBM v1`, UDP port `27411`).

## Build & Install

```bash
cd tools/rustudio-kbm-bridge
cargo build --release
ln -sf "$(pwd)/target/release/rustudio-kbm-bridge" ~/.local/bin/rustudio-kbm-bridge
```

## Run

Auto-discover your iPad running Rustudio on Wi-Fi:

```bash
rustudio-kbm-bridge
```

Or connect directly to the IP shown in the bottom-right corner of Rustudio on iPad:

```bash
rustudio-kbm-bridge --host 192.168.1.42
```

### Options

- `--host <ip>` — iPad IPv4 address (skips broadcast discovery)
- `--port <port>` — UDP port (default: `27411`)
- `--sens <float>` — Mouse sensitivity multiplier (default: `1.0`)
- `--rate <hz>` — Max mouse frame rate in Hz (`60..1000`, default: `1000`)
- `--no-auto-capture` — Disable automatic re-capture on window focus (require clicking inside window)
- `--list` — Discover iPads running Rustudio on LAN (and show their LAN MCP endpoint) and exit

## Controls

- **Auto-Focus (on by default)** — `Alt + Tab` back to this window automatically re-captures cursor & keyboard without clicking (pass `--no-auto-capture` to disable)
- **Bidirectional Clipboard** — `Ctrl + C` / `Ctrl + V` sync text seamlessly between Linux (`wl-copy`/`wl-paste` or `xclip`/`xsel`) and iPad over companion TCP port `27412`
- **`PrintScreen`** (or **`Ctrl + PrintScreen`**) — Captures a PNG screenshot from Rustudio on the iPad, saves it to `~/Pictures/rustudio-ipad-<timestamp>.png`, and copies it to the Linux clipboard (on GNOME, bare `Print` is temporarily suspended while captured and restored on unfocus/exit; `Shift+Print` / `Alt+Print` still take Linux screenshots)
- **Click inside window** — Manually capture cursor & keyboard when paused
- **`Alt + Tab`** (or **`Right Ctrl + Right Shift`**) — Release all keys/buttons on the iPad and exit focus
- **`Alt + ArrowUp` / `Alt + ArrowDown`** — Increase / decrease mouse sensitivity live
