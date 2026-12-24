//! The microphone: the default device, giving mono samples (ADR 0029).
//!
//! [`Microphone`] captures from the system's default input, with `cpal` on
//! native and with `getUserMedia` and an `AudioWorklet` (`microphone.js`) in a
//! browser, and hands each block of samples to a function of the caller's. It
//! neither keeps nor logs a sample: where they go is the caller's, which is
//! `hive`, joining them to `hive-audio`'s mixer.
//!
//! Opening never waits for a permission, so a failure, a refusal among them,
//! shows later in [`Microphone::state`]. Dropping the microphone releases the
//! device, also while a browser is still asking the player.
//!
//! On native a default microphone that cannot be activated is opened by its id,
//! as the output is (the docs of [`audio`](crate::audio)). Such a capture does
//! not follow the default: it stays on its device, so that no other microphone
//! goes live unasked (ADR 0029). `cpal` may not say that this device went, so
//! [`Microphone::state`] checks about once a second that it is still among the
//! active ones, and fails with [`MicrophoneError::NoDevice`] if not.

use std::fmt;

/// Where an open [`Microphone`] stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MicrophoneState {
    /// Nothing comes in yet: the browser is asking the player, or is waiting
    /// for a press to run the capture.
    Opening,
    /// The capture runs.
    Open,
    /// The microphone could not be opened, or was lost. It stays so: drop it
    /// and open another.
    Failed(MicrophoneError),
}

/// Why there is no capture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MicrophoneError {
    /// There is no microphone, or it is gone.
    NoDevice,
    /// The player, the browser or the system refused the microphone.
    NotAllowed,
    /// The device takes neither `f32` nor `i16` samples.
    NoFormat,
    /// The browser offers no capture, as on a page not served securely.
    Unsupported,
    /// The device or the browser failed, with its own words.
    Device(String),
}

impl fmt::Display for MicrophoneError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoDevice => f.write_str("there is no microphone"),
            Self::NotAllowed => f.write_str("the microphone was refused"),
            Self::NoFormat => f.write_str("the microphone takes neither f32 nor i16 samples"),
            Self::Unsupported => f.write_str(
                "this browser gives no microphone here (the page must be served by https or \
                 from localhost)",
            ),
            Self::Device(message) => write!(f, "the microphone failed: {message}"),
        }
    }
}

impl std::error::Error for MicrophoneError {}

/// A capture from the default microphone. Dropping it stops the capture and
/// releases the device.
pub struct Microphone(imp::Microphone);

impl Microphone {
    /// Starts opening the system's default microphone. `make` gets its sample
    /// rate, in Hz, and gives what takes blocks of mono samples, the channels
    /// of a device with several averaged. It is called on the device's thread
    /// (the page's main thread on the web), so it should neither block nor
    /// allocate.
    ///
    /// It never waits for a permission. A failure shows in
    /// [`Microphone::state`], and `make` may then never be called. On native
    /// the call opens the device itself, which may take tens of milliseconds.
    pub fn open<F>(make: impl FnOnce(u32) -> F + 'static) -> Self
    where
        F: FnMut(&[f32]) + Send + 'static,
    {
        Self(imp::Microphone::open(make))
    }

    /// Where the capture stands now. Call it regularly: for a capture opened by
    /// its device's id, this is also where the device is checked for.
    pub fn state(&self) -> MicrophoneState {
        self.0.state()
    }

    /// Lets a browser run the capture it holds back until the player presses a
    /// key or a button: call it from each press. On native it does nothing.
    pub fn resume(&self) {
        self.0.resume();
    }
}

/// The name `microphone.js` registers its processor by.
#[cfg(any(target_arch = "wasm32", test))]
const PROCESSOR: &str = "hive-microphone";

/// The source of the processor, embedded so that a game ships no extra file.
#[cfg(any(target_arch = "wasm32", test))]
const PROCESSOR_SOURCE: &str = include_str!("microphone.js");

/// The error for what a browser throws, by the `name` of its `DOMException`
/// (the names `getUserMedia` documents).
#[cfg(any(target_arch = "wasm32", test))]
fn dom_error(name: &str, message: &str) -> MicrophoneError {
    match name {
        "NotAllowedError" | "SecurityError" => MicrophoneError::NotAllowed,
        "NotFoundError" | "OverconstrainedError" => MicrophoneError::NoDevice,
        _ => MicrophoneError::Device(format!("{name}: {message}")),
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod imp {
    //! The capture with `cpal`.

    use std::sync::{Arc, Mutex, OnceLock, PoisonError};

    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use cpal::{ErrorKind, FromSample, SampleFormat, SizedSample, SupportedStreamConfig};

    use super::{MicrophoneError, MicrophoneState};
    use crate::audio::{
        Watch, choose_config, default_host, is_listed, is_loss, is_written, or_by_id,
    };
    use crate::time::Instant;

    pub(super) struct Microphone {
        /// The running stream, held to be closed on drop, or why there is none.
        stream: Result<cpal::Stream, MicrophoneError>,
        errors: Arc<Errors>,
        /// Set for a capture opened by the device's id.
        watch: Option<Watch>,
    }

    impl Microphone {
        pub(super) fn open<F>(make: impl FnOnce(u32) -> F) -> Self
        where
            F: FnMut(&[f32]) + Send + 'static,
        {
            let errors = Arc::new(Errors::default());
            let (stream, watch) = match start(make, &errors) {
                Ok((stream, by_id)) => (Ok(stream), by_id.map(|id| Watch::new(id, Instant::now()))),
                Err(error) => (Err(error), None),
            };
            Self {
                stream,
                errors,
                watch,
            }
        }

        pub(super) fn state(&self) -> MicrophoneState {
            if let Some(watch) = &self.watch {
                check_listed(watch, &self.errors, Instant::now(), is_listed);
            }
            match (&self.stream, self.errors.lost.get()) {
                (Err(error), _) | (Ok(_), Some(error)) => MicrophoneState::Failed(error.clone()),
                (Ok(_), None) => MicrophoneState::Open,
            }
        }

        // A method as on the web, where it has work to do.
        #[allow(clippy::unused_self)]
        pub(super) fn resume(&self) {}
    }

    /// Loses the capture whose device is no longer `listed`. Without this a
    /// capture could stay open and silent: the thread of `cpal`'s stream waits
    /// for the device's event and learns of a loss only if one more arrives.
    fn check_listed<I>(
        watch: &Watch<I>,
        errors: &Errors,
        now: Instant,
        listed: impl FnOnce(&I) -> bool,
    ) {
        if errors.lost.get().is_none() && watch.gone(now, listed) {
            log::info!("microphone: the device opened is no longer there");
            // A loss the stream reported meanwhile stays.
            let _ = errors.lost.set(MicrophoneError::NoDevice);
        }
    }

    /// Opens the default input device and starts it. The id comes back too if
    /// the device was opened by it.
    fn start<F>(
        make: impl FnOnce(u32) -> F,
        errors: &Arc<Errors>,
    ) -> Result<(cpal::Stream, Option<cpal::DeviceId>), MicrophoneError>
    where
        F: FnMut(&[f32]) + Send + 'static,
    {
        let host = default_host().ok_or(MicrophoneError::NoDevice)?;
        let device = host
            .default_input_device()
            .ok_or(MicrophoneError::NoDevice)?;
        // By id, `cpal` watches no default, and the capture moves to no other
        // device.
        let (device, default, by_id) = or_by_id(
            "microphone",
            device,
            DeviceTrait::default_input_config,
            |device| device.id().ok(),
            || host.devices().ok(),
        );
        let config = match default {
            Ok(config) if is_written(config.sample_format()) => config,
            default => {
                let ranges = device.supported_input_configs()?;
                choose_config(default.ok(), ranges).ok_or(MicrophoneError::NoFormat)?
            }
        };

        let take = make(config.sample_rate());
        let stream = match config.sample_format() {
            SampleFormat::F32 => build::<f32>(&device, config, errors, take)?,
            // `choose_config` gives no other format.
            _ => build::<i16>(&device, config, errors, take)?,
        };
        stream.play()?;
        Ok((stream, by_id))
    }

    /// Builds the stream that gives `take` what the device captures.
    fn build<T>(
        device: &cpal::Device,
        config: SupportedStreamConfig,
        errors: &Arc<Errors>,
        mut take: impl FnMut(&[f32]) + Send + 'static,
    ) -> Result<cpal::Stream, MicrophoneError>
    where
        T: SizedSample,
        f32: FromSample<T>,
    {
        let channels = usize::from(config.channels());
        let errors = Arc::clone(errors);
        let mut buffer = Vec::new();
        let stream = device.build_input_stream(
            config.config(),
            move |input: &[T], _: &cpal::InputCallbackInfo| {
                give_mono(input, channels, &mut buffer, &mut take);
            },
            move |error| errors.report(&error),
            None,
        )?;
        Ok(stream)
    }

    /// Gives `take` the mean of the channels of each frame of `input`, through
    /// `buffer`. The buffer takes the size of the first call with a whole frame
    /// and never grows again: a longer input is given in several pieces, so
    /// that the device's thread allocates only once.
    fn give_mono<T>(
        input: &[T],
        channels: usize,
        buffer: &mut Vec<f32>,
        take: &mut impl FnMut(&[f32]),
    ) where
        T: Copy,
        f32: FromSample<T>,
    {
        let channels = channels.max(1);
        if buffer.is_empty() {
            buffer.resize(input.len() / channels, 0.0);
        }
        // `max(1)`: an input without a whole frame leaves the buffer empty.
        for piece in input.chunks(buffer.len().max(1) * channels) {
            let frames = piece.chunks_exact(channels);
            let mono = &mut buffer[..frames.len()];
            for (to, frame) in mono.iter_mut().zip(frames) {
                let sum: f32 = frame.iter().map(|&s| f32::from_sample_(s)).sum();
                *to = sum / channels as f32;
            }
            if !mono.is_empty() {
                take(mono);
            }
        }
    }

    /// What the device's thread tells the owner of the capture.
    #[derive(Default)]
    struct Errors {
        /// The error that ended the stream, the first one.
        lost: OnceLock<MicrophoneError>,
        /// The kinds of error that did not end it, already logged.
        logged: Mutex<Vec<ErrorKind>>,
    }

    impl Errors {
        /// Takes an error of the running stream. A loss, judged as the output's
        /// are, is kept for the owner, who says why; the rest leave the capture
        /// running and are logged the first time of each kind.
        fn report(&self, error: &cpal::Error) {
            let kind = error.kind();
            if is_loss(kind) {
                // A later loss changes nothing: the first says why.
                let _ = self.lost.set(error.clone().into());
                return;
            }
            let mut logged = self.logged.lock().unwrap_or_else(PoisonError::into_inner);
            if !logged.contains(&kind) {
                logged.push(kind);
                log::warn!("microphone: {error}");
            }
        }
    }

    impl From<cpal::Error> for MicrophoneError {
        fn from(error: cpal::Error) -> Self {
            match error.kind() {
                ErrorKind::DeviceNotAvailable | ErrorKind::HostUnavailable => Self::NoDevice,
                ErrorKind::PermissionDenied => Self::NotAllowed,
                ErrorKind::UnsupportedConfig => Self::NoFormat,
                _ => Self::Device(error.to_string()),
            }
        }
    }

    /// No test here opens a device: a gate must not record whoever runs it.
    #[cfg(test)]
    mod tests {
        use super::*;

        fn mono<T>(calls: &[&[T]], channels: usize) -> Vec<Vec<f32>>
        where
            T: Copy,
            f32: FromSample<T>,
        {
            let mut given = Vec::new();
            let mut buffer = Vec::new();
            for input in calls {
                give_mono(input, channels, &mut buffer, &mut |block: &[f32]| {
                    given.push(block.to_vec());
                });
            }
            given
        }

        #[test]
        fn the_channels_of_each_frame_are_averaged() {
            let stereo: &[f32] = &[1.0, 0.0, -0.5, -0.25, 0.5, -0.5];
            assert_eq!(mono(&[stereo], 2), [[0.5, -0.375, 0.0]]);
            let one: &[f32] = &[0.25, -1.0];
            assert_eq!(mono(&[one], 1), [[0.25, -1.0]]);
        }

        #[test]
        fn i16_samples_are_scaled_by_32768() {
            let input: &[i16] = &[16_384, i16::MIN, i16::MAX, 0];
            assert_eq!(mono(&[input], 1), [[0.5, -1.0, 32_767.0 / 32_768.0, 0.0]]);
            let stereo: &[i16] = &[16_384, 0];
            assert_eq!(mono(&[stereo], 2), [[0.25]]);
        }

        #[test]
        fn a_longer_input_is_given_in_pieces_through_the_same_buffer() {
            let mut buffer = Vec::new();
            let mut given = Vec::new();
            let mut take = |block: &[f32]| given.push(block.to_vec());

            give_mono::<f32>(&[], 2, &mut buffer, &mut take);
            give_mono(&[0.1_f32; 4], 2, &mut buffer, &mut take);
            let capacity = buffer.capacity();
            give_mono(&[0.2_f32; 10], 2, &mut buffer, &mut take);
            give_mono(&[0.3_f32; 2], 2, &mut buffer, &mut take);

            assert_eq!(buffer.capacity(), capacity);
            let lengths: Vec<usize> = given.iter().map(Vec::len).collect();
            assert_eq!(lengths, [2, 2, 2, 1, 1]);
        }

        #[test]
        fn errors_of_cpal_map_to_their_kinds() {
            let of = |kind: ErrorKind| MicrophoneError::from(cpal::Error::new(kind));
            assert_eq!(of(ErrorKind::DeviceNotAvailable), MicrophoneError::NoDevice);
            assert_eq!(of(ErrorKind::HostUnavailable), MicrophoneError::NoDevice);
            assert_eq!(of(ErrorKind::PermissionDenied), MicrophoneError::NotAllowed);
            assert_eq!(of(ErrorKind::UnsupportedConfig), MicrophoneError::NoFormat);
            let busy = cpal::Error::with_message(ErrorKind::DeviceBusy, "in use");
            assert_eq!(
                MicrophoneError::from(busy),
                MicrophoneError::Device("in use".into())
            );
        }

        #[test]
        fn a_capture_whose_device_is_no_longer_listed_is_lost() {
            let start = Instant::now();
            let watch = Watch::new(1, start);
            let errors = Errors::default();
            let second = std::time::Duration::from_secs(1);
            check_listed(&watch, &errors, start + second, |_| true);
            assert_eq!(errors.lost.get(), None);
            check_listed(&watch, &errors, start + second * 2, |_| false);
            assert_eq!(errors.lost.get(), Some(&MicrophoneError::NoDevice));
            check_listed(&watch, &errors, start + second * 3, |_| {
                panic!("a lost capture was checked")
            });
        }

        #[test]
        fn a_glitch_is_no_loss_and_the_first_loss_is_kept() {
            let errors = Errors::default();
            for kind in [
                ErrorKind::Xrun,
                ErrorKind::DeviceChanged,
                ErrorKind::RealtimeDenied,
            ] {
                errors.report(&kind.into());
            }
            assert_eq!(errors.lost.get(), None);
            errors.report(&ErrorKind::DeviceNotAvailable.into());
            errors.report(&ErrorKind::BackendError.into());
            assert_eq!(errors.lost.get(), Some(&MicrophoneError::NoDevice));
        }
    }
}

#[cfg(target_arch = "wasm32")]
mod imp {
    //! The capture with the browser's `getUserMedia` and an `AudioWorklet`,
    //! all on the page's main thread.

    use std::cell::RefCell;
    use std::rc::{Rc, Weak};

    use js_sys::{Array, Float32Array, Promise, Reflect};
    use wasm_bindgen::closure::Closure;
    use wasm_bindgen::{JsCast, JsValue};
    use wasm_bindgen_futures::{JsFuture, spawn_local};
    use web_sys::{
        AudioContext, AudioContextState, AudioWorkletNode, Blob, BlobPropertyBag, MediaStream,
        MediaStreamAudioSourceNode, MediaStreamConstraints, MediaStreamTrack,
        MediaTrackConstraints, MessageEvent, Url,
    };

    use super::{MicrophoneError, MicrophoneState, PROCESSOR, PROCESSOR_SOURCE, dom_error};

    /// The state, shared with the handlers. It is apart from [`Held`], which
    /// owns the handlers, so that they keep no cycle alive.
    type State = Rc<RefCell<MicrophoneState>>;

    pub(super) struct Microphone {
        state: State,
        held: Rc<RefCell<Held>>,
    }

    /// What the capture holds in the browser, as far as it got.
    #[derive(Default)]
    struct Held {
        /// The microphone was dropped or failed: whatever arrives after this
        /// is let go at once.
        released: bool,
        stream: Option<MediaStream>,
        context: Option<AudioContext>,
        /// Kept so that no browser collects a node that is still feeding.
        source: Option<MediaStreamAudioSourceNode>,
        node: Option<AudioWorkletNode>,
        on_ended: Option<Closure<dyn FnMut()>>,
        on_state: Option<Closure<dyn FnMut()>>,
        on_error: Option<Closure<dyn FnMut()>>,
        on_samples: Option<Closure<dyn FnMut(MessageEvent)>>,
    }

    impl Held {
        /// Stops the tracks, closes the context and clears the handlers.
        fn release(&mut self) {
            self.released = true;
            if let Some(source) = self.source.take() {
                // Fails only when nothing is connected.
                let _ = source.disconnect();
            }
            if let Some(node) = self.node.take() {
                node.set_onprocessorerror(None);
                if let Ok(port) = node.port() {
                    port.set_onmessage(None);
                    port.close();
                }
                let _ = node.disconnect();
            }
            if let Some(stream) = self.stream.take() {
                stop(&stream);
            }
            if let Some(context) = self.context.take() {
                context.set_onstatechange(None);
                // Fails only on a context already closed.
                let _ = context.close();
            }
            // The handlers are cleared above, so nothing calls these any more.
            // `on_ended` and `on_error` stay until `Held` is dropped: one of
            // them may be what is running this.
            self.on_state = None;
            self.on_samples = None;
        }
    }

    impl Microphone {
        pub(super) fn open<F>(make: impl FnOnce(u32) -> F + 'static) -> Self
        where
            F: FnMut(&[f32]) + 'static,
        {
            let state = Rc::new(RefCell::new(MicrophoneState::Opening));
            let held = Rc::new(RefCell::new(Held::default()));
            // Asked here, not in the task, so that it happens in this call.
            match ask() {
                Ok(asked) => {
                    let (state, held) = (Rc::clone(&state), Rc::clone(&held));
                    spawn_local(async move {
                        if let Err(error) = capture(asked, make, &state, &held).await {
                            fail(&state, error);
                            held.borrow_mut().release();
                        }
                    });
                }
                Err(error) => fail(&state, error),
            }
            Self { state, held }
        }

        pub(super) fn state(&self) -> MicrophoneState {
            self.state.borrow().clone()
        }

        pub(super) fn resume(&self) {
            if let Some(context) = &self.held.borrow().context {
                // The promise stays pending while the browser holds it back.
                let _ = context.resume();
            }
        }
    }

    impl Drop for Microphone {
        fn drop(&mut self) {
            self.held.borrow_mut().release();
        }
    }

    /// Asks the browser for the microphone, with its echo cancelling on and
    /// without noise suppression and automatic gain, which would change the
    /// loudness and the echo.
    fn ask() -> Result<Promise, MicrophoneError> {
        let window = web_sys::window().ok_or(MicrophoneError::Unsupported)?;
        let devices = window
            .navigator()
            .media_devices()
            .map_err(|_| MicrophoneError::Unsupported)?;
        // A page not served securely has no `mediaDevices`, which the binding
        // does not check.
        if AsRef::<JsValue>::as_ref(&devices).is_undefined() {
            return Err(MicrophoneError::Unsupported);
        }
        let audio = MediaTrackConstraints::new();
        audio.set_echo_cancellation(&JsValue::TRUE);
        audio.set_noise_suppression(&JsValue::FALSE);
        audio.set_auto_gain_control(&JsValue::FALSE);
        let constraints = MediaStreamConstraints::new();
        constraints.set_audio(audio.as_ref());
        devices
            .get_user_media_with_constraints(&constraints)
            .map_err(|error| thrown(&error))
    }

    /// Waits for the player's answer and builds the capture. Each thing is put
    /// in `held` as soon as it exists, so that a drop during a wait releases
    /// it; after each wait, a released capture goes no further.
    async fn capture<F>(
        asked: Promise,
        make: impl FnOnce(u32) -> F,
        state: &State,
        held: &Rc<RefCell<Held>>,
    ) -> Result<(), MicrophoneError>
    where
        F: FnMut(&[f32]) + 'static,
    {
        let stream: MediaStream = JsFuture::from(asked)
            .await
            .map_err(|error| thrown(&error))?
            .unchecked_into();
        if held.borrow().released {
            stop(&stream);
            return Ok(());
        }

        // The device was unplugged, or the permission taken back. `stop` does
        // not raise it.
        let on_ended = lost(state, held, "the capture ended");
        for track in tracks(&stream) {
            track.set_onended(Some(on_ended.as_ref().unchecked_ref()));
        }
        {
            let mut held = held.borrow_mut();
            held.on_ended = Some(on_ended);
            held.stream = Some(stream.clone());
        }

        let context = AudioContext::new().map_err(|error| thrown(&error))?;
        held.borrow_mut().context = Some(context.clone());
        let added = add_processor(&context).await;
        if held.borrow().released {
            return Ok(());
        }
        added.map_err(|error| thrown(&error))?;

        let source = context
            .create_media_stream_source(&stream)
            .map_err(|error| thrown(&error))?;
        let node = AudioWorkletNode::new(&context, PROCESSOR).map_err(|error| thrown(&error))?;
        let port = node.port().map_err(|error| thrown(&error))?;

        let mut take = make(context.sample_rate() as u32);
        let mut buffer = Vec::new();
        let on_samples = Closure::<dyn FnMut(MessageEvent)>::new(move |event: MessageEvent| {
            if let Ok(samples) = event.data().dyn_into::<Float32Array>() {
                buffer.resize(samples.length() as usize, 0.0);
                samples.copy_to(&mut buffer);
                take(&buffer);
            }
        });
        port.set_onmessage(Some(on_samples.as_ref().unchecked_ref()));

        let on_error = lost(state, held, "the audio worklet failed");
        node.set_onprocessorerror(Some(on_error.as_ref().unchecked_ref()));

        let (changed, watched) = (Rc::clone(state), context.clone());
        let on_state = Closure::<dyn FnMut()>::new(move || follow(&changed, &watched));
        context.set_onstatechange(Some(on_state.as_ref().unchecked_ref()));

        // Everything is held before anything else can fail.
        {
            let mut held = held.borrow_mut();
            held.source = Some(source.clone());
            held.node = Some(node.clone());
            held.on_samples = Some(on_samples);
            held.on_error = Some(on_error);
            held.on_state = Some(on_state);
        }
        source
            .connect_with_audio_node(&node)
            .map_err(|error| thrown(&error))?;
        // The node's output is silent; some browsers do not run a node that
        // leads nowhere.
        node.connect_with_audio_node(&context.destination())
            .map_err(|error| thrown(&error))?;

        let _ = context.resume();
        // A context that already runs changes no state.
        follow(state, &context);
        Ok(())
    }

    /// The handler of a capture that stops working: it fails and releases the
    /// device at once. It holds `held` weakly, since `held` owns it.
    fn lost(state: &State, held: &Rc<RefCell<Held>>, why: &'static str) -> Closure<dyn FnMut()> {
        let state = Rc::clone(state);
        let held: Weak<RefCell<Held>> = Rc::downgrade(held);
        Closure::new(move || {
            fail(&state, MicrophoneError::Device(why.into()));
            if let Some(held) = held.upgrade() {
                held.borrow_mut().release();
            }
        })
    }

    /// Loads `microphone.js` into the context's worklet, from a `Blob` URL.
    async fn add_processor(context: &AudioContext) -> Result<(), JsValue> {
        let parts = Array::of1(&PROCESSOR_SOURCE.into());
        let kind = BlobPropertyBag::new();
        kind.set_type("text/javascript");
        let blob = Blob::new_with_str_sequence_and_options(&parts, &kind)?;
        let url = Url::create_object_url_with_blob(&blob)?;
        let added = match context
            .audio_worklet()
            .and_then(|worklet| worklet.add_module(&url))
        {
            Ok(promise) => JsFuture::from(promise).await.map(drop),
            Err(error) => Err(error),
        };
        // Fails only on a malformed URL.
        let _ = Url::revoke_object_url(&url);
        added
    }

    /// `Open` while the context runs and `Opening` while it does not, so that
    /// it is never `Open` with nothing coming in. A failure stays.
    fn follow(state: &State, context: &AudioContext) {
        let mut state = state.borrow_mut();
        if !matches!(*state, MicrophoneState::Failed(_)) {
            *state = if context.state() == AudioContextState::Running {
                MicrophoneState::Open
            } else {
                MicrophoneState::Opening
            };
        }
    }

    /// Keeps the first failure.
    fn fail(state: &State, error: MicrophoneError) {
        let mut state = state.borrow_mut();
        if !matches!(*state, MicrophoneState::Failed(_)) {
            *state = MicrophoneState::Failed(error);
        }
    }

    fn tracks(stream: &MediaStream) -> impl Iterator<Item = MediaStreamTrack> {
        stream
            .get_tracks()
            .iter()
            .map(JsCast::unchecked_into::<MediaStreamTrack>)
            .collect::<Vec<_>>()
            .into_iter()
    }

    /// Releases the device: the browser's indicator goes off.
    fn stop(stream: &MediaStream) {
        for track in tracks(stream) {
            track.set_onended(None);
            track.stop();
        }
    }

    /// The error for a value the browser threw or rejected with.
    fn thrown(value: &JsValue) -> MicrophoneError {
        let text = |key: &str| {
            Reflect::get(value, &key.into())
                .ok()
                .and_then(|field| field.as_string())
                .unwrap_or_default()
        };
        dom_error(&text("name"), &text("message"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_of_a_browser_map_to_their_kinds() {
        for name in ["NotAllowedError", "SecurityError"] {
            assert_eq!(dom_error(name, ""), MicrophoneError::NotAllowed);
        }
        for name in ["NotFoundError", "OverconstrainedError"] {
            assert_eq!(dom_error(name, ""), MicrophoneError::NoDevice);
        }
        assert_eq!(
            dom_error("NotReadableError", "in use"),
            MicrophoneError::Device("NotReadableError: in use".into())
        );
    }

    /// The web part is only compiled by the gate, so what Rust and the script
    /// must agree on is checked here.
    #[test]
    fn the_script_registers_the_processor_under_the_name_asked_for() {
        let registered = format!("registerProcessor(\"{PROCESSOR}\"");
        assert!(PROCESSOR_SOURCE.contains(&registered));
    }
}
