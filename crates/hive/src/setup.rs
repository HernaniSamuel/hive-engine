//! What a game declares before its first tick: its actions.

use std::fmt;

use crate::TickRate;
use crate::input::{ActionId, Button, MAX_ACTIONS};

/// An action as declared: its name and the button it is bound to by default.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActionDef {
    /// The name, `namespace:name`.
    pub name: String,
    /// The button bound to the action until a player rebinds it.
    pub default: Button,
}

/// A mistake in what a game declared in [`Game::init`](crate::Game::init).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SetupError {
    /// The name is not `namespace:name` with both parts non-empty and made of
    /// `[a-z0-9_]`.
    InvalidName(String),
    /// An action with this name is already declared.
    DuplicateName(String),
    /// The default button is already the default of another action.
    DuplicateButton(Button),
    /// More than 256 actions.
    TooManyActions,
}

impl fmt::Display for SetupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidName(name) => write!(
                f,
                "invalid action name {name:?}: expected `namespace:name`, \
                 both parts non-empty and made of a-z, 0-9 and _"
            ),
            Self::DuplicateName(name) => write!(f, "action {name:?} is declared twice"),
            Self::DuplicateButton(button) => {
                write!(f, "{button:?} is the default button of two actions")
            }
            Self::TooManyActions => {
                write!(f, "more than {MAX_ACTIONS} actions declared")
            }
        }
    }
}

impl std::error::Error for SetupError {}

/// The engine's side of [`Game::init`](crate::Game::init): where a game
/// declares its actions and learns the tick rate.
#[derive(Debug)]
pub struct Setup {
    tick_rate: TickRate,
    actions: Vec<ActionDef>,
}

impl Setup {
    pub(crate) fn new(tick_rate: TickRate) -> Self {
        Self {
            tick_rate,
            actions: Vec::new(),
        }
    }

    /// The tick rate the simulation will run at.
    pub fn tick_rate(&self) -> TickRate {
        self.tick_rate
    }

    /// Declares an action named `name` (`namespace:name`) bound to `default`.
    ///
    /// Handles come in declaration order, from 0.
    ///
    /// # Errors
    ///
    /// [`SetupError::InvalidName`] if `name` is malformed,
    /// [`SetupError::DuplicateName`] if it is declared already,
    /// [`SetupError::DuplicateButton`] if `default` is the default of another
    /// action, [`SetupError::TooManyActions`] past 256 actions.
    pub fn action(&mut self, name: &str, default: Button) -> Result<ActionId, SetupError> {
        if !is_valid_name(name) {
            return Err(SetupError::InvalidName(name.to_owned()));
        }
        if self.actions.iter().any(|a| a.name == name) {
            return Err(SetupError::DuplicateName(name.to_owned()));
        }
        if self.actions.iter().any(|a| a.default == default) {
            return Err(SetupError::DuplicateButton(default));
        }
        let Ok(index) = u8::try_from(self.actions.len()) else {
            return Err(SetupError::TooManyActions);
        };
        self.actions.push(ActionDef {
            name: name.to_owned(),
            default,
        });
        Ok(ActionId::new(index))
    }

    pub(crate) fn into_actions(self) -> Vec<ActionDef> {
        self.actions
    }
}

fn is_valid_name(name: &str) -> bool {
    let part_ok = |part: &str| {
        !part.is_empty()
            && part
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    };
    // A second `:` ends up in the name part, which `part_ok` rejects.
    name.split_once(':')
        .is_some_and(|(namespace, name)| part_ok(namespace) && part_ok(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> Setup {
        Setup::new(TickRate::DEFAULT)
    }

    #[test]
    fn ids_come_in_declaration_order() {
        let mut s = setup();
        let a = s.action("game:jump", Button::Space).unwrap();
        let b = s.action("game:fire", Button::MouseLeft).unwrap();
        assert_eq!((a.index(), b.index()), (0, 1));
        let defs = s.into_actions();
        assert_eq!(defs[0].name, "game:jump");
        assert_eq!(defs[1].default, Button::MouseLeft);
    }

    #[test]
    fn tick_rate_is_as_given() {
        let rate = TickRate::new(2).unwrap();
        assert_eq!(Setup::new(rate).tick_rate(), rate);
    }

    #[test]
    fn malformed_names_are_invalid() {
        for name in [
            "",
            "jump",
            ":jump",
            "game:",
            ":",
            "Game:jump",
            "game:Jump",
            "game:ju mp",
            "game:jump:high",
            "game-x:jump",
        ] {
            assert_eq!(
                setup().action(name, Button::A),
                Err(SetupError::InvalidName(name.to_owned())),
                "{name:?}"
            );
        }
        assert!(setup().action("g_1:j_2", Button::A).is_ok());
    }

    #[test]
    fn a_name_cannot_be_declared_twice() {
        let mut s = setup();
        s.action("game:jump", Button::Space).unwrap();
        assert_eq!(
            s.action("game:jump", Button::A),
            Err(SetupError::DuplicateName("game:jump".to_owned()))
        );
    }

    #[test]
    fn a_default_button_cannot_be_used_twice() {
        let mut s = setup();
        s.action("game:jump", Button::Space).unwrap();
        assert_eq!(
            s.action("game:fire", Button::Space),
            Err(SetupError::DuplicateButton(Button::Space))
        );
    }

    #[test]
    fn the_257th_action_is_refused() {
        // Only 66 buttons exist, so 256 actions cannot each have their own
        // default; fill the list directly with a default no new action uses.
        let mut s = setup();
        s.actions = (0..MAX_ACTIONS)
            .map(|i| ActionDef {
                name: format!("t:a{i}"),
                default: Button::B,
            })
            .collect();
        assert_eq!(
            s.action("t:last", Button::C),
            Err(SetupError::TooManyActions)
        );
    }

    #[test]
    fn the_256th_action_is_accepted() {
        let mut s = setup();
        // As above: fill the list directly.
        s.actions = (0..MAX_ACTIONS - 1)
            .map(|i| ActionDef {
                name: format!("t:a{i}"),
                default: Button::B,
            })
            .collect();
        assert_eq!(s.action("t:last", Button::C).unwrap().index(), 255);
    }
}
