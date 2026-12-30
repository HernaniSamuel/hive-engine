//! The page's half of the launcher (ADR 0037): the window of a page, which
//! fetches the game's module and takes each new build of it
//! (`hive::run_served`).
//!
//! The game is not linked into the web program, so what `sandbox_game::options`
//! and the desktop's command line say by default is written out here, on
//! purpose; a test compares the two.
//!
//! The address `?benchmark` flies the recorded flight and shows its report in
//! the page instead of opening the window (`hive::benchmark_served`), over no
//! save. Only with it are these read: `heavy`, the terrain at its longest view
//! distance and most octaves, `blasts`, the flight blowing a ball of radius 100
//! every 2 s as `--benchmark blasts` does, `ticks=<n>`, the ticks flown after
//! the hold, `workers=0`, which keeps every job on the page's thread, and
//! `panel`, which shows the debug panel.
//!
//! `set=<values>`, with `benchmark` or without, is desktop's `--set`. It is read
//! as the address has it, with nothing percent-decoded: a browser leaves the
//! `%`, `:`, `,` and `=` of a query as typed, so `set=audio.volume=25%` arrives
//! whole, and an address that encodes them is refused.
//!
//! `view=<x,y,z,yaw,pitch>` is desktop's `--view`, read the same way, and only
//! without `benchmark`, whose flight moves the camera.

use std::time::Duration;

use hive::{
    Benchmark, ChunkDrawing, Config, FrustumCulling, Options, RunError, SaveName, Served, TickRate,
    Values,
};

use crate::view;

/// The module's file beside the page, as `build-module.mjs` writes it.
const MODULE: &str = "sandbox_game.wasm";

/// The build file beside it, which a published site does not have.
const BUILD_FILE: &str = "sandbox_game.build";

/// The canvas of a measured page and the longest a frame may take, those of
/// desktop's `--benchmark`.
const BENCHMARK_SIZE: (u32, u32) = (1920, 1080);
const BENCHMARK_BUDGET: Duration = Duration::from_micros(16_700);

/// The tick rate of the recorded flight and the ticks the game holds its start
/// before it flies (`sandbox_game::HOLD_TICKS`), which the page, without the
/// game linked, cannot ask for.
const FLIGHT_HZ: u32 = 30;
const HOLD_TICKS: u32 = 150;

/// The ticks flown unless `ticks=<n>` says otherwise: 10 s, so that a run takes
/// about 20 s. The whole flight is 1800.
const DEFAULT_TICKS: u32 = 300;

/// The sliders of `heavy`: their maxima.
const HEAVY_OCTAVES: &str = "8";
const HEAVY_VIEW_DISTANCE: &str = "16";

/// What the address asked to be measured.
struct Measured {
    options: Options,
    benchmark: Benchmark,
}

/// What the address asked for.
enum Asked {
    /// To be measured (`benchmark`).
    Measure(Box<Measured>),
    /// To be played: the game these options ask for, as this says.
    Play(Options, Config),
}

/// The run that the words of the address ask for, which `word` reads, with the
/// values of `set` and, if played, from the `view`.
///
/// # Errors
///
/// The message for a `set` whose text is no list of values, or for a `view`
/// that is none.
fn asked(word: impl Fn(&str) -> Option<String>) -> Result<Asked, String> {
    let values = match word("set") {
        Some(text) => text
            .parse::<Values>()
            .map_err(|error| format!("set: {error}"))?,
        None => Values::default(),
    };
    if let Some(mut measured) = measured(&word) {
        measured.benchmark.values = values;
        return Ok(Asked::Measure(Box::new(measured)));
    }
    let mut played = options();
    if let Some(text) = word("view") {
        view::check(&text).map_err(|message| format!("view: {message}"))?;
        played = played.with("view", &text);
    }
    Ok(Asked::Play(played, config(values)))
}

/// The measured run that the words of the address ask for, which `word` reads;
/// `None` without `benchmark`. A `ticks` that is not a whole number above zero
/// is the default, and only `workers=0` turns the web workers off.
fn measured(word: impl Fn(&str) -> Option<String>) -> Option<Measured> {
    word("benchmark")?;
    let ticks = word("ticks")
        .and_then(|ticks| ticks.parse().ok())
        .filter(|&ticks| ticks > 0)
        .unwrap_or(DEFAULT_TICKS);
    let mut options = options().with("opening", "benchmark");
    if word("heavy").is_some() {
        options = options
            .with("octaves", HEAVY_OCTAVES)
            .with("view_distance", HEAVY_VIEW_DISTANCE);
    }
    if word("blasts").is_some() {
        options = options.with("blasts", "on");
    }
    let benchmark = Benchmark {
        title: "HIVE sandbox benchmark".to_owned(),
        tick_rate: TickRate::new(FLIGHT_HZ).expect("`FLIGHT_HZ` is a valid tick rate"),
        size: BENCHMARK_SIZE,
        skip_ticks: HOLD_TICKS,
        ticks,
        budget: BENCHMARK_BUDGET,
        frustum_culling: FrustumCulling::On,
        chunk_drawing: ChunkDrawing::default(),
        workers: word("workers").as_deref() != Some("0"),
        panel: word("panel").is_some(),
        values: Values::default(),
    };
    Some(Measured { options, benchmark })
}

/// The terrain, as the window opens it.
fn options() -> Options {
    Options::new()
        .with("world", "terrain")
        .with("opening", "window")
}

/// The window, over the save `terrain` of the sandbox: the one desktop opens,
/// and the one a page had when the game was linked into it, with `values` set.
fn config(values: Values) -> Config {
    Config {
        title: "HIVE sandbox".to_owned(),
        tick_rate: TickRate::DEFAULT,
        save: Some(SaveName::new("sandbox", "terrain").expect("`terrain` can name a save")),
        values,
        start: "page, --world terrain".to_owned(),
        ..Config::default()
    }
}

/// Plays the game in the page, or measures it if the address asks.
///
/// # Errors
///
/// A [`RunError::Value`] for a `set` that is no list of values or a `view` that
/// is none, shown in the page; else those of [`hive::run_served`] and [`hive::benchmark_served`];
/// later failures are shown in the page.
pub(crate) fn run() -> Result<(), RunError> {
    let served = Served {
        module: MODULE.to_owned(),
        build: BUILD_FILE.to_owned(),
    };
    let asked = asked(hive::page_query).map_err(|message| {
        hive::show_fatal_error(&message);
        RunError::Value(message)
    })?;
    match asked {
        Asked::Measure(measured) => {
            hive::benchmark_served(served, measured.options, &measured.benchmark)
        }
        Asked::Play(options, config) => hive::run_served(served, options, config),
    }
}

#[cfg(test)]
mod tests {
    use hive::Runner;
    use sandbox_game::{Flight, Opening, WorldKind};

    use super::*;
    use crate::desktop::{benchmark_of, parse_window, window};

    /// The address whose query has these words, each with its value.
    fn address<'a>(words: &'a [(&str, &str)]) -> impl Fn(&str) -> Option<String> + 'a {
        |name| {
            words
                .iter()
                .find(|&&(word, _)| word == name)
                .map(|&(_, value)| value.to_owned())
        }
    }

    fn measured_at(words: &[(&str, &str)]) -> Measured {
        measured(address(words)).expect("the address asks for a benchmark")
    }

    #[test]
    fn only_the_word_benchmark_asks_for_a_measured_run() {
        assert!(measured(address(&[])).is_none());
        // The others are read only with it.
        assert!(measured(address(&[("heavy", ""), ("ticks", "5")])).is_none());
        assert!(measured(address(&[("blasts", "")])).is_none());
        assert!(measured(address(&[("benchmark", "")])).is_some());
    }

    #[test]
    fn the_ticks_are_the_number_given_or_the_default() {
        let ticks = |value| {
            measured_at(&[("benchmark", ""), ("ticks", value)])
                .benchmark
                .ticks
        };
        assert_eq!(measured_at(&[("benchmark", "")]).benchmark.ticks, 300);
        assert_eq!(ticks("1800"), 1800);
        for wrong in ["", "0", "-4", "ten", "1.5"] {
            assert_eq!(ticks(wrong), 300, "{wrong:?}");
        }
    }

    #[test]
    fn only_workers_of_zero_keeps_the_jobs_on_the_page() {
        let workers = |words: &[(&str, &str)]| measured_at(words).benchmark.workers;
        assert!(workers(&[("benchmark", "")]));
        assert!(!workers(&[("benchmark", ""), ("workers", "0")]));
        for other in ["", "1", "4", "off"] {
            assert!(
                workers(&[("benchmark", ""), ("workers", other)]),
                "{other:?}"
            );
        }
    }

    #[test]
    fn only_the_word_panel_shows_the_panel() {
        let panel = |words: &[(&str, &str)]| measured_at(words).benchmark.panel;
        assert!(!panel(&[("benchmark", "")]));
        assert!(panel(&[("benchmark", ""), ("panel", "")]));
        assert!(measured(address(&[("panel", "")])).is_none());
    }

    /// The values the address sets, in the run it asks for.
    fn set(words: &[(&str, &str)]) -> Values {
        match asked(address(words)).expect("the address is well formed") {
            Asked::Measure(measured) => measured.benchmark.values,
            Asked::Play(_, config) => config.values,
        }
    }

    #[test]
    fn set_is_read_with_and_without_benchmark() {
        // A `%` as a browser leaves it.
        let text = "sandbox:gravity=20,audio.volume=25%";
        let values: Values = text.parse().unwrap();
        assert_eq!(set(&[("set", text)]), values);
        assert_eq!(set(&[("benchmark", ""), ("set", text)]), values);
        assert_eq!(set(&[]), Values::default());
        assert_eq!(set(&[("benchmark", "")]), Values::default());
        // `set` alone plays, over the save of the window.
        let played = asked(address(&[("set", text)])).unwrap();
        assert!(matches!(
            played,
            Asked::Play(options_given, played)
                if options_given == options() && played == config(values)
        ));
    }

    #[test]
    fn a_set_that_is_no_list_of_values_is_refused_and_named() {
        for (text, want) in [
            ("", "got \"\""),
            ("render.textures", "got \"render.textures\""),
            ("a=1,a=2", "\"a\" is given twice"),
        ] {
            for words in [&[("set", text)][..], &[("benchmark", ""), ("set", text)]] {
                let Err(message) = asked(address(words)) else {
                    panic!("{words:?} was taken");
                };
                assert!(
                    message.starts_with("set: ") && message.contains(want),
                    "{words:?}: {message}"
                );
            }
        }
    }

    /// The game's options of the played run the address asks for.
    fn played(words: &[(&str, &str)]) -> Options {
        match asked(address(words)).expect("the address is well formed") {
            Asked::Play(options, _) => options,
            Asked::Measure(_) => panic!("{words:?} asks for a measured run"),
        }
    }

    #[test]
    fn view_is_read_only_without_benchmark() {
        let text = "12.5,40,-3,1.57,-0.3";
        assert_eq!(played(&[("view", text)]), options().with("view", text));
        assert_eq!(played(&[]), options());
        // A measured run flies: no view goes to it, and none is checked.
        for view in [text, "nonsense"] {
            let asked = asked(address(&[("benchmark", ""), ("view", view)]));
            let Ok(Asked::Measure(measured)) = asked else {
                panic!("{view:?} asks for no measured run");
            };
            assert_eq!(
                measured.options,
                measured_at(&[("benchmark", "")]).options,
                "{view:?}"
            );
        }
    }

    #[test]
    fn a_view_that_is_none_is_refused_and_named() {
        for text in ["", "1,2,3", "0,0,0,0,2"] {
            let Err(message) = asked(address(&[("view", text)])) else {
                panic!("{text:?} was taken");
            };
            assert!(
                message.starts_with("view: ") && message.contains(&format!("{text:?}")),
                "{message}"
            );
        }
    }

    #[test]
    fn the_pages_benchmark_is_the_desktops_with_fewer_ticks() {
        let flight = Flight::embedded();
        let desktop = benchmark_of(&flight, FrustumCulling::On, ChunkDrawing::default(), false);
        let page = measured_at(&[("benchmark", "")]).benchmark;
        assert_eq!(page.tick_rate, flight.rate());
        assert_eq!(HOLD_TICKS, sandbox_game::HOLD_TICKS);
        assert_eq!(
            page,
            Benchmark {
                ticks: DEFAULT_TICKS,
                ..desktop.clone()
            }
        );
        assert!(DEFAULT_TICKS < desktop.ticks);
    }

    #[test]
    fn a_measured_page_opens_the_benchmark_and_heavy_takes_the_sliders_to_their_maxima() {
        let as_is = measured_at(&[("benchmark", "")]).options;
        assert_eq!(
            as_is,
            sandbox_game::options(WorldKind::Terrain, Opening::Benchmark)
        );
        let heavy = measured_at(&[("benchmark", ""), ("heavy", "")]).options;
        let game = sandbox_game::create(&heavy);
        let runner = Runner::new(game, TickRate::DEFAULT).unwrap();
        for name in ["sandbox:octaves", "sandbox:view_distance"] {
            let param = runner
                .simulation()
                .params()
                .iter()
                .find(|param| param.name == name)
                .unwrap_or_else(|| panic!("no slider {name}"));
            assert_eq!(param.default.to_bits(), param.max.to_bits(), "{name}");
        }
    }

    #[test]
    fn blasts_adds_the_games_option_and_nothing_else() {
        let as_is = measured_at(&[("benchmark", "")]);
        let blasts = measured_at(&[("benchmark", ""), ("blasts", "")]);
        assert_eq!(blasts.benchmark, as_is.benchmark);
        assert_eq!(blasts.options, as_is.options.with("blasts", "on"));
    }

    #[test]
    fn the_page_opens_what_the_desktop_opens_on_the_terrain() {
        let (rate, world, save) = parse_window([]).unwrap();
        assert_eq!(world, WorldKind::Terrain);
        assert_eq!(options(), sandbox_game::options(world, Opening::Window));
        // All but what the copied text says was opened.
        assert_eq!(
            config(Values::default()),
            Config {
                start: "page, --world terrain".to_owned(),
                ..window(rate, world, save)
            }
        );
    }

    /// Desktop has no page: the launcher builds the module there.
    #[test]
    fn a_page_is_not_run_on_desktop() {
        assert!(matches!(run(), Err(RunError::Unsupported)));
    }
}
