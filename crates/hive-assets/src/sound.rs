//! One sound: decoding a WAV file and checking that the engine can play it.

use std::fmt;
use std::io::Cursor;
use std::sync::Arc;

use hound::{SampleFormat, WavReader};

/// The lowest sample rate of a sound, in Hz: telephone quality.
pub const MIN_RATE: u32 = 8_000;

/// The highest sample rate of a sound, in Hz: twice the usual 48 kHz of a
/// sound device.
pub const MAX_RATE: u32 = 96_000;

/// What a 16-bit sample is divided by, so that the samples are in `-1.0..1.0`.
const FULL_SCALE: f32 = 32_768.0;

/// A sound that can be played: one channel of samples in `-1.0..1.0`, at least
/// one, and their rate, in [`MIN_RATE`]`..=`[`MAX_RATE`].
///
/// A clone shares the samples, so handing a clip to another thread copies and
/// frees nothing while the first one lives.
#[derive(Clone, Debug, PartialEq)]
pub struct SoundClip {
    samples: Arc<[f32]>,
    rate: u32,
}

impl SoundClip {
    /// Decodes the bytes of a WAV file of 16-bit PCM with one channel. Each
    /// sample is divided by 32 768.
    ///
    /// # Errors
    ///
    /// [`SoundError::Decode`] for a file that is no WAV, is cut off or uses an
    /// encoding other than PCM and IEEE float. Then, in this order:
    /// [`SoundError::Channels`], [`SoundError::Float`] and
    /// [`SoundError::Bits`] from the header, and, once the samples are read,
    /// [`SoundError::Rate`] and [`SoundError::Empty`].
    pub fn from_wav(bytes: &[u8]) -> Result<Self, SoundError> {
        let mut reader = WavReader::new(Cursor::new(bytes)).map_err(decode_error)?;
        let spec = reader.spec();
        if spec.channels != 1 {
            return Err(SoundError::Channels(spec.channels));
        }
        if spec.sample_format == SampleFormat::Float {
            return Err(SoundError::Float);
        }
        if spec.bits_per_sample != 16 {
            return Err(SoundError::Bits(spec.bits_per_sample));
        }
        // Collecting through a `Result` reserves nothing from the length the
        // header claims, so a false one cannot ask for gigabytes.
        let samples = reader
            .samples::<i16>()
            .map(|sample| sample.map(scale))
            .collect::<Result<Vec<f32>, _>>()
            .map_err(decode_error)?;
        Self::new(samples, spec.sample_rate)
    }

    /// Takes 16-bit samples of one channel at `rate` Hz, for a sound that is
    /// computed and not read from a file.
    ///
    /// # Errors
    ///
    /// In this order: [`SoundError::Rate`] for a rate outside
    /// [`MIN_RATE`]`..=`[`MAX_RATE`], and [`SoundError::Empty`] for no sample.
    pub fn from_pcm16(samples: &[i16], rate: u32) -> Result<Self, SoundError> {
        Self::new(samples.iter().copied().map(scale).collect(), rate)
    }

    /// The samples, in `-1.0..1.0`; never empty.
    pub fn samples(&self) -> &[f32] {
        &self.samples
    }

    /// The samples per second, in Hz.
    pub fn rate(&self) -> u32 {
        self.rate
    }

    /// The clip of `samples` already scaled, if the rate and the length allow.
    fn new(samples: Vec<f32>, rate: u32) -> Result<Self, SoundError> {
        if !(MIN_RATE..=MAX_RATE).contains(&rate) {
            return Err(SoundError::Rate(rate));
        }
        if samples.is_empty() {
            return Err(SoundError::Empty);
        }
        Ok(Self {
            samples: samples.into(),
            rate,
        })
    }
}

/// Why [`SoundClip`] refused what it was given.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SoundError {
    /// The bytes are not a whole, readable WAV file: the decoder's message.
    Decode(String),
    /// The file does not have one channel: how many it has.
    Channels(u16),
    /// The samples are floating point numbers, not integers.
    Float,
    /// The samples are integers of other than 16 bits: how many bits.
    Bits(u16),
    /// The sample rate, in Hz, is outside [`MIN_RATE`]`..=`[`MAX_RATE`].
    Rate(u32),
    /// The sound has no sample.
    Empty,
}

impl fmt::Display for SoundError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Decode(message) => write!(f, "not a readable WAV file: {message}"),
            Self::Channels(channels) => {
                write!(f, "the sound has {channels} channels: a sound is mono")
            }
            Self::Float => write!(f, "the samples are floating point: a sound is 16-bit PCM"),
            Self::Bits(bits) => write!(f, "the samples have {bits} bits: a sound is 16-bit PCM"),
            Self::Rate(rate) => write!(
                f,
                "the sample rate is {rate} Hz: a sound has {MIN_RATE} to {MAX_RATE} Hz"
            ),
            Self::Empty => write!(f, "the sound has no sample"),
        }
    }
}

impl std::error::Error for SoundError {}

/// A 16-bit sample as a number in `-1.0..1.0`.
fn scale(sample: i16) -> f32 {
    f32::from(sample) / FULL_SCALE
}

#[allow(clippy::needless_pass_by_value)] // the shape `map_err` wants
fn decode_error(error: hound::Error) -> SoundError {
    SoundError::Decode(error.to_string())
}

#[cfg(test)]
mod tests {
    use hound::{Sample, WavSpec, WavWriter};

    use super::*;

    /// A WAV file of `samples`, which are interleaved if there are several
    /// channels.
    fn wav_of<S: Sample + Copy>(
        channels: u16,
        sample_rate: u32,
        bits_per_sample: u16,
        sample_format: SampleFormat,
        samples: &[S],
    ) -> Vec<u8> {
        let spec = WavSpec {
            channels,
            sample_rate,
            bits_per_sample,
            sample_format,
        };
        let mut bytes = Cursor::new(Vec::new());
        let mut writer = WavWriter::new(&mut bytes, spec).expect("write the header");
        for &sample in samples {
            writer.write_sample(sample).expect("write a sample");
        }
        writer.finalize().expect("finish the file");
        bytes.into_inner()
    }

    /// A WAV file as the engine wants it, at `rate` Hz.
    fn mono16(rate: u32, samples: &[i16]) -> Vec<u8> {
        wav_of(1, rate, 16, SampleFormat::Int, samples)
    }

    #[test]
    fn samples_and_rate_come_back() {
        let written = [0, 1, -1, 16_384, i16::MAX, i16::MIN];
        let expected = [
            0.0,
            1.0 / 32_768.0,
            -1.0 / 32_768.0,
            0.5,
            32_767.0 / 32_768.0,
            -1.0,
        ];
        for rate in [MIN_RATE, 44_100, MAX_RATE] {
            let clip = SoundClip::from_wav(&mono16(rate, &written)).expect("a sound");
            assert_eq!(clip.samples(), expected);
            assert_eq!(clip.rate(), rate);
            assert_eq!(SoundClip::from_pcm16(&written, rate), Ok(clip));
        }
    }

    #[test]
    fn a_clone_shares_the_samples() {
        let clip = SoundClip::from_pcm16(&[1, 2, 3], 48_000).expect("a sound");
        assert_eq!(clip.clone().samples().as_ptr(), clip.samples().as_ptr());
    }

    #[test]
    fn more_than_one_channel_is_refused() {
        let stereo = wav_of(2, 48_000, 16, SampleFormat::Int, &[1_i16, 2]);
        assert_eq!(SoundClip::from_wav(&stereo), Err(SoundError::Channels(2)));
    }

    #[test]
    fn other_sizes_of_sample_are_refused() {
        let eight = wav_of(1, 48_000, 8, SampleFormat::Int, &[1_i8, 2]);
        assert_eq!(SoundClip::from_wav(&eight), Err(SoundError::Bits(8)));
        let twenty_four = wav_of(1, 48_000, 24, SampleFormat::Int, &[1_i32, 2]);
        assert_eq!(SoundClip::from_wav(&twenty_four), Err(SoundError::Bits(24)));
    }

    #[test]
    fn floating_point_samples_are_refused() {
        let float = wav_of(1, 48_000, 32, SampleFormat::Float, &[0.5_f32]);
        assert_eq!(SoundClip::from_wav(&float), Err(SoundError::Float));
    }

    #[test]
    fn a_rate_out_of_range_is_refused() {
        for rate in [MIN_RATE - 1, MAX_RATE + 1] {
            assert_eq!(
                SoundClip::from_wav(&mono16(rate, &[1])),
                Err(SoundError::Rate(rate))
            );
            assert_eq!(
                SoundClip::from_pcm16(&[1], rate),
                Err(SoundError::Rate(rate))
            );
        }
    }

    #[test]
    fn a_sound_of_no_samples_is_refused() {
        assert_eq!(
            SoundClip::from_wav(&mono16(48_000, &[])),
            Err(SoundError::Empty)
        );
        assert_eq!(SoundClip::from_pcm16(&[], 48_000), Err(SoundError::Empty));
    }

    #[test]
    fn an_empty_file_and_one_that_is_no_wav_are_refused() {
        for bytes in [&b""[..], b"not a sound at all"] {
            assert!(matches!(
                SoundClip::from_wav(bytes),
                Err(SoundError::Decode(_))
            ));
        }
    }

    #[test]
    fn a_file_cut_off_anywhere_is_refused() {
        let bytes = mono16(48_000, &[1, 2, 3, 4]);
        for length in 0..bytes.len() {
            assert!(
                matches!(
                    SoundClip::from_wav(&bytes[..length]),
                    Err(SoundError::Decode(_))
                ),
                "cut to {length} of {} bytes",
                bytes.len()
            );
        }
    }

    #[test]
    fn a_data_length_far_beyond_the_file_is_refused() {
        let mut bytes = mono16(48_000, &[1, 2]);
        // The data chunk's length is the four bytes before its two samples.
        let at = bytes.len() - 8;
        bytes[at..at + 4].copy_from_slice(&(u32::MAX - 1).to_le_bytes());
        assert!(matches!(
            SoundClip::from_wav(&bytes),
            Err(SoundError::Decode(_))
        ));
    }
}
