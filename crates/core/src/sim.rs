use bytemuck::{Pod, Zeroable};

use crate::dsp::{AudioFeatures, SPECTRUM_BINS};
use crate::palette::Palette;
use crate::preset::{PatternKind, Preset};
use crate::types::GridSize;

/// GPU-ready packed cell matching the WGSL shader layout (8 bytes per cell).
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct GpuCell {
    pub glyph_idx: u32,
    pub color_rgba: u32,
}

/// Backend-agnostic cell simulation grid.
/// All buffers are reused across frames; resize rebuilds them cleanly.
pub struct GridSim {
    size: GridSize,
    intensity: Vec<f32>,
    hue: Vec<f32>,
    prev_intensity: Vec<f32>,
    prev_hue: Vec<f32>,
    time: f32,
    hue_offset: f32,
    jitter: f32,
}

impl GridSim {
    pub fn new(size: GridSize) -> Self {
        let count = size.cell_count();
        Self {
            size,
            intensity: vec![0.0; count],
            hue: vec![0.0; count],
            prev_intensity: vec![0.0; count],
            prev_hue: vec![0.0; count],
            time: 0.0,
            hue_offset: 0.0,
            jitter: 0.0,
        }
    }

    pub fn size(&self) -> GridSize {
        self.size
    }

    pub fn resize(&mut self, size: GridSize) {
        if self.size == size {
            return;
        }
        self.size = size;
        let count = size.cell_count();
        self.intensity.resize(count, 0.0);
        self.hue.resize(count, 0.0);
        self.prev_intensity.resize(count, 0.0);
        self.prev_hue.resize(count, 0.0);
        self.intensity.fill(0.0);
        self.hue.fill(0.0);
    }

    pub fn intensities(&self) -> &[f32] {
        &self.intensity
    }

    pub fn hues(&self) -> &[f32] {
        &self.hue
    }

    /// Advances the simulation by one frame using audio features and preset parameters.
    pub fn step(&mut self, features: &AudioFeatures, preset: &Preset, dt: f32) {
        self.time += dt;
        self.hue_offset = (self.hue_offset + dt * preset.hue_speed).rem_euclid(1.0);

        if features.beat {
            self.hue_offset = (self.hue_offset + preset.beat_hue_shift).rem_euclid(1.0);
            self.jitter = 1.0;
        } else {
            self.jitter *= 0.80;
        }

        // Swap current -> prev so we can apply cheap advection/blur feedback without allocating.
        std::mem::swap(&mut self.intensity, &mut self.prev_intensity);
        std::mem::swap(&mut self.hue, &mut self.prev_hue);

        let w = self.size.width as usize;
        let h = self.size.height as usize;
        let inv_w = 1.0 / w.max(1) as f32;
        let inv_h = 1.0 / h.max(1) as f32;
        let aspect = w as f32 / h.max(1) as f32;

        let t = self.time;
        let decay = preset.decay;
        let feedback = preset.feedback;
        let jitter_x = (t * 47.0).sin() * self.jitter * 0.025;
        let jitter_y = (t * 53.0).cos() * self.jitter * 0.025;

        for y in 0..h {
            let v = (y as f32 + 0.5) * inv_h;
            let ny = (v * 2.0 - 1.0) + jitter_y;

            let y_up = y.saturating_sub(1);
            let y_dn = (y + 1).min(h - 1);

            for x in 0..w {
                let u = (x as f32 + 0.5) * inv_w;
                let nx = (u * 2.0 - 1.0) * aspect + jitter_x;
                let idx = y * w + x;

                // Cheap 5-tap feedback blur from previous frame.
                let x_lt = x.saturating_sub(1);
                let x_rt = (x + 1).min(w - 1);
                let p_c = self.prev_intensity[idx];
                let p_avg = (p_c * 2.0
                    + self.prev_intensity[y * w + x_lt]
                    + self.prev_intensity[y * w + x_rt]
                    + self.prev_intensity[y_up * w + x]
                    + self.prev_intensity[y_dn * w + x])
                    * (1.0 / 6.0);
                let trail = (p_c * (1.0 - feedback) + p_avg * feedback) * decay;
                let prev_h = self.prev_hue[idx];

                let (gen_i, gen_h) = match preset.pattern {
                    PatternKind::RadialPulse => {
                        let r = (nx * nx + ny * ny).sqrt();
                        let angle = ny.atan2(nx);
                        let ring = ((r * 7.5 - t * 3.8 - features.bass * 3.2).sin() * 0.5 + 0.5)
                            * (1.0 / (1.0 + r * 0.55));
                        let spokes = (angle * 6.0 + t * 1.4).sin() * 0.5 + 0.5;
                        let center_glow = (-r * r * (3.2 - features.sub_bass * 1.5)).exp()
                            * (0.45 + features.beat_pulse * 0.9);
                        let wave = ring * (0.35 + features.mid * 0.85)
                            + spokes * features.treble * 0.35 * (1.0 - r * 0.45).max(0.0)
                            + center_glow;
                        let hue = r * 0.42 + self.hue_offset + features.mid * 0.12;
                        (wave.clamp(0.0, 1.0), hue)
                    }
                    PatternKind::PlasmaWaves => {
                        let p1 = (nx * 3.2 + t * 1.5 + features.bass * 2.0).sin();
                        let p2 = (ny * 4.1 - t * 1.2 + features.mid * 1.6).sin();
                        let p3 = ((nx * 2.2 + ny * 2.6 + t * 1.1).sin()) * (0.5 + features.treble);
                        let p4 = ((nx * nx + ny * ny).sqrt() * 4.0 - t * 2.5).cos();
                        let val = ((p1 + p2 + p3 + p4) * 0.25 + 0.5).clamp(0.0, 1.0)
                            * (0.42 + features.energy * 0.95);
                        let hue = val * 0.65 + u * 0.3 + self.hue_offset;
                        (val.clamp(0.0, 1.0), hue)
                    }
                    PatternKind::HorizonSpectrum => {
                        let bin = ((u * SPECTRUM_BINS as f32) as usize).min(SPECTRUM_BINS - 1);
                        let bar = features.spectrum[bin] * 0.92;
                        let dist_y = ny.abs();
                        let filled = if dist_y <= bar {
                            (1.0 - dist_y / bar.max(0.01) * 0.35).clamp(0.0, 1.0)
                        } else {
                            let halo = (-(dist_y - bar) * 8.0).exp() * (0.25 + features.treble * 0.5);
                            halo
                        };
                        let horizon_line = (-dist_y * 28.0).exp() * (0.35 + features.bass * 0.6);
                        let hue = u * 0.5 + dist_y * 0.4 + self.hue_offset;
                        ((filled + horizon_line).clamp(0.0, 1.0), hue)
                    }
                    PatternKind::MatrixTunnel => {
                        let r = (nx * nx + ny * ny).sqrt().max(0.06);
                        let inv_r = 0.65 / r;
                        let angle = ny.atan2(nx) / std::f32::consts::TAU + 0.5;
                        let z = inv_r + t * (1.8 + features.bass * 2.4);
                        let rings = (z * 3.0).sin() * 0.5 + 0.5;
                        let rays = ((angle * 16.0 + t * 0.6).sin() * 0.5 + 0.5).powf(2.0);
                        let val = (rings * 0.6 + rays * 0.4)
                            * (1.0 - (-r * 3.5).exp())
                            * (0.45 + features.energy * 0.85);
                        let hue = z * 0.08 + angle * 0.25 + self.hue_offset;
                        (val.clamp(0.0, 1.0), hue)
                    }
                };

                let combined_i = gen_i.max(trail).clamp(0.0, 1.0);
                let combined_h = if gen_i >= trail * 0.85 { gen_h } else { prev_h };
                self.intensity[idx] = combined_i;
                self.hue[idx] = combined_h.rem_euclid(1.0);
            }
        }
    }

    /// Packs the current grid into GPU cell structs for rendering.
    pub fn write_gpu_cells(&self, out: &mut Vec<GpuCell>, palette: &Palette, preset: &Preset) {
        let count = self.size.cell_count();
        out.resize(count, GpuCell::zeroed());
        let ramp = preset.glyph_ramp;
        for i in 0..count {
            let intensity = self.intensity[i];
            let glyph_idx = ramp.map_intensity(intensity);
            let color_rgba = if intensity < 0.04 {
                crate::palette::pack_rgba(palette.background)
            } else {
                palette.sample_u32(self.hue[i] * 0.72 + intensity * 0.28)
            };
            out[i] = GpuCell {
                glyph_idx,
                color_rgba,
            };
        }
    }
}
