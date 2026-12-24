//! The sound output: the default device, asking for samples (ADR 0028).
//!
//! `cpal` owns the device and calls back for samples, on a thread of its own on
//! native and on the page's main thread on the web. This module picks a sample
//! format, hands the callback `f32` buffers whatever the device takes, and
//! tells the caller when the device is gone. It knows nothing of sounds: what
//! fills the buffers is `hive-audio`'s mixer, joined by `hive`.
//!
//! The default device is opened as `cpal` gives it, which follows the system's
//! default. When that cannot be activated, the same endpoint is opened by its id
//! from the host's list, and this module watches the default itself. That works
//! around <https://github.com/RustAudio/cpal/issues/1402>: on Windows, `cpal`'s
//! own device notifications can leave its default device impossible to activate
//! for the rest of the process, as after headphones are unplugged.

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

/// How often a stream opened by a device's id is checked: whether the default
/// output is still that device, and whether the microphone is still there. Both
/// are asked on the main thread, only for such a stream. Over 1000 queries each
/// (Windows 10, release build, 5 devices), the default output's id took 1.9 ms
/// on average and 4.1 ms at worst, and finding an id among the active devices
/// 1.1 ms and 1.5 ms. Once a second the two are 0.3 % of the thread's time and
/// at most a third of one frame at 60 Hz, and a change is seen within that
/// second.
const CHECK_EVERY: Duration = Duration::from_secs(1);

/// An open sound output. Dropping it closes the device.
pub struct AudioOutput {
    stream: cpal::Stream,
    status: Arc<Status>,
    /// Set for a stream opened by the device's id, on which `cpal` does not
    /// report that the default moved.
    follow: Option<Watch>,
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
    /// A default device that cannot be activated is opened by its id instead
    /// (see the module's docs).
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
        let (device, default, by_id) = or_by_id(
            "sound output",
            device,
            DeviceTrait::default_output_config,
            |device| device.id().ok(),
            || host.devices().ok(),
        );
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
        let follow = by_id.map(|id| Watch::new(id, Instant::now()));
        Ok(Self {
            stream,
            status,
            follow,
        })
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
    ///
    /// For an output opened by its id, this is also where the default device is
    /// asked for, about once a second: call it regularly.
    pub fn is_lost(&self) -> bool {
        if let Some(follow) = &self.follow
            && !self.status.lost.load(Ordering::Relaxed)
            && follow.gone(Instant::now(), |opened| {
                default_output_id().as_ref() == Some(opened)
            })
        {
            log::info!("sound output: the default device is no longer the one opened");
            self.status.lost.store(true, Ordering::Relaxed);
        }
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

/// The device to open for the `default` one, with its default configuration:
/// `default` itself if `config` gives one, and otherwise the device of `listed`
/// with the same id, whose id is then returned too. `config` is asked of no other
/// device, since asking may activate it. When that fails as well,
/// `default` and its error are what comes back. `what` names the stream in the
/// log.
///
/// The second way is for <https://github.com/RustAudio/cpal/issues/1402> (see
/// the module's docs); it can go when that is fixed.
pub(crate) fn or_by_id<D, C, E: fmt::Display, I: PartialEq, L: IntoIterator<Item = D>>(
    what: &str,
    default: D,
    config: impl Fn(&D) -> Result<C, E>,
    id: impl Fn(&D) -> Option<I>,
    listed: impl FnOnce() -> Option<L>,
) -> (D, Result<C, E>, Option<I>) {
    let error = match config(&default) {
        Ok(config) => return (default, Ok(config), None),
        Err(error) => error,
    };
    if let Some(wanted) = id(&default)
        && let Some(all) = listed()
        && let Some((device, config)) = all
            .into_iter()
            .filter(|device| id(device).as_ref() == Some(&wanted))
            .find_map(|device| config(&device).ok().map(|config| (device, config)))
    {
        log::info!("{what}: opening the default device by its id, since: {error}");
        return (device, Ok(config), Some(wanted));
    }
    (default, Err(error), None)
}

/// The id of the system's default output at this moment.
fn default_output_id() -> Option<cpal::DeviceId> {
    default_host()?.default_output_device()?.id().ok()
}

/// Whether the device of this id is among the active ones. Listing them
/// activates none, unlike `cpal`'s lists of one direction. Native only: the
/// web's microphone is not `cpal`'s.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn is_listed(id: &cpal::DeviceId) -> bool {
    default_host()
        .and_then(|host| host.devices().ok())
        .is_some_and(|mut all| all.any(|device| device.id().is_ok_and(|other| other == *id)))
}

/// Checks on the device a stream was opened on by its id, at most once every
/// [`CHECK_EVERY`]: `cpal` watches nothing for such a stream.
pub(crate) struct Watch<I = cpal::DeviceId> {
    opened: I,
    /// When the device was last checked. A `Mutex` keeps the owner as shareable
    /// as its stream.
    checked: Mutex<Instant>,
}

impl<I> Watch<I> {
    pub(crate) fn new(opened: I, now: Instant) -> Self {
        Self {
            opened,
            checked: Mutex::new(now),
        }
    }

    /// Whether `holds` is false of the opened device. It is asked only when
    /// [`CHECK_EVERY`] has passed since it last was; in between the answer is no.
    pub(crate) fn gone(&self, now: Instant, holds: impl FnOnce(&I) -> bool) -> bool {
        let mut checked = self.checked.lock().unwrap_or_else(PoisonError::into_inner);
        if now.duration_since(*checked) < CHECK_EVERY {
            return false;
        }
        *checked = now;
        !holds(&self.opened)
    }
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

    /// A device for [`or_by_id`]: its id, and whether it can be activated.
    type Fake = (u8, bool);

    fn pick(default: Fake, listed: &[Fake]) -> (Fake, Result<u8, &'static str>, Option<u8>) {
        or_by_id(
            "test",
            default,
            |&(id, works)| works.then_some(id).ok_or("cannot be activated"),
            |&(id, _)| Some(id),
            || Some(listed.to_vec()),
        )
    }

    #[test]
    fn a_default_that_can_be_activated_is_opened_without_listing_the_devices() {
        let picked = or_by_id(
            "test",
            1,
            |&id| Ok::<_, &str>(id),
            |&id| Some(id),
            || -> Option<[u8; 0]> { panic!("the devices were listed") },
        );
        assert_eq!(picked, (1, Ok(1), None));
    }

    #[test]
    fn a_default_that_cannot_be_activated_is_opened_by_its_id() {
        let picked = pick((2, false), &[(1, true), (2, true)]);
        assert_eq!(picked, ((2, true), Ok(2), Some(2)));
    }

    #[test]
    fn with_no_working_device_of_its_id_the_defaults_error_is_kept() {
        for listed in [&[][..], &[(1, true)], &[(2, false)]] {
            let picked = pick((2, false), listed);
            assert_eq!(picked, ((2, false), Err("cannot be activated"), None));
        }
    }

    /// The fallback and the listing on the machine's own devices: the default is
    /// made to fail once. No stream is opened.
    #[cfg(windows)]
    #[test]
    fn the_default_output_is_found_in_the_list_by_its_id() {
        let Some(host) = default_host() else { return };
        let Some(device) = host.default_output_device() else {
            return;
        };
        let wanted = device.id().ok();
        let failed = std::cell::Cell::new(false);
        let (_, config, by_id) = or_by_id(
            "test",
            device,
            |device| {
                if failed.replace(true) {
                    device.default_output_config()
                } else {
                    Err(cpal::Error::new(ErrorKind::BackendError))
                }
            },
            |device| device.id().ok(),
            || host.devices().ok(),
        );
        assert!(config.is_ok(), "{config:?}");
        assert_eq!(by_id, wanted);
        assert!(by_id.is_some_and(|id| is_listed(&id)));
    }

    #[test]
    fn the_opened_device_is_checked_once_an_interval() {
        let start = Instant::now();
        let watch = Watch::new(1, start);
        let soon = start + CHECK_EVERY / 2;
        assert!(!watch.gone(soon, |_| panic!("checked too soon")));
        let later = start + CHECK_EVERY;
        assert!(!watch.gone(later, |&opened| opened == 1));
        assert!(!watch.gone(later + CHECK_EVERY / 2, |_| panic!("checked too soon")));
        assert!(watch.gone(later + CHECK_EVERY, |&opened| opened == 2));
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
