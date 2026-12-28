use std::f32::consts::TAU;
use textgroove_core::{
    ATLAS_CHARS, DspAnalyzer, FFT_SIZE, GridSize, GlyphRamp, PALETTES, PRESETS, Quality,
    GridSim, SyntheticSignal, build_atlas, text_glyph, downmix_interleaved_to_mono,
};

fn sine_wave(freq: f32, sample_rate: u32, len: usize, amp: f32) -> Vec<f32> {
    (0..len)
        .map(|i| (TAU * freq * i as f32 / sample_rate as f32).sin() * amp)
        .collect()
}

#[test]
fn glyph_ramp_maps_extremes_and_monotonic() {
    for ramp in [GlyphRamp::Ascii, GlyphRamp::Blocks, GlyphRamp::Hybrid] {
        let indices = ramp.indices();
        assert_eq!(ramp.map_intensity(0.0), indices[0]);
        assert_eq!(ramp.map_intensity(-0.5), indices[0]);
        assert_eq!(ramp.map_intensity(1.0), *indices.last().unwrap());
        assert_eq!(ramp.map_intensity(1.5), *indices.last().unwrap());
    }
    assert_eq!(GlyphRamp::Ascii.map_intensity(0.0), 0); // ' '
    assert_eq!(GlyphRamp::Ascii.map_intensity(1.0), 9); // '@'
    assert_eq!(GlyphRamp::Blocks.map_intensity(1.0), 13); // '█'
}

#[test]
fn glyph_atlas_dimensions_and_full_block() {
    let atlas = build_atlas();
    assert_eq!(atlas.glyph_count, ATLAS_CHARS.len() as u32 + 95);
    assert_eq!(text_glyph('~'), atlas.glyph_count - 1);
    assert_eq!(text_glyph('é'), text_glyph('e'));
    assert_eq!(atlas.width, atlas.glyph_count * 8);
    assert_eq!(atlas.height, 8);
    assert_eq!(atlas.pixels.len(), (atlas.width * atlas.height) as usize);

    // Space (index 0) must be completely empty.
    for y in 0..8 {
        for x in 0..8 {
            assert_eq!(atlas.pixels[y * atlas.width as usize + x], 0);
        }
    }
    // Full block '█' (last ramp glyph) must be completely filled.
    let last_x = (ATLAS_CHARS.len() - 1) * 8;
    for y in 0..8 {
        for x in 0..8 {
            assert_eq!(atlas.pixels[y * atlas.width as usize + last_x + x], 255);
        }
    }
}

#[test]
fn fft_band_mapping_distinguishes_bass_and_treble() {
    let sr = 48_000;
    let mut analyzer = DspAnalyzer::new(sr);

    let bass_wave = sine_wave(100.0, sr, FFT_SIZE * 2, 0.8);
    analyzer.push_mono(&bass_wave);
    let mut bass_feat = analyzer.analyze();
    for _ in 0..10 {
        bass_feat = analyzer.analyze();
    }
    assert!(
        bass_feat.bass > bass_feat.treble * 2.0,
        "expected bass ({}) > 2 * treble ({})",
        bass_feat.bass,
        bass_feat.treble
    );

    let mut treble_analyzer = DspAnalyzer::new(sr);
    let treble_wave = sine_wave(8_000.0, sr, FFT_SIZE * 2, 0.8);
    treble_analyzer.push_mono(&treble_wave);
    let mut treble_feat = treble_analyzer.analyze();
    for _ in 0..10 {
        treble_feat = treble_analyzer.analyze();
    }
    assert!(
        treble_feat.treble > treble_feat.bass * 2.0,
        "expected treble ({}) > 2 * bass ({})",
        treble_feat.treble,
        treble_feat.bass
    );
}

#[test]
fn beat_detector_fires_on_loud_onset() {
    let sr = 48_000;
    let mut analyzer = DspAnalyzer::new(sr);
    let silence = vec![0.0f32; 800];

    // Warm up history with quiet signal.
    for _ in 0..20 {
        analyzer.push_mono(&silence);
        let feat = analyzer.analyze();
        assert!(!feat.beat, "should not beat on silence");
    }

    // Inject a loud low-frequency kick transient.
    let kick = sine_wave(90.0, sr, 1024, 0.95);
    let mut detected = false;
    for _ in 0..4 {
        analyzer.push_mono(&kick);
        if analyzer.analyze().beat {
            detected = true;
            break;
        }
    }
    assert!(detected, "expected beat detector to fire on loud onset");
}

#[test]
fn downmix_stereo_to_mono_averages_channels() {
    let stereo = [1.0f32, 0.0, -0.5, 0.5, 0.4, 0.8];
    let mut mono = Vec::new();
    downmix_interleaved_to_mono(&stereo, 2, &mut mono);
    assert_eq!(mono.len(), 3);
    assert!((mono[0] - 0.5).abs() < 1e-6);
    assert!((mono[1] - 0.0).abs() < 1e-6);
    assert!((mono[2] - 0.6).abs() < 1e-6);
}

#[test]
fn quality_and_grid_parsing() {
    assert_eq!("xs".parse::<Quality>().unwrap().grid_size(), GridSize::new(80, 45));
    assert_eq!("m".parse::<Quality>().unwrap().grid_size(), GridSize::new(160, 90));
    assert_eq!("l".parse::<Quality>().unwrap().grid_size(), GridSize::new(320, 180));
    assert_eq!("xl".parse::<Quality>().unwrap().grid_size(), GridSize::new(640, 360));
    assert_eq!("320x180".parse::<GridSize>().unwrap(), GridSize::new(320, 180));
    assert!("100".parse::<GridSize>().is_err());
    assert!(PALETTES.len() >= 4);
    assert!(PRESETS.len() >= 3);
}

#[test]
fn every_preset_draws_something_at_every_quality() {
    for preset in &PRESETS {
        for quality in Quality::ALL {
            let mut sim = GridSim::new(quality.grid_size());
            let mut signal = SyntheticSignal::new(120.0);
            for _ in 0..90 {
                sim.step(&signal.next_features(1.0 / 60.0), preset, 1.0 / 60.0);
            }
            let lit = sim.intensities().iter().filter(|&&i| i > 0.1).count();
            assert!(lit > 20, "{} at {quality} lit only {lit} cells", preset.name);
            assert!(sim.intensities().iter().all(|i| (0.0..=1.0).contains(i)));
            assert!(sim.hues().iter().all(|h| h.is_finite()));
        }
    }
}

#[test]
fn sensitivity_scales_the_response() {
    let level = |sensitivity: f32| {
        let mut analyzer = DspAnalyzer::new(48_000);
        analyzer.set_sensitivity(sensitivity);
        analyzer.push_mono(&sine_wave(100.0, 48_000, FFT_SIZE, 0.05));
        analyzer.analyze().bass
    };
    assert!(level(2.0) > level(1.0) * 1.5);
    assert!(level(0.5) < level(1.0) * 0.75);
}
