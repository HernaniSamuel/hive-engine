//! The main thread's half: which sounds are under way, and how each is heard
//! from where the listener is.

use std::f32::consts::FRAC_PI_4;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{SyncSender, sync_channel};

use glam::{Quat, Vec3};
use hive_assets::SoundClip;

use crate::microphone::MicrophoneJack;
use crate::mixer::Mixer;
use crate::settings::{AudioSettings, Muffling};
use crate::shared::{SLOTS, Shared, Start, Targets};

/// A sound farther than this, in blocks (metres), is not heard (the plan of
/// M10a).
const MAX_DISTANCE: f32 = 48.0;

/// The distance within which a sound gets no louder as it gets closer: without
/// it the gain at the listener would be unbounded.
const NEAR_DISTANCE: f32 = 1.0;

/// The cutoff of a sound in the open: above what is heard.
const CLEAR_CUTOFF: f32 = 20_000.0;

/// The ranges `hive`'s Game API clamps to, applied here too so that no number
/// given to this crate can make the output NaN or a sound endless.
const MAX_VOLUME: f32 = 4.0;
const MIN_PITCH: f32 = 0.25;
const MAX_PITCH: f32 = 4.0;

/// The two halves of a mixer whose output has `rate` samples per second and
/// channel, the device's. A rate of 0 is taken as 1.
pub fn channel(rate: u32) -> (Voices, Mixer) {
    let rate = rate.max(1);
    let shared = Arc::new(Shared::default());
    // As many starts as slots: a queued start holds its slot, so a send fails
    // only when the mixer is gone.
    let (sender, receiver) = sync_channel(SLOTS);
    let voices = Voices {
        shared: Arc::clone(&shared),
        starts: sender,
        rate: f64::from(rate),
        sources: [Source::default(); SLOTS],
    };
    (voices, Mixer::new(shared, receiver, rate))
}

/// Where the listener is and which way it faces: the camera. A rotation of
/// zero or not finite counts as none, and a position not finite as the origin.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hearing {
    /// The position, in world space.
    pub position: Vec3,
    /// The rotation: without one the listener looks along -Z with +X to its
    /// right (ADR 0010).
    pub rotation: Quat,
}

impl Hearing {
    /// `point` of the world in the listener's axes.
    fn view(&self, point: Vec3) -> Vec3 {
        let position = if self.position.is_finite() {
            self.position
        } else {
            Vec3::ZERO
        };
        let length = self.rotation.length();
        let rotation = if length.is_finite() && length > 0.0 {
            self.rotation.normalize()
        } else {
            Quat::IDENTITY
        };
        rotation.inverse() * (point - position)
    }
}

/// What the surroundings of the listener do to sound.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RoomSound {
    /// The level of the reverb added to the sounds; 0 is none.
    pub wet: f32,
    /// The time the reverb takes to fall by 60 dB, in seconds.
    pub decay: f32,
}

/// What [`Voices`] keeps of a sound under way, to hear it again from elsewhere.
#[derive(Clone, Copy, Debug, Default)]
struct Source {
    position: Vec3,
    volume: f32,
}

/// The main thread's half of a mixer (see [`channel`]).
#[derive(Debug)]
pub struct Voices {
    shared: Arc<Shared>,
    starts: SyncSender<Start>,
    /// The output's samples per second.
    rate: f64,
    /// By slot; meaningful only for a busy one.
    sources: [Source; SLOTS],
}

impl Voices {
    /// Starts `clip` once at `position`, its samples multiplied by `volume`
    /// (0 to 4) and played `pitch` times as fast (0.25 to 4), and says whether
    /// it did. `occluded` says whether blocks muffle a position; it is asked
    /// only if the sound is played and `settings.occlusion` is on.
    ///
    /// Nothing is played beyond 48 m, when 64 sounds are under way, when the
    /// mixer is gone or when a number is not finite.
    ///
    /// The mixer shares the clip's samples. Keep a clone of the clip for as
    /// long as the mixer lives, so that it never frees one on its thread.
    #[allow(clippy::too_many_arguments)] // the plan's signature: a sound and how it is heard
    pub fn play(
        &mut self,
        clip: &SoundClip,
        position: Vec3,
        volume: f32,
        pitch: f32,
        hearing: &Hearing,
        settings: &AudioSettings,
        mut occluded: impl FnMut(Vec3) -> bool,
    ) -> bool {
        if !(position.is_finite() && volume.is_finite() && pitch.is_finite()) {
            return false;
        }
        let view = hearing.view(position);
        let distance = view.length();
        if distance.is_nan() || distance > MAX_DISTANCE {
            return false;
        }
        // Acquire: what the mixer did with the slot is over before it is
        // taken again.
        let Some((index, slot)) = self
            .shared
            .slots
            .iter()
            .enumerate()
            .find(|(_, slot)| !slot.busy.load(Ordering::Acquire))
        else {
            return false;
        };
        let source = Source {
            position,
            volume: volume.clamp(0.0, MAX_VOLUME),
        };
        let muffled = (settings.occlusion && occluded(position)).then(|| settings.muffling());
        slot.store(targets(view, source.volume, muffled));
        // The master volume too, or a sound started before the first `update`
        // would not follow the settings.
        self.shared.volume.store(settings.master_volume());
        slot.busy.store(true, Ordering::Release);
        let start = Start {
            slot: index,
            clip: clip.clone(),
            step: f64::from(pitch.clamp(MIN_PITCH, MAX_PITCH)) * f64::from(clip.rate()) / self.rate,
        };
        if self.starts.try_send(start).is_err() {
            slot.busy.store(false, Ordering::Release);
            return false;
        }
        self.sources[index] = source;
        true
    }

    /// Where to plug a microphone in; what an older one feeds is no longer
    /// heard, and its loudness is forgotten.
    pub fn microphone(&mut self) -> MicrophoneJack {
        MicrophoneJack::plug(&self.shared)
    }

    /// The highest loudness of the microphone since the last call, from 0 to
    /// 1: the RMS of 10 ms of its samples, after the gain. `None` if nothing
    /// was measured.
    pub fn take_loudness(&mut self) -> Option<f32> {
        self.shared.microphone.take_loudness()
    }

    /// Tells the mixer how every sound under way is heard now, with the volume,
    /// the reverb and the microphone's gain. Call it once a frame. `occluded` is as in
    /// [`Voices::play`], asked once for each sound under way.
    pub fn update(
        &mut self,
        hearing: &Hearing,
        settings: &AudioSettings,
        room: RoomSound,
        mut occluded: impl FnMut(Vec3) -> bool,
    ) {
        self.shared.volume.store(settings.master_volume());
        self.shared
            .wet
            .store(if settings.reverb { room.wet } else { 0.0 });
        self.shared.decay.store(room.decay);
        self.shared
            .microphone
            .set_gain(settings.microphone_gain.factor());
        for (slot, source) in self.shared.slots.iter().zip(&self.sources) {
            // A slot the mixer frees right after this gets targets nobody
            // reads: the next sound stores its own.
            if !slot.busy.load(Ordering::Acquire) {
                continue;
            }
            let muffled =
                (settings.occlusion && occluded(source.position)).then(|| settings.muffling());
            slot.store(targets(
                hearing.view(source.position),
                source.volume,
                muffled,
            ));
        }
    }

    /// How many sounds are under way, at most 64.
    pub fn playing(&self) -> usize {
        self.shared
            .slots
            .iter()
            .filter(|slot| slot.busy.load(Ordering::Acquire))
            .count()
    }
}

/// How a sound of `volume` at `view`, in the listener's axes, is heard;
/// `muffled` says how blocks muffle it, if any are in the way.
fn targets(view: Vec3, volume: f32, muffled: Option<Muffling>) -> Targets {
    let distance = view.length();
    let cutoff = muffled.map_or(CLEAR_CUTOFF, |muffling| muffling.cutoff);
    if distance.is_nan() || distance > MAX_DISTANCE {
        return Targets {
            cutoff,
            ..Targets::default()
        };
    }
    let near = distance.max(NEAR_DISTANCE);
    // Inverse distance, faded so that it reaches 0 at the farthest.
    let gain = volume * (1.0 - (distance / MAX_DISTANCE).powi(2)).max(0.0) / near;
    // Constant power: -1 is all left, 0 is both at 0.707, 1 is all right.
    let pan = (view.x / near).clamp(-1.0, 1.0);
    let (sin, cos) = ((pan + 1.0) * FRAC_PI_4).sin_cos();
    let direct = muffled.map_or(1.0, |muffling| muffling.level);
    Targets {
        left: gain * cos * direct,
        right: gain * sin * direct,
        cutoff,
        // The room still carries a sound that is behind blocks.
        send: gain,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{MicrophoneGain, Volume};

    const HERE: Hearing = Hearing {
        position: Vec3::ZERO,
        rotation: Quat::IDENTITY,
    };

    fn clip() -> SoundClip {
        SoundClip::from_pcm16(&[1000; 100], 48_000).expect("a sound")
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-6
    }

    #[test]
    fn the_targets_follow_distance_side_and_occlusion() {
        let clear = targets(Vec3::new(2.0, 0.0, 0.0), 1.0, None);
        let gain = (1.0 - (2.0_f32 / 48.0).powi(2)) / 2.0;
        assert!(close(clear.left, 0.0) && close(clear.right, gain));
        assert!(close(clear.send, gain) && close(clear.cutoff, 20_000.0));

        let defaults = Some(AudioSettings::default().muffling());
        let muffled = targets(Vec3::new(2.0, 0.0, 0.0), 1.0, defaults);
        assert!(close(muffled.right, gain * 0.4) && close(muffled.cutoff, 800.0));
        assert!(close(muffled.send, gain), "the room still carries it");

        // At the listener: in the middle, and no louder than at 1 m.
        let at_ears = targets(Vec3::ZERO, 1.0, None);
        assert!(close(at_ears.send, 1.0) && close(at_ears.left, at_ears.right));
        assert!(close(targets(Vec3::Z * 48.0, 1.0, None).send, 0.0));
        assert!(close(targets(Vec3::Z * 60.0, 1.0, None).send, 0.0));
        assert!(close(targets(Vec3::NAN, 1.0, None).left, 0.0));
    }

    #[test]
    fn update_stores_the_volume_and_the_room_and_no_wet_with_reverb_off() {
        let (mut voices, _mixer) = channel(48_000);
        let room = RoomSound {
            wet: 0.5,
            decay: 2.0,
        };
        let mut settings = AudioSettings {
            volume: Volume::Half,
            ..AudioSettings::default()
        };
        voices.update(&HERE, &settings, room, |_| false);
        assert!(close(voices.shared.volume.load(), 0.5));
        assert!(close(voices.shared.wet.load(), 0.5));
        assert!(close(voices.shared.decay.load(), 2.0));
        settings.reverb = false;
        voices.update(&HERE, &settings, room, |_| false);
        assert!(close(voices.shared.wet.load(), 0.0));
    }

    #[test]
    fn muffled_sounds_follow_the_level_and_the_cutoff() {
        let (mut voices, _mixer) = channel(48_000);
        let mut settings = AudioSettings {
            muffled_level: 0.7,
            muffled_cutoff: 3_000.0,
            ..AudioSettings::default()
        };
        let at = Vec3::new(2.0, 0.0, 0.0);
        let gain = (1.0 - (2.0_f32 / 48.0).powi(2)) / 2.0;
        assert!(voices.play(&clip(), at, 1.0, 1.0, &HERE, &settings, |_| true));
        let started = voices.shared.slots[0].load();
        assert!(close(started.right, gain * 0.7) && close(started.cutoff, 3_000.0));
        assert!(close(started.send, gain), "the room still carries it");

        settings.muffled_level = 0.1;
        settings.muffled_cutoff = 200.0;
        voices.update(&HERE, &settings, RoomSound::default(), |_| true);
        let moved = voices.shared.slots[0].load();
        assert!(close(moved.right, gain * 0.1) && close(moved.cutoff, 200.0));

        // In the open neither setting is heard.
        voices.update(&HERE, &settings, RoomSound::default(), |_| false);
        let clear = voices.shared.slots[0].load();
        assert!(close(clear.right, gain) && close(clear.cutoff, 20_000.0));
    }

    #[test]
    fn the_master_volume_is_the_players_times_the_games() {
        let (mut voices, _mixer) = channel(48_000);
        for (volume, game, master) in [
            (Volume::Half, 0.5, 0.25),
            (Volume::Half, 9.0, 0.5),
            (Volume::Full, 0.0, 0.0),
            (Volume::Off, 1.0, 0.0),
            (Volume::ThreeQuarters, f32::NAN, 0.75),
        ] {
            let settings = AudioSettings {
                volume,
                game_volume: game,
                ..AudioSettings::default()
            };
            // Before the first `update`, and then again by it.
            voices.shared.volume.store(-1.0);
            assert!(voices.play(&clip(), Vec3::ZERO, 1.0, 1.0, &HERE, &settings, |_| false));
            assert!(close(voices.shared.volume.load(), master), "{game}");
            voices.shared.volume.store(-1.0);
            voices.update(&HERE, &settings, RoomSound::default(), |_| false);
            assert!(close(voices.shared.volume.load(), master), "{game}");
        }
    }

    #[test]
    fn update_passes_the_microphones_gain_on() {
        let (mut voices, _mixer) = channel(48_000);
        let settings = AudioSettings {
            microphone_gain: MicrophoneGain::Quadruple,
            ..AudioSettings::default()
        };
        let mut feed = voices.microphone().connect(48_000);
        // The gain is 100 % before the first update.
        feed.write(&[0.1; 480]);
        assert!(close(voices.take_loudness().unwrap(), 0.1));
        voices.update(&HERE, &settings, RoomSound::default(), |_| false);
        feed.write(&[0.1; 480]);
        assert!(close(voices.take_loudness().unwrap(), 0.4));
    }

    #[test]
    fn occlusion_is_asked_only_of_sounds_under_way_and_only_when_on() {
        let (mut voices, _mixer) = channel(48_000);
        let settings = AudioSettings::default();
        let off = AudioSettings {
            occlusion: false,
            ..settings
        };
        let at = Vec3::new(3.0, 0.0, 0.0);
        assert!(voices.play(&clip(), at, 1.0, 1.0, &HERE, &off, |_| panic!("off")));
        voices.update(&HERE, &off, RoomSound::default(), |_| panic!("off"));
        let mut asked = Vec::new();
        voices.update(&HERE, &settings, RoomSound::default(), |position| {
            asked.push(position);
            true
        });
        assert_eq!(asked, [at]);
        assert!(close(voices.shared.slots[0].load().cutoff, 800.0));
    }

    #[test]
    fn a_sound_too_far_or_not_finite_takes_no_slot_and_asks_nothing() {
        let (mut voices, _mixer) = channel(48_000);
        let settings = AudioSettings::default();
        let near = Vec3::new(0.0, 0.0, -1.0);
        for (position, volume, pitch) in [
            (Vec3::new(0.0, 0.0, -48.1), 1.0, 1.0),
            (Vec3::splat(f32::MAX), 1.0, 1.0),
            (Vec3::NAN, 1.0, 1.0),
            (near, f32::INFINITY, 1.0),
            (near, 1.0, f32::NAN),
        ] {
            assert!(
                !voices.play(&clip(), position, volume, pitch, &HERE, &settings, |_| {
                    panic!("not played")
                })
            );
        }
        assert_eq!(voices.playing(), 0);
        let edge = Vec3::new(0.0, 0.0, -48.0);
        assert!(voices.play(&clip(), edge, 1.0, 1.0, &HERE, &settings, |_| false));
    }

    #[test]
    fn without_a_mixer_the_slot_is_free_again() {
        let (mut voices, mixer) = channel(48_000);
        drop(mixer);
        let settings = AudioSettings::default();
        assert!(!voices.play(&clip(), Vec3::ZERO, 1.0, 1.0, &HERE, &settings, |_| false));
        assert_eq!(voices.playing(), 0);
    }

    #[test]
    fn a_broken_camera_still_hears() {
        let broken = Hearing {
            position: Vec3::NAN,
            rotation: Quat::from_xyzw(0.0, 0.0, 0.0, 0.0),
        };
        assert_eq!(broken.view(Vec3::X), Vec3::X);
    }
}
