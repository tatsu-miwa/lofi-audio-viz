use dasp::Sample;
use spectrum_analyzer::scaling::divide_by_N_sqrt;
use spectrum_analyzer::windows::hann_window;
use spectrum_analyzer::{FrequencyLimit, samples_fft_to_spectrum};

pub const FFT_SIZE: usize = 2048;
pub const SPECTRUM_BINS: usize = 32;
pub const WAVEFORM_LEN: usize = 128;
const FLUX_HISTORY_LEN: usize = 43; // ~0.7s at 60 fps

/// Per-frame audio analysis features passed from the DSP thread to the simulation.
#[derive(Debug, Clone, Copy)]
pub struct AudioFeatures {
    /// 20..60 Hz energy (normalized ~0..1+)
    pub sub_bass: f32,
    /// 60..250 Hz energy
    pub bass: f32,
    /// 250..1500 Hz energy
    pub mid: f32,
    /// 1500..4500 Hz energy
    pub high_mid: f32,
    /// 4500..16000 Hz energy
    pub treble: f32,
    /// Overall RMS/weighted energy
    pub energy: f32,
    /// Positive spectral flux (onset strength)
    pub spectral_flux: f32,
    /// True for one frame when a beat/onset is detected
    pub beat: bool,
    /// Decaying beat envelope (1.0 on hit -> 0.0)
    pub beat_pulse: f32,
    /// Log-spaced spectrum bar heights (0..1)
    pub spectrum: [f32; SPECTRUM_BINS],
    /// Recent mono waveform (-1..1), auto-gained for display
    pub waveform: [f32; WAVEFORM_LEN],
}

impl Default for AudioFeatures {
    fn default() -> Self {
        Self {
            sub_bass: 0.0,
            bass: 0.0,
            mid: 0.0,
            high_mid: 0.0,
            treble: 0.0,
            energy: 0.0,
            spectral_flux: 0.0,
            beat: false,
            beat_pulse: 0.0,
            spectrum: [0.0; SPECTRUM_BINS],
            waveform: [0.0; WAVEFORM_LEN],
        }
    }
}

impl AudioFeatures {
    /// Applies a sensitivity gain to already-analyzed features (demo signal).
    pub fn scale(&mut self, gain: f32) {
        for level in [
            &mut self.sub_bass,
            &mut self.bass,
            &mut self.mid,
            &mut self.high_mid,
            &mut self.treble,
            &mut self.energy,
        ] {
            *level = (*level * gain).min(1.5);
        }
        self.beat_pulse = (self.beat_pulse * gain).min(1.0);
        for bin in &mut self.spectrum {
            *bin = (*bin * gain).min(1.0);
        }
        for sample in &mut self.waveform {
            *sample = (*sample * gain.sqrt()).clamp(-1.0, 1.0);
        }
    }
}

/// Converts interleaved multi-channel `f32` samples into mono using `dasp::Sample`.
pub fn downmix_interleaved_to_mono(interleaved: &[f32], channels: usize, out: &mut Vec<f32>) {
    out.clear();
    if channels == 0 {
        return;
    }
    if channels == 1 {
        out.extend_from_slice(interleaved);
        return;
    }
    let inv = 1.0 / channels as f32;
    let frames = interleaved.len() / channels;
    out.reserve(frames);
    for frame in interleaved.chunks_exact(channels) {
        let mut sum = 0.0f32;
        for &s in frame {
            sum = sum.add_amp(s);
        }
        out.push(sum * inv);
    }
}

/// Reusable DSP analyzer (windowed FFT + log-band mapping + adaptive spectral-flux beat detector).
/// Keeps working buffers allocated so steady-state updates avoid unnecessary churn.
pub struct DspAnalyzer {
    sample_rate: u32,
    ring: Vec<f32>,
    write_pos: usize,
    window_input: Vec<f32>,
    prev_mags: Vec<f32>,
    flux_history: [f32; FLUX_HISTORY_LEN],
    flux_idx: usize,
    flux_count: usize,
    beat_cooldown: u32,
    beat_pulse: f32,
    smoothed_bands: [f32; 5],
    smoothed_spectrum: [f32; SPECTRUM_BINS],
    sensitivity: f32,
}

impl DspAnalyzer {
    pub fn new(sample_rate: u32) -> Self {
        Self {
            sample_rate: sample_rate.max(8_000),
            ring: vec![0.0; FFT_SIZE],
            write_pos: 0,
            window_input: vec![0.0; FFT_SIZE],
            prev_mags: vec![0.0; FFT_SIZE / 2],
            flux_history: [0.0; FLUX_HISTORY_LEN],
            flux_idx: 0,
            flux_count: 0,
            beat_cooldown: 0,
            beat_pulse: 0.0,
            smoothed_bands: [0.0; 5],
            smoothed_spectrum: [0.0; SPECTRUM_BINS],
            sensitivity: 1.0,
        }
    }

    /// Input gain for the visuals; above 1.0 also makes beats trigger more easily.
    pub fn set_sensitivity(&mut self, sensitivity: f32) {
        self.sensitivity = sensitivity.clamp(0.1, 10.0);
    }

    pub fn set_sample_rate(&mut self, sample_rate: u32) {
        self.sample_rate = sample_rate.max(8_000);
    }

    /// Pushes mono PCM samples into the analyzer's circular history buffer.
    pub fn push_mono(&mut self, samples: &[f32]) {
        if samples.len() >= FFT_SIZE {
            let tail = &samples[samples.len() - FFT_SIZE..];
            self.ring.copy_from_slice(tail);
            self.write_pos = 0;
            return;
        }
        for &s in samples {
            self.ring[self.write_pos] = s;
            self.write_pos = (self.write_pos + 1) % FFT_SIZE;
        }
    }

    /// Runs one analysis frame on the current circular sample buffer.
    pub fn analyze(&mut self) -> AudioFeatures {
        // Linearize circular ring buffer into window_input (oldest -> newest).
        let first_len = FFT_SIZE - self.write_pos;
        self.window_input[..first_len].copy_from_slice(&self.ring[self.write_pos..]);
        self.window_input[first_len..].copy_from_slice(&self.ring[..self.write_pos]);

        // Hann window via spectrum-analyzer.
        let windowed = hann_window(&self.window_input);
        let spectrum = match samples_fft_to_spectrum(
            &windowed,
            self.sample_rate,
            FrequencyLimit::Range(20.0.into(), 16_000.0.into()),
            Some(&divide_by_N_sqrt),
        ) {
            Ok(s) => s,
            Err(_) => return AudioFeatures::default(),
        };

        let mut band_sums = [0.0f32; 5];
        let mut band_counts = [0u32; 5];
        let mut spec_sums = [0.0f32; SPECTRUM_BINS];
        let mut spec_counts = [0u32; SPECTRUM_BINS];
        let mut flux = 0.0f32;

        let log_min = 20.0f32.ln();
        let log_max = 16_000.0f32.ln();
        let inv_log_span = 1.0 / (log_max - log_min);

        for (bin_idx, (freq, val)) in spectrum.data().iter().enumerate() {
            let f = freq.val();
            let mag = val.val();

            // Accumulate into 5 perceptual frequency bands.
            let b = if f < 60.0 {
                0
            } else if f < 250.0 {
                1
            } else if f < 1_500.0 {
                2
            } else if f < 4_500.0 {
                3
            } else {
                4
            };
            band_sums[b] += mag;
            band_counts[b] += 1;

            // Accumulate into 32 log-spaced display bins.
            let norm = ((f.max(20.0).ln() - log_min) * inv_log_span).clamp(0.0, 0.9999);
            let s_idx = (norm * SPECTRUM_BINS as f32) as usize;
            spec_sums[s_idx] += mag;
            spec_counts[s_idx] += 1;

            // Half-wave rectified spectral flux (emphasize low/mid transients for beats).
            if bin_idx < self.prev_mags.len() {
                let diff = mag - self.prev_mags[bin_idx];
                if diff > 0.0 {
                    let weight = if f < 250.0 { 1.6 } else { 0.8 };
                    flux += diff * weight;
                }
                self.prev_mags[bin_idx] = mag;
            }
        }

        // Normalize and softly compress band energies for visual stability.
        let gains = [0.22, 0.25, 0.38, 0.55, 0.72];
        for i in 0..5 {
            let avg = if band_counts[i] > 0 {
                band_sums[i] / band_counts[i] as f32
            } else {
                0.0
            };
            let target = (avg * gains[i] * self.sensitivity).clamp(0.0, 1.5);
            let alpha = if target > self.smoothed_bands[i] {
                0.55
            } else {
                0.18
            };
            self.smoothed_bands[i] += (target - self.smoothed_bands[i]) * alpha;
        }

        for i in 0..SPECTRUM_BINS {
            let avg = if spec_counts[i] > 0 {
                spec_sums[i] / spec_counts[i] as f32
            } else {
                0.0
            };
            let tilt = 0.22 + (i as f32 / SPECTRUM_BINS as f32) * 0.55;
            let target = (avg * tilt * self.sensitivity).clamp(0.0, 1.0);
            let alpha = if target > self.smoothed_spectrum[i] {
                0.60
            } else {
                0.20
            };
            self.smoothed_spectrum[i] += (target - self.smoothed_spectrum[i]) * alpha;
        }

        // Adaptive threshold beat detection over sliding flux history.
        let flux = flux * self.sensitivity;
        let beat = self.detect_beat(flux);
        if beat {
            self.beat_pulse = 1.0;
        } else {
            self.beat_pulse *= 0.86;
        }

        let energy = (self.smoothed_bands[0] * 0.28
            + self.smoothed_bands[1] * 0.30
            + self.smoothed_bands[2] * 0.20
            + self.smoothed_bands[3] * 0.12
            + self.smoothed_bands[4] * 0.10)
            .clamp(0.0, 1.5);

        AudioFeatures {
            sub_bass: self.smoothed_bands[0],
            bass: self.smoothed_bands[1],
            mid: self.smoothed_bands[2],
            high_mid: self.smoothed_bands[3],
            treble: self.smoothed_bands[4],
            energy,
            spectral_flux: flux,
            beat,
            beat_pulse: self.beat_pulse,
            spectrum: self.smoothed_spectrum,
            waveform: self.display_waveform(),
        }
    }

    /// Downsamples the newest audio, starting on a rising zero crossing so the
    /// trace holds still. Expects `window_input` to be linearized.
    fn display_waveform(&self) -> [f32; WAVEFORM_LEN] {
        const STRIDE: usize = 8;
        const SPAN: usize = WAVEFORM_LEN * STRIDE;
        let latest = FFT_SIZE - SPAN;
        let start = (latest.saturating_sub(512)..latest)
            .rev()
            .find(|&i| self.window_input[i] <= 0.0 && self.window_input[i + 1] > 0.0)
            .unwrap_or(latest);
        let samples = &self.window_input[start..start + SPAN];
        let peak = samples.iter().fold(0.0f32, |m, &s| m.max(s.abs()));
        let gain = self.sensitivity.sqrt() / peak.max(0.05);
        std::array::from_fn(|i| (samples[i * STRIDE] * gain).clamp(-1.0, 1.0))
    }

    fn detect_beat(&mut self, flux: f32) -> bool {
        let count = self.flux_count.max(1) as f32;
        let mean: f32 = self.flux_history.iter().take(self.flux_count).sum::<f32>() / count;
        let variance: f32 = self
            .flux_history
            .iter()
            .take(self.flux_count)
            .map(|&x| {
                let d = x - mean;
                d * d
            })
            .sum::<f32>()
            / count;
        let stddev = variance.sqrt();

        // Update history buffer after computing baseline threshold.
        self.flux_history[self.flux_idx] = flux;
        self.flux_idx = (self.flux_idx + 1) % FLUX_HISTORY_LEN;
        if self.flux_count < FLUX_HISTORY_LEN {
            self.flux_count += 1;
        }

        if self.beat_cooldown > 0 {
            self.beat_cooldown -= 1;
            return false;
        }

        let threshold = (mean + stddev * 1.45 / self.sensitivity.sqrt()).max(0.8);
        if self.flux_count >= 8 && flux > threshold {
            // ~180 ms minimum spacing at 60 fps
            self.beat_cooldown = 11;
            true
        } else {
            false
        }
    }
}

/// Synthetic musical signal generator used for M1 and demo/silence fallback.
pub struct SyntheticSignal {
    time: f32,
    bpm: f32,
    last_beat_idx: i32,
    beat_pulse: f32,
}

impl SyntheticSignal {
    pub fn new(bpm: f32) -> Self {
        Self {
            time: 0.0,
            bpm: bpm.max(40.0),
            last_beat_idx: -1,
            beat_pulse: 0.0,
        }
    }

    pub fn next_features(&mut self, dt: f32) -> AudioFeatures {
        self.time += dt;
        let beat_period = 60.0 / self.bpm;
        let beat_idx = (self.time / beat_period).floor() as i32;
        let beat = beat_idx != self.last_beat_idx;
        if beat {
            self.last_beat_idx = beat_idx;
            self.beat_pulse = 1.0;
        } else {
            self.beat_pulse *= 0.88;
        }

        let t = self.time;
        let sub_bass = (0.35 + 0.65 * self.beat_pulse).clamp(0.0, 1.0);
        let bass = (0.28 + 0.55 * self.beat_pulse + 0.15 * (t * 2.1).sin().abs()).clamp(0.0, 1.0);
        let mid = (0.25 + 0.35 * (t * 1.7).sin().abs() + 0.2 * (t * 3.3).cos().abs()).clamp(0.0, 1.0);
        let high_mid = (0.18 + 0.35 * (t * 5.2).sin().abs()).clamp(0.0, 1.0);
        let treble = (0.15 + 0.40 * (t * 8.4).sin().abs() * (0.4 + 0.6 * self.beat_pulse)).clamp(0.0, 1.0);
        let energy = (sub_bass * 0.3 + bass * 0.3 + mid * 0.2 + high_mid * 0.1 + treble * 0.1).clamp(0.0, 1.0);

        let mut spectrum = [0.0f32; SPECTRUM_BINS];
        for (i, bin) in spectrum.iter_mut().enumerate() {
            let x = i as f32 / (SPECTRUM_BINS - 1) as f32;
            let wave = ((x * 7.0 - t * 3.2).sin() * 0.5 + 0.5) * 0.65;
            let bass_bump = (1.0 - x * 3.0).clamp(0.0, 1.0) * self.beat_pulse * 0.7;
            *bin = (wave * (0.4 + 0.6 * mid) + bass_bump).clamp(0.0, 1.0);
        }

        AudioFeatures {
            sub_bass,
            bass,
            mid,
            high_mid,
            treble,
            energy,
            spectral_flux: if beat { 2.5 } else { 0.3 },
            beat,
            beat_pulse: self.beat_pulse,
            spectrum,
            waveform: std::array::from_fn(|i| {
                let x = i as f32 / WAVEFORM_LEN as f32;
                (x * 19.0 + t * 6.0).sin() * (0.35 + 0.4 * self.beat_pulse)
                    + (x * 53.0 - t * 11.0).sin() * 0.2 * treble
            }),
        }
    }
}
