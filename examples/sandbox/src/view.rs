//! What the launcher takes as a view, `--view` on desktop and the word `view`
//! of a page's address: the text of the game's option `view`, which the game
//! reads itself. Here only what is refused before any window, since the game
//! ignores a text it cannot read.

/// The farthest a coordinate may be from the origin, in blocks: beyond it the
/// steps of an `f32` reach a sixteenth of a block.
const FARTHEST: f32 = 1_000_000.0;

/// Whether `text` is a view, `x,y,z,yaw,pitch`: five finite numbers, no
/// coordinate beyond [`FARTHEST`] and no pitch beyond a quarter turn (the game
/// then brings it to its own limit of 89 degrees).
///
/// # Errors
///
/// A message that names the text and says what a view is.
pub(crate) fn check(text: &str) -> Result<(), String> {
    let numbers: Option<Vec<f32>> = text
        .split(',')
        .map(|part| part.parse::<f32>().ok().filter(|number| number.is_finite()))
        .collect();
    match numbers.as_deref() {
        Some(&[x, y, z, _, pitch])
            if [x, y, z]
                .iter()
                .all(|coordinate| coordinate.abs() <= FARTHEST)
                && pitch.abs() <= std::f32::consts::FRAC_PI_2 =>
        {
            Ok(())
        }
        _ => Err(format!(
            "{text:?} is no view: expected `x,y,z,yaw,pitch`, five numbers, the position \
             within {FARTHEST} blocks of the origin and the pitch within a quarter turn, \
             in radians"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn five_numbers_within_the_limits_are_a_view() {
        for text in [
            "0,0,0,0,0",
            "12.5,40,-3,1.57,-0.3",
            "1000000,-1000000,1e6,-100,1.5707964",
            "0,0,0,7,-1.5707964",
        ] {
            assert_eq!(check(text), Ok(()), "{text:?}");
        }
    }

    #[test]
    fn each_wrong_view_is_refused_and_named() {
        for text in [
            "",
            "1,2,3,4",
            "1,2,3,0,0,6",
            "1,2,3,0,0,",
            "1,2,3,0",
            "x,2,3,0,0",
            "1, 2,3,0,0",
            "nan,2,3,0,0",
            "1,inf,3,0,0",
            "1,2,3,inf,0",
            "1000001,0,0,0,0",
            "0,-1000001,0,0,0",
            "0,0,2e6,0,0",
            "0,0,0,0,1.6",
            "0,0,0,0,-1.6",
        ] {
            let message = check(text).unwrap_err();
            assert!(
                message.contains(&format!("{text:?}")) && message.contains("x,y,z,yaw,pitch"),
                "{message}"
            );
        }
    }
}
