//! The sandbox: HIVE's test game, which runs on desktop and in the browser.
//!
//! The window is cleared to a color whose hue turns once every 10 seconds. The
//! simulation computes the hue at the tick rate and the presentation
//! interpolates it between ticks, so the color glides at any frame rate; at a
//! low tick rate (`--tick-rate 2`) the difference between the two is easy to
//! see. Space pauses and resumes the turning, and I switches interpolation
//! off and on: both are actions, applied on a tick (ADR 0004, 0005).
//!
//! `cargo run -p sandbox -- --screenshot clear` renders the scene `clear` (the
//! clear color after a fixed number of ticks) to `target/screenshots/clear.png`
//! without opening a window, and exits: how agents see what a step draws. It
//! is desktop only and takes no other argument.
//!
//! It depends only on `hive` (layer 5 of `docs/ARCHITECTURE.md`) and has no
//! `cfg` for the platform: `hive::run` and `hive::screenshot` do that work.

use std::error::Error;
use std::fmt;
use std::fs;
use std::io::Write as _;
use std::path::PathBuf;

use hive::{
    ActionId, Button, Color, Config, Frame, Game, Screenshot, Setup, SetupError, TickInput,
    TickRate,
};

/// Seconds the hue takes to turn once, at any tick rate.
const TURN_SECONDS: u32 = 10;

/// HSV saturation and value of the clear color. Chosen by eye: a color that
/// is clearly not grey, and not so bright that it hurts on a dark desktop.
const SATURATION: f32 = 0.6;
const VALUE: f32 = 0.8;

/// The actions the game declares in `init`.
#[derive(Clone, Copy, Debug)]
struct Actions {
    pause: ActionId,
    interpolate: ActionId,
}

/// The game: a hue that advances one step per tick.
#[derive(Debug)]
struct Sandbox {
    /// Ticks into the current turn, in `0..turn`.
    hue: u32,
    /// `hue` of the tick before, what the presentation interpolates from.
    previous_hue: u32,
    /// Ticks in one turn: `TURN_SECONDS` times the tick rate.
    turn: u32,
    paused: bool,
    /// Whether `present` interpolates between `previous_hue` and `hue`.
    interpolate: bool,
    /// Declared by `init`; `None` before it.
    actions: Option<Actions>,
}

impl Sandbox {
    fn new() -> Self {
        Self {
            hue: 0,
            previous_hue: 0,
            // Overwritten by `init`, which knows the tick rate; never zero, so
            // a `Sandbox` is valid before it.
            turn: TURN_SECONDS * TickRate::DEFAULT.hz(),
            paused: false,
            interpolate: true,
            actions: None,
        }
    }
}

impl Game for Sandbox {
    fn init(&mut self, setup: &mut Setup) -> Result<(), SetupError> {
        self.turn = TURN_SECONDS * setup.tick_rate().hz();
        self.actions = Some(Actions {
            pause: setup.action("sandbox:pause", Button::Space)?,
            interpolate: setup.action("sandbox:interpolate", Button::I)?,
        });
        Ok(())
    }

    fn tick(&mut self, input: &TickInput) {
        self.previous_hue = self.hue;
        if let Some(actions) = self.actions {
            if input.pressed(actions.pause) {
                self.paused = !self.paused;
            }
            if input.pressed(actions.interpolate) {
                self.interpolate = !self.interpolate;
            }
        }
        if !self.paused {
            self.hue = (self.hue + 1) % self.turn;
        }
    }

    fn present(&self, alpha: f32, frame: &mut Frame) {
        let ticks = if self.interpolate {
            // The short way round: from `turn - 1` to 0 is one step forward,
            // not a trip back through the whole turn.
            let step = (self.hue + self.turn - self.previous_hue) % self.turn;
            (self.previous_hue as f32 + step as f32 * alpha).rem_euclid(self.turn as f32)
        } else {
            self.hue as f32
        };
        frame.clear_color = hue_color(ticks / self.turn as f32);
    }
}

/// The color at `turn`, a fraction of a full turn of the hue, with the
/// sandbox's saturation and value. HSV is taken as sRGB, as color pickers do.
fn hue_color(turn: f32) -> Color {
    let sector = turn.rem_euclid(1.0) * 6.0;
    let chroma = VALUE * SATURATION;
    let second = chroma * (1.0 - (sector % 2.0 - 1.0).abs());
    let (r, g, b) = match sector as u32 {
        0 => (chroma, second, 0.0),
        1 => (second, chroma, 0.0),
        2 => (0.0, chroma, second),
        3 => (0.0, second, chroma),
        4 => (second, 0.0, chroma),
        _ => (chroma, 0.0, second),
    };
    let floor = VALUE - chroma;
    Color::from_srgb(r + floor, g + floor, b + floor)
}

/// A wrong command line.
struct UsageError(String);

impl fmt::Display for UsageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

// `main` prints a returned error with `Debug`: show the message, not a quoted
// string.
impl fmt::Debug for UsageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl Error for UsageError {}

/// The tick rate asked for on the command line (`--tick-rate <hz>`), or the
/// default. On the web there are no arguments, so it is always the default.
fn parse_tick_rate(args: impl IntoIterator<Item = String>) -> Result<TickRate, UsageError> {
    let mut rate = TickRate::DEFAULT;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if arg != "--tick-rate" {
            return Err(UsageError(format!("unknown argument {arg:?}")));
        }
        rate = args
            .next()
            .and_then(|hz| hz.parse().ok())
            .and_then(TickRate::new)
            .ok_or_else(|| {
                UsageError(format!(
                    "--tick-rate expects {} to {}",
                    TickRate::MIN_HZ,
                    TickRate::MAX_HZ
                ))
            })?;
    }
    Ok(rate)
}

/// A picture `--screenshot` can take: a fixed state of the game, so the same
/// scene is the same image on every run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scene {
    /// The clear color after `CLEAR_TICKS` ticks, nothing else.
    Clear,
}

/// Ticks of the `clear` scene, at `SCREENSHOT_HZ`. The picture is drawn with
/// `alpha` 0, so it shows the hue of the tick before the last: 25 of a turn of
/// 300, the middle of the first sector (`sector` = 0.5 in `hue_color`), whose
/// color is orange, sRGB (0.8, 0.56, 0.32). A hue in the middle of a sector
/// keeps one ulp of float error from flipping the color into the next sector.
const CLEAR_TICKS: u32 = 26;

/// Tick rate of the scenes: the default, written out so that a scene does not
/// change if the default does.
const SCREENSHOT_HZ: u32 = 30;

/// Size of a screenshot: large enough to read a panel, small enough to open
/// quickly.
const SCREENSHOT_SIZE: (u32, u32) = (1280, 720);

/// Where screenshots go, relative to the current directory (agents run from
/// the repository root). `target/` is not committed.
const SCREENSHOT_DIR: &str = "target/screenshots";

impl Scene {
    const ALL: [Self; 1] = [Self::Clear];

    /// The name on the command line and in the file name.
    fn name(self) -> &'static str {
        match self {
            Self::Clear => "clear",
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|scene| scene.name() == name)
    }

    /// The names of every scene, for messages.
    fn names() -> String {
        Self::ALL.map(Self::name).join(", ")
    }

    fn spec(self) -> Screenshot {
        let (width, height) = SCREENSHOT_SIZE;
        let tick_rate = TickRate::new(SCREENSHOT_HZ).unwrap_or(TickRate::DEFAULT);
        match self {
            Self::Clear => Screenshot {
                width,
                height,
                tick_rate,
                ticks: CLEAR_TICKS,
                debug_panel: false,
            },
        }
    }
}

/// What the command line asks for.
#[derive(Debug, PartialEq, Eq)]
enum Command {
    /// Open the window at this tick rate.
    Run(TickRate),
    /// Render a scene to a file and exit.
    Screenshot(Scene),
}

/// Reads the command line: `--tick-rate <hz>` for the window, or
/// `--screenshot <scene>` alone.
fn parse_command(args: impl IntoIterator<Item = String>) -> Result<Command, UsageError> {
    let args: Vec<String> = args.into_iter().collect();
    if !args.iter().any(|arg| arg == "--screenshot") {
        return parse_tick_rate(args).map(Command::Run);
    }
    match args.as_slice() {
        [flag, name] if flag == "--screenshot" => Scene::from_name(name)
            .map(Command::Screenshot)
            .ok_or_else(|| {
                UsageError(format!(
                    "unknown scene {name:?}; the scenes are: {}",
                    Scene::names()
                ))
            }),
        [flag] if flag == "--screenshot" => Err(UsageError(format!(
            "--screenshot expects a scene: {}",
            Scene::names()
        ))),
        _ => Err(UsageError(
            "--screenshot takes only a scene and no other argument".to_owned(),
        )),
    }
}

/// Renders `scene` and writes it to `SCREENSHOT_DIR/<scene>.png`, returning
/// the path.
fn take_screenshot(scene: Scene) -> Result<PathBuf, Box<dyn Error>> {
    let image = hive::screenshot(Sandbox::new(), &scene.spec())?;
    let png = image.to_png()?;
    fs::create_dir_all(SCREENSHOT_DIR)?;
    let path = PathBuf::from(SCREENSHOT_DIR).join(format!("{}.png", scene.name()));
    fs::write(&path, png)?;
    Ok(path)
}

fn main() -> Result<(), Box<dyn Error>> {
    match parse_command(std::env::args().skip(1))? {
        Command::Run(tick_rate) => hive::run(
            Sandbox::new(),
            Config {
                title: "HIVE sandbox".to_owned(),
                tick_rate,
            },
        )?,
        Command::Screenshot(scene) => {
            let path = take_screenshot(scene)?;
            // The result of the command, on stdout for whoever runs it (an
            // agent opens this file); `println!` is linted against.
            writeln!(std::io::stdout(), "{}", path.display())?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use hive::{Runner, Simulation};

    use super::*;

    fn runner(hz: u32) -> Runner<Sandbox> {
        Runner::new(Sandbox::new(), TickRate::new(hz).unwrap()).unwrap()
    }

    /// Presses `button` and runs the one tick that sees it.
    fn tap(runner: &mut Runner<Sandbox>, hz: u32, button: Button) {
        let tick = TickRate::new(hz).unwrap().tick_duration();
        runner.input_button(button, true, false);
        runner.input_button(button, false, false);
        assert_eq!(runner.frame(tick), 1);
    }

    fn assert_close(a: Color, b: Color) {
        assert!(
            (a.r - b.r).abs() < 1e-4 && (a.g - b.g).abs() < 1e-4 && (a.b - b.b).abs() < 1e-4,
            "{a:?} is not {b:?}"
        );
    }

    /// A simulation stepped `n` times with no input.
    fn stepped(hz: u32, n: u32) -> Simulation<Sandbox> {
        let mut sim = Simulation::new(Sandbox::new(), TickRate::new(hz).unwrap()).unwrap();
        for _ in 0..n {
            sim.step(&TickInput::default());
        }
        sim
    }

    #[test]
    fn a_turn_lasts_ten_seconds_at_any_rate() {
        assert_eq!(runner(30).simulation().game().turn, 300);
        assert_eq!(runner(2).simulation().game().turn, 20);
    }

    #[test]
    fn the_hue_advances_one_per_tick_and_wraps() {
        let sim = stepped(30, 3);
        assert_eq!((sim.game().previous_hue, sim.game().hue), (2, 3));
        let sim = stepped(30, 300);
        assert_eq!((sim.game().previous_hue, sim.game().hue), (299, 0));
    }

    #[test]
    fn space_pauses_and_resumes() {
        let mut r = runner(30);
        r.frame(TickRate::DEFAULT.tick_duration());
        assert_eq!(r.simulation().game().hue, 1);

        tap(&mut r, 30, Button::Space);
        assert!(r.simulation().game().paused);
        let held = r.simulation().game().hue;
        r.frame(TickRate::DEFAULT.tick_duration() * 3);
        assert_eq!(r.simulation().game().hue, held);

        tap(&mut r, 30, Button::Space);
        assert!(!r.simulation().game().paused);
        assert_eq!(r.simulation().game().hue, held + 1);
    }

    #[test]
    fn i_toggles_interpolation() {
        let mut r = runner(30);
        assert!(r.simulation().game().interpolate);
        tap(&mut r, 30, Button::I);
        assert!(!r.simulation().game().interpolate);
        tap(&mut r, 30, Button::I);
        assert!(r.simulation().game().interpolate);
    }

    #[test]
    fn present_goes_the_short_way_across_the_wrap() {
        let sim = stepped(30, 300);
        let mut frame = Frame::default();
        sim.present(0.5, &mut frame);
        assert_close(frame.clear_color, hue_color(299.5 / 300.0));
        // Not the long way round (149.5 of 300).
        let long_way = hue_color(149.5 / 300.0);
        assert!((frame.clear_color.r - long_way.r).abs() > 1e-2);
    }

    #[test]
    fn present_without_interpolation_uses_the_hue_alone() {
        let mut r = runner(30);
        tap(&mut r, 30, Button::I);
        // Seven ticks: a frame is cut to 250 ms, which is 7 whole ticks.
        r.frame(TickRate::DEFAULT.tick_duration() * 7);
        assert_eq!(r.simulation().game().hue, 8);
        let mut frame = Frame::default();
        r.simulation().present(0.5, &mut frame);
        assert_close(frame.clear_color, hue_color(8.0 / 300.0));
    }

    #[test]
    fn hue_color_hits_the_primaries() {
        // Full turn is red again; a third and two thirds are green and blue.
        let red = Color::from_srgb(0.8, 0.32, 0.32);
        assert_close(hue_color(0.0), red);
        assert_close(hue_color(1.0), red);
        assert_close(hue_color(1.0 / 3.0), Color::from_srgb(0.32, 0.8, 0.32));
        assert_close(hue_color(2.0 / 3.0), Color::from_srgb(0.32, 0.32, 0.8));
    }

    #[test]
    fn tick_rate_argument() {
        let args = |a: &[&str]| a.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert_eq!(parse_tick_rate(args(&[])).unwrap(), TickRate::DEFAULT);
        assert_eq!(
            parse_tick_rate(args(&["--tick-rate", "2"])).unwrap().hz(),
            2
        );
        for bad in [
            &["--tick-rate"][..],
            &["--tick-rate", "0"],
            &["--tick-rate", "241"],
            &["--tick-rate", "x"],
        ] {
            let message = parse_tick_rate(args(bad)).unwrap_err().to_string();
            assert_eq!(message, "--tick-rate expects 1 to 240");
        }
        assert!(parse_tick_rate(args(&["--bogus"])).is_err());
    }

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn command_line_picks_the_window_or_a_scene() {
        assert_eq!(
            parse_command(args(&[])).unwrap(),
            Command::Run(TickRate::DEFAULT)
        );
        assert_eq!(
            parse_command(args(&["--tick-rate", "2"])).unwrap(),
            Command::Run(TickRate::new(2).unwrap())
        );
        assert_eq!(
            parse_command(args(&["--screenshot", "clear"])).unwrap(),
            Command::Screenshot(Scene::Clear)
        );
    }

    #[test]
    fn an_unknown_or_missing_scene_names_the_scenes() {
        let message = |a: &[&str]| parse_command(args(a)).unwrap_err().to_string();
        let unknown = message(&["--screenshot", "nope"]);
        assert!(
            unknown.contains("\"nope\"") && unknown.contains("clear"),
            "{unknown}"
        );
        let missing = message(&["--screenshot"]);
        assert!(
            missing.contains("expects a scene") && missing.contains("clear"),
            "{missing}"
        );
    }

    #[test]
    fn a_screenshot_takes_no_other_argument() {
        for mixed in [
            &["--screenshot", "clear", "--tick-rate", "2"][..],
            &["--tick-rate", "2", "--screenshot", "clear"],
            &["--screenshot", "clear", "extra"],
            &["--screenshot", "--tick-rate", "2"],
        ] {
            let message = parse_command(args(mixed)).unwrap_err().to_string();
            assert!(message.contains("no other argument"), "{message}");
        }
        // Without `--screenshot`, an unknown argument is still refused.
        assert!(parse_command(args(&["clear"])).is_err());
    }

    #[test]
    fn scene_names_round_trip() {
        for scene in Scene::ALL {
            assert_eq!(Scene::from_name(scene.name()), Some(scene));
        }
        assert_eq!(Scene::from_name("Clear"), None);
    }

    /// The `clear` scene is the orange of the middle of the first hue sector.
    /// A GPU test: it renders offscreen, so it needs an adapter (ADR 0004,
    /// step 4 of the M1 plan: the software one will do).
    #[test]
    fn the_clear_scene_is_orange() {
        let spec = Scene::Clear.spec();
        let image = hive::screenshot(Sandbox::new(), &spec).unwrap();
        assert_eq!((image.width, image.height), (1280, 720));
        for (x, y) in [(0, 0), (640, 360), (1279, 719)] {
            let pixel = image.pixel(x, y);
            for (got, want) in pixel.into_iter().zip([204, 143, 82, 255]) {
                assert!(got.abs_diff(want) <= 1, "pixel ({x}, {y}) is {pixel:?}");
            }
        }
    }
}
