mod audio;
mod cli;
mod renderer;

use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;
use clap::Parser;
use textgroove_core::{
    AudioFeatures, CellMode, GpuCell, GridSim, GridSize, PALETTES, PRESETS, Quality,
    SyntheticSignal,
};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, NamedKey};
use winit::window::{Fullscreen, Window, WindowId};

use crate::audio::blackhole::BlackholeCapture;
use crate::cli::{Cli, InputMode};
use crate::renderer::Renderer;

enum AudioSource {
    Demo(SyntheticSignal),
    Blackhole(BlackholeCapture),
    #[cfg(target_os = "macos")]
    Sck(crate::audio::sck::SckCapture),
}

impl AudioSource {
    fn from_cli(cli: &Cli) -> Self {
        match cli.input {
            InputMode::Demo => Self::Demo(SyntheticSignal::new(118.0)),
            InputMode::Blackhole => match BlackholeCapture::start(cli.device.as_deref()) {
                Ok(cap) => Self::Blackhole(cap),
                Err(err) => {
                    eprintln!("textgroove: {err}");
                    eprintln!("textgroove: falling back to synthetic demo signal.");
                    Self::Demo(SyntheticSignal::new(118.0))
                }
            },
            InputMode::Sck => {
                #[cfg(target_os = "macos")]
                {
                    match crate::audio::sck::SckCapture::start() {
                        Ok(cap) => Self::Sck(cap),
                        Err(err) => {
                            eprintln!("textgroove: {err}");
                            eprintln!("textgroove: falling back to synthetic demo signal.");
                            Self::Demo(SyntheticSignal::new(118.0))
                        }
                    }
                }
                #[cfg(not(target_os = "macos"))]
                {
                    eprintln!("textgroove: ScreenCaptureKit is only available on macOS; using demo signal.");
                    Self::Demo(SyntheticSignal::new(118.0))
                }
            }
        }
    }

    fn set_sensitivity(&self, value: f32) {
        match self {
            AudioSource::Demo(_) => {}
            AudioSource::Blackhole(cap) => cap.worker.set_sensitivity(value),
            #[cfg(target_os = "macos")]
            AudioSource::Sck(cap) => cap.set_sensitivity(value),
        }
    }

    fn next_features(&mut self, dt: f32, sensitivity: f32) -> AudioFeatures {
        match self {
            // Real inputs apply the gain on the DSP thread instead.
            AudioSource::Demo(synth) => {
                let mut features = synth.next_features(dt);
                features.scale(sensitivity);
                features
            }
            AudioSource::Blackhole(cap) => cap.worker.features().take(),
            #[cfg(target_os = "macos")]
            AudioSource::Sck(cap) => cap.features().take(),
        }
    }
}

/// Selectable input gains, roughly 1.4x apart.
const SENSITIVITY: [f32; 11] = [0.25, 0.35, 0.5, 0.7, 1.0, 1.4, 2.0, 2.8, 4.0, 5.6, 8.0];
const SENSITIVITY_DEFAULT: usize = 4;
/// How long a status message stays on screen.
const HUD_DURATION: Duration = Duration::from_secs(2);

struct App {
    window: Option<Arc<Window>>,
    renderer: Option<Renderer>,
    sim: GridSim,
    audio: AudioSource,
    gpu_cells: Vec<GpuCell>,
    quality: Quality,
    grid_size: GridSize,
    cell_mode: CellMode,
    palette_idx: usize,
    preset_idx: usize,
    paused: bool,
    sensitivity_idx: usize,
    hud_text: String,
    hud_until: Instant,
    frame_interval: Duration,
    last_frame: Instant,
    next_frame: Instant,
}

impl App {
    fn new(cli: Cli) -> Self {
        let (grid_size, quality) = cli.initial_grid_and_quality();
        let fps = cli.fps.clamp(1, 240);
        let audio = AudioSource::from_cli(&cli);
        let now = Instant::now();
        Self {
            window: None,
            renderer: None,
            sim: GridSim::new(grid_size),
            audio,
            gpu_cells: Vec::with_capacity(grid_size.cell_count()),
            quality,
            grid_size,
            cell_mode: cli.cellmode,
            palette_idx: PRESETS[0].palette_index,
            preset_idx: 0,
            paused: false,
            sensitivity_idx: SENSITIVITY_DEFAULT,
            hud_text: String::new(),
            hud_until: now,
            frame_interval: Duration::from_secs_f64(1.0 / fps as f64),
            last_frame: now,
            next_frame: now,
        }
    }

    /// Shows a message on screen (and in the terminal).
    fn notify(&mut self, message: String) {
        eprintln!("textgroove: {message}");
        self.hud_text = message;
        self.hud_until = Instant::now() + HUD_DURATION;
    }

    fn set_palette(&mut self, idx: usize) {
        self.palette_idx = idx;
        self.notify(format!("Palette {}: {}", idx + 1, PALETTES[idx].name));
    }

    fn step_sensitivity(&mut self, step: isize) {
        self.sensitivity_idx = self
            .sensitivity_idx
            .saturating_add_signed(step)
            .min(SENSITIVITY.len() - 1);
        let value = SENSITIVITY[self.sensitivity_idx];
        self.audio.set_sensitivity(value);
        let filled = "#".repeat(self.sensitivity_idx + 1);
        let empty = "-".repeat(SENSITIVITY.len() - 1 - self.sensitivity_idx);
        self.notify(format!("Sensitivity [{filled}{empty}] {value}x"));
    }

    fn apply_quality(&mut self, next: Quality) {
        self.quality = next;
        self.grid_size = next.grid_size();
        self.sim.resize(self.grid_size);
        if let Some(renderer) = self.renderer.as_mut() {
            renderer.set_grid_size(self.grid_size);
        }
        self.notify(format!("Grid {} ({})", self.grid_size, self.quality.label()));
    }

    fn cycle_preset(&mut self) {
        self.preset_idx = (self.preset_idx + 1) % PRESETS.len();
        self.palette_idx = PRESETS[self.preset_idx].palette_index % PALETTES.len();
        self.notify(format!(
            "Preset {}/{}: {}",
            self.preset_idx + 1,
            PRESETS.len(),
            PRESETS[self.preset_idx].name
        ));
    }

    fn render_frame(&mut self) {
        let now = Instant::now();
        let dt = now.duration_since(self.last_frame).as_secs_f32().min(0.1);
        self.last_frame = now;

        let preset = &PRESETS[self.preset_idx];
        if !self.paused {
            let features = self
                .audio
                .next_features(dt, SENSITIVITY[self.sensitivity_idx]);
            if features.beat && preset.beat_cycle_palette {
                self.palette_idx = (self.palette_idx + 1) % PALETTES.len();
            }
            self.sim.step(&features, preset, dt);
        }

        let palette = &PALETTES[self.palette_idx];
        self.sim.write_gpu_cells(&mut self.gpu_cells, palette, preset);

        // A pause stays labelled after other messages have expired.
        let hud = if now < self.hud_until {
            self.hud_text.as_str()
        } else if self.paused {
            "Paused"
        } else {
            ""
        };

        if let Some(renderer) = self.renderer.as_mut() {
            let background = palette.background_f32();
            if !renderer.render(&self.gpu_cells, self.cell_mode, background, hud) {
                if let Some(win) = self.window.as_ref() {
                    let s = win.inner_size();
                    renderer.resize_surface(s.width, s.height);
                }
            }
        }
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title("textgroove")
            .with_inner_size(LogicalSize::new(960.0, 540.0))
            .with_resizable(true);
        let window = Arc::new(
            event_loop
                .create_window(attrs)
                .expect("failed to create window"),
        );
        let renderer = Renderer::new(Arc::clone(&window), self.grid_size)
            .expect("failed to initialize wgpu renderer");
        self.window = Some(window);
        self.renderer = Some(renderer);
        eprintln!(
            "textgroove: started (grid {}, mode {}, preset '{}', palette '{}')",
            self.grid_size,
            self.cell_mode,
            PRESETS[self.preset_idx].name,
            PALETTES[self.palette_idx].name
        );
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                if let Some(renderer) = self.renderer.as_mut() {
                    renderer.resize_surface(size.width, size.height);
                }
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                match event.logical_key.as_ref() {
                    Key::Named(NamedKey::Escape) => event_loop.exit(),
                    Key::Named(NamedKey::Space) => {
                        self.paused = !self.paused;
                        self.notify(if self.paused { "Paused" } else { "Resumed" }.into());
                    }
                    Key::Named(NamedKey::Tab) => self.cycle_preset(),
                    Key::Named(NamedKey::ArrowUp) => self.step_sensitivity(1),
                    Key::Named(NamedKey::ArrowDown) => self.step_sensitivity(-1),
                    Key::Character(c) => match c.to_ascii_lowercase().as_str() {
                        "q" => event_loop.exit(),
                        "p" => self.cycle_preset(),
                        "1" => self.set_palette(0),
                        "2" => self.set_palette(1),
                        "3" => self.set_palette(2),
                        "4" => self.set_palette(3),
                        "-" | "[" => self.apply_quality(self.quality.step_down()),
                        "+" | "=" | "]" => self.apply_quality(self.quality.step_up()),
                        "f" => {
                            if let Some(win) = self.window.as_ref() {
                                if win.fullscreen().is_some() {
                                    win.set_fullscreen(None);
                                } else {
                                    win.set_fullscreen(Some(Fullscreen::Borderless(None)));
                                }
                            }
                        }
                        "m" => {
                            self.cell_mode = match self.cell_mode {
                                CellMode::Glyph => CellMode::Pixel,
                                CellMode::Pixel => CellMode::Glyph,
                            };
                            self.notify(format!("Cell mode: {}", self.cell_mode));
                        }
                        _ => {}
                    },
                    _ => {}
                }
            }
            WindowEvent::RedrawRequested => {
                self.render_frame();
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let now = Instant::now();
        if now >= self.next_frame {
            self.next_frame = now + self.frame_interval;
            if let Some(win) = self.window.as_ref() {
                win.request_redraw();
            }
        }
        event_loop.set_control_flow(ControlFlow::WaitUntil(self.next_frame));
    }
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let event_loop = EventLoop::new()?;
    let mut app = App::new(cli);
    event_loop.run_app(&mut app)?;
    Ok(())
}
