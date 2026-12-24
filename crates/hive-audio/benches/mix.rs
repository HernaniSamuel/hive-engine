//! Benchmarks of [`Mixer::render`](hive_audio::Mixer::render) (ADR 0015): run
//! them with `cargo bench -p hive-audio`.
//!
//! `mix/64_voices` is one buffer of 480 stereo frames (10 ms at 48 kHz) with
//! every slot taken, by clips of 44.1 kHz so that they are resampled, and with
//! every gain and cutoff on its way to a new target, the most work a voice
//! does, and with the reverb on, its wet level and decay on their way too. M10a asks for under 1 ms.

// The criterion macros generate undocumented public items.
#![allow(missing_docs)]
// Clippy exempts `unwrap` only inside `#[test]` functions; a benchmark may
// stop at the first error, as a test does.
#![allow(clippy::unwrap_used)]

use std::hint::black_box;

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use glam::{Quat, Vec3};
use hive_assets::SoundClip;
use hive_audio::{AudioSettings, Hearing, Mixer, RoomSound, channel};

const RATE: u32 = 48_000;
const FRAMES: usize = 480;

/// A mixer with 64 voices whose targets have just changed.
fn mixer(clip: &SoundClip) -> Mixer {
    let (mut voices, mut mixer) = channel(RATE);
    let settings = AudioSettings::default();
    let mut hearing = Hearing {
        position: Vec3::ZERO,
        rotation: Quat::IDENTITY,
    };
    for i in 0..64 {
        let position = Vec3::new(i as f32 * 0.25 - 8.0, 0.0, -4.0);
        let muffled = i % 2 == 0;
        assert!(voices.play(clip, position, 1.0, 1.0, &hearing, &settings, |_| muffled));
    }
    mixer.render(&mut [0.0; 2], 2);
    hearing.position = Vec3::new(3.0, 0.0, 0.0);
    // Clear becomes muffled and muffled clear.
    let room = RoomSound {
        wet: 0.5,
        decay: 3.0,
    };
    voices.update(&hearing, &settings, room, |position| {
        (position.x * 4.0) as i32 % 2 != 0
    });
    mixer
}

fn bench_mix(c: &mut Criterion) {
    let samples: Vec<i16> = (0..44_100_i32)
        .map(|i| (i * 737 % 20_000 - 10_000) as i16)
        .collect();
    let clip = SoundClip::from_pcm16(&samples, 44_100).unwrap();
    let mut out = [0.0; FRAMES * 2];

    let mut group = c.benchmark_group("mix");
    group.bench_function("64_voices", |b| {
        b.iter_batched_ref(
            || mixer(&clip),
            |mixer| mixer.render(black_box(&mut out), 2),
            BatchSize::SmallInput,
        );
    });
    group.finish();
}

criterion_group!(benches, bench_mix);
criterion_main!(benches);
