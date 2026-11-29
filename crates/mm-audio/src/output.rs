//! Audio outputs: [`AudioOut`] backends that run a [`Renderer`].
//!
//! - [`CpalOut`] (feature `cpal`): the default output device through `cpal`
//!   (WASAPI, CoreAudio, ALSA, WebAudio). Its callback runs [`Renderer::fill`], which
//!   never blocks or allocates. When the device goes away it reports itself
//!   [`lost`](CpalOut::lost); the caller reopens one, retrying with a [`Backoff`].
//! - [`CaptureOut`]: a virtual device pumped by the caller's clock, keeping what it
//!   produced, for checking real-time playback without a sound card
//!   (`movie-player --audio-capture FILE`).

/// When to try again to open an output after a failure: after 0.5 s, then twice as
/// long each time, up to 30 s. An output that opens but fails again before it has
/// played for [`SETTLE_S`](Self::SETTLE_S) counts as a failed try: the delays only start
/// over once it has ([`settle`](Self::settle)). Times are the caller's clock, in
/// seconds.
#[derive(Debug, Clone, Default)]
pub struct Backoff {
    /// Next try (`None`: now).
    next: Option<f64>,
    delay: f64,
    /// When the output on trial opened.
    opened: Option<f64>,
}

impl Backoff {
    pub const FIRST_S: f64 = 0.5;
    pub const MAX_S: f64 = 30.0;
    /// How long a reopened output must play before it counts as working.
    pub const SETTLE_S: f64 = 1.0;

    /// A try at `now` opened the output: on trial until [`settle`](Self::settle).
    pub fn opened(&mut self, now: f64) {
        self.next = None;
        self.opened = Some(now);
    }

    /// The output is going (`running`: its callbacks run) at `now`: once it has played
    /// for [`SETTLE_S`](Self::SETTLE_S) since it opened, the delays start over.
    pub fn settle(&mut self, now: f64, running: bool) {
        if !running {
            // Not playing yet: the trial starts when it does.
            if self.opened.is_some() {
                self.opened = Some(now);
            }
        } else if self.opened.is_some_and(|t| now - t >= Self::SETTLE_S) {
            *self = Backoff::default();
        }
    }

    /// The output failed at `now`: if it was on trial, that try failed (wait longer);
    /// else retry at once.
    pub fn lost(&mut self, now: f64) {
        if self.opened.take().is_some() {
            self.failed(now);
        } else {
            *self = Backoff::default();
        }
    }

    /// Whether to try at `now`.
    pub fn due(&self, now: f64) -> bool {
        self.next.is_none_or(|t| now >= t)
    }

    /// A try at `now` failed.
    pub fn failed(&mut self, now: f64) {
        self.delay = if self.delay == 0.0 {
            Self::FIRST_S
        } else {
            (self.delay * 2.0).min(Self::MAX_S)
        };
        self.next = Some(now + self.delay);
    }

    /// Seconds until the next try.
    pub fn delay(&self) -> f64 {
        self.delay
    }
}

/// The latency of a callback of `frames` frames at `rate` Hz (ms): until its first frame
/// is played, as the backend reports it (cpal's playback minus callback time stamps).
/// Only a backend reporting none at all gets half the buffer, a guess.
#[cfg_attr(not(feature = "cpal"), allow(dead_code))]
fn callback_latency_ms(reported_ms: f64, frames: usize, rate: f64) -> f64 {
    if reported_ms > 0.0 {
        reported_ms
    } else {
        frames as f64 * 1000.0 / rate / 2.0
    }
}

#[cfg(test)]
mod tests {
    use super::Backoff;

    #[test]
    fn latency_is_the_reported_delay_without_an_extra_half_buffer() {
        // 512 frames at 48 kHz (10.7 ms) played 20 ms after the callback: 20 ms.
        assert_eq!(super::callback_latency_ms(20.0, 512, 48_000.0), 20.0);
        // A backend reporting no delay: half the buffer.
        let half = super::callback_latency_ms(0.0, 480, 48_000.0);
        assert!((half - 5.0).abs() < 1e-9);
    }

    #[test]
    fn backoff_doubles_up_to_the_cap() {
        let mut b = Backoff::default();
        assert!(b.due(0.0));
        b.failed(0.0);
        assert!(!b.due(0.4) && b.due(0.5));
        let mut t = 0.5;
        let mut delays = Vec::new();
        for _ in 0..10 {
            b.failed(t);
            delays.push(b.delay());
            t += b.delay();
            assert!(b.due(t) && !b.due(t - 0.01));
        }
        assert_eq!(&delays[..4], &[1.0, 2.0, 4.0, 8.0]);
        assert_eq!(delays[9], Backoff::MAX_S);
    }

    #[test]
    fn a_reopened_output_must_play_a_while_before_the_delays_start_over() {
        let mut b = Backoff::default();
        // Lost after playing fine: reopen at once.
        b.lost(10.0);
        assert!(b.due(10.0));
        // Opens, but fails again within a second, again and again: the delays grow.
        let mut t = 10.0;
        for want in [0.5, 1.0, 2.0, 4.0] {
            b.opened(t);
            b.settle(t + 0.3, true);
            t += 0.5;
            b.lost(t);
            assert_eq!(b.delay(), want);
            assert!(!b.due(t + want - 0.01) && b.due(t + want));
            t += want;
        }
        // Opens and its callbacks only start late: the second counts from then.
        b.opened(t);
        b.settle(t + 5.0, false);
        b.settle(t + 5.5, true);
        assert!(b.delay() > 0.0, "still on trial");
        b.settle(t + 6.0, true);
        assert_eq!(b.delay(), 0.0, "settled");
        b.lost(t + 100.0);
        assert!(b.due(t + 100.0));
    }

    #[cfg(feature = "cpal")]
    #[test]
    fn only_a_lost_device_host_or_stream_is_fatal() {
        use cpal::ErrorKind as K;
        for k in [
            K::DeviceNotAvailable,
            K::HostUnavailable,
            K::StreamInvalidated,
        ] {
            assert!(super::cpal_out::fatal(k), "{k:?}");
        }
        for k in [
            K::Xrun,
            K::DeviceBusy,
            K::DeviceChanged,
            K::RealtimeDenied,
            K::BackendError,
            K::Other,
        ] {
            assert!(!super::cpal_out::fatal(k), "{k:?}");
        }
    }
}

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
    use std::sync::atomic::{AtomicBool, Ordering};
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
        /// The device it plays on, if the backend names it.
        device: Option<cpal::DeviceId>,
        error: Arc<Mutex<Option<String>>>,
        /// The stream stopped for good (device unplugged, server gone): reopen.
        lost: Arc<AtomicBool>,
    }

    /// Frames of the conversion buffer for non-`f32` devices (larger callbacks are
    /// converted in pieces).
    const SCRATCH_FRAMES: usize = 16384;

    /// The callback's latency: until its first frame is played.
    fn latency_ms(info: &OutputCallbackInfo, samples: usize, channels: usize, rate: f64) -> f64 {
        let ts = info.timestamp();
        let reported = ts.playback.duration_since(ts.callback).as_secs_f64() * 1000.0;
        super::callback_latency_ms(reported, samples / channels.max(1), rate)
    }

    /// Whether the stream is over for good: the device or the audio host went away, or
    /// the stream must be rebuilt. Everything else (an xrun, a busy device, a refused
    /// real-time priority, a backend hiccup, a reroute cpal made itself) leaves it
    /// playing.
    pub(super) fn fatal(kind: cpal::ErrorKind) -> bool {
        use cpal::ErrorKind as K;
        matches!(
            kind,
            K::DeviceNotAvailable | K::HostUnavailable | K::StreamInvalidated
        )
    }

    /// Backends that follow the default output themselves for a stream opened on it
    /// (cpal 0.18: CoreAudio reroutes it, `DeviceChanged`; WASAPI reports
    /// `StreamInvalidated`): asking whether the default changed would reroute twice.
    const FOLLOWS_DEFAULT: bool = cfg!(any(target_os = "macos", target_os = "ios", windows));

    fn on_error(
        error: Arc<Mutex<Option<String>>>,
        lost: Arc<AtomicBool>,
    ) -> impl FnMut(cpal::Error) {
        move |e: cpal::Error| {
            // (Formatting allocates: only for the error that ends the stream.)
            if fatal(e.kind()) {
                lost.store(true, Ordering::Release);
                if let Ok(mut g) = error.try_lock() {
                    *g = Some(e.to_string());
                }
            }
        }
    }

    /// An `f32` device: rendered straight into its buffer.
    fn build_f32(
        device: &cpal::Device,
        config: StreamConfig,
        mut r: Renderer,
        error: Arc<Mutex<Option<String>>>,
        lost: Arc<AtomicBool>,
    ) -> Result<cpal::Stream, String> {
        let channels = usize::from(config.channels);
        let rate = f64::from(config.sample_rate);
        device
            .build_output_stream(
                config,
                move |data: &mut [f32], info: &OutputCallbackInfo| {
                    r.set_latency_ms(latency_ms(info, data.len(), channels, rate));
                    r.fill(data, channels);
                },
                on_error(error, lost),
                None,
            )
            .map_err(|e| e.to_string())
    }

    /// Another sample format: rendered into a buffer allocated here, never in the
    /// callback, and converted (larger callbacks in pieces).
    fn build<T>(
        device: &cpal::Device,
        config: StreamConfig,
        mut r: Renderer,
        error: Arc<Mutex<Option<String>>>,
        lost: Arc<AtomicBool>,
    ) -> Result<cpal::Stream, String>
    where
        T: SizedSample + FromSample<f32>,
    {
        let channels = usize::from(config.channels);
        let rate = f64::from(config.sample_rate);
        let mut scratch: Vec<f32> = vec![0.0; SCRATCH_FRAMES * channels];
        device
            .build_output_stream(
                config,
                move |data: &mut [T], info: &OutputCallbackInfo| {
                    r.set_latency_ms(latency_ms(info, data.len(), channels, rate));
                    for d in data.chunks_mut(scratch.len()) {
                        let s = &mut scratch[..d.len()];
                        r.fill(s, channels);
                        for (d, &v) in d.iter_mut().zip(s.iter()) {
                            *d = T::from_sample(v);
                        }
                    }
                },
                on_error(error, lost),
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
            let lost = Arc::new(AtomicBool::new(false));
            let (e, l) = (error.clone(), lost.clone());
            let stream = match format {
                SampleFormat::F32 => build_f32(&device, config, r, e, l),
                SampleFormat::I16 => build::<i16>(&device, config, r, e, l),
                SampleFormat::U16 => build::<u16>(&device, config, r, e, l),
                SampleFormat::I32 => build::<i32>(&device, config, r, e, l),
                SampleFormat::F64 => build::<f64>(&device, config, r, e, l),
                SampleFormat::U8 => build::<u8>(&device, config, r, e, l),
                f => Err(format!("unsupported sample format {f}")),
            }?;
            stream.play().map_err(|e| e.to_string())?;
            Ok((
                CpalOut {
                    _stream: stream,
                    rate,
                    description,
                    device: device.id().ok(),
                    error,
                    lost,
                },
                c,
            ))
        }

        /// Whether the stream stopped for good (the device went away): drop this output
        /// and [`open`](Self::open) another (see [`super::Backoff`]).
        pub fn lost(&self) -> bool {
            self.lost.load(Ordering::Acquire)
        }

        /// A check whether the system's default output is now another device (the
        /// stream stays on the old one; reopen to follow), to run off the UI thread: it
        /// asks the audio host, which may block. `None` where there is nothing to check:
        /// the backend follows the default itself, or does not name devices.
        pub fn default_change_check(&self) -> Option<impl FnOnce() -> bool + Send + 'static> {
            if FOLLOWS_DEFAULT {
                return None;
            }
            let mine = self.device.clone()?;
            Some(move || {
                cpal::default_host()
                    .default_output_device()
                    .and_then(|d| d.id().ok())
                    .is_some_and(|d| d != mine)
            })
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
    use crate::realtime::{Controller, Renderer, channel_pair_manual};

    /// A virtual device driven by the caller's clock: [`pump`](Self::pump) renders up to
    /// a time, as a device would have consumed it, each period time-stamped with its own
    /// time on that clock. With the UI's (possibly virtual) clock this records exactly
    /// what the player would have played. Pump before updating the controller: the
    /// periods up to now were played before the UI tick that happens now.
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
            let (c, renderer) = channel_pair_manual(rate);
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
                self.renderer
                    .set_clock(self.frames as f64 / f64::from(self.rate));
                self.renderer.fill(&mut self.buf, 2);
                self.pending.extend_from_slice(&self.buf);
                self.frames += PERIOD as u64;
            }
            // Commands sent from now on are stamped with now.
            self.renderer.set_clock(seconds.max(0.0));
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
