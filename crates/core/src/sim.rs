use bytemuck::{Pod, Zeroable};

use crate::dsp::{AudioFeatures, SPECTRUM_BINS, WAVEFORM_LEN};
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
    /// Distance travelled / rotation so far. Accumulated so that changes in
    /// loudness alter the speed without making the picture jump.
    travel: f32,
    spin: f32,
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
            travel: 0.0,
            spin: 0.0,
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

        self.travel += dt * (1.0 + features.bass * 1.6 + features.beat_pulse * 0.8);
        self.spin += dt * (0.3 + features.mid * 0.8);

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
        let travel = self.travel;
        let spin = self.spin;

        // Fire climbs the same fraction of the screen per frame at any resolution.
        let rise = (h / 45).max(1);
        let flicker = (t * 20.0) as u32;

        // Metaball centres and radii are shared by every cell.
        let bands = [
            features.sub_bass,
            features.bass,
            features.mid,
            features.high_mid,
            features.treble,
        ];
        let balls: [(f32, f32, f32); 5] = std::array::from_fn(|i| {
            let k = i as f32;
            (
                (spin * (0.7 + k * 0.23) + k).sin() * aspect * 0.45,
                (spin * (0.9 + k * 0.17) + k * 2.0).cos() * 0.6,
                0.23 + bands[i].min(1.0) * 0.18,
            )
        });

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
                let mut trail = trail;
                let mut prev_h = self.prev_hue[idx];
                if preset.pattern == PatternKind::Fire {
                    // Pull heat up from the rows below instead of blurring in place.
                    let near = (y + rise).min(h - 1) * w;
                    let far = (y + rise * 2).min(h - 1) * w;
                    trail = (self.prev_intensity[near + x_lt]
                        + self.prev_intensity[near + x]
                        + self.prev_intensity[near + x_rt]
                        + self.prev_intensity[far + x])
                        * 0.25
                        * decay
                        * (1.04 - hash((u * 48.0) as u32, flicker ^ (v * 24.0) as u32) * 0.16);
                    prev_h = self.prev_hue[near + x];
                }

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
                        let z = inv_r + travel * 1.6;
                        let rings = (z * 3.0).sin() * 0.5 + 0.5;
                        let rays = ((angle * std::f32::consts::TAU * 8.0 + t * 0.6).sin() * 0.5 + 0.5).powf(2.0);
                        let val = (rings * 0.6 + rays * 0.4)
                            * (1.0 - (-r * 3.5).exp())
                            * (0.45 + features.energy * 0.85);
                        let hue = z * 0.08 + angle * 0.25 + self.hue_offset;
                        (val.clamp(0.0, 1.0), hue)
                    }
                    // Stars are drawn after this loop.
                    PatternKind::Starfield => (0.0, 0.0),
                    PatternKind::Oscilloscope => {
                        // Span the wave across the whole cell so steep parts stay connected.
                        let a = -sample_wave(&features.waveform, u - inv_w * 0.5) * 0.7;
                        let b = -sample_wave(&features.waveform, u + inv_w * 0.5) * 0.7;
                        let dist = (a.min(b) - ny).max(ny - a.max(b)).max(0.0);
                        let line = (1.0 - dist / (inv_h * 2.0).max(0.05)).max(0.0);
                        let glow = (-dist * 9.0).exp() * features.energy * 0.35;
                        (line.max(glow), u * 0.5 + self.hue_offset)
                    }
                    PatternKind::Fire => {
                        let mut heat = 0.0;
                        if v > 0.9 {
                            let bin = ((u * SPECTRUM_BINS as f32) as usize).min(SPECTRUM_BINS - 1);
                            let fuel = 0.35
                                + features.spectrum[bin] * 0.6
                                + features.sub_bass * 0.3
                                + features.beat_pulse * 0.35;
                            heat = fuel * (0.35 + hash((u * 64.0) as u32, flicker) * 1.1);
                        }
                        (heat.clamp(0.0, 1.0), 0.0)
                    }
                    PatternKind::Kaleidoscope => {
                        let r = (nx * nx + ny * ny).sqrt();
                        let wedge = std::f32::consts::TAU / 8.0;
                        let a = ((ny.atan2(nx) + spin * 0.5).rem_euclid(wedge) - wedge * 0.5).abs();
                        let (sin, cos) = a.sin_cos();
                        let sum = (r * cos * 9.0 + travel * 1.3).sin()
                            + (r * sin * 13.0 - travel).sin()
                            + (r * 8.0 - travel * 2.0 + features.bass * 3.0).sin();
                        let val = (sum / 6.0 + 0.5).powi(2) * (0.55 + features.energy * 0.9);
                        (val.clamp(0.0, 1.0), r * 0.35 + a + self.hue_offset)
                    }
                    PatternKind::Rain => {
                        let col = (u * 64.0) as u32;
                        let bin = (col as usize * SPECTRUM_BINS / 64).min(SPECTRUM_BINS - 1);
                        let speed = 0.12 + hash(col, 1) * 0.22;
                        let head = (hash(col, 2) + travel * speed).fract() * 1.6;
                        let tail = 0.12 + features.spectrum[bin] * 0.45;
                        let behind = head - v;
                        let val = if (0.0..tail).contains(&behind) {
                            (1.0 - behind / tail) * (0.7 + features.energy * 0.5)
                        } else {
                            0.0
                        };
                        (val.clamp(0.0, 1.0), 0.0)
                    }
                    PatternKind::Rotozoomer => {
                        let (sin, cos) = (spin * 1.2).sin_cos();
                        let zoom = 3.0 + (spin * 0.9).sin() * 1.2 - features.beat_pulse * 0.7;
                        let tx = ((nx * cos - ny * sin) * zoom).floor();
                        let ty = ((nx * sin + ny * cos) * zoom).floor();
                        let val = if (tx as i32 + ty as i32) & 1 == 0 {
                            0.55 + features.mid * 0.45
                        } else {
                            0.12 + features.treble * 0.3
                        };
                        (val.clamp(0.0, 1.0), tx * 0.11 + ty * 0.07 + self.hue_offset)
                    }
                    PatternKind::Metaballs => {
                        let field: f32 = balls
                            .iter()
                            .map(|&(cx, cy, rad)| {
                                let (dx, dy) = (nx - cx, ny - cy);
                                rad * rad / (dx * dx + dy * dy + 0.001)
                            })
                            .sum();
                        let val = if field > 1.0 {
                            0.65 + (field - 1.0) * 0.15
                        } else {
                            field * field * 0.55
                        };
                        (val.clamp(0.0, 1.0), field.min(3.0) * 0.2 + self.hue_offset)
                    }
                    PatternKind::Moire => {
                        let swing = (spin * 0.8).sin() * 0.8;
                        let lift = (spin * 1.3).cos() * 0.5;
                        let d1 = ((nx - swing).powi(2) + (ny - lift).powi(2)).sqrt();
                        let d2 = ((nx + swing).powi(2) + (ny + lift).powi(2)).sqrt();
                        let cross = (d1 * 20.0 - travel * 2.0).sin() * (d2 * 20.0 - travel * 2.0).sin();
                        let val = (cross * 0.5 + 0.5)
                            * (0.45 + features.energy * 0.7 + features.beat_pulse * 0.25);
                        (val.clamp(0.0, 1.0), (d1 - d2) * 0.3 + self.hue_offset)
                    }
                };

                let combined_i = gen_i.max(trail).clamp(0.0, 1.0);
                let combined_h = if gen_i >= trail * 0.85 { gen_h } else { prev_h };
                self.intensity[idx] = combined_i;
                self.hue[idx] = combined_h.rem_euclid(1.0);
            }
        }

        if preset.pattern == PatternKind::Starfield {
            self.draw_stars(features);
        }
    }

    /// Stars are positioned from their index and `travel`, so no particle state is kept.
    fn draw_stars(&mut self, features: &AudioFeatures) {
        const STARS: u32 = 240;
        let w = self.size.width as i32;
        let h = self.size.height as i32;
        let (cx, cy) = (w as f32 * 0.5, h as f32 * 0.5);
        let reach = (cx * cx + cy * cy).sqrt();

        for star in 0..STARS {
            let (sin, cos) = (hash(star, 3) * std::f32::consts::TAU).sin_cos();
            let depth = (hash(star, 4) + self.travel * (0.12 + hash(star, 5) * 0.18)).fract();
            let radius = depth * depth * reach;
            let streak = 1.0 + depth * reach * (0.02 + features.beat_pulse * 0.07);
            let bright = (0.2 + depth * 0.7 + features.treble * 0.3).min(1.0);
            let hue = (hash(star, 6) * 0.4 + self.hue_offset).rem_euclid(1.0);

            for step in 0..streak as u32 {
                let r = radius - step as f32;
                let x = (cx + cos * r).floor() as i32;
                let y = (cy + sin * r).floor() as i32;
                if r < 0.0 || x < 0 || y < 0 || x >= w || y >= h {
                    continue;
                }
                let idx = (y * w + x) as usize;
                let value = bright * (1.0 - step as f32 / streak * 0.6);
                if value > self.intensity[idx] {
                    self.intensity[idx] = value;
                    self.hue[idx] = hue;
                }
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
                // Flames, rain and the tunnel are shaded by brightness rather than hue.
                let shade = match preset.pattern {
                    PatternKind::Fire | PatternKind::Rain | PatternKind::MatrixTunnel => intensity * 0.98,
                    _ => self.hue[i] * 0.72 + intensity * 0.28,
                };
                palette.sample_u32(shade)
            };
            out[i] = GpuCell {
                glyph_idx,
                color_rgba,
            };
        }
    }
}

/// Linear interpolation into the waveform at position `u` in `0..1`.
fn sample_wave(wave: &[f32; WAVEFORM_LEN], u: f32) -> f32 {
    let pos = u.clamp(0.0, 1.0) * (WAVEFORM_LEN - 1) as f32;
    let i = pos as usize;
    let next = (i + 1).min(WAVEFORM_LEN - 1);
    wave[i] + (wave[next] - wave[i]) * (pos - i as f32)
}

/// Cheap deterministic pseudo-random value in `0..1`.
fn hash(a: u32, b: u32) -> f32 {
    let mut n = a.wrapping_mul(0x9E37_79B1) ^ b.wrapping_mul(0x85EB_CA77);
    n = (n ^ (n >> 15)).wrapping_mul(0x2C1B_3C6D);
    n = (n ^ (n >> 13)).wrapping_mul(0x297A_2D39);
    ((n ^ (n >> 16)) >> 8) as f32 / (1u32 << 24) as f32
}
