# textgroove roadmap

## v0.1.0 (current)

Working: system audio capture via ScreenCaptureKit, keyboard controls, 4 presets, 4 palettes.

## Ideas for future versions

- New presets: Starfield, Oscilloscope, Fire, Kaleidoscope, Rain
- Load presets and palettes from files
- Make `sck` the default `--input` (currently `demo`)
- Beat sensitivity control
- On-screen control panel (keyboard controls are enough for now)
- Look into projectM / cava for ideas

## Known gaps from the original brief

- Frame rate and CPU targets (60 fps, < 5%) have not been measured
- The audio callback and FFT still allocate memory on each pass
- Beat detector timing assumes 60 updates per second, but the DSP thread runs at about 125
- Tests use generated signals, not recorded fixtures
- No app icon; the `.app` bundle script has not been run or tested
- BlackHole input has not been tested with a real device
- FFT uses `microfft` (through `spectrum-analyzer`) instead of `rustfft`
