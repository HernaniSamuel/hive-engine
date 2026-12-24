//! What [`Audio`](super::audio::Audio) needs of the sound output and of the
//! microphone, so that its tests run it on fake ones: a gate must neither play
//! nor record. [`Platform`] is `hive-platform`'s, the only one the client uses.

use std::time::Duration;

use hive_platform::audio::{AudioError, AudioOutput};
use hive_platform::microphone::{Microphone, MicrophoneState};

/// An open sound output, as [`AudioOutput`] is. Dropping it closes it.
pub(super) trait OutputDevice {
    /// As [`AudioOutput::set_playing`].
    fn set_playing(&self, playing: bool);
    /// As [`AudioOutput::is_lost`].
    fn is_lost(&self) -> bool;
    /// As [`AudioOutput::take_longest_fill`].
    fn take_longest_fill(&self) -> Duration;
}

/// A capture, as [`Microphone`] is. Dropping it releases the device.
pub(super) trait CaptureDevice {
    /// As [`Microphone::state`].
    fn state(&self) -> MicrophoneState;
    /// As [`Microphone::resume`].
    fn resume(&self);
}

/// Where the devices come from.
pub(super) trait Devices {
    type Output: OutputDevice;
    type Capture: CaptureDevice;

    /// As [`AudioOutput::open`].
    fn open_output<F>(&mut self, make: impl FnOnce(u32) -> F) -> Result<Self::Output, AudioError>
    where
        F: FnMut(&mut [f32], usize) + Send + 'static;

    /// As [`Microphone::open`].
    fn open_microphone<F>(&mut self, make: impl FnOnce(u32) -> F + 'static) -> Self::Capture
    where
        F: FnMut(&[f32]) + Send + 'static;
}

/// The system's default devices.
#[derive(Debug, Default)]
pub(super) struct Platform;

impl Devices for Platform {
    type Output = AudioOutput;
    type Capture = Microphone;

    fn open_output<F>(&mut self, make: impl FnOnce(u32) -> F) -> Result<Self::Output, AudioError>
    where
        F: FnMut(&mut [f32], usize) + Send + 'static,
    {
        AudioOutput::open(make)
    }

    fn open_microphone<F>(&mut self, make: impl FnOnce(u32) -> F + 'static) -> Self::Capture
    where
        F: FnMut(&[f32]) + Send + 'static,
    {
        Microphone::open(make)
    }
}

impl OutputDevice for AudioOutput {
    fn set_playing(&self, playing: bool) {
        AudioOutput::set_playing(self, playing);
    }

    fn is_lost(&self) -> bool {
        AudioOutput::is_lost(self)
    }

    fn take_longest_fill(&self) -> Duration {
        AudioOutput::take_longest_fill(self)
    }
}

impl CaptureDevice for Microphone {
    fn state(&self) -> MicrophoneState {
        Microphone::state(self)
    }

    fn resume(&self) {
        Microphone::resume(self);
    }
}
