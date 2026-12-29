# 0047. Values have names in text, and only what was changed is written

Status: Accepted
Date: 2026-12-29

Amends 0038.

## Context

The debug panel changes three kinds of values: the fields of the crates' settings
structs (contract 4), those a game asks for as well (ADR 0038), and the game's parameters
(ADR 0007). M18c must mark, undo, reset, keep in two sets and copy all of them, and take
them back from a command line or a page's address, so that an agent can repeat what the
owner saw. A parameter has a name already, `sandbox:amplitude`. A field has a group and a
label meant for the eye, `audio` and `muffled cutoff (Hz)`, and no name.

## Decision

**Every value has one name.** A parameter keeps its own. A field is
`<group>.<label>`, the label as the panel draws it, in lowercase, without a unit in
parentheses, each space an underscore: `audio.muffled_cutoff`, `frame.frame_budget`. No
crate declares it: it follows from what the struct already lists.

**Values are written `name=value`, joined by commas, with no spaces:**
`sandbox:amplitude=200,render.vsync=off`. A toggle is `on` or `off`, a quality or a
choice the name of its option, a number the shortest decimal that reads back the same, a
budget its milliseconds. The panel's text, the command line and the address all use this
form. An unknown name, a value that does not read, a number out of range and an option
the world cannot use are errors that say what was expected: nothing is clamped or
skipped in silence.

**A value is changed when it is not at its default,** and only changed ones are written,
with one exception: `render.chunk_borders`, whose default depends on the build's profile,
is always in the copied text. That is all the exception does: at its default it has no
mark, no count and no place in a set.
The default is the struct's own, the parameter's as declared, or, for what a game may ask
for, what the game asks for at that moment. Such a value is changed while the player
holds it, even where the two are equal. "Not changed" is a state of its own, not a copy
of the default: going back to it follows the game again.

**The player's hold** (ADR 0038) therefore ends not only at the group's reset but
wherever the player puts the value back to not changed: a reset of that value, of its
group or of everything, undoing the change that began the hold, and changing to a set of
values that does not have it. A value given at the start is held like one moved by hand.

**The microphone is never turned on by any of this.** Only its own switch does that (ADR
0029): it has no name in text, no set holds it, and undo and redo never touch it. While
it is on it is marked and counted like any changed value, and each reset that covers it
(its own, its group's, everything's) turns it off, which undo does not take back.

## Consequences

- A new setting or parameter gets a mark, undo, a reset and a place on the command line
  with no code of its own.
- A label is now also a name: rewording one breaks the commands written with it. A test
  lists every name, so that it is not done unseen. There is no promise between versions,
  and no save holds these names.
- Two labels of a group must differ after the rule is applied, and no option's name may
  hold a comma, an equals sign or a space. The same test checks both.
- The text says nothing of the other values at their default, so it repeats a run only on
  the same version. A new default that depends on the build joins the exception.
- `Settings::reset` (contract 4), which only reached sliders, has no caller left and goes
  away: whoever holds the values resets them.
- Values are not the world: edited blocks, the player and what a game keeps for itself are
  in a save, not here.

## Alternatives considered

- **A name declared beside each label:** labels could change freely, but every crate and
  every visitor gains an argument to say again what the label says.
- **A file (TOML or JSON) of values:** room for structure, but it does not fit in an
  address or a chat, and brings a parser for a flat list.
- **Writing every value, not only the changed:** independent of the defaults, but some
  forty values hide the three that matter.
- **Clamping what is out of range,** as the panel and the Game API do: a mistyped number
  would give a wrong measurement that looks right.
- **Undo and sets as copies of every value:** simpler, but putting one back would freeze
  what the game asks for, and could turn on a microphone whose device was lost.
