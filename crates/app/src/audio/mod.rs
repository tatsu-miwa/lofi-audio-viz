pub mod blackhole;
#[cfg(target_os = "macos")]
pub mod sck;

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use ringbuf::HeapRb;
use ringbuf::traits::{Consumer, Split};
use textgroove_core::{AudioFeatures, DspAnalyzer, downmix_interleaved_to_mono};

/// Capacity in interleaved `f32` samples (~0.68s at 48 kHz stereo).
pub const AUDIO_RING_CAPACITY: usize = 65_536;

pub type AudioProducer = ringbuf::HeapProd<f32>;
pub type AudioConsumer = ringbuf::HeapCons<f32>;

/// Creates a lock-free SPSC ring buffer for passing interleaved `f32` audio samples
/// from an audio capture callback to the dedicated DSP thread.
pub fn create_audio_ring() -> (AudioProducer, AudioConsumer) {
    let rb = HeapRb::<f32>::new(AUDIO_RING_CAPACITY);
    rb.split()
}

/// Shared handle to the latest audio features produced by the DSP thread.
#[derive(Clone)]
pub struct SharedFeatures {
    inner: Arc<Mutex<AudioFeatures>>,
}

impl SharedFeatures {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(AudioFeatures::default())),
        }
    }

    pub fn store(&self, features: AudioFeatures) {
        if let Ok(mut guard) = self.inner.lock() {
            // Preserve beat edge flag until the render thread consumes it.
            let pending_beat = guard.beat;
            *guard = features;
            guard.beat |= pending_beat;
        }
    }

    /// Reads the latest features and clears the one-shot `beat` flag so each
    /// detected beat triggers once on the render thread.
    pub fn take(&self) -> AudioFeatures {
        if let Ok(mut guard) = self.inner.lock() {
            let out = *guard;
            guard.beat = false;
            out
        } else {
            AudioFeatures::default()
        }
    }
}

/// Dedicated background thread running FFT + band mapping + beat detection.
pub struct DspWorker {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    features: SharedFeatures,
    /// `f32` bits, so the UI thread can change it without locking.
    sensitivity: Arc<AtomicU32>,
}

impl DspWorker {
    pub fn spawn(mut consumer: AudioConsumer, sample_rate: u32, channels: usize) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&stop);
        let features = SharedFeatures::new();
        let out_features = features.clone();
        let sensitivity = Arc::new(AtomicU32::new(1.0f32.to_bits()));
        let gain = Arc::clone(&sensitivity);

        let handle = thread::Builder::new()
            .name("textgroove-dsp".into())
            .spawn(move || {
                let mut analyzer = DspAnalyzer::new(sample_rate);
                let mut interleaved = vec![0.0f32; 4096];
                let mut mono = Vec::with_capacity(4096);
                let tick = Duration::from_millis(8); // ~125 Hz analysis cadence

                while !stop_flag.load(Ordering::Relaxed) {
                    let count = consumer.pop_slice(&mut interleaved);
                    if count > 0 {
                        let ch = channels.max(1);
                        let aligned = (count / ch) * ch;
                        if aligned > 0 {
                            downmix_interleaved_to_mono(&interleaved[..aligned], ch, &mut mono);
                            analyzer.push_mono(&mono);
                        }
                    }
                    analyzer.set_sensitivity(f32::from_bits(gain.load(Ordering::Relaxed)));
                    let feat = analyzer.analyze();
                    out_features.store(feat);
                    thread::sleep(tick);
                }
            })
            .expect("failed to spawn DSP thread");

        Self {
            stop,
            handle: Some(handle),
            features,
            sensitivity,
        }
    }

    pub fn set_sensitivity(&self, value: f32) {
        self.sensitivity.store(value.to_bits(), Ordering::Relaxed);
    }

    pub fn features(&self) -> &SharedFeatures {
        &self.features
    }
}

impl Drop for DspWorker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}
