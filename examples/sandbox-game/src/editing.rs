//! Breaking and placing blocks (ADR 0022): the buttons and their repeat, the
//! shout that breaks (ADR 0029), the chosen block, what a frame shows of them,
//! and the fixed edits of the scene `editing`.
//!
//! An edit is made in `tick`, along the view the camera has after it has moved,
//! with a raycast of its own. The outline `present` asks for is found by the
//! engine along the view of the frame, so it can be up to a tick ahead of what
//! a click changes.

use hive_api::math::Vec3;
use hive_api::{
    ActionId, BlockId, Button, Color, Cube, Frame, ParamId, Ray, RayHit, Setup, SetupError, Target,
    TickInput, World, WorldPos,
};

use super::sounds::Materials;
use super::{Blocks, player};

/// How far from the camera a block can be broken, copied or built on, in blocks
/// along the view (the M8 plan's value).
const REACH: f32 = 8.0;

/// A held button acts again every `1 / REPEATS_PER_SECOND` of a second (the M8
/// plan's value).
const REPEATS_PER_SECOND: u32 = 5;

/// The range and default of `sandbox:shout`, the loudness of the voice that
/// breaks the targeted block, in percent as the metric `audio.voice` shows it
/// (the M10b plan's values).
const SHOUT: (f32, f32, f32) = (1.0, 100.0, 20.0);

/// The colors of the outline and of the crosshair (the M8 plan's: black, and
/// white with the dark edge the renderer gives it).
const OUTLINE: Color = Color {
    r: 0.0,
    g: 0.0,
    b: 0.0,
};
const CROSSHAIR: Color = Color {
    r: 1.0,
    g: 1.0,
    b: 1.0,
};

/// Where the small cube that shows the chosen block sits (the M8 plan's
/// values): this far ahead of the camera, past the near plane (0.05 m) and
/// close enough to rarely sink into a wall; this wide; and this many
/// half-heights of the view at that distance to the right and down, which is
/// inside any picture at least 1.25 times as wide as it is high.
const CUBE_AHEAD: f32 = 0.12;
const CUBE_SIZE: f32 = 0.02;
const CUBE_RIGHT: f32 = 1.0;
const CUBE_DOWN: f32 = 0.75;

/// What a button does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Act {
    /// Chooses the block to place.
    Choose(Choice),
    /// Chooses the targeted block.
    Pick,
    /// Breaks the targeted block.
    Break,
    /// Places the chosen block against the targeted one.
    Place,
}

/// A block the number keys choose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Choice {
    Stone,
    Dirt,
    Brick,
    Grass,
}

impl Choice {
    fn block(self, blocks: Blocks) -> BlockId {
        match self {
            Self::Stone => blocks.stone,
            Self::Dirt => blocks.dirt,
            Self::Brick => blocks.brick,
            Self::Grass => blocks.grass,
        }
    }
}

/// How many actions there are.
const ACTS: usize = 7;

/// Every action with its name and its button, in the order a tick applies them:
/// what chooses a block comes before what places it, and breaking before
/// placing.
const BINDINGS: [(&str, Button, Act); ACTS] = [
    (
        "sandbox:stone_key",
        Button::Digit1,
        Act::Choose(Choice::Stone),
    ),
    (
        "sandbox:dirt_key",
        Button::Digit2,
        Act::Choose(Choice::Dirt),
    ),
    (
        "sandbox:brick_key",
        Button::Digit3,
        Act::Choose(Choice::Brick),
    ),
    (
        "sandbox:grass_key",
        Button::Digit4,
        Act::Choose(Choice::Grass),
    ),
    ("sandbox:pick", Button::MouseMiddle, Act::Pick),
    ("sandbox:break", Button::MouseLeft, Act::Break),
    ("sandbox:place", Button::MouseRight, Act::Place),
];

/// The block the player looks at from `eye` along `forward`, within reach.
pub(super) fn target(world: &World, eye: Vec3, forward: Vec3) -> Option<RayHit> {
    world.raycast(&Ray {
        origin: eye,
        direction: forward,
        reach: REACH,
    })
}

/// The player's editing: declared in `init`, after the blocks.
#[derive(Debug)]
pub(super) struct Editing {
    blocks: Blocks,
    /// What breaking and placing sound like.
    materials: Materials,
    /// The action of each entry of `BINDINGS`.
    actions: [ActionId; ACTS],
    /// The block the right button places.
    chosen: BlockId,
    /// Ticks between two edits of a held button, and of quiet between two
    /// shouts: a fifth of a second.
    period: u32,
    /// The parameter `sandbox:shout`.
    shout_param: ParamId,
    /// The loudness that counts as a shout, in percent: the last value of
    /// `shout_param`.
    shout: f32,
    /// The ticks of quiet still owed before the next shout counts; 0 when a
    /// shout would break.
    hush: u32,
    /// For each entry of `BINDINGS`, the ticks until a held button acts again;
    /// only the entries that repeat use theirs.
    wait: [u32; ACTS],
}

impl Editing {
    /// Declares the buttons and `sandbox:shout`, with stone chosen.
    ///
    /// # Errors
    ///
    /// Those of [`Setup::action`] and [`Setup::param`].
    pub(super) fn declare(
        setup: &mut Setup,
        blocks: Blocks,
        materials: Materials,
    ) -> Result<Self, SetupError> {
        let mut actions = Vec::with_capacity(ACTS);
        for (name, button, _) in BINDINGS {
            actions.push(setup.action(name, button)?);
        }
        Ok(Self {
            blocks,
            materials,
            // One action per binding was pushed.
            actions: std::array::from_fn(|i| actions[i]),
            chosen: blocks.stone,
            // At least 1: below 5 Hz a held button acts on every tick.
            period: (setup.tick_rate().hz() / REPEATS_PER_SECOND).max(1),
            shout_param: setup.param("sandbox:shout", SHOUT.0..=SHOUT.1, SHOUT.2)?,
            shout: SHOUT.2,
            hush: 0,
            wait: [0; ACTS],
        })
    }

    /// The block the right button places.
    pub(super) fn chosen(&self) -> BlockId {
        self.chosen
    }

    /// Chooses `block`, as a save says.
    pub(super) fn choose(&mut self, block: BlockId) {
        self.chosen = block;
    }

    /// Takes `sandbox:shout` if it changed. For every tick, also those in
    /// which nothing is edited: a change is given only once.
    pub(super) fn read_params(&mut self, input: &TickInput) {
        if let Some(shout) = input.param(self.shout_param) {
            self.shout = shout;
        }
    }

    /// Whether the voice of this tick is a new shout. One counts when it
    /// reaches the threshold, and the next only after `period` ticks in a row
    /// under half of it, so that neither a long shout nor the dips within a
    /// word break more than one block.
    fn shouted(&mut self, input: &TickInput) -> bool {
        let voice = input.voice.get();
        let threshold = self.shout / 100.0;
        if self.hush > 0 {
            self.hush = if voice < threshold / 2.0 {
                self.hush - 1
            } else {
                self.period
            };
            false
        } else if voice >= threshold {
            self.hush = self.period;
            true
        } else {
            false
        }
    }

    /// Does what the buttons and the voice ask on this tick, seen from `eye` along `forward`.
    /// `body` is where the feet of a walking player are: no block is placed in
    /// it. Without one, none is placed in the cell of `eye`.
    ///
    /// A press acts on its own tick, so a tap shorter than a tick counts. While
    /// held, breaking and placing act again every `period` ticks; the others act
    /// on the press alone. A shout breaks as the left button does, once
    /// (`shouted`); with the button on the same tick, one block is broken.
    pub(super) fn tick(
        &mut self,
        input: &TickInput,
        eye: Vec3,
        forward: Vec3,
        body: Option<Vec3>,
        world: &mut World,
    ) {
        let shouted = self.shouted(input);
        for (index, (_, _, act)) in BINDINGS.into_iter().enumerate() {
            let action = self.actions[index];
            let due = if input.pressed(action) {
                self.wait[index] = self.period;
                true
            } else if input.down(action) && matches!(act, Act::Break | Act::Place) {
                self.wait[index] = self.wait[index].saturating_sub(1);
                let due = self.wait[index] == 0;
                if due {
                    self.wait[index] = self.period;
                }
                due
            } else {
                false
            };
            if due || (shouted && act == Act::Break) {
                self.apply(act, eye, forward, body, world);
            }
        }
    }

    /// One action, seen from `eye` along `forward`. Nothing happens if it needs
    /// a block and none is within reach.
    fn apply(&mut self, act: Act, eye: Vec3, forward: Vec3, body: Option<Vec3>, world: &mut World) {
        let target = || target(world, eye, forward);
        let edit = match act {
            Act::Choose(choice) => {
                self.chosen = choice.block(self.blocks);
                None
            }
            Act::Pick => {
                if let Some(hit) = target() {
                    self.chosen = world.block(hit.block);
                }
                None
            }
            Act::Break => target().map(|hit| (hit.block, BlockId::AIR)),
            Act::Place => {
                // No block in the player: in the body if it walks, else in
                // the camera's own cell. With the camera inside a block there
                // is no cell before it, so nothing is placed.
                let camera = WorldPos::from(eye.floor().as_i64vec3());
                target()
                    .and_then(|hit| hit.before)
                    .filter(|&cell| match body {
                        Some(feet) => !player::overlaps(feet, cell),
                        None => cell != camera,
                    })
                    .map(|cell| (cell, self.chosen))
            }
        };
        if let Some((pos, block)) = edit {
            // The ray ends where the world is not loaded, so both blocks of a
            // hit can be written, and every block named here is declared.
            let old = world.block(pos);
            let written = world.set_block(pos, block);
            debug_assert!(written.is_ok(), "{written:?}");
            if block == BlockId::AIR {
                self.materials.broke(pos, old, world);
            } else {
                self.materials.placed(pos, block, world);
            }
        }
    }

    /// Adds to `frame`, whose camera is already set, the outline of the
    /// targeted block, the crosshair and the cube of the chosen block.
    pub(super) fn present(&self, frame: &mut Frame) {
        frame.target = Some(Target {
            reach: REACH,
            color: OUTLINE,
        });
        frame.crosshair = Some(CROSSHAIR);
        let camera = frame.camera;
        let half_height = CUBE_AHEAD * (camera.fov_y / 2.0).tan();
        let offset = Vec3::new(
            CUBE_RIGHT * half_height,
            -CUBE_DOWN * half_height,
            -CUBE_AHEAD,
        );
        frame.cubes.push(Cube {
            center: camera.position + camera.rotation * offset,
            size: CUBE_SIZE,
            color: self.blocks.color(self.chosen),
        });
    }
}

/// One tick of the scene `editing`: the camera goes to `eye`, looking at `at`,
/// and `button` is used once from there.
#[derive(Clone, Copy, Debug)]
pub(super) struct Step {
    pub(super) eye: Vec3,
    pub(super) at: Vec3,
    button: Button,
}

impl Step {
    const fn new(eye: [f32; 3], at: [f32; 3], button: Button) -> Self {
        Self {
            eye: Vec3::from_array(eye),
            at: Vec3::from_array(at),
            button,
        }
    }

    /// Uses the step's button on `editing`, seen along `forward`.
    pub(super) fn apply(self, editing: &mut Editing, forward: Vec3, world: &mut World) {
        let bound = BINDINGS
            .into_iter()
            .find(|&(_, button, _)| button == self.button);
        debug_assert!(bound.is_some(), "{:?} does nothing", self.button);
        if let Some((_, _, act)) = bound {
            // The scene flies.
            editing.apply(act, self.eye, forward, None, world);
        }
    }
}

/// Where the edits of the scene `editing` are made from: in front of the
/// stairs and above them, within `REACH` of every block it edits.
const EYE: [f32; 3] = [7.0, 7.0, 13.0];

/// Where the picture of the scene `editing` is taken from, near the grass
/// column it builds, with the stairs behind. Chosen by looking at the picture.
const LAST_EYE: [f32; 3] = [10.5, 6.0, 15.5];

/// The edits of the scene `editing`, over the shapes: blocks broken out of the
/// stairs and the floor, a column of grass and one of stone placed, and last the
/// view of the picture, from which the middle button copies the top of the
/// grass. Each step aims at the middle of a face.
pub(super) const SCENE_STEPS: [Step; 12] = [
    // A notch of three blocks in the front of the stairs.
    Step::new(EYE, [10.5, 4.5, 8.0], Button::MouseLeft),
    Step::new(EYE, [10.5, 3.5, 8.0], Button::MouseLeft),
    Step::new(EYE, [11.5, 3.5, 8.0], Button::MouseLeft),
    // A hole in the floor, two blocks long.
    Step::new(EYE, [6.5, 1.0, 11.5], Button::MouseLeft),
    Step::new(EYE, [7.5, 1.0, 11.5], Button::MouseLeft),
    // Two of grass on the floor, the second on top of the first.
    Step::new(EYE, [9.5, 1.0, 10.5], Button::Digit4),
    Step::new(EYE, [9.5, 1.0, 10.5], Button::MouseRight),
    Step::new(EYE, [9.5, 2.0, 10.5], Button::MouseRight),
    // Stone on the floor.
    Step::new(EYE, [4.5, 1.0, 10.5], Button::Digit1),
    Step::new(EYE, [4.5, 1.0, 10.5], Button::MouseRight),
    // Stone on the stone, seen from above.
    Step::new(EYE, [4.5, 2.0, 10.5], Button::MouseRight),
    // The picture: the grass is copied, so the cube shows it.
    Step::new(LAST_EYE, [9.5, 2.5, 11.0], Button::MouseMiddle),
];

#[cfg(test)]
pub(crate) mod tests {
    use hive::math::Vec2;
    use hive::{Loudness, PresentInput, Runner, TickRate};

    use super::*;
    use crate::flight::Flight;
    use crate::player::Body;
    use crate::{MAX_PITCH, Mode, Sandbox, WorldKind, looking};

    /// The floor block under the test views: (4 + 16) is even, so stone.
    const FLOOR: WorldPos = WorldPos::new(4, 0, 16);
    /// The cell on top of it.
    const ABOVE: WorldPos = WorldPos::new(4, 1, 16);
    /// The middle of the top face of `FLOOR`.
    const TOP: Vec3 = Vec3::new(4.5, 1.0, 16.5);

    /// The shapes world with its camera at `eye`, looking at `at`.
    fn sandbox_at(eye: Vec3, at: Vec3) -> Sandbox {
        let mut game = Sandbox::new(WorldKind::Shapes);
        game.position = eye;
        game.previous_position = eye;
        (game.yaw, game.pitch) = looking(eye, at);
        game
    }

    /// A runner of `sandbox_at`, after the tick that fills the chunk.
    fn runner_at(hz: u32, eye: Vec3, at: Vec3) -> Runner<Sandbox> {
        let mut r = Runner::new(sandbox_at(eye, at), TickRate::new(hz).unwrap()).unwrap();
        r.step();
        r
    }

    /// Presses and releases `button` within one tick, and runs it.
    fn tap(r: &mut Runner<Sandbox>, button: Button) {
        r.input_button(button, true, false);
        r.input_button(button, false, false);
        r.step();
    }

    fn blocks(r: &Runner<Sandbox>) -> Blocks {
        r.simulation().game().blocks.unwrap()
    }

    fn chosen(r: &Runner<Sandbox>) -> BlockId {
        r.simulation().game().editing.as_ref().unwrap().chosen
    }

    /// The blocks in the column over `FLOOR`, from the bottom.
    fn height(r: &Runner<Sandbox>) -> i32 {
        (1..16)
            .take_while(|&y| r.world().block(WorldPos::new(4, y, 16)) != BlockId::AIR)
            .count() as i32
    }

    #[test]
    fn the_buttons_break_place_copy_and_choose() {
        let mut r = runner_at(30, Vec3::new(4.5, 4.0, 18.0), TOP);
        let blocks = blocks(&r);
        assert_eq!(chosen(&r), blocks.stone, "stone at the start");
        assert_eq!(r.world().block(FLOOR), blocks.stone);

        tap(&mut r, Button::MouseLeft);
        assert_eq!(r.world().block(FLOOR), BlockId::AIR);

        // Look at the dirt beside the hole.
        let beside = WorldPos::new(3, 0, 16);
        let mut r = runner_at(30, Vec3::new(3.5, 4.0, 18.0), Vec3::new(3.5, 1.0, 16.5));
        let cell = WorldPos::new(3, 1, 16);
        assert_eq!(r.world().block(beside), blocks.dirt);
        tap(&mut r, Button::MouseMiddle);
        assert_eq!(chosen(&r), blocks.dirt);
        tap(&mut r, Button::MouseRight);
        assert_eq!(r.world().block(cell), blocks.dirt);
        // The new block is now the target.
        tap(&mut r, Button::MouseLeft);
        assert_eq!(r.world().block(cell), BlockId::AIR);

        for (button, want) in [
            (Button::Digit1, blocks.stone),
            (Button::Digit2, blocks.dirt),
            (Button::Digit3, blocks.brick),
            (Button::Digit4, blocks.grass),
        ] {
            tap(&mut r, button);
            assert_eq!(chosen(&r), want, "{button:?}");
            tap(&mut r, Button::MouseRight);
            assert_eq!(r.world().block(cell), want, "{button:?}");
            tap(&mut r, Button::MouseLeft);
            assert_eq!(r.world().block(cell), BlockId::AIR, "{button:?}");
        }
    }

    /// A key and a button of the same tick: the block chosen is the one placed,
    /// and breaking goes before placing.
    #[test]
    fn a_tick_chooses_then_breaks_then_places() {
        // Straight down, so that the ray goes through the hole it breaks.
        let mut r = runner_at(30, Vec3::new(4.5, 4.0, 16.5), TOP);
        let blocks = blocks(&r);
        for button in [Button::Digit3, Button::MouseRight, Button::MouseLeft] {
            r.input_button(button, true, false);
        }
        r.step();
        // Broken first, so the ray placing goes through the hole and finds
        // nothing to build on. Placing first would have left a brick to break.
        assert_eq!(r.world().block(FLOOR), BlockId::AIR);
        assert_eq!(r.world().block(ABOVE), BlockId::AIR);
        assert_eq!(chosen(&r), blocks.brick);
    }

    /// Looking straight down from high above, each placed block is the next
    /// target, so the column counts the edits.
    #[test]
    fn a_held_button_acts_five_times_a_second() {
        let eye = Vec3::new(4.5, 7.5, 16.5);
        // At 30 Hz every 6th tick: ticks 1, 7 and 13 of the hold.
        let mut r = runner_at(30, eye, TOP);
        r.input_button(Button::MouseRight, true, false);
        let heights: Vec<i32> = (0..13)
            .map(|_| {
                r.step();
                height(&r)
            })
            .collect();
        assert_eq!(heights, [1, 1, 1, 1, 1, 1, 2, 2, 2, 2, 2, 2, 3]);
        r.input_button(Button::MouseRight, false, false);
        for _ in 0..12 {
            r.step();
        }
        assert_eq!(height(&r), 3, "released");

        // Below 5 Hz, every tick.
        let mut r = runner_at(2, eye, TOP);
        r.input_button(Button::MouseRight, true, false);
        for want in 1..=4 {
            r.step();
            assert_eq!(height(&r), want);
        }
    }

    #[test]
    fn a_tap_shorter_than_a_tick_acts_once() {
        let mut r = runner_at(30, Vec3::new(4.5, 7.5, 16.5), TOP);
        tap(&mut r, Button::MouseRight);
        for _ in 0..12 {
            r.step();
        }
        assert_eq!(height(&r), 1);
        // A second tap does not wait for the repeat.
        tap(&mut r, Button::MouseRight);
        tap(&mut r, Button::MouseRight);
        assert_eq!(height(&r), 3);
    }

    #[test]
    fn nothing_is_placed_in_the_cameras_cell() {
        // The camera is in the cell on top of the floor block it looks at.
        let mut r = runner_at(30, Vec3::new(4.5, 1.6, 16.5), TOP);
        tap(&mut r, Button::MouseRight);
        assert_eq!(r.world().block(ABOVE), BlockId::AIR);
        // It can still be broken.
        tap(&mut r, Button::MouseLeft);
        assert_eq!(r.world().block(FLOOR), BlockId::AIR);

        // Inside a block: it is the target, and nothing is placed.
        let mut r = runner_at(30, Vec3::new(4.5, 0.6, 16.5), Vec3::new(4.5, 0.0, 16.5));
        let before = r.world().block(ABOVE);
        tap(&mut r, Button::MouseRight);
        assert_eq!(r.world().block(ABOVE), before);
        tap(&mut r, Button::MouseLeft);
        assert_eq!(r.world().block(FLOOR), BlockId::AIR);
    }

    /// A runner of the shapes with the player walking, its feet at `feet`,
    /// looking straight down.
    fn standing_at(feet: Vec3) -> Runner<Sandbox> {
        let mut game = Sandbox::new(WorldKind::Shapes);
        let body = Body::at(feet);
        (game.mode, game.body) = (Mode::Walking, Some(body));
        (game.position, game.previous_position) = (body.eyes(), body.eyes());
        (game.yaw, game.pitch) = (0.0, -MAX_PITCH);
        let mut r = Runner::new(game, TickRate::DEFAULT).unwrap();
        r.step();
        r
    }

    #[test]
    fn a_block_cannot_be_placed_in_the_body_and_can_below_it_in_a_jump() {
        let mut r = standing_at(Vec3::new(4.5, 1.0, 16.5));
        tap(&mut r, Button::MouseRight);
        assert_eq!(r.world().block(ABOVE), BlockId::AIR);

        r.input_button(Button::Space, true, false);
        r.step();
        r.input_button(Button::Space, false, false);
        // Up to where the feet are over the cell on the floor.
        for _ in 0..6 {
            r.step();
        }
        let feet = |r: &Runner<Sandbox>| r.simulation().game().body.unwrap().position.y;
        assert!(feet(&r) > 2.1, "{}", feet(&r));
        tap(&mut r, Button::MouseRight);
        assert_eq!(r.world().block(ABOVE), blocks(&r).stone);
        for _ in 0..30 {
            r.step();
        }
        assert_eq!(feet(&r).to_bits(), 2.0_f32.to_bits(), "stands on it");
    }

    /// A body over two columns keeps both clear, the camera's cell or not.
    #[test]
    fn no_block_is_placed_in_any_cell_of_the_body() {
        // The camera is in column 4; the body reaches into column 5.
        let mut r = standing_at(Vec3::new(4.9, 1.0, 16.5));
        let beside = WorldPos::new(5, 1, 16);
        let eye = r.simulation().game().position;
        let aim = Vec3::new(5.1, 1.0, 16.5);
        let pitch_and_yaw = looking(eye, aim);
        // Turned by the mouse from straight down, `yaw` 0, to `aim`.
        let sensitivity = r.simulation().game().sensitivity;
        r.input_look(Vec2::new(
            (0.0 - pitch_and_yaw.0).rem_euclid(std::f32::consts::TAU) / sensitivity,
            (-MAX_PITCH - pitch_and_yaw.1) / sensitivity,
        ));
        r.step();
        let frame = frame_of(&r);
        let hit = r
            .world()
            .raycast(&Ray {
                origin: eye,
                direction: frame.camera.forward(),
                reach: REACH,
            })
            .unwrap();
        assert_eq!(hit.before, Some(beside), "the aim");
        tap(&mut r, Button::MouseRight);
        assert_eq!(r.world().block(beside), BlockId::AIR);
    }

    #[test]
    fn nothing_happens_beyond_the_reach() {
        // The floor's top is 8.2 blocks below.
        let mut r = runner_at(30, Vec3::new(4.5, 9.2, 16.5), TOP);
        let stone = blocks(&r).stone;
        tap(&mut r, Button::Digit3);
        for button in [Button::MouseLeft, Button::MouseRight, Button::MouseMiddle] {
            tap(&mut r, button);
        }
        assert_eq!(r.world().block(FLOOR), stone);
        assert_eq!(r.world().block(ABOVE), BlockId::AIR);
        assert_eq!(chosen(&r), blocks(&r).brick, "nothing was copied");
        // 7.9 blocks below is within it.
        let mut r = runner_at(30, Vec3::new(4.5, 8.9, 16.5), TOP);
        tap(&mut r, Button::MouseLeft);
        assert_eq!(r.world().block(FLOOR), BlockId::AIR);
    }

    /// Runs `ticks` ticks with the voice at `percent`.
    fn say(r: &mut Runner<Sandbox>, percent: f32, ticks: u32) {
        r.input_voice(Loudness::new(percent / 100.0));
        for _ in 0..ticks {
            r.step();
        }
    }

    /// A runner that looks straight down a column of six blocks on the floor.
    fn over_a_column(hz: u32) -> Runner<Sandbox> {
        let mut r = runner_at(hz, Vec3::new(4.5, 7.5, 16.5), TOP);
        for _ in 0..6 {
            tap(&mut r, Button::MouseRight);
        }
        assert_eq!(height(&r), 6);
        r
    }

    #[test]
    fn a_shout_breaks_one_block_until_a_pause() {
        for hz in [30, 60] {
            // 0.2 s of ticks.
            let pause = hz / 5;
            let mut r = over_a_column(hz);
            say(&mut r, 80.0, 1);
            assert_eq!(height(&r), 5, "at once, {hz} Hz");
            say(&mut r, 80.0, 3 * hz);
            assert_eq!(height(&r), 5, "however long, {hz} Hz");

            // One tick short of the pause.
            say(&mut r, 0.0, pause - 1);
            say(&mut r, 80.0, 1);
            assert_eq!(height(&r), 5, "a short dip, {hz} Hz");
            // Half of the threshold is not under it, and the ticks of quiet
            // start over after it.
            say(&mut r, 0.0, pause - 1);
            say(&mut r, 10.0, 1);
            say(&mut r, 0.0, pause - 1);
            say(&mut r, 80.0, 1);
            assert_eq!(height(&r), 5, "not in a row, {hz} Hz");
            say(&mut r, 10.0, 2 * pause);
            say(&mut r, 80.0, 1);
            assert_eq!(height(&r), 5, "not quiet enough, {hz} Hz");

            say(&mut r, 9.0, pause);
            assert_eq!(height(&r), 5, "quiet breaks nothing, {hz} Hz");
            say(&mut r, 80.0, 1);
            assert_eq!(height(&r), 4, "after the pause, {hz} Hz");
        }
    }

    #[test]
    fn a_shout_needs_the_loudness_of_the_slider() {
        let mut r = over_a_column(30);
        say(&mut r, 19.0, 30);
        assert_eq!(height(&r), 6, "under the default");
        say(&mut r, 20.0, 1);
        assert_eq!(height(&r), 5, "at the default");

        let shout = r.simulation().game().editing.as_ref().unwrap().shout_param;
        let def = &r.simulation().params()[shout.index()];
        assert_eq!(def.name, "sandbox:shout");
        assert_eq!((def.min, def.max, def.default), (1.0, 100.0, 20.0));
        r.input_param(shout, 60.0);
        // Half of the new threshold is 30: this is quiet enough.
        say(&mut r, 29.0, 6);
        say(&mut r, 59.0, 30);
        assert_eq!(height(&r), 5, "under the slider");
        say(&mut r, 60.0, 1);
        assert_eq!(height(&r), 4, "at the slider");
        r.input_param(shout, 1.0);
        say(&mut r, 0.0, 6);
        say(&mut r, 1.0, 1);
        assert_eq!(height(&r), 3, "lowered");
    }

    #[test]
    fn a_shout_and_the_left_button_on_one_tick_break_one_block() {
        let mut r = over_a_column(30);
        r.input_voice(Loudness::new(0.8));
        tap(&mut r, Button::MouseLeft);
        assert_eq!(height(&r), 5);
    }

    /// A flight of one pose, at `eye`, looking down.
    pub(crate) fn hovering(eye: Vec3) -> Flight {
        // The layout of a flight file (`flight.rs`): magic, version 1, 30 Hz,
        // one pose of position, yaw and pitch.
        let mut bytes = b"HVFL\x01\0\x1e\0\x01\0\0\0".to_vec();
        for value in [eye.x, eye.y, eye.z, 0.0, -1.55] {
            bytes.extend(value.to_le_bytes());
        }
        Flight::parse(&bytes).unwrap()
    }

    fn frame_of(r: &Runner<Sandbox>) -> Frame {
        let mut frame = Frame::default();
        r.simulation().present(&PresentInput::default(), &mut frame);
        frame
    }

    #[test]
    fn nothing_is_edited_or_shown_while_a_flight_plays() {
        let eye = Vec3::new(4.5, 4.0, 16.5);
        let mut game = sandbox_at(eye, TOP);
        game.pilot = crate::flight::Pilot::new(Some(hovering(eye)));
        let mut r = Runner::new(game, TickRate::DEFAULT).unwrap();
        r.step();
        let stone = blocks(&r).stone;
        let shown = frame_of(&r);
        assert!(shown.target.is_some() && shown.crosshair.is_some());
        assert_eq!(shown.cubes.len(), 1);

        tap(&mut r, Button::F);
        r.input_button(Button::MouseLeft, true, false);
        r.input_button(Button::Digit3, true, false);
        // A slider moved while the flight plays is kept; a shout does nothing.
        let shout = r.simulation().game().editing.as_ref().unwrap().shout_param;
        r.input_param(shout, 90.0);
        r.input_voice(Loudness::new(1.0));
        for _ in 0..13 {
            r.step();
        }
        assert_eq!(r.world().block(FLOOR), stone);
        assert_eq!(chosen(&r), stone);
        let kept = r.simulation().game().editing.as_ref().unwrap().shout;
        assert_eq!(kept.to_bits(), 90.0_f32.to_bits());
        r.input_voice(Loudness::ZERO);
        let hidden = frame_of(&r);
        assert_eq!((hidden.target, hidden.crosshair), (None, None));
        assert!(hidden.cubes.is_empty());

        // Once it stops, the player edits again.
        r.input_button(Button::MouseLeft, false, false);
        tap(&mut r, Button::F);
        tap(&mut r, Button::MouseLeft);
        assert_eq!(r.world().block(FLOOR), BlockId::AIR);
    }

    /// The frame asks for the outline and the crosshair, and has the cube of
    /// the chosen block in the lower right of the view, wherever it looks.
    #[test]
    fn the_frame_shows_the_target_the_crosshair_and_the_chosen_block() {
        let mut r = runner_at(30, Vec3::new(4.5, 4.0, 18.0), TOP);
        tap(&mut r, Button::Digit4);
        let frame = frame_of(&r);
        assert_eq!(
            frame.target,
            Some(Target {
                reach: 8.0,
                color: OUTLINE
            })
        );
        assert_eq!(frame.crosshair, Some(CROSSHAIR));
        let [cube] = frame.cubes[..] else {
            panic!("one cube, not {}", frame.cubes.len());
        };
        assert_eq!(cube.color, blocks(&r).color(blocks(&r).grass));
        assert!((cube.size - 0.02).abs() < 1e-6);
        // In the camera's own axes.
        let camera = frame.camera;
        let seen = camera.rotation.inverse() * (cube.center - camera.position);
        let half_height = 0.12 * (camera.fov_y / 2.0).tan();
        let want = Vec3::new(half_height, -0.75 * half_height, -0.12);
        assert!((seen - want).length() < 1e-5, "{seen}");
    }

    /// The script of the scene `editing` leaves the blocks it says, one step a
    /// tick, and ends at the view of the picture.
    #[test]
    fn the_scene_script_breaks_and_places_its_blocks() {
        let mut r = Runner::new(
            Sandbox::new(WorldKind::Shapes).scripted(),
            TickRate::DEFAULT,
        )
        .unwrap();
        for _ in 0..SCENE_STEPS.len() {
            r.step();
        }
        let blocks = blocks(&r);
        for ((x, y, z), want) in [
            ((10, 4, 7), BlockId::AIR),
            ((10, 3, 7), BlockId::AIR),
            ((11, 3, 7), BlockId::AIR),
            ((6, 0, 11), BlockId::AIR),
            ((7, 0, 11), BlockId::AIR),
            ((9, 1, 10), blocks.grass),
            ((9, 2, 10), blocks.grass),
            ((4, 1, 10), blocks.stone),
            ((4, 2, 10), blocks.stone),
        ] {
            let pos = WorldPos::new(x, y, z);
            assert_eq!(r.world().block(pos), want, "({x}, {y}, {z})");
        }
        assert_eq!(chosen(&r), blocks.grass);
        // Later ticks leave the camera there, and alpha 0 shows it.
        r.step();
        let last = SCENE_STEPS[SCENE_STEPS.len() - 1];
        let frame = frame_of(&r);
        assert_eq!(frame.camera.position, last.eye);
        let toward = (last.at - last.eye).normalize();
        assert!(frame.camera.forward().dot(toward) > 0.9999);
        assert_eq!(crate::tests::camera_of(&r, 0.0, Vec2::ZERO), frame.camera);
    }
}
