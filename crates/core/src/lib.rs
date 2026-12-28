pub mod dsp;
pub mod glyph;
pub mod palette;
pub mod preset;
pub mod sim;
pub mod types;

pub use dsp::{AudioFeatures, DspAnalyzer, FFT_SIZE, SPECTRUM_BINS, SyntheticSignal, WAVEFORM_LEN, downmix_interleaved_to_mono};
pub use glyph::{ATLAS_CHARS, GLYPH_HEIGHT, GLYPH_WIDTH, GlyphAtlas, GlyphRamp, build_atlas, text_glyph};
pub use palette::{PALETTES, Palette, pack_rgba};
pub use preset::{PRESETS, PatternKind, Preset};
pub use sim::{GpuCell, GridSim};
pub use types::{CellMode, GridSize, Quality};
