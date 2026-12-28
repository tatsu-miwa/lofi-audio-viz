# textgroove

A native macOS lo-fi ASCII/block audio visualizer in Rust for Apple Silicon (`aarch64-apple-darwin`, macOS 14.4+).

Visualizes live system audio (or a BlackHole loopback device, or a synthetic demo beat) as a chunky, limited-palette character grid rendered with `wgpu` + `winit` and nearest-neighbor 8×8 bitmap glyphs (`font8x8` + CP437 block shades `░▒▓█`).

## Features

- **Audio capture**
  - `--input sck` — macOS ScreenCaptureKit system audio capture (excludes own process, minimal 2×2 video stream). Requires Screen Recording permission.
  - `--input blackhole` — `cpal` input capture from BlackHole or any loopback device (auto-detects `BlackHole` or select via `--device NAME`).
  - `--input demo` — synthetic beat/signal generator (default for instant testing without permissions).
- **Configurable low-res grid**
  - `--quality xs|s|m|l|xl` (`80x45`, `120x68`, `160x90`, `320x180`, `640x360`)
  - `--grid WxH` for custom sizes
  - `--cellmode glyph|pixel` to switch between 8×8 bitmap glyphs and solid colored pixel cells
- **DSP & Simulation (`crates/core`)**
  - Lock-free SPSC ring buffer (`ringbuf`) between audio callback and dedicated DSP thread
  - Hann-windowed FFT via `spectrum-analyzer`, 5 perceptual frequency bands + 32 log-spaced bins
  - Adaptive-threshold spectral-flux beat/onset detector
  - 4 built-in limited palettes: CGA 16, Amber CRT, Green CRT, xterm Neon
  - 12 built-in data-driven presets: Radial Pulse, Plasma Waves, Horizon Spectrum, Matrix Tunnel, Starfield, Oscilloscope, Fire, Kaleidoscope, Rain, Rotozoomer, Metaballs, Moiré
  - Neighbor advection/blur feedback trails + beat-driven hue shifts & jitter

## Build & Run

```bash
# Run unit tests (core DSP, glyph atlas, beat detection, parsing)
cargo test

# Run with synthetic demo signal (default 160x90 glyph grid)
cargo run --release -- --input demo

# Capture live system audio via ScreenCaptureKit
cargo run --release -- --input sck

# Capture via BlackHole loopback device
cargo run --release -- --input blackhole --device BlackHole

# Ultra-chunky pixel mode
cargo run --release -- --quality xs --cellmode pixel
```

## Keyboard Controls

| Key | Action |
|---|---|
| `Space` | Pause / resume simulation |
| `1`–`4` | Select color palette |
| `Tab` / `P` | Next preset |
| `-` / `[` | Step grid resolution down |
| `+` / `=` / `]` | Step grid resolution up |
| `M` | Toggle `glyph` / `pixel` cell mode |
| `↑` / `↓` | Raise / lower sensitivity (0.25x to 8x) |
| `F` | Toggle fullscreen |
| `Q` / `Esc` | Quit |

## Screen Recording Permission (for `--input sck`)

1. Open **System Settings → Privacy & Security → Screen & System Audio Recording**
2. Enable access for your terminal app (or `textgroove.app`)
3. Restart `textgroove`

## Packaging

```bash
chmod +x packaging/bundle.sh
./packaging/bundle.sh
# Produces target/release/textgroove.app with Info.plist
```

## Workspace Layout

- `crates/core` — pure-Rust DSP, glyph atlas generator, palettes, presets, backend-agnostic grid simulation, unit tests
- `crates/app` — `wgpu` + `winit` window/renderer, lock-free audio ring & DSP worker, `cpal` & ScreenCaptureKit capture backends, CLI
- `packaging/` — macOS `Info.plist` (with `NSScreenCaptureUsageDescription`) and `.app` bundle script
