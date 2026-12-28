use anyhow::{Context, Result, anyhow};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, Stream, StreamConfig};
use ringbuf::traits::Producer;

use crate::audio::{AudioProducer, DspWorker, create_audio_ring};

pub struct BlackholeCapture {
    _stream: Stream,
    pub worker: DspWorker,
    pub device_name: String,
}

impl BlackholeCapture {
    pub fn start(device_filter: Option<&str>) -> Result<Self> {
        let host = cpal::default_host();
        let device = select_input_device(&host, device_filter)?;
        let device_name = device
            .description()
            .map(|d| d.name().to_string())
            .unwrap_or_else(|_| "unknown input".into());

        let supported = device
            .default_input_config()
            .with_context(|| format!("failed to query default input config for '{device_name}'"))?;
        let sample_format = supported.sample_format();
        let config: StreamConfig = supported.into();
        let sample_rate = config.sample_rate;
        let channels = config.channels as usize;

        let (mut producer, consumer) = create_audio_ring();
        let worker = DspWorker::spawn(consumer, sample_rate, channels);

        let err_fn = |err| {
            eprintln!("textgroove (cpal): stream error: {err}");
        };

        let stream = match sample_format {
            SampleFormat::F32 => device.build_input_stream(
                config,
                move |data: &[f32], _| {
                    push_samples(&mut producer, data);
                },
                err_fn,
                None,
            )?,
            SampleFormat::I16 => device.build_input_stream(
                config,
                move |data: &[i16], _| {
                    for &s in data {
                        let f = s as f32 / i16::MAX as f32;
                        let _ = producer.try_push(f);
                    }
                },
                err_fn,
                None,
            )?,
            SampleFormat::U16 => device.build_input_stream(
                config,
                move |data: &[u16], _| {
                    for &s in data {
                        let f = (s as f32 / u16::MAX as f32) * 2.0 - 1.0;
                        let _ = producer.try_push(f);
                    }
                },
                err_fn,
                None,
            )?,
            other => {
                return Err(anyhow!(
                    "unsupported input sample format {other:?} on '{device_name}'"
                ));
            }
        };

        stream
            .play()
            .with_context(|| format!("failed to start audio stream on '{device_name}'"))?;

        eprintln!(
            "textgroove: cpal capture started on '{device_name}' ({sample_rate} Hz, {channels} ch, {sample_format:?})"
        );

        Ok(Self {
            _stream: stream,
            worker,
            device_name,
        })
    }
}

fn push_samples(producer: &mut AudioProducer, data: &[f32]) {
    let _ = producer.push_slice(data);
}

fn select_input_device(host: &cpal::Host, filter: Option<&str>) -> Result<cpal::Device> {
    if let Some(needle) = filter {
        let lower = needle.to_ascii_lowercase();
        let devices = host
            .input_devices()
            .context("failed to enumerate input devices")?;
        for dev in devices {
            if let Ok(desc) = dev.description() {
                if desc.name().to_ascii_lowercase().contains(&lower) {
                    return Ok(dev);
                }
            }
        }
        return Err(anyhow!(
            "no input device matching '{needle}' found; pass --device with a substring of your loopback device name"
        ));
    }

    // Prefer a BlackHole device automatically when present.
    if let Ok(devices) = host.input_devices() {
        for dev in devices {
            if let Ok(desc) = dev.description() {
                if desc.name().to_ascii_lowercase().contains("blackhole") {
                    return Ok(dev);
                }
            }
        }
    }

    host.default_input_device()
        .context("no default input device available")
}
