//! What the two halves of a mixer share: atomics, and the message that starts
//! a sound. Nothing here locks, so the device's thread never waits.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use hive_assets::SoundClip;

use crate::microphone::Capture;

/// How many sounds can be under way at once (the plan of M10a).
pub(crate) const SLOTS: usize = 64;

/// An `f32` that both halves reach, as its bits.
///
/// The accesses are relaxed: a set of targets read half updated lasts one
/// buffer, and the mixer's ramps hide it.
#[derive(Debug, Default)]
pub(crate) struct SharedF32(AtomicU32);

impl SharedF32 {
    pub(crate) fn store(&self, value: f32) {
        self.0.store(value.to_bits(), Ordering::Relaxed);
    }

    pub(crate) fn load(&self) -> f32 {
        f32::from_bits(self.0.load(Ordering::Relaxed))
    }
}

/// How one sound is to be heard.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Targets {
    /// The gain of the left side.
    pub(crate) left: f32,
    /// The gain of the right side.
    pub(crate) right: f32,
    /// The cutoff of the low-pass, in Hz.
    pub(crate) cutoff: f32,
    /// The gain into the reverb.
    pub(crate) send: f32,
}

/// The place of one sound under way.
#[derive(Debug, Default)]
pub(crate) struct Slot {
    /// Set by the main thread when it takes the slot, cleared by the mixer
    /// when the sound ends.
    pub(crate) busy: AtomicBool,
    left: SharedF32,
    right: SharedF32,
    cutoff: SharedF32,
    send: SharedF32,
}

impl Slot {
    pub(crate) fn store(&self, targets: Targets) {
        self.left.store(targets.left);
        self.right.store(targets.right);
        self.cutoff.store(targets.cutoff);
        self.send.store(targets.send);
    }

    pub(crate) fn load(&self) -> Targets {
        Targets {
            left: self.left.load(),
            right: self.right.load(),
            cutoff: self.cutoff.load(),
            send: self.send.load(),
        }
    }
}

/// Everything both halves see.
#[derive(Debug)]
pub(crate) struct Shared {
    pub(crate) slots: [Slot; SLOTS],
    /// The master volume.
    pub(crate) volume: SharedF32,
    /// The wet level of the reverb.
    pub(crate) wet: SharedF32,
    /// The decay time of the reverb, in seconds.
    pub(crate) decay: SharedF32,
    pub(crate) microphone: Capture,
}

impl Default for Shared {
    fn default() -> Self {
        Self {
            slots: std::array::from_fn(|_| Slot::default()),
            volume: SharedF32::default(),
            wet: SharedF32::default(),
            decay: SharedF32::default(),
            microphone: Capture::default(),
        }
    }
}

/// A sound to start in a slot taken for it.
#[derive(Debug)]
pub(crate) struct Start {
    pub(crate) slot: usize,
    pub(crate) clip: SoundClip,
    /// How many samples of the clip one sample of the output advances.
    pub(crate) step: f64,
}
