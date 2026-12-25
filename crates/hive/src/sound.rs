//! The sounds a game asked for that nobody has taken yet (ADR 0027). Nothing
//! here plays or decodes anything, so a headless build has all of it.

use hive_api::{PlayError, SoundPlay};

/// The most requests that wait to be taken. A server that never takes them
/// must not grow (ADR 0027), and it is far above the 64 sounds that can be
/// heard at once.
const MAX_REQUESTS: usize = 256;

/// The highest [`SoundPlay::volume`]: four times the file.
const MAX_VOLUME: f32 = 4.0;

/// The range of [`SoundPlay::pitch`]: two octaves down to two up.
const MIN_PITCH: f32 = 0.25;
const MAX_PITCH: f32 = 4.0;

/// The requests of a world that nobody has taken yet.
#[derive(Debug, Default)]
pub(crate) struct SoundRequests {
    /// How many sounds the game declared: the ids below it are valid.
    declared: usize,
    waiting: Vec<SoundPlay>,
}

impl SoundRequests {
    /// No request yet, for a game that declared `declared` sounds.
    pub(crate) fn new(declared: usize) -> Self {
        Self {
            declared,
            waiting: Vec::new(),
        }
    }

    /// Checks `play`, clamps it and keeps it, unless [`MAX_REQUESTS`] wait
    /// already: that drops it, which is no error.
    pub(crate) fn push(&mut self, play: &SoundPlay) -> Result<(), PlayError> {
        if play.sound.index() >= self.declared {
            return Err(PlayError::UnknownSound(play.sound));
        }
        if !(play.position.is_finite() && play.volume.is_finite() && play.pitch.is_finite()) {
            return Err(PlayError::NotFinite);
        }
        if self.waiting.len() < MAX_REQUESTS {
            self.waiting.push(SoundPlay {
                volume: play.volume.clamp(0.0, MAX_VOLUME),
                pitch: play.pitch.clamp(MIN_PITCH, MAX_PITCH),
                ..*play
            });
        }
        Ok(())
    }

    /// Moves the waiting requests to the end of `out`, oldest first.
    pub(crate) fn take(&mut self, out: &mut Vec<SoundPlay>) {
        out.append(&mut self.waiting);
    }
}

#[cfg(test)]
mod tests {
    use glam::Vec3;
    use hive_api::SoundId;

    use super::*;

    fn play(sound: u16) -> SoundPlay {
        SoundPlay {
            sound: SoundId::new(sound),
            position: Vec3::new(1.0, 2.0, 3.0),
            volume: 1.0,
            pitch: 1.0,
        }
    }

    fn taken(requests: &mut SoundRequests) -> Vec<SoundPlay> {
        let mut out = Vec::new();
        requests.take(&mut out);
        out
    }

    #[test]
    fn an_id_past_the_declared_sounds_is_unknown() {
        let mut requests = SoundRequests::new(2);
        assert_eq!(requests.push(&play(1)), Ok(()));
        assert_eq!(
            requests.push(&play(2)),
            Err(PlayError::UnknownSound(SoundId::new(2)))
        );
        assert_eq!(taken(&mut requests), [play(1)]);
        assert_eq!(
            SoundRequests::default().push(&play(0)),
            Err(PlayError::UnknownSound(SoundId::new(0)))
        );
    }

    #[test]
    fn a_number_that_is_not_finite_is_refused() {
        let mut requests = SoundRequests::new(1);
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let mut x = play(0);
            x.position.x = bad;
            let mut y = play(0);
            y.position.y = bad;
            let mut z = play(0);
            z.position.z = bad;
            let volume = SoundPlay {
                volume: bad,
                ..play(0)
            };
            let pitch = SoundPlay {
                pitch: bad,
                ..play(0)
            };
            for request in [x, y, z, volume, pitch] {
                assert_eq!(
                    requests.push(&request),
                    Err(PlayError::NotFinite),
                    "{request:?}"
                );
            }
        }
        assert_eq!(taken(&mut requests), []);
    }

    #[test]
    fn volume_and_pitch_are_clamped() {
        let mut requests = SoundRequests::new(1);
        for (volume, pitch) in [(-1.0, 0.0), (0.0, 0.25), (4.0, 4.0), (9.0, 100.0)] {
            requests
                .push(&SoundPlay {
                    volume,
                    pitch,
                    ..play(0)
                })
                .unwrap();
        }
        let got: Vec<(f32, f32)> = taken(&mut requests)
            .iter()
            .map(|p| (p.volume, p.pitch))
            .collect();
        assert_eq!(got, [(0.0, 0.25), (0.0, 0.25), (4.0, 4.0), (4.0, 4.0)]);
    }

    #[test]
    fn the_257th_request_is_dropped_until_they_are_taken() {
        let mut requests = SoundRequests::new(1);
        let numbered = |i: u16| SoundPlay {
            position: Vec3::new(f32::from(i), 0.0, 0.0),
            ..play(0)
        };
        for i in 0..257 {
            assert_eq!(requests.push(&numbered(i)), Ok(()));
        }
        // A full list still says what is wrong with a request.
        assert_eq!(
            requests.push(&play(1)),
            Err(PlayError::UnknownSound(SoundId::new(1)))
        );
        let got = taken(&mut requests);
        assert_eq!(got.len(), 256);
        assert_eq!(got.first(), Some(&numbered(0)));
        assert_eq!(got.last(), Some(&numbered(255)));
        requests.push(&numbered(300)).unwrap();
        assert_eq!(taken(&mut requests), [numbered(300)]);
    }
}
