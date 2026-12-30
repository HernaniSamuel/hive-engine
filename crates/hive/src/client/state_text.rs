//! The state of the debug panel as text, which its button `copy state` puts on
//! the clipboard (the M18c plan): the build, what was opened, the tick, the
//! view, the values and the metrics, so that what was seen can be said and
//! repeated. The `values` lines go behind `--set` ([`super::values`], ADR 0047)
//! and the `view` line behind the sandbox's `--view`.
//!
//! [`text`] is a function of plain data ([`Report`]): it reads no clock, no
//! window and no setting.

use std::fmt::Write as _;

use hive_render::RenderSettings;

use super::edits::OtherSet;
use super::readings::{NO_NUMBER, Readings, value_text};
use super::values::{State, Value};
use crate::math::EulerRot;
use crate::{Camera, Tick, TickRate};

/// The one value written even at its default, which depends on the build's
/// profile (ADR 0047), so that neither `values` line is ever empty.
const ALWAYS: &str = "render.chunk_borders";

/// What [`text`] writes.
#[derive(Clone, Copy, Debug)]
pub(super) struct Report<'a> {
    /// Whether the build has `debug_assertions`.
    pub(super) debug: bool,
    /// Whether it runs in a page.
    pub(super) web: bool,
    /// The window's size in physical pixels.
    pub(super) size: (u32, u32),
    /// The physical pixels of a point of the panel.
    pub(super) scale: f32,
    /// What the launcher says it opened; empty for no line.
    pub(super) start: &'a str,
    /// The next tick, as the panel shows it: frozen with it.
    pub(super) tick: Tick,
    /// The simulation's rate.
    pub(super) tick_rate: TickRate,
    /// The frame's camera.
    pub(super) camera: Camera,
    /// Every value in force, by name, changed or not, but the microphone.
    pub(super) values: &'a [(String, State)],
    /// The other set; `None` while it is empty.
    pub(super) other: Option<OtherSet<'a>>,
    /// The metrics the panel shows, live or frozen.
    pub(super) readings: &'a Readings,
    /// The number of the picked frame.
    pub(super) picked: Option<u64>,
}

/// `report` as lines of text, each ended by a line break.
pub(super) fn text(report: &Report<'_>) -> String {
    let mut text = String::from("HIVE state\n");
    let profile = if report.debug { "debug" } else { "release" };
    let platform = if report.web { "web" } else { "desktop" };
    let (width, height) = report.size;
    line(
        &mut text,
        format_args!(
            "build: {profile}, {platform}, {width}x{height} at scale {}",
            report.scale
        ),
    );
    if !report.start.is_empty() {
        line(&mut text, format_args!("start: {}", report.start));
    }
    line(
        &mut text,
        format_args!("tick: {} at {} Hz", report.tick.0, report.tick_rate.hz()),
    );
    line(&mut text, format_args!("view: {}", view(&report.camera)));
    line(
        &mut text,
        format_args!("values: {}", values(report.values.iter())),
    );
    if let Some(other) = report.other {
        // Without one a reload has dropped since the set was left.
        let declared = other
            .values
            .iter()
            .filter(|(name, _)| report.values.iter().any(|(known, _)| known == name));
        line(
            &mut text,
            format_args!("values {}: {}", other.set.name(), values(declared)),
        );
    }
    metrics(&mut text, report);
    text
}

fn line(text: &mut String, content: std::fmt::Arguments<'_>) {
    // Writing into a `String` cannot fail.
    let _ = writeln!(text, "{content}");
}

/// `x,y,z,yaw,pitch`: the camera's position, then the yaw about +Y and the
/// pitch about X of its rotation, in radians, each number the shortest decimal
/// that reads back the same. A roll is left out.
fn view(camera: &Camera) -> String {
    let at = camera.position;
    let (yaw, pitch, _) = camera.rotation.to_euler(EulerRot::YXZ);
    // A zero of an angle may come out negative, which reads as noise.
    let (yaw, pitch) = (yaw + 0.0, pitch + 0.0);
    format!("{},{},{},{yaw},{pitch}", at.x, at.y, at.z)
}

/// The changed ones of `values`, and `ALWAYS` changed or not, as
/// [`Values`](super::values::Values) reads them.
fn values<'a>(values: impl Iterator<Item = &'a (String, State)>) -> String {
    let written: Vec<String> = values
        .filter_map(|(name, state)| {
            let value = state.or_else(|| {
                (name == ALWAYS).then(|| Value::Toggle(RenderSettings::default().chunk_borders))
            })?;
            Some(format!("{name}={value}"))
        })
        .collect();
    written.join(",")
}

/// The heading of the metrics and a line for each that was ever read.
fn metrics(text: &mut String, report: &Report<'_>) {
    let readings = report.readings;
    // A picked frame has one number a metric, and none of the other set.
    let other = report.other.filter(|_| report.picked.is_none());
    if let Some(picked) = report.picked {
        let before = readings.taken().saturating_sub(picked + 1);
        line(
            text,
            format_args!("metrics (ms; the picked frame, {before} before the last):"),
        );
    } else {
        let set = other.map_or_else(String::new, |other| format!(", {}", other.set.name()));
        line(text, format_args!("metrics (ms; mean or last, max{set}):"));
    }
    for row in readings.rows() {
        let Some(shown) = row.shown else {
            continue;
        };
        let name = row.metric.name();
        if let Some(picked) = report.picked {
            let value = readings
                .value(row, picked)
                .filter(|_| row.is_of_its_frame())
                .map_or_else(|| NO_NUMBER.to_owned(), |value| value_text(row.kind, value));
            line(text, format_args!("{name} {value}"));
            continue;
        }
        let other = other.map_or_else(String::new, |other| {
            let number = other
                .numbers
                .get(row.metric, row.kind)
                .map_or_else(|| NO_NUMBER.to_owned(), super::readings::Numbers::first);
            format!(" {number}")
        });
        let idle = if row.idle { " idle" } else { "" };
        line(
            text,
            format_args!("{name} {} {}{other}{idle}", shown.first(), shown.max()),
        );
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use hive_diagnostics::{Instant, Metric, Metrics};

    use super::super::edits::{Set, SetNumbers};
    use super::*;
    use crate::math::{Quat, Vec3};

    const FRAME: Metric = Metric::new("frame");
    const SIM: Metric = Metric::new("sim");
    const TICKS: Metric = Metric::new("sim.ticks");

    /// Two frames: `sim` of 1 ms then 3 ms and its ticks, and `frame` of
    /// 2 ms then 4 ms, which [`Readings`] puts a place back.
    fn readings(start: Instant) -> (Readings, Metrics) {
        let mut readings = Readings::empty();
        let mut metrics = Metrics::new();
        for (frame, (sim, period)) in (0..).zip([(1, 2), (3, 4)]) {
            metrics.record(SIM, Duration::from_millis(sim));
            metrics.record(FRAME, Duration::from_millis(period));
            metrics.gauge(TICKS, sim);
            let now = start + Duration::from_millis(frame);
            metrics.end_frame(now);
            readings.take(now, &metrics);
        }
        readings.refresh(&metrics);
        (readings, metrics)
    }

    fn state(name: &str, value: Option<Value>) -> (String, State) {
        (name.to_owned(), value)
    }

    fn report<'a>(readings: &'a Readings, values: &'a [(String, State)]) -> Report<'a> {
        Report {
            debug: true,
            web: false,
            size: (1920, 1080),
            scale: 1.25,
            start: "--world terrain",
            tick: Tick(5123),
            tick_rate: TickRate::DEFAULT,
            camera: Camera {
                position: Vec3::new(12.5, 40.0, -3.0),
                rotation: Quat::IDENTITY,
                ..Camera::default()
            },
            values,
            other: None,
            readings,
            picked: None,
        }
    }

    /// The values in force in the tests, one of them not changed.
    fn in_force() -> Vec<(String, State)> {
        vec![
            state(ALWAYS, None),
            state("render.textures", None),
            state("audio.echo_level", Some(Value::Number(2.0))),
            state("sandbox:amplitude", Some(Value::Number(200.0))),
        ]
    }

    /// The default of the chunk borders, as this build writes it.
    fn borders() -> Value {
        Value::Toggle(RenderSettings::default().chunk_borders)
    }

    #[test]
    fn the_text_of_a_live_panel_is_whole() {
        let (readings, _) = readings(Instant::now());
        let values = in_force();
        let borders = borders();
        assert_eq!(
            text(&report(&readings, &values)),
            format!(
                "HIVE state\n\
                 build: debug, desktop, 1920x1080 at scale 1.25\n\
                 start: --world terrain\n\
                 tick: 5123 at 30 Hz\n\
                 view: 12.5,40,-3,0,0\n\
                 values: render.chunk_borders={borders},audio.echo_level=2,sandbox:amplitude=200\n\
                 metrics (ms; mean or last, max):\n\
                 frame 3.000 4.000\n\
                 sim 2.000 3.000\n\
                 sim.ticks 3 3\n"
            )
        );
    }

    #[test]
    fn the_build_is_named_and_an_empty_start_has_no_line() {
        let readings = Readings::empty();
        let values = [state(ALWAYS, Some(Value::Toggle(false)))];
        let written = text(&Report {
            debug: false,
            web: true,
            size: (800, 600),
            scale: 1.0,
            start: "",
            ..report(&readings, &values)
        });
        assert_eq!(
            written,
            "HIVE state\n\
             build: release, web, 800x600 at scale 1\n\
             tick: 5123 at 30 Hz\n\
             view: 12.5,40,-3,0,0\n\
             values: render.chunk_borders=off\n\
             metrics (ms; mean or last, max):\n"
        );
    }

    /// A metric with no number is left out, one that stopped ends in `idle`,
    /// and the other set has its values and its numbers, `-` where it has
    /// none. A parameter the game no longer declares is not written.
    #[test]
    fn a_second_set_has_its_line_and_its_column() {
        let start = Instant::now();
        let (mut readings, mut metrics) = readings(start);
        let numbers = SetNumbers::of(&readings);
        // A later window holds only `frame`, so the others are idle.
        metrics.record(FRAME, Duration::from_millis(5));
        metrics.record(Metric::new("ui"), Duration::from_millis(1));
        let later = start + Duration::from_secs(10);
        metrics.end_frame(later);
        readings.take(later, &metrics);
        let values = in_force();
        let others = [
            state(ALWAYS, None),
            state("render.textures", Some(Value::Toggle(false))),
            state("sandbox:gone", Some(Value::Number(1.0))),
            state("sandbox:amplitude", None),
        ];
        let borders = borders();
        let written = text(&Report {
            other: Some(OtherSet {
                set: Set::A,
                values: &others,
                numbers: &numbers,
            }),
            ..report(&readings, &values)
        });
        let (_, rest) = written.split_once("values: ").expect("values");
        assert_eq!(
            rest,
            format!(
                "render.chunk_borders={borders},audio.echo_level=2,sandbox:amplitude=200\n\
                 values A: render.chunk_borders={borders},render.textures=off\n\
                 metrics (ms; mean or last, max, A):\n\
                 frame 5.000 5.000 3.000\n\
                 sim 2.000 3.000 2.000 idle\n\
                 sim.ticks 3 3 3 idle\n\
                 ui 1.000 1.000 -\n"
            )
        );
    }

    #[test]
    fn a_picked_frame_gives_its_own_numbers() {
        let (readings, _) = readings(Instant::now());
        let numbers = SetNumbers::of(&readings);
        let values = in_force();
        let others = in_force();
        let written = text(&Report {
            other: Some(OtherSet {
                set: Set::B,
                values: &others,
                numbers: &numbers,
            }),
            picked: Some(0),
            ..report(&readings, &values)
        });
        let (_, rest) = written.split_once("metrics ").expect("metrics");
        // `frame` of the first frame is what the second recorded.
        assert_eq!(
            rest,
            "(ms; the picked frame, 1 before the last):\n\
             frame 4.000\n\
             sim 1.000\n\
             sim.ticks 1\n"
        );
    }

    /// The camera that the sandbox makes of a view's `yaw` and `pitch`: the
    /// game cannot be linked here, so this is its `orientation`.
    fn turned(yaw: f32, pitch: f32) -> Quat {
        Quat::from_euler(EulerRot::YXZ, yaw, pitch, 0.0)
    }

    /// The text of a camera, read as the sandbox reads it, gives that camera:
    /// the position bit for bit and the angles within the 1e-5 of the M18c
    /// plan's step 3, at its limit of 89 degrees too.
    #[test]
    fn a_view_read_from_a_camera_gives_that_camera() {
        let limit = 89.0_f32.to_radians();
        let position = Vec3::new(-999_999.94, 0.1, 1.0 / 3.0);
        for yaw in [0.0, 0.3, 1.57, 3.1, 3.2, 4.7, 6.2, -2.5] {
            for pitch in [0.0, -0.3, 1.2, limit, -limit] {
                let camera = Camera {
                    position,
                    rotation: turned(yaw, pitch),
                    ..Camera::default()
                };
                let numbers: Vec<f32> = view(&camera)
                    .split(',')
                    .map(|number| number.parse().expect("a number"))
                    .collect();
                let [x, y, z, read_yaw, read_pitch] = numbers[..] else {
                    panic!("{numbers:?}");
                };
                assert_eq!(
                    [x, y, z].map(f32::to_bits),
                    position.to_array().map(f32::to_bits)
                );
                let got = turned(read_yaw, read_pitch);
                for axis in [Vec3::NEG_Z, Vec3::X] {
                    let apart = (got * axis - camera.rotation * axis).length();
                    assert!(apart < 1e-5, "{yaw} {pitch}: {apart}");
                }
                assert!((read_pitch - pitch).abs() < 1e-5, "{pitch}: {read_pitch}");
            }
        }
    }
}
