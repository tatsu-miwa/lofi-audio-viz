//! ScreenCaptureKit system audio capture for macOS 14.4+ (Apple Silicon).
//!
//! Creates an `SCStream` capturing the main display with minimal video (2×2)
//! and `capturesAudio = true`, `excludesCurrentProcessAudio = true`.
//! Audio frames arrive on ScreenCaptureKit's serial callback queue as
//! `CMSampleBuffer`s, are converted to interleaved `f32` samples, and pushed
//! into the lock-free `ringbuf` SPSC ring consumed by `DspWorker`.

use std::ptr;
use std::sync::{Mutex, mpsc};
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AnyThread, DefinedClass, define_class, msg_send};
use objc2_core_audio_types::AudioBufferList;
use objc2_core_media::{CMBlockBuffer, CMSampleBuffer};
use objc2_foundation::{NSArray, NSError};
use objc2_screen_capture_kit::{
    SCContentFilter, SCShareableContent, SCStream, SCStreamConfiguration, SCStreamOutput,
    SCStreamOutputType,
};
use ringbuf::traits::Producer;

use crate::audio::{AudioProducer, DspWorker, SharedFeatures, create_audio_ring};

const SCK_SAMPLE_RATE: i64 = 48_000;
const SCK_CHANNELS: i64 = 2;

/// Rust ivars stored on the Objective-C `SCStreamOutput` delegate object.
struct AudioOutputIvars {
    // Wrapped in a Mutex solely to satisfy Objective-C Sync requirements;
    // ScreenCaptureKit delivers callbacks serially and we use `try_lock`
    // so the audio thread never blocks.
    producer: Mutex<AudioProducer>,
    // Small reusable staging buffer for interleaving planar SCK float audio.
    interleaved: Mutex<Vec<f32>>,
}

define_class!(
    // SAFETY:
    // - Superclass `NSObject` has no subclassing restrictions.
    // - `AudioOutputDelegate` does not implement custom `Drop` logic that
    //   re-enters Objective-C; its Rust ivars (`Mutex<AudioProducer>`,
    //   `Mutex<Vec<f32>>`) are plain `Send + Sync` types dropped cleanly when
    //   the Obj-C refcount hits zero.
    #[unsafe(super(NSObject))]
    #[ivars = AudioOutputIvars]
    #[name = "TextgrooveAudioOutputDelegate"]
    struct AudioOutputDelegate;

    unsafe impl NSObjectProtocol for AudioOutputDelegate {}

    unsafe impl SCStreamOutput for AudioOutputDelegate {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        unsafe fn stream_did_output_sample_buffer_of_type(
            &self,
            _stream: &SCStream,
            sample_buffer: &CMSampleBuffer,
            output_type: SCStreamOutputType,
        ) {
            if output_type != SCStreamOutputType::Audio {
                return;
            }
            // SAFETY: Called by ScreenCaptureKit with a valid audio CMSampleBuffer
            // for the duration of this callback.
            unsafe {
                extract_and_push_audio(sample_buffer, self.ivars());
            }
        }
    }
);

impl AudioOutputDelegate {
    fn new(producer: AudioProducer) -> Retained<Self> {
        let this = Self::alloc().set_ivars(AudioOutputIvars {
            producer: Mutex::new(producer),
            interleaved: Mutex::new(Vec::with_capacity(4096)),
        });
        // SAFETY: `NSObject::init` is the standard designated initializer.
        unsafe { msg_send![super(this), init] }
    }
}

/// Extracts `f32` PCM samples from a ScreenCaptureKit audio `CMSampleBuffer`
/// and pushes them as interleaved stereo into the lock-free ring buffer.
///
/// # Safety
/// `sample_buffer` must be a valid `CMSampleBuffer` containing audio data.
unsafe fn extract_and_push_audio(sample_buffer: &CMSampleBuffer, ivars: &AudioOutputIvars) {
    // 1. Query the required byte size for the AudioBufferList struct itself.
    let mut size_needed: usize = 0;
    let status = unsafe {
        sample_buffer.audio_buffer_list_with_retained_block_buffer(
            &mut size_needed,
            ptr::null_mut(),
            0,
            None,
            None,
            0,
            ptr::null_mut(),
        )
    };
    if status != 0 || size_needed == 0 {
        return;
    }

    // Allocate an aligned backing buffer for the variable-length AudioBufferList
    // (1 header + N `AudioBuffer` entries). Using `Vec<u64>` guarantees 8-byte
    // alignment on 64-bit Apple Silicon.
    let u64_len = size_needed.div_ceil(std::mem::size_of::<u64>());
    let mut storage = vec![0u64; u64_len];
    let abl_ptr = storage.as_mut_ptr() as *mut AudioBufferList;

    // 2. Populate the AudioBufferList and retain the underlying CMBlockBuffer
    //    so sample pointers remain valid while we copy out of them.
    let mut block_buf_ptr: *mut CMBlockBuffer = ptr::null_mut();
    let status = unsafe {
        sample_buffer.audio_buffer_list_with_retained_block_buffer(
            &mut size_needed,
            abl_ptr,
            size_needed,
            None,
            None,
            0,
            &mut block_buf_ptr,
        )
    };

    // Ensure the retained CoreFoundation block buffer is ALWAYS released when
    // this scope exits (even on early return).
    struct BlockGuard(*mut CMBlockBuffer);
    impl Drop for BlockGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: CoreMedia returned a +1 retained CMBlockBuffer pointer.
                unsafe {
                    let cf_type = self.0 as *const std::ffi::c_void;
                    CFRelease(cf_type);
                }
            }
        }
    }
    let _block_guard = BlockGuard(block_buf_ptr);

    if status != 0 || block_buf_ptr.is_null() {
        return;
    }

    // SAFETY: `abl_ptr` points to a properly aligned, CoreMedia-initialized
    // `AudioBufferList` whose trailing flexible array holds `mNumberBuffers` entries.
    let (num_buffers, buffers) = unsafe {
        let num = (*abl_ptr).mNumberBuffers as usize;
        let first_ptr = (*abl_ptr).mBuffers.as_ptr();
        (num, std::slice::from_raw_parts(first_ptr, num))
    };

    if num_buffers == 0 {
        return;
    }

    let (Ok(mut prod), Ok(mut staging)) = (ivars.producer.try_lock(), ivars.interleaved.try_lock())
    else {
        return;
    };

    if num_buffers == 1 {
        // Already interleaved PCM float data.
        let buf = &buffers[0];
        if buf.mData.is_null() || buf.mDataByteSize == 0 {
            return;
        }
        let sample_count = buf.mDataByteSize as usize / std::mem::size_of::<f32>();
        // SAFETY: CoreMedia guarantees `mData` holds `mDataByteSize` bytes backed
        // by the retained `CMBlockBuffer` alive via `_block_guard`.
        let samples = unsafe { std::slice::from_raw_parts(buf.mData as *const f32, sample_count) };
        let _ = prod.push_slice(samples);
    } else {
        // Non-interleaved (planar) PCM float data — SCK's standard format on macOS.
        // Interleave channels into `staging` before pushing into the ring buffer.
        let b0 = &buffers[0];
        if b0.mData.is_null() || b0.mDataByteSize == 0 {
            return;
        }
        let frames = b0.mDataByteSize as usize / std::mem::size_of::<f32>();
        staging.clear();
        staging.reserve(frames * num_buffers);

        // SAFETY: Each non-null buffer is backed by the retained `CMBlockBuffer`.
        let mut planes: Vec<&[f32]> = Vec::with_capacity(num_buffers);
        for b in buffers {
            if b.mData.is_null() || b.mDataByteSize == 0 {
                return;
            }
            let len = b.mDataByteSize as usize / std::mem::size_of::<f32>();
            planes.push(unsafe { std::slice::from_raw_parts(b.mData as *const f32, len) });
        }

        let common_frames = planes.iter().map(|p| p.len()).min().unwrap_or(0);
        for i in 0..common_frames {
            for plane in &planes {
                staging.push(plane[i]);
            }
        }
        let _ = prod.push_slice(&staging);
    }
}

unsafe extern "C" {
    fn CFRelease(cf: *const std::ffi::c_void);
}

pub struct SckCapture {
    stream: Retained<SCStream>,
    _delegate: Retained<AudioOutputDelegate>,
    worker: DspWorker,
}

impl SckCapture {
    /// Starts system audio capture via ScreenCaptureKit.
    ///
    /// Prints clear instructions if macOS Screen Recording permission has not
    /// been granted yet (detected via error or an empty shareable display list).
    pub fn start() -> Result<Self> {
        let content = fetch_shareable_content()?;
        // SAFETY: `displays()` returns the captured display list on `SCShareableContent`.
        let displays = unsafe { content.displays() };
        if displays.is_empty() {
            print_permission_help();
            return Err(anyhow!(
                "ScreenCaptureKit returned no shareable displays (Screen Recording permission likely missing)"
            ));
        }
        let display = displays.objectAtIndex(0);
        let empty_windows = NSArray::new();

        // SAFETY: Creating a content filter for the main display with no excluded windows.
        let filter = unsafe {
            SCContentFilter::initWithDisplay_excludingWindows(
                SCContentFilter::alloc(),
                &display,
                &empty_windows,
            )
        };

        // SAFETY: Configuring minimal 2×2 video + 48 kHz stereo audio excluding our own process.
        let config = unsafe {
            let cfg = SCStreamConfiguration::new();
            cfg.setWidth(2);
            cfg.setHeight(2);
            cfg.setCapturesAudio(true);
            cfg.setExcludesCurrentProcessAudio(true);
            cfg.setSampleRate(SCK_SAMPLE_RATE as _);
            cfg.setChannelCount(SCK_CHANNELS as _);
            cfg
        };

        let (producer, consumer) = create_audio_ring();
        let worker = DspWorker::spawn(consumer, SCK_SAMPLE_RATE as u32, SCK_CHANNELS as usize);
        let delegate = AudioOutputDelegate::new(producer);

        // SAFETY: Creating the SCStream with our valid filter and config.
        let stream = unsafe {
            SCStream::initWithFilter_configuration_delegate(
                SCStream::alloc(),
                &filter,
                &config,
                None,
            )
        };

        let output_proto: &ProtocolObject<dyn SCStreamOutput> =
            ProtocolObject::from_ref(&*delegate);

        // SAFETY: Adding our delegate for audio output on SCK's default serial queue (`None`).
        let added = unsafe {
            stream.addStreamOutput_type_sampleHandlerQueue_error(
                output_proto,
                SCStreamOutputType::Audio,
                None,
            )
        };
        if let Err(err) = added {
            return Err(anyhow!(
                "failed to attach ScreenCaptureKit audio output: {}",
                err.localizedDescription()
            ));
        }

        start_stream_sync(&stream)?;
        eprintln!(
            "textgroove: ScreenCaptureKit capture started ({SCK_SAMPLE_RATE} Hz, {SCK_CHANNELS} ch)"
        );

        Ok(Self {
            stream,
            _delegate: delegate,
            worker,
        })
    }

    pub fn features(&self) -> &SharedFeatures {
        self.worker.features()
    }

    pub fn set_sensitivity(&self, value: f32) {
        self.worker.set_sensitivity(value);
    }
}

impl Drop for SckCapture {
    fn drop(&mut self) {
        let (tx, rx) = mpsc::sync_channel::<()>(1);
        let handler = RcBlock::new(move |_err: *mut NSError| {
            let _ = tx.send(());
        });
        // SAFETY: Best-effort clean shutdown of the SCStream before releasing our delegate.
        unsafe {
            self.stream.stopCaptureWithCompletionHandler(Some(&handler));
        }
        let _ = rx.recv_timeout(Duration::from_secs(1));
    }
}

fn fetch_shareable_content() -> Result<Retained<SCShareableContent>> {
    let (tx, rx) = mpsc::sync_channel::<Result<Retained<SCShareableContent>, String>>(1);

    let handler = RcBlock::new(
        move |content: *mut SCShareableContent, err: *mut NSError| {
            // SAFETY: ScreenCaptureKit invokes this completion handler with either
            // a valid `SCShareableContent` pointer or a valid `NSError` pointer.
            unsafe {
                if !err.is_null() {
                    let msg = (*err).localizedDescription().to_string();
                    let _ = tx.send(Err(msg));
                } else if !content.is_null() {
                    match Retained::retain(content) {
                        Some(retained) => {
                            let _ = tx.send(Ok(retained));
                        }
                        None => {
                            let _ = tx.send(Err("failed to retain SCShareableContent".into()));
                        }
                    }
                } else {
                    let _ = tx.send(Err("empty ScreenCaptureKit response".into()));
                }
            }
        },
    );

    // SAFETY: Completion handler is heap-allocated via RcBlock and stays alive
    // until ScreenCaptureKit invokes it.
    unsafe {
        SCShareableContent::getShareableContentWithCompletionHandler(&handler);
    }

    match rx
        .recv_timeout(Duration::from_secs(5))
        .context("timed out waiting for ScreenCaptureKit permission / shareable content")?
    {
        Ok(content) => Ok(content),
        Err(msg) => {
            print_permission_help();
            Err(anyhow!("ScreenCaptureKit unavailable: {msg}"))
        }
    }
}

fn start_stream_sync(stream: &SCStream) -> Result<()> {
    let (tx, rx) = mpsc::sync_channel::<Result<(), String>>(1);
    let handler = RcBlock::new(move |err: *mut NSError| {
        // SAFETY: Valid NSError pointer if non-null.
        unsafe {
            if !err.is_null() {
                let msg = (*err).localizedDescription().to_string();
                let _ = tx.send(Err(msg));
            } else {
                let _ = tx.send(Ok(()));
            }
        }
    });

    // SAFETY: Completion handler stays alive via RcBlock until invoked.
    unsafe {
        stream.startCaptureWithCompletionHandler(Some(&handler));
    }

    rx.recv_timeout(Duration::from_secs(5))
        .context("timed out waiting for ScreenCaptureKit stream to start")?
        .map_err(|msg| {
            print_permission_help();
            anyhow!("ScreenCaptureKit failed to start: {msg}")
        })
}

fn print_permission_help() {
    eprintln!(
        "\
textgroove: Screen Recording permission is required for `--input sck`.
  1. Open System Settings -> Privacy & Security -> Screen & System Audio Recording
  2. Enable access for your terminal app (or textgroove.app)
  3. Restart textgroove
  Tip: Alternatively, install BlackHole and run with `--input blackhole`."
    );
}
