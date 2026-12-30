//! Values as text (ADR 0047): the list `name=value,...` that [`Values`] holds,
//! the name each field of a settings struct has and how each kind of value is
//! read and written.
//!
//! Nothing here touches a settings struct: [`super::tuning`] writes them.

use std::error::Error;
use std::fmt;
use std::ops::RangeInclusive;
use std::str::FromStr;
use std::time::Duration;

use hive_diagnostics::Quality;

/// The microphone has no name in text (ADR 0047): only its own switch turns
/// it on. This is the name its field would have, by which it is refused.
pub(super) const MICROPHONE: &str = "audio.microphone";

/// The longest a budget may be, in milliseconds: the end of the range the
/// panel's field can be dragged to.
pub(super) const BUDGET_MAX_MS: u32 = 1000;

/// The name of the group of the game's parameters, which has no settings
/// struct.
pub(super) const PARAMETERS: &str = "parameters";

/// Nanoseconds in a millisecond.
const NANOS_PER_MS: u128 = 1_000_000;

/// The digits after the point that a time in milliseconds has at most: one
/// more would be under a nanosecond.
const DECIMALS: usize = 6;

/// Values to set at the start, by name, as `name=value` joined by commas with
/// no spaces (ADR 0047), such as `sandbox:amplitude=200,render.vsync=off`.
///
/// The names and values are kept as texts, since a game's parameters are known
/// only after its `init`: what a name is and whether its value reads is checked
/// when they are set, before any window opens ([`run`](super::run)).
///
/// A parameter goes by its own name; a setting of the engine by
/// `<group>.<label>`, the label as the debug panel draws it, in lowercase,
/// without a unit in parentheses, with `_` for each space. A toggle is `on` or
/// `off`, a quality or a choice the name of its option, a number a decimal and
/// a time budget its milliseconds. The microphone cannot be set.
///
/// The default is no values, which writes as the empty text; the empty text
/// itself does not parse.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Values(Vec<(String, String)>);

impl Values {
    /// The names and value texts, in the order given.
    pub(super) fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
    }
}

impl FromStr for Values {
    type Err = ValuesError;

    fn from_str(text: &str) -> Result<Self, ValuesError> {
        let mut values: Vec<(String, String)> = Vec::new();
        for part in text.split(',') {
            let Some((name, value)) = part.split_once('=') else {
                return Err(ValuesError::NoValue(part.to_owned()));
            };
            if name.is_empty() {
                return Err(ValuesError::NoName(part.to_owned()));
            }
            if values.iter().any(|(given, _)| given == name) {
                return Err(ValuesError::Twice(name.to_owned()));
            }
            values.push((name.to_owned(), value.to_owned()));
        }
        Ok(Self(values))
    }
}

impl fmt::Display for Values {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, (name, value)) in self.iter().enumerate() {
            let comma = if index == 0 { "" } else { "," };
            write!(f, "{comma}{name}={value}")?;
        }
        Ok(())
    }
}

/// Why a text is no [`Values`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ValuesError {
    /// This part, between commas, has no `=`. The whole text if it is empty.
    NoValue(String),
    /// This part has nothing before its `=`.
    NoName(String),
    /// This name is given more than once.
    Twice(String),
}

impl fmt::Display for ValuesError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoValue(part) => write!(f, "expected `name=value`, got {part:?}"),
            Self::NoName(part) => write!(f, "expected a name before the `=` of {part:?}"),
            Self::Twice(name) => write!(f, "{name:?} is given twice"),
        }
    }
}

impl Error for ValuesError {}

/// The name of the field of `group` that the panel draws as `label`.
pub(super) fn field_name(group: &str, label: &str) -> String {
    let label = match label.rsplit_once(" (") {
        Some((before, unit)) if unit.ends_with(')') => before,
        _ => label,
    };
    format!("{group}.{}", label.to_lowercase().replace(' ', "_"))
}

/// The label of a budget's field, which the panel draws and its name follows.
pub(super) fn budget_label(metric: &str) -> String {
    format!("{metric} budget")
}

/// What a field takes, and so how its value reads.
#[derive(Clone, Debug)]
pub(super) enum Kind {
    Toggle,
    Quality,
    /// One of these options.
    Choice(&'static [&'static str]),
    /// A number within the range.
    Number(RangeInclusive<f32>),
    /// A budget, of at most [`BUDGET_MAX_MS`].
    Time,
}

/// The value of a field or a parameter.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Value {
    Toggle(bool),
    Quality(Quality),
    /// The name of the option.
    Choice(&'static str),
    Number(f32),
    Time(Duration),
}

impl Value {
    /// The value of `kind` that `text` says.
    ///
    /// # Errors
    ///
    /// What was expected, if `text` does not say one. Nothing is clamped.
    pub(super) fn read(kind: &Kind, text: &str) -> Result<Self, String> {
        match kind {
            Kind::Toggle => match text {
                "on" => Ok(Self::Toggle(true)),
                "off" => Ok(Self::Toggle(false)),
                _ => Err("expected on or off".to_owned()),
            },
            Kind::Quality => Quality::ALL
                .into_iter()
                .find(|level| level.name() == text)
                .map(Self::Quality)
                .ok_or_else(|| one_of(&Quality::ALL.map(Quality::name))),
            Kind::Choice(options) => options
                .iter()
                .find(|&&option| option == text)
                .map(|&option| Self::Choice(option))
                .ok_or_else(|| one_of(options)),
            Kind::Number(range) => text
                .parse()
                .ok()
                // A NaN is in no range, and the ends are finite.
                .filter(|number| range.contains(number))
                .map(Self::Number)
                .ok_or_else(|| {
                    format!(
                        "expected a number from {} to {}",
                        range.start(),
                        range.end()
                    )
                }),
            Kind::Time => read_time(text).map(Self::Time).ok_or_else(|| {
                format!(
                    "expected milliseconds from 0 to {BUDGET_MAX_MS}, with at most \
                     {DECIMALS} decimals"
                )
            }),
        }
    }
}

/// What a value differs by from its default: `None` if it is not changed, or
/// what it is (ADR 0047). "Not changed" is a state of its own: going back to it
/// follows a game again.
pub(super) type State = Option<Value>;

/// The text that [`Value::read`] gives the same value back from.
impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Toggle(on) => f.write_str(if on { "on" } else { "off" }),
            Self::Quality(level) => f.write_str(level.name()),
            Self::Choice(option) => f.write_str(option),
            // The shortest decimal that reads back the same.
            Self::Number(number) => write!(f, "{number}"),
            Self::Time(time) => {
                let nanos = time.as_nanos();
                write!(f, "{}", nanos / NANOS_PER_MS)?;
                let rest = nanos % NANOS_PER_MS;
                if rest == 0 {
                    return Ok(());
                }
                let decimals = format!("{rest:0DECIMALS$}");
                write!(f, ".{}", decimals.trim_end_matches('0'))
            }
        }
    }
}

fn one_of(options: &[&str]) -> String {
    format!("expected one of {}", options.join(", "))
}

/// The time that `text` says in milliseconds, `digits[.digits]`, without
/// passing through a float, which would move it by a nanosecond.
fn read_time(text: &str) -> Option<Duration> {
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    let (whole, decimals) = match text.split_once('.') {
        Some((whole, decimals)) if digits(decimals) => (whole, decimals),
        Some(_) => return None,
        None => (text, ""),
    };
    if !digits(whole) || decimals.len() > DECIMALS {
        return None;
    }
    let whole: u64 = whole.parse().ok()?;
    let rest: u64 = format!("{decimals:0<DECIMALS$}").parse().ok()?;
    let time = Duration::from_millis(whole).checked_add(Duration::from_nanos(rest))?;
    (time <= Duration::from_millis(u64::from(BUDGET_MAX_MS))).then_some(time)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hive_diagnostics::Metric;

    #[test]
    fn a_list_is_read_in_order_and_written_as_it_was() {
        let text = "sandbox:amplitude=200,render.vsync=off,audio.volume=25%";
        let values: Values = text.parse().unwrap();
        assert_eq!(
            values.iter().collect::<Vec<_>>(),
            [
                ("sandbox:amplitude", "200"),
                ("render.vsync", "off"),
                ("audio.volume", "25%"),
            ]
        );
        assert_eq!(values.to_string(), text);
        assert_eq!(Values::default().to_string(), "");
        assert_eq!(Values::default().iter().count(), 0);
    }

    #[test]
    fn each_wrong_list_is_refused_with_what_is_wrong() {
        let no_value = |part: &str| ValuesError::NoValue(part.to_owned());
        for (text, error) in [
            ("", no_value("")),
            ("render.vsync", no_value("render.vsync")),
            ("a=1,", no_value("")),
            ("a=1,b", no_value("b")),
            ("=1", ValuesError::NoName("=1".to_owned())),
            ("a=1,b=2,a=3", ValuesError::Twice("a".to_owned())),
        ] {
            assert_eq!(text.parse::<Values>(), Err(error), "{text:?}");
        }
        let message = |text: &str| text.parse::<Values>().unwrap_err().to_string();
        assert!(message("vsync").contains("\"vsync\""));
        assert!(message("=1").contains("\"=1\""));
        assert!(message("a=1,a=2").contains("\"a\""));
    }

    #[test]
    fn a_name_is_the_label_without_its_unit_in_lowercase_with_underscores() {
        for (group, label, name) in [
            ("render", "vsync", "render.vsync"),
            ("audio", "muffled cutoff (Hz)", "audio.muffled_cutoff"),
            ("audio", "echo per metre (s)", "audio.echo_per_metre"),
            ("save", "interval (s)", "save.interval"),
        ] {
            assert_eq!(field_name(group, label), name);
        }
        let frame = budget_label(Metric::new("frame").name());
        assert_eq!(field_name("frame", &frame), "frame.frame_budget");
    }

    #[test]
    fn every_kind_of_value_written_and_read_gives_the_same_bits() {
        let number = Kind::Number(-1e30..=1e30);
        let options: &[&str] = &["off", "x-ray"];
        let mut cases = vec![
            (Kind::Toggle, Value::Toggle(true)),
            (Kind::Toggle, Value::Toggle(false)),
            (Kind::Choice(options), Value::Choice("x-ray")),
        ];
        cases.extend(Quality::ALL.map(|level| (Kind::Quality, Value::Quality(level))));
        for bits in [
            0.0_f32,
            -0.0,
            1.0,
            0.1,
            1.0 / 3.0,
            -1234.567,
            16_777_217.0,
            1e-40,
            3.0e29,
        ] {
            cases.push((number.clone(), Value::Number(bits)));
        }
        for nanos in [
            0,
            1,
            100,
            999_999,
            1_000_000,
            16_700_000,
            16_699_999,
            1_000_000_000,
        ] {
            cases.push((Kind::Time, Value::Time(Duration::from_nanos(nanos))));
        }
        for (kind, value) in cases {
            let text = value.to_string();
            let read = Value::read(&kind, &text).expect(&text);
            match (value, read) {
                (Value::Number(a), Value::Number(b)) => {
                    assert_eq!(a.to_bits(), b.to_bits(), "{text}");
                }
                _ => assert_eq!(value, read, "{text}"),
            }
        }
        assert_eq!(
            Value::Time(Duration::from_micros(16_700)).to_string(),
            "16.7"
        );
        assert_eq!(Value::Time(Duration::from_millis(5)).to_string(), "5");
        assert_eq!(Value::Number(200.0).to_string(), "200");
    }

    #[test]
    fn a_text_that_is_no_value_of_the_kind_says_what_was_expected() {
        let number = Kind::Number(0.0..=2.0);
        for (kind, text, expected) in [
            (Kind::Toggle, "true", "on or off"),
            (Kind::Toggle, "", "on or off"),
            (Kind::Quality, "High", "off, low, medium, high, ultra"),
            (Kind::Choice(&["a", "b"]), "c", "one of a, b"),
            (number.clone(), "2.5", "from 0 to 2"),
            (number.clone(), "-0.1", "from 0 to 2"),
            (number.clone(), "nan", "from 0 to 2"),
            (number.clone(), "inf", "from 0 to 2"),
            (number.clone(), "1 ", "from 0 to 2"),
            (number, "", "from 0 to 2"),
            (Kind::Time, "1000.000001", "from 0 to 1000"),
            (Kind::Time, "-1", "from 0 to 1000"),
            (Kind::Time, "1.0000001", "6 decimals"),
            (Kind::Time, "1.", "milliseconds"),
            (Kind::Time, ".5", "milliseconds"),
            (Kind::Time, "5ms", "milliseconds"),
            (Kind::Time, "99999999999999999999", "milliseconds"),
        ] {
            let error = Value::read(&kind, text).unwrap_err();
            assert!(error.contains(expected), "{text:?}: {error}");
        }
    }
}
