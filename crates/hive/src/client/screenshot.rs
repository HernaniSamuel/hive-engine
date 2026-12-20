//! A game rendered to an image, with no window: [`screenshot`].
//!
//! It is the loop of [`run`](crate::run) cut down to what a picture needs: a
//! [`Runner`], an exact number of ticks, one `present`, and an offscreen
//! render read back to the CPU. Agents and the sandbox's `--screenshot` use it
//! to see what a step draws. Desktop only: reading pixels back blocks the
//! thread, which the web does not allow.

use std::error::Error;
use std::fmt;
use std::io;

use hive_diagnostics::Metrics;
use hive_platform::IS_WEB;
use hive_platform::window::block_on;
use hive_render::{Offscreen, RenderError};

use crate::{Frame, Game, Runner, SetupError, TickRate};

/// What [`screenshot`] renders: the picture's size and how far the game runs
/// before it is taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Screenshot {
    /// Width in pixels; at least 1 and at most the device's texture limit.
    pub width: u32,
    /// Height in pixels; same limits as `width`.
    pub height: u32,
    /// The simulation's ticks per second, as in [`Config`](crate::Config).
    pub tick_rate: TickRate,
    /// How many ticks the game runs before the picture: exactly this many, at
    /// any tick rate. The picture is drawn with `alpha` 0, so `present` shows
    /// the state of the last tick.
    pub ticks: u32,
    /// Draw the debug panel over the picture. Not used yet: the panel arrives
    /// in a later step, and until then this is ignored.
    pub debug_panel: bool,
}

/// A rendered picture: `width * height` pixels, RGBA, 8 bits per channel,
/// sRGB encoded, rows from top to bottom.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// `width * height * 4` bytes, with no padding between rows.
    pub rgba: Vec<u8>,
}

impl Image {
    /// The pixel at column `x`, row `y` (row 0 is the top), as `[r, g, b, a]`.
    ///
    /// # Panics
    ///
    /// If `x` or `y` is outside the image.
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        assert!(
            x < self.width && y < self.height,
            "pixel ({x}, {y}) is outside a {}x{} image",
            self.width,
            self.height
        );
        let at = (y as usize * self.width as usize + x as usize) * 4;
        [
            self.rgba[at],
            self.rgba[at + 1],
            self.rgba[at + 2],
            self.rgba[at + 3],
        ]
    }

    /// The image as the bytes of a PNG file (8-bit RGBA).
    ///
    /// # Errors
    ///
    /// The encoder's error as an [`io::Error`]; with the output in memory and
    /// a buffer that matches the size, it does not happen in practice.
    pub fn to_png(&self) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, self.width, self.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(&self.rgba)?;
        writer.finish()?;
        Ok(bytes)
    }
}

/// Why [`screenshot`] failed.
#[derive(Debug)]
pub enum ScreenshotError {
    /// The game's `init` was refused ([`SetupError`]).
    Setup(SetupError),
    /// The GPU could not be set up, was lost, or could not be read back.
    Render(RenderError),
    /// A side of the picture is zero or over what the device can draw.
    Size {
        /// The width asked for.
        width: u32,
        /// The height asked for.
        height: u32,
        /// The largest side the device allows.
        max: u32,
    },
    /// This platform cannot take screenshots (the web): nothing was rendered.
    Unsupported,
}

impl fmt::Display for ScreenshotError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Setup(e) => write!(f, "the game could not start: {e}"),
            Self::Render(e) => write!(f, "the renderer failed: {e}"),
            Self::Size { width, height, max } => write!(
                f,
                "a {width}x{height} screenshot is not possible: each side must be 1 to {max}"
            ),
            Self::Unsupported => write!(f, "screenshots are not supported on the web"),
        }
    }
}

impl Error for ScreenshotError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Setup(e) => Some(e),
            Self::Render(e) => Some(e),
            Self::Size { .. } | Self::Unsupported => None,
        }
    }
}

impl From<RenderError> for ScreenshotError {
    fn from(error: RenderError) -> Self {
        match error {
            RenderError::Size { width, height, max } => Self::Size { width, height, max },
            other => Self::Render(other),
        }
    }
}

/// Runs `game` for `spec.ticks` ticks and renders how it then looks to an
/// image, with no window.
///
/// The ticks come from [`Runner::step`], not from a clock, so the count is
/// exact at any tick rate (a clock clamps a frame to 250 ms, which is shorter
/// than a tick below 4 Hz). The game is presented with `alpha` 0, and its
/// clear color is what the picture shows, drawn by the same code as the
/// window's frame.
///
/// Native only: it blocks until the GPU is done.
///
/// # Errors
///
/// [`ScreenshotError::Unsupported`] on the web, before anything is
/// rendered; [`ScreenshotError::Setup`] if the game's `init` fails;
/// [`ScreenshotError::Size`] for a zero side or one over the device's limit;
/// [`ScreenshotError::Render`] when there is no adapter (not even a software
/// one), the device is refused or lost, or the pixels cannot be read.
pub fn screenshot<G: Game>(game: G, spec: &Screenshot) -> Result<Image, ScreenshotError> {
    if IS_WEB {
        return Err(ScreenshotError::Unsupported);
    }
    let mut runner = Runner::new(game, spec.tick_rate).map_err(ScreenshotError::Setup)?;
    // The device comes before the ticks, so a bad size fails at once.
    let mut offscreen =
        block_on(Offscreen::new(spec.width, spec.height)).ok_or(ScreenshotError::Unsupported)??;

    for _ in 0..spec.ticks {
        runner.step();
    }
    let mut frame = Frame::default();
    runner.present(&mut frame);
    let color = frame.clear_color;
    // The frame's timings have no reader yet; the debug panel shows them.
    let mut metrics = Metrics::new();
    offscreen.render([color.r, color.g, color.b], None, &mut metrics)?;
    let rgba = block_on(offscreen.read_rgba8()).ok_or(ScreenshotError::Unsupported)??;
    Ok(Image {
        width: spec.width,
        height: spec.height,
        rgba,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Color, TickInput};

    /// Clears to a grey that grows by 10 sRGB levels per tick, so the picture
    /// says how many ticks ran and with which alpha it was presented.
    #[derive(Debug, Default)]
    struct Ticker {
        ticks: u32,
    }

    impl Game for Ticker {
        fn init(&mut self, _setup: &mut crate::Setup) -> Result<(), SetupError> {
            Ok(())
        }

        fn tick(&mut self, _input: &TickInput) {
            self.ticks += 1;
        }

        fn present(&self, alpha: f32, frame: &mut Frame) {
            assert!(alpha.to_bits() == 0.0_f32.to_bits(), "alpha is {alpha}");
            let level = f32::from(u8::try_from(self.ticks * 10).unwrap()) / 255.0;
            frame.clear_color = Color::from_srgb(level, level, 0.0);
        }
    }

    struct Failing;

    impl Game for Failing {
        fn init(&mut self, setup: &mut crate::Setup) -> Result<(), SetupError> {
            setup.action("test:a", crate::Button::Space)?;
            setup.action("test:a", crate::Button::Enter)?;
            Ok(())
        }

        fn tick(&mut self, _input: &TickInput) {}

        fn present(&self, _alpha: f32, _frame: &mut Frame) {}
    }

    /// Held for the whole of a screenshot in a test, device creation included.
    /// Many wgpu devices created at once intermittently deadlock in the
    /// graphics stack on some machines (found in `hive-render`'s tests, cause
    /// unknown), so these tests take turns: an empirical guard, as there.
    static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn shoot<G: Game>(game: G, spec: &Screenshot) -> Result<Image, ScreenshotError> {
        let _turn = ONE_AT_A_TIME
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        screenshot(game, spec)
    }

    fn spec(ticks: u32, hz: u32) -> Screenshot {
        Screenshot {
            width: 5,
            height: 3,
            tick_rate: TickRate::new(hz).unwrap(),
            ticks,
            debug_panel: false,
        }
    }

    #[test]
    fn the_color_is_the_one_after_exactly_the_ticks_asked_at_any_rate() {
        // 1 Hz is the case a clock-driven loop gets wrong: a tick is longer
        // than the 250 ms a frame is clamped to.
        for hz in [1, 30, 240] {
            let image = shoot(Ticker::default(), &spec(7, hz)).unwrap();
            assert_eq!((image.width, image.height), (5, 3));
            assert_eq!(image.rgba.len(), 5 * 3 * 4);
            for (x, y) in [(0, 0), (4, 2), (2, 1)] {
                let [r, g, b, a] = image.pixel(x, y);
                assert!(
                    r.abs_diff(70) <= 1 && g.abs_diff(70) <= 1,
                    "{hz} Hz: {r} {g}"
                );
                assert_eq!((b, a), (0, 255), "{hz} Hz");
            }
        }
    }

    #[test]
    fn zero_ticks_show_the_game_as_it_starts() {
        let image = shoot(Ticker::default(), &spec(0, 30)).unwrap();
        assert_eq!(image.pixel(0, 0), [0, 0, 0, 255]);
    }

    #[test]
    fn a_zero_side_is_a_size_error() {
        for (width, height) in [(0, 3), (5, 0), (0, 0)] {
            let spec = Screenshot {
                width,
                height,
                ..spec(1, 30)
            };
            match shoot(Ticker::default(), &spec) {
                Err(ScreenshotError::Size {
                    width: w,
                    height: h,
                    max,
                }) => {
                    assert_eq!((w, h), (width, height));
                    assert!(max > 0);
                }
                other => panic!("{width}x{height}: expected Size, got {other:?}"),
            }
        }
    }

    #[test]
    fn a_side_over_the_device_limit_is_a_size_error() {
        let spec = Screenshot {
            width: u32::MAX,
            ..spec(1, 30)
        };
        assert!(matches!(
            shoot(Ticker::default(), &spec),
            Err(ScreenshotError::Size { .. })
        ));
    }

    #[test]
    fn a_refused_init_is_a_setup_error() {
        assert!(matches!(
            shoot(Failing, &spec(1, 30)),
            Err(ScreenshotError::Setup(SetupError::DuplicateName(_)))
        ));
    }

    #[test]
    fn pixel_reads_row_major_from_the_top() {
        let image = Image {
            width: 2,
            height: 2,
            rgba: (0..16).collect(),
        };
        assert_eq!(image.pixel(0, 0), [0, 1, 2, 3]);
        assert_eq!(image.pixel(1, 0), [4, 5, 6, 7]);
        assert_eq!(image.pixel(0, 1), [8, 9, 10, 11]);
        assert_eq!(image.pixel(1, 1), [12, 13, 14, 15]);
    }

    #[test]
    #[should_panic(expected = "outside a 2x2 image")]
    fn pixel_outside_the_image_panics() {
        let image = Image {
            width: 2,
            height: 2,
            rgba: vec![0; 16],
        };
        let _ = image.pixel(2, 0);
    }

    #[test]
    fn to_png_decodes_back_to_the_same_size_and_pixels() {
        // Distinct values in every byte, so a swapped channel or row shows.
        let (width, height) = (7_u32, 5_u32);
        let rgba: Vec<u8> = (0..width * height * 4)
            .map(|i| (i * 7 % 251) as u8)
            .collect();
        let image = Image {
            width,
            height,
            rgba,
        };
        let bytes = image.to_png().unwrap();

        let mut reader = png::Decoder::new(io::Cursor::new(bytes))
            .read_info()
            .unwrap();
        let mut decoded = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut decoded).unwrap();
        assert_eq!((info.width, info.height), (width, height));
        assert_eq!(info.color_type, png::ColorType::Rgba);
        assert_eq!(info.bit_depth, png::BitDepth::Eight);
        assert_eq!(&decoded[..info.buffer_size()], &image.rgba[..]);
    }
}
