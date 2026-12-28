use clap::{Parser, ValueEnum};
use textgroove_core::{CellMode, GridSize, Quality};

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum InputMode {
    /// Capture system output audio via ScreenCaptureKit (requires Screen Recording permission).
    Sck,
    /// Capture from a loopback input device (e.g. BlackHole) via cpal.
    Blackhole,
    /// Synthetic demo signal (no audio capture required).
    Demo,
}

#[derive(Debug, Parser)]
#[command(name = "textgroove", about = "Lo-fi ASCII/block audio visualizer for macOS")]
pub struct Cli {
    /// Audio input source.
    #[arg(long, value_enum, default_value_t = InputMode::Demo)]
    pub input: InputMode,

    /// Internal simulation grid size (e.g. 80x45, 160x90, 320x180, 640x360).
    #[arg(long, value_parser = clap::value_parser!(GridSize))]
    pub grid: Option<GridSize>,

    /// Named grid quality preset (xs, s, m, l, xl).
    #[arg(long, value_parser = clap::value_parser!(Quality))]
    pub quality: Option<Quality>,

    /// Cell rendering mode: glyph or solid pixel.
    #[arg(long, value_parser = clap::value_parser!(CellMode), default_value_t = CellMode::Glyph)]
    pub cellmode: CellMode,

    /// Target frame rate cap.
    #[arg(long, default_value_t = 60)]
    pub fps: u32,

    /// Optional input device name substring for `--input blackhole`.
    #[arg(long)]
    pub device: Option<String>,
}

impl Cli {
    pub fn initial_grid_and_quality(&self) -> (GridSize, Quality) {
        if let Some(grid) = self.grid {
            (grid, Quality::nearest_for(grid))
        } else if let Some(q) = self.quality {
            (q.grid_size(), q)
        } else {
            (Quality::M.grid_size(), Quality::M)
        }
    }
}
