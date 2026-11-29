//! Audio outputs: [`AudioOut`] backends that run a [`Renderer`].
//!
//! - [`CpalOut`] (feature `cpal`): the default output device through `cpal`
//!   (WASAPI, CoreAudio, ALSA, WebAudio). Its callback runs [`Renderer::fill`], which
//!   never blocks.
//! - [`CaptureOut`] (not on wasm): a thread that runs the renderer at the pace of the
//!   wall clock and keeps what it produced, for checking real-time playback without a
//!   sound card (`movie-player --audio-capture FILE`).

/// A running audio output.
pub trait AudioOut {
    /// Frames per second (mixers must be made at this rate).
    fn rate(&self) -> u32;
    /// What it plays on.
    fn description(&self) -> String;
    /// The last error the output reported, if any (e.g. the device went away).
    fn error(&self) -> Option<String>;
}

#[cfg(feature = "cpal")]
pub use self::cpal_out::CpalOut;

#[cfg(feature = "cpal")]
mod cpal_out {
    use std::sync::{Arc, Mutex};

    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use cpal::{FromSample, OutputCallbackInfo, SampleFormat, SizedSample, StreamConfig};

    use super::AudioOut;
    use crate::realtime::{Controller, Renderer, channel_pair};

    /// The default output device.
    pub struct CpalOut {
        _stream: cpal::Stream,
        rate: u32,
        description: String,
        error: Arc<Mutex<Option<String>>>,
    }

    fn build<T>(
        device: &cpal::Device,
        config: StreamConfig,
        mut r: Renderer,
        error: Arc<Mutex<Option<String>>>,
    ) -> Result<cpal::Stream, String>
    where
        T: SizedSample + FromSample<f32>,
    {
        let channels = usize::from(config.channels);
        let rate = f64::from(config.sample_rate);
        // Grown once to the largest callback size seen (allocation only then).
        let mut scratch: Vec<f32> = Vec::with_capacity(16384);
        device
            .build_output_stream(
                config,
                move |data: &mut [T], info: &OutputCallbackInfo| {
                    let ts = info.timestamp();
                    let lat = ts.playback.duration_since(ts.callback).as_secs_f64() * 1000.0;
                    r.set_latency_ms(
                        lat + data.len() as f64 / channels as f64 * 1000.0 / rate / 2.0,
                    );
                    if scratch.len() < data.len() {
                        scratch.resize(data.len(), 0.0);
                    }
                    let s = &mut scratch[..data.len()];
                    r.fill(s, channels);
                    for (d, &v) in data.iter_mut().zip(s.iter()) {
                        *d = T::from_sample(v);
                    }
                },
                move |e| {
                    if let Ok(mut g) = error.lock() {
                        *g = Some(e.to_string());
                    }
                },
                None,
            )
            .map_err(|e| e.to_string())
    }

    impl CpalOut {
        /// Open the default output device and start it (silent until a mixer plays).
        pub fn open() -> Result<(CpalOut, Controller), String> {
            let host = cpal::default_host();
            let device = host
                .default_output_device()
                .ok_or("no audio output device")?;
            let supported = device.default_output_config().map_err(|e| e.to_string())?;
            let format = supported.sample_format();
            let config: StreamConfig = supported.into();
            let rate = config.sample_rate;
            if !(16_000..=192_000).contains(&rate) {
                return Err(format!("unsupported output rate {rate} Hz"));
            }
            let description = format!(
                "{} ({} Hz, {} ch)",
                device
                    .description()
                    .map(|d| d.to_string())
                    .unwrap_or_else(|_| "default output".into()),
                rate,
                config.channels
            );
            let (c, r) = channel_pair(rate);
            let error = Arc::new(Mutex::new(None));
            let e = error.clone();
            let stream = match format {
                SampleFormat::F32 => build::<f32>(&device, config, r, e),
                SampleFormat::I16 => build::<i16>(&device, config, r, e),
                SampleFormat::U16 => build::<u16>(&device, config, r, e),
                SampleFormat::I32 => build::<i32>(&device, config, r, e),
                SampleFormat::F64 => build::<f64>(&device, config, r, e),
                SampleFormat::U8 => build::<u8>(&device, config, r, e),
                f => Err(format!("unsupported sample format {f}")),
            }?;
            stream.play().map_err(|e| e.to_string())?;
            Ok((
                CpalOut {
                    _stream: stream,
                    rate,
                    description,
                    error,
                },
                c,
            ))
        }
    }

    impl AudioOut for CpalOut {
        fn rate(&self) -> u32 {
            self.rate
        }
        fn description(&self) -> String {
            self.description.clone()
        }
        fn error(&self) -> Option<String> {
            self.error.lock().ok().and_then(|g| g.clone())
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub use self::capture::CaptureOut;

#[cfg(not(target_arch = "wasm32"))]
mod capture {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use super::AudioOut;
    use crate::realtime::{Controller, channel_pair};

    /// Renders in real time into memory instead of a device.
    pub struct CaptureOut {
        rate: u32,
        stop: Arc<AtomicBool>,
        samples: Arc<Mutex<Vec<f32>>>,
        thread: Option<std::thread::JoinHandle<()>>,
    }

    /// Frames per simulated callback.
    const PERIOD: usize = 512;

    impl CaptureOut {
        /// Start capturing stereo at `rate` Hz.
        pub fn open(rate: u32) -> Result<(CaptureOut, Controller), String> {
            let (c, mut r) = channel_pair(rate);
            let stop = Arc::new(AtomicBool::new(false));
            let samples = Arc::new(Mutex::new(Vec::new()));
            let (s, st) = (samples.clone(), stop.clone());
            let thread = std::thread::Builder::new()
                .name("audio-capture".into())
                .spawn(move || {
                    let start = Instant::now();
                    let mut buf = vec![0f32; 2 * PERIOD];
                    let mut frames: u64 = 0;
                    while !st.load(Ordering::Relaxed) {
                        // Keep one period ahead of the wall clock, like a device buffer.
                        let due = start.elapsed().as_secs_f64() * f64::from(rate);
                        if (frames as f64) < due + PERIOD as f64 {
                            r.fill(&mut buf, 2);
                            if let Ok(mut v) = s.lock() {
                                v.extend_from_slice(&buf);
                            }
                            frames += PERIOD as u64;
                        } else {
                            std::thread::sleep(Duration::from_millis(2));
                        }
                    }
                })
                .map_err(|e| e.to_string())?;
            Ok((
                CaptureOut {
                    rate,
                    stop,
                    samples,
                    thread: Some(thread),
                },
                c,
            ))
        }

        /// Stop and return what was rendered (stereo interleaved).
        pub fn finish(mut self) -> Vec<f32> {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(t) = self.thread.take() {
                let _ = t.join();
            }
            self.samples
                .lock()
                .map(|mut v| std::mem::take(&mut *v))
                .unwrap_or_default()
        }
    }

    impl Drop for CaptureOut {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(t) = self.thread.take() {
                let _ = t.join();
            }
        }
    }

    impl AudioOut for CaptureOut {
        fn rate(&self) -> u32 {
            self.rate
        }
        fn description(&self) -> String {
            format!("capture ({} Hz)", self.rate)
        }
        fn error(&self) -> Option<String> {
            None
        }
    }
}
