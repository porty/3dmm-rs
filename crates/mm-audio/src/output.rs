//! Audio outputs: [`AudioOut`] backends that run a [`Renderer`].
//!
//! - [`CpalOut`] (feature `cpal`): the default output device through `cpal`
//!   (WASAPI, CoreAudio, ALSA, WebAudio). Its callback runs [`Renderer::fill`], which
//!   never blocks.
//! - [`CaptureOut`]: a virtual device pumped by the caller's clock, keeping what it
//!   produced, for checking real-time playback without a sound card
//!   (`movie-player --audio-capture FILE`).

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

pub use self::capture::CaptureOut;

mod capture {
    use super::AudioOut;
    use crate::realtime::{Controller, Renderer, channel_pair};

    /// A virtual device driven by the caller's clock: [`pump`](Self::pump) renders up to
    /// a time, as a device would have consumed it. With the UI's (possibly virtual)
    /// clock this records exactly what the player would have played.
    pub struct CaptureOut {
        rate: u32,
        renderer: Renderer,
        frames: u64,
        /// Rendered and not yet taken (stereo interleaved).
        pending: Vec<f32>,
        buf: Vec<f32>,
    }

    /// Frames per simulated callback.
    pub const PERIOD: usize = 512;

    impl CaptureOut {
        /// A stereo capture at `rate` Hz.
        pub fn open(rate: u32) -> (CaptureOut, Controller) {
            let (c, renderer) = channel_pair(rate);
            (
                CaptureOut {
                    rate,
                    renderer,
                    frames: 0,
                    pending: Vec::new(),
                    buf: vec![0.0; 2 * PERIOD],
                },
                c,
            )
        }

        /// Render whole periods until `seconds` of output exist.
        pub fn pump(&mut self, seconds: f64) {
            let due = (seconds.max(0.0) * f64::from(self.rate)) as u64;
            while self.frames + PERIOD as u64 <= due {
                self.renderer.fill(&mut self.buf, 2);
                self.pending.extend_from_slice(&self.buf);
                self.frames += PERIOD as u64;
            }
        }

        /// Frames rendered so far.
        pub fn frames(&self) -> u64 {
            self.frames
        }

        /// Take what was rendered since the last call.
        pub fn take(&mut self) -> Vec<f32> {
            std::mem::take(&mut self.pending)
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
