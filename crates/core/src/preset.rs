use crate::glyph::GlyphRamp;

/// Built-in procedural visualization pattern functions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatternKind {
    /// Bass-driven radial rings + treble sparkles + trailing advection.
    RadialPulse,
    /// Horizontal wave bands and plasma interference.
    PlasmaWaves,
    /// Classic spectrum bars mirrored across the horizon with pulsing sky.
    HorizonSpectrum,
    /// Chunky concentric tunnel vortex driven by beat & energy.
    MatrixTunnel,
}

/// Data-driven preset definition (can later be loaded from config files).
#[derive(Debug, Clone, Copy)]
pub struct Preset {
    pub name: &'static str,
    pub pattern: PatternKind,
    pub glyph_ramp: GlyphRamp,
    /// Multiplier applied to previous frame intensity each tick (0.0..=0.98).
    pub decay: f32,
    /// Blend factor for neighbor advection/blur feedback (0.0..=1.0).
    pub feedback: f32,
    /// Default palette index into `crate::palette::PALETTES`.
    pub palette_index: usize,
    /// Hue shift applied on detected beats.
    pub beat_hue_shift: f32,
    /// Whether beats cycle the active palette automatically.
    pub beat_cycle_palette: bool,
    /// Base hue rotation speed (cycles per second).
    pub hue_speed: f32,
}

pub const PRESETS: [Preset; 4] = [
    Preset {
        name: "Radial Pulse",
        pattern: PatternKind::RadialPulse,
        glyph_ramp: GlyphRamp::Hybrid,
        decay: 0.88,
        feedback: 0.42,
        palette_index: 3, // xterm Neon
        beat_hue_shift: 0.18,
        beat_cycle_palette: false,
        hue_speed: 0.08,
    },
    Preset {
        name: "Plasma Waves",
        pattern: PatternKind::PlasmaWaves,
        glyph_ramp: GlyphRamp::Blocks,
        decay: 0.84,
        feedback: 0.35,
        palette_index: 0, // CGA 16
        beat_hue_shift: 0.25,
        beat_cycle_palette: true,
        hue_speed: 0.12,
    },
    Preset {
        name: "Horizon Spectrum",
        pattern: PatternKind::HorizonSpectrum,
        glyph_ramp: GlyphRamp::Ascii,
        decay: 0.82,
        feedback: 0.28,
        palette_index: 1, // Amber CRT
        beat_hue_shift: 0.08,
        beat_cycle_palette: false,
        hue_speed: 0.04,
    },
    Preset {
        name: "Matrix Tunnel",
        pattern: PatternKind::MatrixTunnel,
        glyph_ramp: GlyphRamp::Blocks,
        decay: 0.90,
        feedback: 0.50,
        palette_index: 2, // Green CRT
        beat_hue_shift: 0.12,
        beat_cycle_palette: false,
        hue_speed: 0.06,
    },
];
