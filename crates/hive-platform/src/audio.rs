//! The sound output: the default device, asking for samples (ADR 0028).
//!
//! `cpal` owns the device and calls back for samples, on a thread of its own on
//! native and on the page's main thread on the web. This module picks a sample
//! format, hands the callback `f32` buffers whatever the device takes, and
//! tells the caller when the device is gone. It knows nothing of sounds: what
//! fills the buffers is `hive-audio`'s mixer, joined by `hive`.

use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{
    ErrorKind, FromSample, SampleFormat, SizedSample, SupportedStreamConfig,
    SupportedStreamConfigRange,
};

use crate::time::Instant;

/// Why no sound output could be opened. A game runs in silence then.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AudioError {
    /// There is no sound host or no output device.
    NoDevice,
    /// The device takes neither `f32` nor `i16` samples.
    NoFormat,
    /// The device or the system refused, with its own words.
    Device(String),
}

impl fmt::Display for AudioError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoDevice => f.write_str("there is no sound output device"),
            Self::NoFormat => f.write_str("the sound device takes neither f32 nor i16 samples"),
            Self::Device(message) => write!(f, "the sound device failed: {message}"),
        }
    }
}

impl std::error::Error for AudioError {}

impl From<cpal::Error> for AudioError {
    fn from(error: cpal::Error) -> Self {
        Self::Device(error.to_string())
    }
}

/// An open sound output. Dropping it closes the device.
pub struct AudioOutput {
    stream: cpal::Stream,
    status: Arc<Status>,
}

impl AudioOutput {
    /// Opens the default device and starts it. `make` gets its sample rate, in
    /// Hz, and gives what fills a buffer of interleaved samples, for a number
    /// of channels. The fill is called on the device's thread (the page's main
    /// thread on the web), so it should neither block nor allocate.
    ///
    /// The device's default configuration is used if it takes `f32` or `i16`,
    /// and otherwise one it supports with either, with the default's number of
    /// channels if there is one.
    ///
    /// # Errors
    ///
    /// [`AudioError`] if there is no device, it takes no format this crate
    /// writes, or it cannot be opened or started. Some systems, Windows among
    /// them, start a stream after this has returned: a failure then is logged
    /// and shows in [`AudioOutput::is_lost`].
    pub fn open<F>(make: impl FnOnce(u32) -> F) -> Result<Self, AudioError>
    where
        F: FnMut(&mut [f32], usize) + Send + 'static,
    {
        let host = default_host().ok_or(AudioError::NoDevice)?;
        let device = host.default_output_device().ok_or(AudioError::NoDevice)?;
        let default = device.default_output_config();
        let config = match default {
            Ok(config) if is_written(config.sample_format()) => config,
            default => {
                let ranges = device.supported_output_configs()?;
                choose_config(default.ok(), ranges).ok_or(AudioError::NoFormat)?
            }
        };

        let status = Arc::new(Status::default());
        let fill = make(config.sample_rate());
        let stream = match config.sample_format() {
            SampleFormat::F32 => build(&device, config, &status, fill)?,
            // `choose_config` gives no other format.
            _ => build(&device, config, &status, i16_callback(fill))?,
        };
        stream.play()?;
        Ok(Self { stream, status })
    }

    /// Starts or pauses the output; the sounds under way wait. On the web,
    /// `true` also resumes a context that the browser suspended, so call it
    /// again from a later key or mouse press.
    ///
    /// A failure is not returned: it is logged, once per kind, and a lost
    /// device shows in [`AudioOutput::is_lost`].
    pub fn set_playing(&self, playing: bool) {
        let result = if playing {
            self.stream.play()
        } else {
            self.stream.pause()
        };
        if let Err(error) = result {
            self.status.report_call(&error);
        }
    }

    /// Whether the stream died, as when the device is unplugged, the default
    /// device changes or the system's sound service stops: the output stays
    /// silent, and the caller opens another.
    pub fn is_lost(&self) -> bool {
        self.status.lost.load(Ordering::Relaxed)
    }

    /// The longest time one call of the fill took, its conversion included,
    /// since the last call of this; zero if there was none.
    pub fn take_longest_fill(&self) -> Duration {
        self.status.take_longest()
    }
}

/// The sound system, if there is one. Not `cpal::default_host`, which panics
/// where there is none, such as a browser without Web Audio.
pub(crate) fn default_host() -> Option<cpal::Host> {
    cpal::ALL_HOSTS
        .iter()
        .find_map(|&id| cpal::host_from_id(id).ok())
}

/// What the device's threads tell the owner of the output.
#[derive(Default)]
struct Status {
    lost: AtomicBool,
    /// The longest fill since it was last taken, in nanoseconds.
    longest_nanos: AtomicU64,
    /// The kinds of error already logged.
    logged: Mutex<Vec<ErrorKind>>,
}

impl Status {
    /// Takes an error of the running stream: a loss sets the flag, and each
    /// kind is logged the first time.
    fn report(&self, error: &cpal::Error) {
        if is_loss(error.kind()) {
            self.lost.store(true, Ordering::Relaxed);
        }
        self.log_once(error);
    }

    /// Takes the error of a call that starts or pauses the stream. A device
    /// that cannot do it (many ALSA ones cannot pause) keeps playing, so that
    /// is no loss: reopening would not help.
    fn report_call(&self, error: &cpal::Error) {
        if error.kind() == ErrorKind::UnsupportedOperation {
            self.log_once(error);
        } else {
            self.report(error);
        }
    }

    fn log_once(&self, error: &cpal::Error) {
        let kind = error.kind();
        let mut logged = self.logged.lock().unwrap_or_else(PoisonError::into_inner);
        if !logged.contains(&kind) {
            logged.push(kind);
            log::warn!("sound output: {error}");
        }
    }

    fn record_fill(&self, took: Duration) {
        let nanos = u64::try_from(took.as_nanos()).unwrap_or(u64::MAX);
        self.longest_nanos.fetch_max(nanos, Ordering::Relaxed);
    }

    fn take_longest(&self) -> Duration {
        Duration::from_nanos(self.longest_nanos.swap(0, Ordering::Relaxed))
    }
}

/// Whether the stream is dead after it reports an error of this kind. All are
/// losses but these three, which leave it running: on Windows any other error
/// ends the thread that fills the stream.
pub(crate) fn is_loss(kind: ErrorKind) -> bool {
    !matches!(
        kind,
        ErrorKind::Xrun | ErrorKind::DeviceChanged | ErrorKind::RealtimeDenied
    )
}

/// Whether this module can write samples of this format.
pub(crate) fn is_written(format: SampleFormat) -> bool {
    matches!(format, SampleFormat::F32 | SampleFormat::I16)
}

/// The configuration to open: the default if its samples are `f32` or `i16`.
/// Otherwise the first of `ranges` with either that has the default's number of
/// channels, so that a stereo device does not lose its two sides, else the
/// first with either; at the default's sample rate if it can, else at 48 or
/// 44.1 kHz, else at its highest.
pub(crate) fn choose_config(
    default: Option<SupportedStreamConfig>,
    ranges: impl IntoIterator<Item = SupportedStreamConfigRange>,
) -> Option<SupportedStreamConfig> {
    if let Some(config) = default
        && is_written(config.sample_format())
    {
        return Some(config);
    }
    let channels = default.map(|config| config.channels());
    // `min_by_key` keeps the first of equals, and `false` sorts before `true`.
    let range = ranges
        .into_iter()
        .filter(|range| is_written(range.sample_format()))
        .min_by_key(|range| Some(range.channels()) != channels)?;
    default
        .and_then(|config| range.try_with_sample_rate(config.sample_rate()))
        .or_else(|| range.try_with_standard_sample_rate())
        .or_else(|| Some(range.with_max_sample_rate()))
}

/// The callback of a device that takes `i16`: the fill writes into a buffer of
/// `f32` kept between calls, which is converted.
fn i16_callback(
    mut fill: impl FnMut(&mut [f32], usize) + Send + 'static,
) -> impl FnMut(&mut [i16], usize) + Send + 'static {
    let mut buffer = Vec::new();
    move |out, channels| fill_i16(&mut fill, &mut buffer, out, channels)
}

/// Fills `out` through `buffer`. The buffer takes the size of the first call's
/// output and never grows again: a longer output is filled in several pieces of
/// whole frames, so that the device's thread allocates only once.
fn fill_i16(
    fill: &mut impl FnMut(&mut [f32], usize),
    buffer: &mut Vec<f32>,
    out: &mut [i16],
    channels: usize,
) {
    if buffer.is_empty() {
        buffer.resize(out.len(), 0.0);
    }
    // `max(1)`: an empty first call leaves the buffer empty, and there is
    // nothing to cut.
    for piece in out.chunks_mut(buffer.len().max(1)) {
        let samples = &mut buffer[..piece.len()];
        fill(samples, channels);
        to_i16(samples, piece);
    }
}

/// Converts samples within -1 to 1 to `i16`, by the 32768 that decoding
/// divides by. Beyond that range they saturate, and NaN becomes silence.
fn to_i16(samples: &[f32], out: &mut [i16]) {
    for (to, &sample) in out.iter_mut().zip(samples) {
        // `as` saturates and takes NaN to 0.
        *to = (sample * 32_768.0).round() as i16;
    }
}

/// Builds the stream that calls `fill`, timing each call.
fn build<T>(
    device: &cpal::Device,
    config: SupportedStreamConfig,
    status: &Arc<Status>,
    mut fill: impl FnMut(&mut [T], usize) + Send + 'static,
) -> Result<cpal::Stream, AudioError>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = usize::from(config.channels());
    let timing = Arc::clone(status);
    let errors = Arc::clone(status);
    let stream = device.build_output_stream(
        config.config(),
        move |out: &mut [T], _: &cpal::OutputCallbackInfo| {
            let start = Instant::now();
            fill(out, channels);
            timing.record_fill(start.elapsed());
        },
        move |error| errors.report(&error),
        None,
    )?;
    Ok(stream)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cpal::SupportedBufferSize;

    fn config(format: SampleFormat, rate: u32) -> SupportedStreamConfig {
        SupportedStreamConfig::new(2, rate, SupportedBufferSize::Unknown, format)
    }

    fn range(format: SampleFormat, min: u32, max: u32) -> SupportedStreamConfigRange {
        SupportedStreamConfigRange::new(2, min, max, SupportedBufferSize::Unknown, format)
    }

    #[test]
    fn an_f32_or_i16_default_is_taken_as_it_is() {
        for format in [SampleFormat::F32, SampleFormat::I16] {
            let default = config(format, 96_000);
            let ranges = [range(SampleFormat::F32, 8_000, 48_000)];
            assert_eq!(choose_config(Some(default), ranges), Some(default));
        }
    }

    #[test]
    fn a_range_with_the_defaults_channels_comes_before_an_earlier_one() {
        let mono = SupportedStreamConfigRange::new(
            1,
            8_000,
            48_000,
            SupportedBufferSize::Unknown,
            SampleFormat::I16,
        );
        let ranges = [
            mono,
            range(SampleFormat::I16, 8_000, 48_000),
            range(SampleFormat::F32, 8_000, 48_000),
        ];
        let chosen = choose_config(Some(config(SampleFormat::I32, 48_000)), ranges);
        assert_eq!(chosen, Some(config(SampleFormat::I16, 48_000)));
        // With none of its number of channels, the first that can be written.
        let chosen = choose_config(Some(config(SampleFormat::I32, 48_000)), [mono]);
        assert_eq!(chosen.map(|config| config.channels()), Some(1));
    }

    #[test]
    fn another_default_gives_the_first_f32_or_i16_range_at_its_rate() {
        let ranges = [
            range(SampleFormat::I32, 8_000, 192_000),
            range(SampleFormat::I16, 8_000, 192_000),
            range(SampleFormat::F32, 8_000, 192_000),
        ];
        let chosen = choose_config(Some(config(SampleFormat::I32, 96_000)), ranges);
        assert_eq!(chosen, Some(config(SampleFormat::I16, 96_000)));
    }

    #[test]
    fn a_rate_the_range_lacks_gives_a_standard_one_or_the_highest() {
        let default = Some(config(SampleFormat::I32, 192_000));
        let chosen = choose_config(default, [range(SampleFormat::F32, 8_000, 48_000)]);
        assert_eq!(chosen, Some(config(SampleFormat::F32, 48_000)));
        let chosen = choose_config(None, [range(SampleFormat::I16, 8_000, 32_000)]);
        assert_eq!(chosen, Some(config(SampleFormat::I16, 32_000)));
    }

    #[test]
    fn a_device_without_f32_or_i16_has_no_configuration() {
        let default = Some(config(SampleFormat::I32, 48_000));
        let ranges = [range(SampleFormat::I32, 8_000, 48_000)];
        assert_eq!(choose_config(default, ranges), None);
        assert_eq!(choose_config(None, []), None);
    }

    #[test]
    fn samples_become_i16_and_saturate() {
        let samples = [0.0, 0.5, -0.5, -1.0, 1.0, 3.0, -3.0, f32::NAN];
        let mut out = [1_i16; 8];
        to_i16(&samples, &mut out);
        assert_eq!(
            out,
            [
                0,
                16_384,
                -16_384,
                i16::MIN,
                i16::MAX,
                i16::MAX,
                i16::MIN,
                0
            ]
        );
    }

    #[test]
    fn i16_output_is_filled_in_whole_frames_through_a_buffer_that_grows_once() {
        let mut calls = Vec::new();
        let mut next = 0_u16;
        let mut fill = |out: &mut [f32], channels: usize| {
            calls.push((out.len(), channels));
            for sample in out {
                next += 1;
                *sample = f32::from(next) / 32_768.0;
            }
        };
        let mut buffer = Vec::new();

        let mut empty = [0_i16; 0];
        fill_i16(&mut fill, &mut buffer, &mut empty, 2);
        let mut first = [0_i16; 4];
        fill_i16(&mut fill, &mut buffer, &mut first, 2);
        let capacity = buffer.capacity();
        let mut longer = [0_i16; 10];
        fill_i16(&mut fill, &mut buffer, &mut longer, 2);
        let mut shorter = [0_i16; 2];
        fill_i16(&mut fill, &mut buffer, &mut shorter, 2);

        assert_eq!(first, [1, 2, 3, 4]);
        assert_eq!(longer, [5, 6, 7, 8, 9, 10, 11, 12, 13, 14]);
        assert_eq!(shorter, [15, 16]);
        assert_eq!(buffer.capacity(), capacity);
        assert_eq!(calls, [(4, 2), (4, 2), (4, 2), (2, 2), (2, 2)]);
    }

    #[test]
    fn every_error_but_the_three_a_stream_survives_is_a_loss() {
        for kind in [
            ErrorKind::Xrun,
            ErrorKind::DeviceChanged,
            ErrorKind::RealtimeDenied,
        ] {
            let status = Status::default();
            status.report(&kind.into());
            status.report_call(&kind.into());
            assert!(!status.lost.load(Ordering::Relaxed), "{kind:?}");
        }
        for kind in [
            ErrorKind::DeviceNotAvailable,
            ErrorKind::StreamInvalidated,
            ErrorKind::HostUnavailable,
            ErrorKind::DeviceBusy,
            ErrorKind::BackendError,
            ErrorKind::UnsupportedConfig,
            ErrorKind::UnsupportedOperation,
        ] {
            let status = Status::default();
            status.report(&kind.into());
            assert!(status.lost.load(Ordering::Relaxed), "{kind:?}");
        }
    }

    #[test]
    fn a_device_that_cannot_pause_is_not_lost() {
        let status = Status::default();
        status.report_call(&ErrorKind::UnsupportedOperation.into());
        assert!(!status.lost.load(Ordering::Relaxed));
        status.report_call(&ErrorKind::StreamInvalidated.into());
        assert!(status.lost.load(Ordering::Relaxed));
    }

    #[test]
    fn each_kind_of_error_is_logged_once() {
        let status = Status::default();
        for _ in 0..3 {
            status.report(&ErrorKind::Xrun.into());
            status.report(&ErrorKind::BackendError.into());
        }
        let logged = status.logged.lock().unwrap_or_else(PoisonError::into_inner);
        assert_eq!(*logged, [ErrorKind::Xrun, ErrorKind::BackendError]);
    }

    #[test]
    fn the_longest_fill_is_taken_once() {
        let status = Status::default();
        status.record_fill(Duration::from_micros(30));
        status.record_fill(Duration::from_micros(80));
        status.record_fill(Duration::from_micros(10));
        assert_eq!(status.take_longest(), Duration::from_micros(80));
        assert_eq!(status.take_longest(), Duration::ZERO);
    }

    /// A machine that runs the tests may or may not have a sound device; both
    /// must work, without a panic.
    #[test]
    fn opening_gives_an_output_or_an_error() {
        let opened = AudioOutput::open(|rate| {
            assert!(rate > 0);
            |out: &mut [f32], _: usize| out.fill(0.0)
        });
        match opened {
            Ok(output) => {
                output.set_playing(false);
                output.set_playing(true);
                let _ = (output.is_lost(), output.take_longest_fill());
            }
            Err(error) => assert!(!error.to_string().is_empty()),
        }
    }
}
