//! Renders the mixer and measures what comes out, through the public API.

// Silence, copied channels and sizes of buffer are compared exactly on purpose.
#![allow(clippy::float_cmp)]

use std::f32::consts::{PI, TAU};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use glam::{Quat, Vec3};
use hive_assets::SoundClip;
use hive_audio::{AudioSettings, Hearing, Mixer, RoomSound, Voices, Volume, channel};

const RATE: u32 = 48_000;

/// The listener at the origin, looking along -Z.
const HERE: Hearing = Hearing {
    position: Vec3::ZERO,
    rotation: Quat::IDENTITY,
};

/// One metre ahead.
const AHEAD: Vec3 = Vec3::new(0.0, 0.0, -1.0);

/// `seconds` of a sine of `frequency` Hz at half of full scale, sampled at
/// `rate` Hz.
fn sine(frequency: f32, rate: u32, seconds: f32) -> SoundClip {
    let length = (rate as f32 * seconds) as usize;
    let samples: Vec<i16> = (0..length)
        // Half a sample off, so that no sample is exactly 0.
        .map(|i| (i as f32 + 0.5) * frequency / rate as f32)
        .map(|turns| ((TAU * turns).sin() * 16_384.0) as i16)
        .collect();
    SoundClip::from_pcm16(&samples, rate).expect("a sound")
}

/// A constant: whatever changes in the output is the mixer's doing.
fn constant(value: i16, samples: usize) -> SoundClip {
    SoundClip::from_pcm16(&vec![value; samples], RATE).expect("a sound")
}

fn play(voices: &mut Voices, clip: &SoundClip, position: Vec3, volume: f32, pitch: f32) -> bool {
    let settings = AudioSettings::default();
    voices.play(clip, position, volume, pitch, &HERE, &settings, |_| false)
}

fn render(mixer: &mut Mixer, frames: usize, channels: usize) -> Vec<f32> {
    // Not zero, so that a sample left unwritten shows.
    let mut out = vec![9.0; frames * channels];
    mixer.render(&mut out, channels);
    out
}

/// The left and right samples of `frames` stereo frames.
fn stereo(mixer: &mut Mixer, frames: usize) -> (Vec<f32>, Vec<f32>) {
    let out = render(mixer, frames, 2);
    (
        out.iter().step_by(2).copied().collect(),
        out.iter().skip(1).step_by(2).copied().collect(),
    )
}

fn rms(samples: &[f32]) -> f32 {
    (samples.iter().map(|x| x * x).sum::<f32>() / samples.len() as f32).sqrt()
}

fn peak(samples: &[f32]) -> f32 {
    samples.iter().fold(0.0, |peak, x| peak.max(x.abs()))
}

/// The largest difference between neighbouring samples.
fn largest_step(samples: &[f32]) -> f32 {
    samples
        .windows(2)
        .fold(0.0, |step, pair| step.max((pair[1] - pair[0]).abs()))
}

/// The frequency of a sine at [`RATE`], from how often it crosses 0 upwards.
fn frequency(samples: &[f32]) -> f32 {
    let crossings: Vec<usize> = (1..samples.len())
        .filter(|&i| samples[i - 1] < 0.0 && samples[i] >= 0.0)
        .collect();
    let (first, last) = (crossings[0], crossings[crossings.len() - 1]);
    (crossings.len() - 1) as f32 * RATE as f32 / (last - first) as f32
}

/// How many samples there are up to the last that is not 0.
fn sounding(samples: &[f32]) -> usize {
    samples.iter().rposition(|&x| x != 0.0).map_or(0, |i| i + 1)
}

/// Left and right of one sound of a 500 Hz sine at `position`.
fn heard(position: Vec3, hearing: &Hearing) -> (f32, f32) {
    let (mut voices, mut mixer) = channel(RATE);
    let clip = sine(500.0, RATE, 0.1);
    let settings = AudioSettings::default();
    assert!(voices.play(&clip, position, 1.0, 1.0, hearing, &settings, |_| false));
    let (left, right) = stereo(&mut mixer, 4800);
    (rms(&left), rms(&right))
}

#[test]
fn a_sound_on_the_right_is_louder_on_the_right() {
    let at = Vec3::new(3.0, 0.0, -1.0);
    let (left, right) = heard(at, &HERE);
    assert!(right > 3.0 * left, "{left} {right}");
    let turned_around = Hearing {
        rotation: Quat::from_rotation_y(PI),
        ..HERE
    };
    let (left, right) = heard(at, &turned_around);
    assert!(left > 3.0 * right, "{left} {right}");
}

#[test]
fn a_sound_ahead_or_behind_is_centred() {
    for z in [-5.0, 5.0] {
        let (left, right) = heard(Vec3::new(0.0, 0.0, z), &HERE);
        assert!(left > 0.01);
        assert!((left - right).abs() < 1e-6, "{left} {right}");
    }
}

#[test]
fn twice_as_far_is_half_as_loud() {
    let (near, _) = heard(AHEAD, &HERE);
    let (far, _) = heard(AHEAD * 2.0, &HERE);
    assert!((far / near - 0.5).abs() < 0.025, "{near} {far}");
}

#[test]
fn a_muffled_sound_loses_more_at_5_khz_than_at_200_hz() {
    let level = |frequency, muffled: bool| {
        let (mut voices, mut mixer) = channel(RATE);
        let clip = sine(frequency, RATE, 0.1);
        let settings = AudioSettings::default();
        assert!(voices.play(&clip, AHEAD, 1.0, 1.0, &HERE, &settings, |_| muffled));
        rms(&stereo(&mut mixer, 4800).0)
    };
    let kept_low = level(200.0, true) / level(200.0, false);
    let kept_high = level(5000.0, true) / level(5000.0, false);
    // 0.4 of the gain, and then what an 800 Hz low-pass lets through.
    assert!((0.35..0.41).contains(&kept_low), "{kept_low}");
    assert!(kept_high < 0.1, "{kept_high}");
}

#[test]
fn a_playing_sound_becomes_muffled_and_clear_again() {
    // The level of a 5 kHz sine that starts `muffled` or not and, after 10 ms,
    // is updated to `then`: measured after 100 ms more, ten time constants.
    let level = |muffled: bool, then: bool| {
        let (mut voices, mut mixer) = channel(RATE);
        let clip = sine(5000.0, RATE, 0.2);
        let settings = AudioSettings::default();
        assert!(voices.play(&clip, AHEAD, 1.0, 1.0, &HERE, &settings, |_| muffled));
        stereo(&mut mixer, 480);
        voices.update(&HERE, &settings, RoomSound::default(), |_| then);
        stereo(&mut mixer, 4800);
        rms(&stereo(&mut mixer, 2400).0)
    };
    let (clear, muffled) = (level(false, false), level(true, true));
    assert!(muffled < 0.1 * clear, "{muffled} {clear}");
    let got = level(false, true);
    assert!((got / muffled - 1.0).abs() < 0.01, "{got}, not {muffled}");
    let got = level(true, false);
    assert!((got / clear - 1.0).abs() < 0.01, "{got}, not {clear}");
}

#[test]
fn a_sound_that_starts_occluded_has_no_bright_first_block() {
    let first_block = |muffled: bool| {
        let (mut voices, mut mixer) = channel(RATE);
        let clip = sine(5000.0, RATE, 0.1);
        let settings = AudioSettings::default();
        assert!(voices.play(&clip, AHEAD, 1.0, 1.0, &HERE, &settings, |_| muffled));
        peak(&stereo(&mut mixer, 128).0)
    };
    // A low-pass starting from silence overshoots what it settles to, but
    // never comes near the clear sound: one that began open, or at the gain of
    // a clear sound, and ramped there would give over 0.3 of it.
    let (occluded, clear) = (first_block(true), first_block(false));
    assert!(occluded < 0.15 * clear, "{occluded} {clear}");
}

#[test]
fn pitch_2_ends_in_half_the_time_and_doubles_the_frequency() {
    let clip = sine(500.0, RATE, 0.1);
    for (pitch, frames, expected) in [(1.0, 4800, 500.0), (2.0, 2400, 1000.0)] {
        let (mut voices, mut mixer) = channel(RATE);
        assert!(play(&mut voices, &clip, AHEAD, 1.0, pitch));
        let (left, _) = stereo(&mut mixer, 6000);
        assert_eq!(sounding(&left), frames, "pitch {pitch}");
        let got = frequency(&left[..frames]);
        assert!((got - expected).abs() < 5.0, "pitch {pitch}: {got} Hz");
    }
}

#[test]
fn a_clip_of_another_rate_keeps_its_frequency_and_length() {
    for rate in [8_000, 22_050, 44_100, 96_000] {
        let (mut voices, mut mixer) = channel(RATE);
        assert!(play(&mut voices, &sine(500.0, rate, 0.1), AHEAD, 1.0, 1.0));
        let (left, _) = stereo(&mut mixer, 6000);
        assert!(sounding(&left).abs_diff(4800) <= 6, "{rate} Hz");
        let got = frequency(&left[..sounding(&left)]);
        assert!((got - 500.0).abs() < 5.0, "{rate} Hz: {got} Hz");
    }
}

#[test]
fn a_slot_is_free_again_after_its_sound() {
    let (mut voices, mut mixer) = channel(RATE);
    let clip = constant(1000, 100);
    for _ in 0..3 {
        for _ in 0..64 {
            assert!(play(&mut voices, &clip, AHEAD, 1.0, 1.0));
        }
        render(&mut mixer, 99, 2);
        assert_eq!(voices.playing(), 64);
        render(&mut mixer, 1, 2);
        assert_eq!(voices.playing(), 0);
    }
}

#[test]
fn the_65th_sound_is_not_played() {
    let (mut voices, mut mixer) = channel(RATE);
    let clip = constant(16_000, 100);
    for _ in 0..64 {
        assert!(play(&mut voices, &clip, AHEAD, 0.0, 1.0));
    }
    assert!(!play(&mut voices, &clip, AHEAD, 1.0, 1.0));
    assert_eq!(voices.playing(), 64);
    assert!(peak(&render(&mut mixer, 100, 2)) == 0.0);
}

#[test]
fn a_jump_in_a_target_makes_no_step_above_a_10_ms_ramp() {
    // Each change is of the whole of a gain of about 0.35, or of the volume.
    let change = |hearing: Hearing, settings: AudioSettings, muffled: bool| {
        let (mut voices, mut mixer) = channel(RATE);
        let clip = constant(16_384, RATE as usize);
        assert!(play(&mut voices, &clip, AHEAD, 1.0, 1.0));
        let before = stereo(&mut mixer, 1000).0;
        voices.update(&hearing, &settings, RoomSound::default(), |_| muffled);
        let after = stereo(&mut mixer, 9600).0;
        let mut all = before[500..].to_vec();
        all.extend(after);
        all
    };
    let settings = AudioSettings::default();
    let level = 0.5 * std::f32::consts::FRAC_1_SQRT_2;
    // The most a ramp of 480 samples moves in one, with room for rounding.
    let allowed = level / 480.0 * 1.01;

    // Turned to the left: the sound goes wholly to the right.
    let turned = Hearing {
        rotation: Quat::from_rotation_y(PI / 2.0),
        ..HERE
    };
    let silent = AudioSettings {
        volume: Volume::Off,
        ..settings
    };
    for (samples, end) in [
        (change(turned, settings, false), 0.0),
        (change(HERE, silent, false), 0.0),
        (change(HERE, settings, true), 0.4 * level),
    ] {
        assert!((samples[0] - level).abs() < 0.01, "{}", samples[0]);
        let last = samples[samples.len() - 1];
        assert!((last - end).abs() < 0.001, "ends at {last}, not {end}");
        assert!(
            largest_step(&samples) <= allowed,
            "{}",
            largest_step(&samples)
        );
        // Still on the way after 5 ms.
        assert!((samples[500 + 240] - end).abs() > 0.3 * (level - end));
    }
}

#[test]
fn a_volume_of_off_is_silent_from_the_first_sample() {
    let (mut voices, mut mixer) = channel(RATE);
    let off = AudioSettings {
        volume: Volume::Off,
        ..AudioSettings::default()
    };
    assert!(
        voices.play(&constant(16_000, 100), AHEAD, 1.0, 1.0, &HERE, &off, |_| {
            false
        })
    );
    assert!(peak(&render(&mut mixer, 100, 2)) == 0.0);
}

#[test]
fn output_stays_within_one_with_64_loud_voices() {
    for value in [i16::MAX, i16::MIN] {
        let (mut voices, mut mixer) = channel(RATE);
        let clip = constant(value, 1000);
        for _ in 0..64 {
            assert!(play(&mut voices, &clip, Vec3::ZERO, 4.0, 1.0));
        }
        for channels in [1, 2] {
            let out = render(&mut mixer, 400, channels);
            assert!(out.iter().all(|x| x.abs() <= 1.0));
            assert!(peak(&out) > 0.99);
        }
    }
}

#[test]
fn one_two_and_six_channels() {
    let output = |channels| {
        let (mut voices, mut mixer) = channel(RATE);
        let at = Vec3::new(2.0, 0.0, -1.0);
        assert!(play(&mut voices, &sine(500.0, RATE, 0.01), at, 1.0, 1.0));
        render(&mut mixer, 600, channels)
    };
    let two = output(2);
    for (frame, mono) in two.chunks_exact(2).zip(output(1)) {
        assert!((mono - 0.5 * (frame[0] + frame[1])).abs() < 1e-6);
    }
    for (frame, six) in two.chunks_exact(2).zip(output(6).chunks_exact(6)) {
        assert_eq!(&six[..2], frame);
        assert_eq!(&six[2..], [0.0; 4]);
    }
    assert!(peak(&two) > 0.01);
}

#[test]
fn any_size_of_buffer_gives_the_same_samples() {
    let output = |sizes: &[usize]| {
        let (mut voices, mut mixer) = channel(RATE);
        assert!(play(
            &mut voices,
            &sine(300.0, 44_100, 0.02),
            AHEAD,
            1.0,
            1.3
        ));
        sizes
            .iter()
            .flat_map(|&frames| render(&mut mixer, frames, 2))
            .collect::<Vec<f32>>()
    };
    assert_eq!(output(&[1000]), output(&[1, 127, 128, 129, 0, 615]));
}

#[test]
fn an_incomplete_frame_and_no_channel_get_silence() {
    let (mut voices, mut mixer) = channel(RATE);
    assert!(play(&mut voices, &constant(16_000, 100), AHEAD, 1.0, 1.0));
    let mut out = [9.0; 7];
    mixer.render(&mut out, 0);
    assert_eq!(out, [0.0; 7]);
    mixer.render(&mut out, 2);
    assert!(out[5] > 0.0);
    assert!(out[6] == 0.0);
}

/// A closed room that rings for a second.
const ROOM: RoomSound = RoomSound {
    wet: 0.5,
    decay: 1.0,
};

/// A 10 ms sound ahead, in [`ROOM`] with `settings`, rendered past its end.
fn after_a_sound(settings: AudioSettings, muffled: bool) -> (Voices, Mixer) {
    let (mut voices, mut mixer) = channel(RATE);
    voices.update(&HERE, &settings, ROOM, |_| false);
    let clip = sine(500.0, RATE, 0.01);
    assert!(voices.play(&clip, AHEAD, 1.0, 1.0, &HERE, &settings, |_| muffled));
    stereo(&mut mixer, 960);
    assert_eq!(voices.playing(), 0);
    (voices, mixer)
}

#[test]
fn a_sound_in_a_room_echoes_on_both_sides_after_it_ends() {
    let (_voices, mut mixer) = after_a_sound(AudioSettings::default(), false);
    let (left, right) = stereo(&mut mixer, 4800);
    assert!(
        rms(&left) > 1e-3 && rms(&right) > 1e-3,
        "{} {}",
        rms(&left),
        rms(&right)
    );
    // And fades to exact silence: 300 dB at 60 a second.
    for _ in 0..9 {
        stereo(&mut mixer, RATE as usize);
    }
    assert!(peak(&render(&mut mixer, 4800, 2)) == 0.0);
}

#[test]
fn with_reverb_off_there_is_no_echo() {
    let off = AudioSettings {
        reverb: false,
        ..AudioSettings::default()
    };
    let (_voices, mut mixer) = after_a_sound(off, false);
    assert!(peak(&render(&mut mixer, 9600, 2)) == 0.0);
}

#[test]
fn the_room_carries_a_muffled_sound_as_it_does_a_clear_one() {
    let tail = |muffled| {
        let (_voices, mut mixer) = after_a_sound(AudioSettings::default(), muffled);
        render(&mut mixer, 4800, 2)
    };
    assert_eq!(tail(true), tail(false));
}

#[test]
fn the_volume_ramps_while_only_the_echoes_sound() {
    let off = AudioSettings {
        volume: Volume::Off,
        ..AudioSettings::default()
    };
    // Two renders alike, but for the volume of one going off 30 ms in, when
    // the sound is over and only the lines are heard.
    let tail = |then: AudioSettings| {
        let (mut voices, mut mixer) = after_a_sound(AudioSettings::default(), false);
        stereo(&mut mixer, 480);
        voices.update(&HERE, &then, ROOM, |_| false);
        stereo(&mut mixer, 9600).0
    };
    let (unchanged, faded) = (tail(AudioSettings::default()), tail(off));
    // The volume leaves 1 along its ramp, of 480 samples, instead of jumping.
    assert!(peak(&unchanged[..240]) > 1e-3);
    for (i, (faded, unchanged)) in faded[..240].iter().zip(&unchanged).enumerate() {
        let expected = unchanged * (-((i + 1) as f32) / 480.0).exp();
        assert!((faded - expected).abs() <= 1e-5, "{i}: {faded} {expected}");
    }
    assert!(peak(&faded[4800..]) == 0.0);
}

#[test]
fn the_send_of_a_playing_sound_follows_the_listener() {
    // The echoes left of a 500 ms sound when the listener is at `then` from
    // 2 ms into it: by its end what was sent at first has faded by 30 dB.
    let tail = |then: Hearing| {
        let (mut voices, mut mixer) = channel(RATE);
        let settings = AudioSettings::default();
        voices.update(&HERE, &settings, ROOM, |_| false);
        assert!(play(&mut voices, &sine(500.0, RATE, 0.5), AHEAD, 1.0, 1.0));
        stereo(&mut mixer, 96);
        voices.update(&then, &settings, ROOM, |_| false);
        stereo(&mut mixer, 24_480);
        assert_eq!(voices.playing(), 0);
        rms(&stereo(&mut mixer, 4800).0)
    };
    let far = Hearing {
        position: Vec3::new(0.0, 0.0, 39.0),
        ..HERE
    };
    let (stayed, left) = (tail(HERE), tail(far));
    assert!(left < 0.1 * stayed, "{left} {stayed}");
}

#[test]
fn a_longer_decay_time_rings_longer() {
    // The level of the echoes of a 10 ms sound, one second after it.
    let late = |decay: f32| {
        let (mut voices, mut mixer) = channel(RATE);
        let settings = AudioSettings::default();
        voices.update(&HERE, &settings, RoomSound { decay, ..ROOM }, |_| false);
        assert!(play(&mut voices, &sine(500.0, RATE, 0.01), AHEAD, 1.0, 1.0));
        stereo(&mut mixer, RATE as usize);
        rms(&stereo(&mut mixer, 4800).0)
    };
    let (short, long) = (late(0.3), late(3.0));
    assert!(long > 1e-4 && long > 100.0 * short, "{long} {short}");
}

/// A voice of 10 ms blocks at 44.1 kHz, echoed for a second in `room`: the
/// loudest sample of each side.
fn voice_in(settings: AudioSettings, room: RoomSound) -> (f32, f32) {
    let (mut voices, mut mixer) = channel(RATE);
    let mut feed = voices.microphone().connect(44_100);
    voices.update(&HERE, &settings, room, |_| false);
    let (mut left, mut right) = (0.0_f32, 0.0_f32);
    for block in 0..100 {
        let samples: Vec<f32> = (block * 441..(block + 1) * 441)
            .map(|i| 0.5 * (TAU * 440.0 * i as f32 / 44_100.0).sin())
            .collect();
        feed.write(&samples);
        let (l, r) = stereo(&mut mixer, 480);
        (left, right) = (left.max(peak(&l)), right.max(peak(&r)));
    }
    (left, right)
}

#[test]
fn a_voice_is_heard_only_as_the_echo_of_a_wet_room() {
    let wet = RoomSound {
        wet: 0.5,
        decay: 1.0,
    };
    let settings = AudioSettings::default();
    let (left, right) = voice_in(settings, wet);
    assert!(left > 0.05 && right > 0.05, "{left} {right}");

    let dry = RoomSound { wet: 0.0, ..wet };
    assert_eq!(voice_in(settings, dry), (0.0, 0.0));
    let off = AudioSettings {
        reverb: false,
        ..settings
    };
    assert_eq!(voice_in(off, wet), (0.0, 0.0));
}

#[test]
fn the_voice_is_not_heard_before_its_first_echo() {
    let (mut voices, mut mixer) = channel(RATE);
    let mut feed = voices.microphone().connect(RATE);
    let room = RoomSound {
        wet: 1.0,
        decay: 1.0,
    };
    voices.update(&HERE, &AudioSettings::default(), room, |_| false);
    // The mixer sees the jack, then enough to start on.
    stereo(&mut mixer, 480);
    for _ in 0..10 {
        feed.write(&[0.5; 480]);
    }
    // The shortest line of the reverb is 1031 samples: nothing is direct.
    let (left, right) = stereo(&mut mixer, 1000);
    assert_eq!((peak(&left), peak(&right)), (0.0, 0.0));
    let (left, _) = stereo(&mut mixer, 1000);
    assert!(peak(&left) > 0.0);
}

#[test]
fn a_feed_on_another_thread_is_echoed() {
    let (mut voices, mut mixer) = channel(RATE);
    let jack = voices.microphone();
    let room = RoomSound {
        wet: 1.0,
        decay: 1.0,
    };
    voices.update(&HERE, &AudioSettings::default(), room, |_| false);
    let stop = Arc::new(AtomicBool::new(false));
    let capture = thread::spawn({
        let stop = Arc::clone(&stop);
        move || {
            let mut feed = jack.connect(RATE);
            while !stop.load(Ordering::Relaxed) {
                feed.write(&[0.5; 480]);
                thread::yield_now();
            }
        }
    });
    let mut loudest = 0.0_f32;
    let started = Instant::now();
    // Until heard, however the two are scheduled, then a while more.
    while loudest == 0.0 && started.elapsed() < Duration::from_secs(10) {
        loudest = loudest.max(peak(&stereo(&mut mixer, 480).0));
        thread::yield_now();
    }
    for _ in 0..200 {
        let (left, right) = stereo(&mut mixer, 480);
        loudest = loudest.max(peak(&left)).max(peak(&right));
    }
    stop.store(true, Ordering::Relaxed);
    capture.join().expect("the capture");
    assert!(loudest > 0.0 && loudest <= 1.0, "{loudest}");
    assert!((voices.take_loudness().expect("measured") - 0.5).abs() < 1e-4);
}
