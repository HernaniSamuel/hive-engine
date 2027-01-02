//! What the sandbox saves of itself (ADR 0032). Which save it opens is the
//! launcher's to say.
//!
//! The engine saves the blocks and the parameters; here is the rest: where the
//! player is and how it looks, the body, the hue, the pause and the
//! interpolation, the chosen block and whether the shapes or the rooms were
//! written. The beacon, a playing flight, the mouse capture and the echo in force
//! are not saved.
//!
//! The bytes, version 1, numbers little-endian, a `bool` one byte, 0 or 1:
//!
//! | What | As |
//! |---|---|
//! | version | `u8` |
//! | world | `u8`: 0 terrain, 1 shapes, 2 rooms, 3 biomes |
//! | mode | `u8`: 0 flying, 1 landing, 2 walking |
//! | camera position, yaw, pitch | 5 `f32` |
//! | whether there is a body | `bool` |
//! | the body: position, velocity, on the ground | 6 `f32` and a `bool`, only if there is one |
//! | hue, as a fraction of a turn, since its ticks depend on the tick rate | `f32` |
//! | paused, interpolate | 2 `bool` |
//! | chosen block's name | `u8` length, then UTF-8 |
//! | whether the shapes or the rooms were written | `bool`, only in those two |

use hive_api::math::Vec3;
use hive_api::{BlockId, RestoreError};

use super::player::Body;
use super::{Blocks, MAX_PITCH, Mode, Sandbox, Scenery};

/// The version of the bytes [`Sandbox::save_state`] writes, the first of them.
const VERSION: u8 = 1;

/// The blocks that can be saved as chosen, with their names in the bytes.
fn choices(blocks: Blocks) -> [(&'static str, BlockId); 14] {
    [
        ("sandbox:stone", blocks.stone),
        ("sandbox:dirt", blocks.dirt),
        ("sandbox:brick", blocks.brick),
        ("sandbox:grass", blocks.grass),
        ("sandbox:scorched", blocks.scorched),
        ("sandbox:sand", blocks.sand),
        ("sandbox:sandstone", blocks.sandstone),
        ("sandbox:snow", blocks.snow),
        ("sandbox:frost", blocks.frost),
        ("sandbox:wood", blocks.wood),
        ("sandbox:leaves", blocks.leaves),
        ("sandbox:needles", blocks.needles),
        ("sandbox:cactus", blocks.cactus),
        ("sandbox:water", blocks.water),
    ]
}

impl Sandbox {
    fn world_byte(&self) -> u8 {
        match self.scenery {
            Scenery::Terrain(ref terrain) if terrain.is_hills() => 0,
            Scenery::Shapes { .. } => 1,
            Scenery::Rooms { .. } => 2,
            Scenery::Terrain(_) => 3,
        }
    }

    /// Appends the game's state to `out`, as the module's table says.
    pub(super) fn save_state(&self, out: &mut Vec<u8>) {
        let mode = match self.mode {
            Mode::Flying => 0,
            Mode::Landing => 1,
            Mode::Walking => 2,
        };
        out.extend([VERSION, self.world_byte(), mode]);
        put_vec3(out, self.position);
        put_f32(out, self.yaw);
        put_f32(out, self.pitch);
        out.push(u8::from(self.body.is_some()));
        if let Some(body) = self.body {
            put_vec3(out, body.position);
            put_vec3(out, body.velocity);
            out.push(u8::from(body.on_ground));
        }
        put_f32(out, self.hue as f32 / self.turn as f32);
        out.extend([u8::from(self.paused), u8::from(self.interpolate)]);
        // A block that has no name here is saved as stone, the block a new game
        // has. Only the first four have a key; the middle button copies the
        // others.
        let name = self
            .blocks
            .zip(self.editing.as_ref())
            .and_then(|(blocks, editing)| {
                choices(blocks)
                    .into_iter()
                    .find(|&(_, id)| id == editing.chosen())
            })
            .map_or("sandbox:stone", |(name, _)| name);
        // Every name is a few bytes.
        out.push(name.len() as u8);
        out.extend_from_slice(name.as_bytes());
        if let Scenery::Shapes { filled } | Scenery::Rooms { filled } = self.scenery {
            out.push(u8::from(filled));
        }
    }

    /// Takes back the state [`save_state`](Self::save_state) wrote. For after
    /// `init`, which declares the blocks and sets the length of a turn.
    ///
    /// # Errors
    ///
    /// A [`RestoreError`], with the game unchanged, for bytes of another
    /// version or of another world, cut short or too long, or with a number
    /// that is not finite or a value that means nothing.
    pub(super) fn restore_state(&mut self, saved: &[u8]) -> Result<(), RestoreError> {
        let mut bytes = Reader(saved);
        let version = bytes.byte()?;
        if version != VERSION {
            return Err(error(format!("version {version} of the state is unknown")));
        }
        if bytes.byte()? != self.world_byte() {
            return Err(error("the state is of another world"));
        }
        let mode = match bytes.byte()? {
            0 => Mode::Flying,
            1 => Mode::Landing,
            2 => Mode::Walking,
            other => return Err(error(format!("{other} is no way of moving"))),
        };
        let position = bytes.vec3()?;
        let yaw = bytes.f32()?;
        let pitch = bytes.f32()?.clamp(-MAX_PITCH, MAX_PITCH);
        let body = if bytes.bool()? {
            Some(Body {
                position: bytes.vec3()?,
                velocity: bytes.vec3()?,
                on_ground: bytes.bool()?,
            })
        } else {
            None
        };
        let fraction = bytes.f32()?;
        let paused = bytes.bool()?;
        let interpolate = bytes.bool()?;
        let length = bytes.byte()?;
        let name = bytes.take(usize::from(length))?;
        let filled = match self.scenery {
            Scenery::Terrain(_) => false,
            Scenery::Shapes { .. } | Scenery::Rooms { .. } => bytes.bool()?,
        };
        if !bytes.0.is_empty() {
            return Err(error("the state is longer than it should be"));
        }

        self.mode = mode;
        (self.position, self.previous_position) = (position, position);
        (self.yaw, self.pitch) = (yaw, pitch);
        self.body = body;
        // The nearest tick of this run's turn.
        let hue = (fraction.rem_euclid(1.0) * self.turn as f32).round() as u32 % self.turn;
        (self.hue, self.previous_hue) = (hue, hue);
        (self.paused, self.interpolate) = (paused, interpolate);
        if let Some((blocks, editing)) = self.blocks.zip(self.editing.as_mut()) {
            let chosen = choices(blocks)
                .into_iter()
                .find(|(known, _)| known.as_bytes() == name)
                .map_or(blocks.stone, |(_, id)| id);
            editing.choose(chosen);
        }
        if let Scenery::Shapes { filled: written } | Scenery::Rooms { filled: written } =
            &mut self.scenery
        {
            *written = filled;
        }
        self.resumed = true;
        Ok(())
    }
}

fn put_f32(out: &mut Vec<u8>, value: f32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn put_vec3(out: &mut Vec<u8>, value: Vec3) {
    for part in value.to_array() {
        put_f32(out, part);
    }
}

fn error(reason: impl Into<String>) -> RestoreError {
    RestoreError(reason.into())
}

/// What is left to read of a saved state.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, length: usize) -> Result<&'a [u8], RestoreError> {
        let (taken, rest) = self
            .0
            .split_at_checked(length)
            .ok_or_else(|| error("the state is cut short"))?;
        self.0 = rest;
        Ok(taken)
    }

    fn byte(&mut self) -> Result<u8, RestoreError> {
        Ok(self.take(1)?[0])
    }

    fn bool(&mut self) -> Result<bool, RestoreError> {
        match self.byte()? {
            0 => Ok(false),
            1 => Ok(true),
            other => Err(error(format!("{other} is neither yes nor no"))),
        }
    }

    /// A finite number.
    fn f32(&mut self) -> Result<f32, RestoreError> {
        let mut bytes = [0; 4];
        bytes.copy_from_slice(self.take(4)?);
        let value = f32::from_le_bytes(bytes);
        if value.is_finite() {
            Ok(value)
        } else {
            Err(error("a number of the state is not finite"))
        }
    }

    fn vec3(&mut self) -> Result<Vec3, RestoreError> {
        Ok(Vec3::new(self.f32()?, self.f32()?, self.f32()?))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use hive::math::Vec2;
    use hive::{
        Button, Frame, Game, OpenError, PresentInput, Ray, Runner, Setup, SetupError, TickInput,
        TickRate, World, WorldPos,
    };
    use hive_api::{StageChunk, StageId, StageWorld, Stages};

    use super::*;
    use crate::islands::Islands;
    use crate::terrain::tests::id_of;
    use crate::tests::{VIEW, assert_views, camera_of, fly, viewing};
    use crate::{Blocks, Opening, WorldKind, biomes, trees};

    const HZ: u32 = 30;

    /// A save as its files stand: each the latest written.
    type Files = BTreeMap<String, Vec<u8>>;

    /// Takes what changed into `files`.
    fn store(r: &mut Runner<Sandbox>, files: &mut Files) {
        for file in r.save() {
            files.insert(
                file.name,
                file.parts.iter().flat_map(|part| part.to_vec()).collect(),
            );
        }
    }

    fn open(game: Sandbox, hz: u32, files: &Files) -> Runner<Sandbox> {
        let files = files.clone().into_iter().collect();
        Runner::open(game, TickRate::new(hz).unwrap(), files).unwrap()
    }

    /// Presses and releases `button` within one tick, and runs it.
    fn tap(r: &mut Runner<Sandbox>, button: Button) {
        r.input_button(button, true, false);
        r.input_button(button, false, false);
        r.step();
    }

    fn chosen(r: &Runner<Sandbox>) -> BlockId {
        r.simulation().game().editing.as_ref().unwrap().chosen()
    }

    /// The hit of the block under the crosshair.
    fn target(r: &Runner<Sandbox>) -> hive::RayHit {
        let camera = camera_of(r, 1.0, Vec2::ZERO);
        r.world()
            .raycast(&Ray {
                origin: camera.position,
                direction: camera.forward(),
                reach: 8.0,
            })
            .expect("the ground is in reach")
    }

    /// The state that comes back, to compare two games by.
    fn player(r: &Runner<Sandbox>) -> impl PartialEq + std::fmt::Debug + use<> {
        let game = r.simulation().game();
        (
            (game.mode, game.body, game.position),
            (game.yaw, game.pitch),
            (game.paused, game.interpolate),
            chosen(r),
        )
    }

    /// The values of the game's and the terrain's parameters.
    fn params(r: &Runner<Sandbox>) -> Vec<f32> {
        let own = r.simulation().game().params.unwrap();
        let terrain = [
            "sandbox:seed",
            "sandbox:amplitude",
            "sandbox:wavelength",
            "sandbox:octaves",
            "sandbox:roughness",
            "sandbox:view_distance",
        ]
        .map(|name| id_of(r, name));
        [
            own.saturation,
            own.value,
            own.speed,
            own.sensitivity,
            own.walk_speed,
            own.jump_height,
            own.gravity,
        ]
        .into_iter()
        .chain(terrain)
        .map(|id| r.param_value(id))
        .collect()
    }

    /// Edits in two terrains, the player and the parameters are all there in a
    /// second run over the files (the M11 plan's "Done when").
    #[test]
    fn a_second_run_finds_the_blocks_the_player_and_the_parameters() {
        let mut r = Runner::new(
            Sandbox::in_window(WorldKind::Terrain),
            TickRate::new(HZ).unwrap(),
        )
        .unwrap();
        // Flat ground and little of it, quick to generate.
        r.input_param(id_of(&r, "sandbox:amplitude"), 0.0);
        r.input_param(id_of(&r, "sandbox:view_distance"), 4.0);
        let load = |r: &mut Runner<Sandbox>| {
            r.step();
            r.finish_loading();
        };
        load(&mut r);
        // Lands, then looks 45 degrees down at the ground ahead.
        r.step();
        assert_eq!(r.simulation().game().mode, Mode::Walking);
        r.input_look(Vec2::new(0.0, 45.0_f32.to_radians() / 0.002));
        r.step();

        // In the first terrain, a block broken.
        let broken = target(&r).block;
        tap(&mut r, Button::MouseLeft);
        assert_eq!(r.world().block(broken), BlockId::AIR);

        // In the second, which is as flat, a brick placed to the side.
        r.input_param(id_of(&r, "sandbox:seed"), 8.0);
        load(&mut r);
        assert_ne!(r.world().block(broken), BlockId::AIR);
        for _ in 0..HZ {
            fly(&mut r, &[Button::D], Vec2::ZERO);
        }
        let placed = target(&r).before.expect("above the ground");
        tap(&mut r, Button::Digit3);
        tap(&mut r, Button::MouseRight);
        let brick = r.simulation().game().blocks.unwrap().brick;
        assert_eq!(r.world().block(placed), brick);

        let saturation = r.simulation().game().params.unwrap().saturation;
        r.input_param(saturation, 0.25);
        tap(&mut r, Button::P);
        for _ in 0..5 {
            r.step();
        }
        let mut files = Files::new();
        store(&mut r, &mut files);
        assert!(files.keys().any(|name| name.starts_with("region.1.")));
        assert!(files.keys().any(|name| name.starts_with("region.2.")));

        let mut again = open(Sandbox::in_window(WorldKind::Terrain), HZ, &files);
        assert_eq!(player(&again), player(&r));
        assert_eq!(again.simulation().game().hue, r.simulation().game().hue);
        assert_eq!(params(&again), params(&r));
        assert_eq!(chosen(&again), brick);
        // The body does not move while its ground loads, nor after.
        load(&mut again);
        load(&mut again);
        let (before, after) = (r.simulation().game(), again.simulation().game());
        assert_eq!(after.body.unwrap().position, before.body.unwrap().position);
        assert_eq!(after.position, before.position);
        assert!(after.body.unwrap().on_ground);
        assert_eq!(again.world().block(placed), brick);
        assert_ne!(again.world().block(broken), BlockId::AIR);
        again.input_param(id_of(&again, "sandbox:seed"), 7.0);
        load(&mut again);
        assert_eq!(again.world().block(broken), BlockId::AIR);
        assert_ne!(again.world().block(placed), brick);
    }

    /// A game in the shapes with its body standing on the floor, clear of the
    /// stairs and the sphere.
    fn walking(hz: u32) -> Runner<Sandbox> {
        let mut game = Sandbox::new(WorldKind::Shapes);
        let body = Body::at(Vec3::new(25.5, 1.0, 5.5));
        (game.mode, game.body) = (Mode::Walking, Some(body));
        (game.position, game.previous_position) = (body.eyes(), body.eyes());
        let mut r = Runner::new(game, TickRate::new(hz).unwrap()).unwrap();
        r.step();
        r
    }

    /// Walking, flying and landing each come back, also at another tick rate,
    /// with the hue at the same point of its turn.
    #[test]
    fn every_way_of_moving_comes_back_at_any_tick_rate() {
        let walking = walking(HZ);
        let mut flying = self::walking(HZ);
        tap(&mut flying, Button::G);
        for _ in 0..10 {
            fly(&mut flying, &[Button::Space], Vec2::new(30.0, 10.0));
        }
        tap(&mut flying, Button::I);
        let mut landing = Runner::new(
            Sandbox::in_window(WorldKind::Terrain),
            TickRate::new(HZ).unwrap(),
        )
        .unwrap();
        landing.input_look(Vec2::new(100.0, 50.0));
        landing.step();

        for (mut r, world, mode) in [
            (walking, WorldKind::Shapes, Mode::Walking),
            (flying, WorldKind::Shapes, Mode::Flying),
            (landing, WorldKind::Terrain, Mode::Landing),
        ] {
            assert_eq!(r.simulation().game().mode, mode);
            let mut files = Files::new();
            store(&mut r, &mut files);
            for hz in [HZ, 144] {
                let again = open(Sandbox::in_window(world), hz, &files);
                assert_eq!(player(&again), player(&r), "{mode:?} at {hz} Hz");
                let turn = |r: &Runner<Sandbox>| {
                    let game = r.simulation().game();
                    game.hue as f32 / game.turn as f32
                };
                assert!(
                    (turn(&again) - turn(&r)).abs() < 0.5 / (10 * hz) as f32 + 1e-6,
                    "{} and {}",
                    turn(&again),
                    turn(&r)
                );
                let game = again.simulation().game();
                assert_eq!(game.previous_hue, game.hue);
                assert_eq!(game.previous_position, game.position);
            }
        }
    }

    /// A flying player that left its body behind finds it there.
    #[test]
    fn a_body_left_behind_stays_behind() {
        let mut r = walking(HZ);
        tap(&mut r, Button::G);
        for _ in 0..30 {
            fly(&mut r, &[Button::Space], Vec2::ZERO);
        }
        let mut files = Files::new();
        store(&mut r, &mut files);
        let mut again = open(Sandbox::in_window(WorldKind::Shapes), HZ, &files);
        for _ in 0..3 {
            again.step();
        }
        let game = again.simulation().game();
        assert_eq!(game.body, r.simulation().game().body);
        assert_eq!(game.position, r.simulation().game().position);
    }

    /// The view given goes over the camera and the way of moving that a save
    /// restored, on the first tick after it; the body stays as saved.
    #[test]
    fn a_view_goes_over_what_a_save_restored() {
        for world in WorldKind::ALL {
            // The terrain still waits to land, the rooms walk.
            let game = Sandbox::in_window(world);
            let mut r = Runner::new(game, TickRate::new(HZ).unwrap()).unwrap();
            r.step();
            let mut files = Files::new();
            store(&mut r, &mut files);
            let mut again = open(viewing(world, Opening::Window, VIEW), HZ, &files);
            again.step();
            assert_views(camera_of(&again, 0.0, Vec2::ZERO), VIEW, -0.3);
            let game = again.simulation().game();
            assert_eq!(game.mode, Mode::Flying, "{world:?}");
            assert_eq!(game.body, r.simulation().game().body, "{world:?}");
        }
        // A body left far from its world's start.
        let mut r = walking(HZ);
        r.step();
        let mut files = Files::new();
        store(&mut r, &mut files);
        let game = viewing(WorldKind::Shapes, Opening::Window, VIEW);
        let mut again = open(game, HZ, &files);
        again.step();
        assert_views(camera_of(&again, 1.0, Vec2::ZERO), VIEW, -0.3);
        assert_eq!(again.simulation().game().body, r.simulation().game().body);
    }

    /// The shapes are written by a new game only: what was broken out of them
    /// stays broken.
    #[test]
    fn the_shapes_are_not_written_a_second_time() {
        let mut r = walking(HZ);
        // Down at the floor.
        r.input_look(Vec2::new(0.0, 45.0_f32.to_radians() / 0.002));
        r.step();
        let broken = target(&r).block;
        tap(&mut r, Button::MouseLeft);
        assert_eq!(r.world().block(broken), BlockId::AIR);
        let mut files = Files::new();
        store(&mut r, &mut files);
        let mut again = open(Sandbox::in_window(WorldKind::Shapes), HZ, &files);
        again.step();
        assert_eq!(again.world().block(broken), BlockId::AIR);
        assert_ne!(again.world().block(WorldPos::new(0, 0, 0)), BlockId::AIR);
    }

    /// A game with the four blocks the sandbox had before `sandbox:scorched`,
    /// which writes one of each and saves `state` as its own.
    struct Older {
        state: Vec<u8>,
        blocks: Vec<BlockId>,
    }

    impl Game for Older {
        fn init(&mut self, setup: &mut Setup) -> Result<(), SetupError> {
            for name in [
                "sandbox:stone",
                "sandbox:dirt",
                "sandbox:brick",
                "sandbox:grass",
            ] {
                self.blocks.push(setup.block(&hive_api::BlockDef {
                    name: name.to_owned(),
                    color: hive_api::Color::default(),
                    opaque: true,
                    textures: None,
                })?);
            }
            Ok(())
        }

        fn tick(&mut self, _: &TickInput, world: &mut World) {
            for (x, &block) in (0..).zip(&self.blocks) {
                world.set_block(WorldPos::new(x, 1, 0), block).unwrap();
            }
        }

        fn present(&self, _: &PresentInput, _: &mut Frame) {}

        fn save(&self, out: &mut Vec<u8>) {
            out.extend_from_slice(&self.state);
        }
    }

    #[test]
    fn a_save_from_before_the_scorched_block_opens_with_it_declared() {
        let older = Older {
            state: state_of(&walking(HZ)),
            blocks: Vec::new(),
        };
        let mut older = Runner::new(older, TickRate::new(HZ).unwrap()).unwrap();
        older.step();
        let mut files = Files::new();
        for file in older.save() {
            files.insert(
                file.name,
                file.parts.iter().flat_map(|part| part.to_vec()).collect(),
            );
        }

        let r = open(Sandbox::in_window(WorldKind::Shapes), HZ, &files);
        let blocks = r.simulation().game().blocks.unwrap();
        for (x, block) in (0..).zip([blocks.stone, blocks.dirt, blocks.brick, blocks.grass]) {
            assert_eq!(r.world().block(WorldPos::new(x, 1, 0)), block);
        }
        assert_eq!(blocks.scorched.index(), 5);
    }

    /// A save of the rooms opens again as it was left, its broken block not
    /// written anew, and as no other world; nor do the rooms open theirs.
    #[test]
    fn a_save_of_the_rooms_opens_as_the_rooms_only() {
        let mut r = Runner::new(
            Sandbox::in_window(WorldKind::Rooms),
            TickRate::new(HZ).unwrap(),
        )
        .unwrap();
        r.step();
        // Down at the floor.
        r.input_look(Vec2::new(0.0, 45.0_f32.to_radians() / 0.002));
        r.step();
        let broken = target(&r).block;
        tap(&mut r, Button::MouseLeft);
        assert_eq!(r.world().block(broken), BlockId::AIR);
        let mut files = Files::new();
        store(&mut r, &mut files);

        let mut again = open(Sandbox::in_window(WorldKind::Rooms), HZ, &files);
        assert_eq!(player(&again), player(&r));
        again.step();
        assert_eq!(again.world().block(broken), BlockId::AIR);
        assert_ne!(again.world().block(WorldPos::new(0, 0, 0)), BlockId::AIR);

        let rooms = state_of(&r);
        for other in [WorldKind::Terrain, WorldKind::Shapes, WorldKind::Biomes] {
            let opened = open_over(other, &rooms);
            assert!(matches!(opened, Err(OpenError::Game(_))), "{opened:?}");
        }
        for other in [
            walking(HZ),
            Runner::new(Sandbox::new(WorldKind::Terrain), TickRate::new(HZ).unwrap()).unwrap(),
        ] {
            let opened = open_over(WorldKind::Rooms, &state_of(&other));
            assert!(matches!(opened, Err(OpenError::Game(_))), "{opened:?}");
        }
    }

    /// The bytes of the terrain and of the shapes, written out by hand: a
    /// third world changes neither.
    #[test]
    fn the_other_worlds_save_the_bytes_they_did() {
        let bytes = |world, world_byte: u8| {
            let mut game = Sandbox::new(world);
            game.position = Vec3::new(1.0, 2.0, 3.0);
            (game.yaw, game.pitch) = (0.5, -0.25);
            let mut got = Vec::new();
            game.save(&mut got);
            // Version 1, the world, flying; then position, yaw and pitch; no
            // body; hue 0, not paused, interpolating; the chosen block.
            let mut want = vec![1, world_byte, 0];
            want.extend([0, 0, 0x80, 0x3f, 0, 0, 0, 0x40, 0, 0, 0x40, 0x40]);
            want.extend([0, 0, 0, 0x3f, 0, 0, 0x80, 0xbe]);
            want.extend([0, 0, 0, 0, 0, 0, 1, 13]);
            want.extend_from_slice(b"sandbox:stone");
            (got, want)
        };
        let (got, want) = bytes(WorldKind::Terrain, 0);
        assert_eq!(got, want);
        let (got, want) = bytes(WorldKind::Biomes, 3);
        assert_eq!(got, want);
        // The shapes add whether they were written.
        let (got, mut want) = bytes(WorldKind::Shapes, 1);
        want.push(0);
        assert_eq!(got, want);
    }

    /// A game that saves the bytes it is given, to hand the sandbox any state.
    struct Forged(Vec<u8>);

    impl Game for Forged {
        fn init(&mut self, _: &mut Setup) -> Result<(), SetupError> {
            Ok(())
        }

        fn tick(&mut self, _: &TickInput, _: &mut World) {}

        fn present(&self, _: &PresentInput, _: &mut Frame) {}

        fn save(&self, out: &mut Vec<u8>) {
            out.extend_from_slice(&self.0);
        }
    }

    /// A world of biomes comes back with its player, its sliders and its
    /// blocks, and no other world opens its save.
    #[test]
    fn a_save_of_the_biomes_opens_as_the_biomes_only() {
        let rate = TickRate::new(HZ).unwrap();
        let mut r = Runner::new(Sandbox::in_window(WorldKind::Biomes), rate).unwrap();
        r.input_param(id_of(&r, "sandbox:view_distance"), 8.0);
        r.input_param(id_of(&r, "sandbox:biome_size"), 2048.0);
        r.step();
        r.finish_loading();
        r.step();
        assert_eq!(r.simulation().game().mode, Mode::Walking);
        // Straight down, at the ground under the body's feet.
        r.input_look(Vec2::new(0.0, 4000.0));
        r.step();
        let broken = target(&r).block;
        tap(&mut r, Button::MouseLeft);
        tap(&mut r, Button::Digit3);
        let mut files = Files::new();
        store(&mut r, &mut files);
        assert_eq!(r.world().block(broken), BlockId::AIR);

        let mut again = open(Sandbox::in_window(WorldKind::Biomes), HZ, &files);
        assert_eq!(player(&again), player(&r));
        assert_eq!(
            again
                .param_value(id_of(&again, "sandbox:biome_size"))
                .to_bits(),
            2048.0_f32.to_bits()
        );
        again.step();
        again.finish_loading();
        assert_eq!(again.world().block(broken), BlockId::AIR);
        assert!(matches!(
            open_over(WorldKind::Terrain, &state_of(&r)),
            Err(OpenError::Game(_))
        ));
    }

    /// Where [`BeforeTrees`] builds a brick: in the air beside the player, over
    /// the forest that is there now.
    const BUILT: WorldPos = WorldPos::new(-178, 100, 80);

    /// The world of biomes as M20 had it, before the trees: its nine blocks,
    /// four biomes and the sliders of its land, with no `sandbox:trees`. It
    /// asks for that world around a player flying at (-180, 100, 80), builds a
    /// brick in it and saves the state M20 did.
    struct BeforeTrees {
        brick: BlockId,
    }

    impl Game for BeforeTrees {
        fn init(&mut self, setup: &mut Setup) -> Result<(), SetupError> {
            let mut blocks = Vec::new();
            for name in [
                "stone",
                "dirt",
                "brick",
                "grass",
                "scorched",
                "sand",
                "sandstone",
                "snow",
                "frost",
            ] {
                blocks.push(setup.block(&hive_api::BlockDef {
                    name: format!("sandbox:{name}"),
                    color: hive_api::Color::default(),
                    opaque: true,
                    textures: None,
                })?);
            }
            let [stone, dirt, brick, grass, _, sand, sandstone, snow, frost] = blocks[..] else {
                unreachable!("nine names");
            };
            self.brick = brick;
            // M20's table: name, climate, base, amplitude and wavelength,
            // octaves and roughness, then surface, soil and rock.
            for (name, climate, (base, amplitude, wavelength), (octaves, roughness), land) in [
                (
                    "plains",
                    (0.55, 0.60),
                    (68.0, 10.0, 220.0),
                    (4, 0.45),
                    [grass, dirt, stone],
                ),
                (
                    "desert",
                    (0.85, 0.20),
                    (72.0, 16.0, 140.0),
                    (3, 0.40),
                    [sand, sandstone, stone],
                ),
                (
                    "mountains",
                    (0.35, 0.35),
                    (150.0, 130.0, 420.0),
                    (6, 0.50),
                    [stone, stone, stone],
                ),
                (
                    "tundra",
                    (0.12, 0.60),
                    (70.0, 14.0, 260.0),
                    (4, 0.45),
                    [frost, dirt, stone],
                ),
            ] {
                let [surface, soil, rock] = land;
                setup.biome(hive_api::BiomeDef {
                    name: format!("sandbox:{name}"),
                    color: hive_api::Color::default(),
                    climate: hive_api::Climate {
                        temperature: climate.0,
                        humidity: climate.1,
                    },
                    land: hive_api::TerrainDef {
                        base_height: base,
                        amplitude,
                        wavelength,
                        octaves,
                        roughness,
                        soil_depth: 3,
                        surface,
                        soil,
                        rock,
                    },
                    high: (name == "mountains").then_some(hive_api::HighGround {
                        from: 170.0,
                        surface: snow,
                        soil: snow,
                    }),
                })?;
            }
            setup.param("sandbox:seed", 0.0..=999.0, 7.0)?;
            setup.param("sandbox:biome_size", 256.0..=8192.0, 2048.0)?;
            setup.param("sandbox:biome_blend", 0.01..=0.5, 0.12)?;
            setup.param("sandbox:view_distance", 4.0..=16.0, 4.0)?;
            Ok(())
        }

        fn tick(&mut self, _: &TickInput, world: &mut World) {
            let def = hive_api::WorldGenDef {
                seed: 7,
                land: hive_api::Land::Biomes(hive_api::BiomeLayout {
                    size: 2048.0,
                    blend: 0.12,
                    trees: 1.0,
                    sea: None,
                }),
                stages: Vec::new(),
            };
            let area = hive_api::StreamArea {
                center: WorldPos::new(-180, 100, 80),
                radius: 4,
            };
            world.stream(&def, &area).unwrap();
            if world.is_loaded(BUILT) {
                world.set_block(BUILT, self.brick).unwrap();
            }
        }

        fn present(&self, _: &PresentInput, _: &mut Frame) {}

        fn save(&self, out: &mut Vec<u8>) {
            // Version 1, the biomes, flying; position (-180, 100, 80), yaw 0.5,
            // pitch -0.25; no body; hue 0, not paused, interpolating; brick.
            out.extend([1, 3, 0]);
            out.extend([0, 0, 0x34, 0xc3, 0, 0, 0xc8, 0x42, 0, 0, 0xa0, 0x42]);
            out.extend([0, 0, 0, 0x3f, 0, 0, 0x80, 0xbe]);
            out.extend([0, 0, 0, 0, 0, 0, 1, 13]);
            out.extend_from_slice(b"sandbox:brick");
        }
    }

    /// A save made before the trees opens over its terrain's record, which has
    /// no trees: the player and the sliders come back, `sandbox:trees` takes
    /// its default, the trees grow and what was built goes out of view.
    #[test]
    fn a_save_of_the_biomes_from_before_the_trees_opens() {
        let rate = TickRate::new(HZ).unwrap();
        let mut older = Runner::new(
            BeforeTrees {
                brick: BlockId::AIR,
            },
            rate,
        )
        .unwrap();
        older.step();
        older.finish_loading();
        older.step();
        assert_eq!(older.world().block(BUILT), older.simulation().game().brick);
        let mut files = Files::new();
        for file in older.save() {
            files.insert(
                file.name,
                file.parts.iter().flat_map(|part| part.to_vec()).collect(),
            );
        }
        // A terrain's record is written with its edited chunks alone.
        assert!(files.keys().any(|name| name.starts_with("region.")));

        let mut r = open(Sandbox::in_window(WorldKind::Biomes), HZ, &files);
        // No sea, so that the ground is the one the save was made over; the sea
        // has its own test.
        r.input_param(id_of(&r, "sandbox:sea"), 0.0);
        r.step();
        r.finish_loading();
        let game = r.simulation().game();
        assert_eq!(game.mode, Mode::Flying);
        assert_eq!(game.position, Vec3::new(-180.0, 100.0, 80.0));
        let blocks = game.blocks.unwrap();
        assert_eq!(chosen(&r), blocks.brick);
        assert_eq!(
            r.param_value(id_of(&r, "sandbox:biome_size")).to_bits(),
            2048.0_f32.to_bits()
        );
        assert_eq!(
            r.param_value(id_of(&r, "sandbox:trees")).to_bits(),
            1.0_f32.to_bits()
        );
        let wood = (0..320).any(|y| {
            (-196..-164)
                .any(|x| (64..96).any(|z| r.world().block(WorldPos::new(x, y, z)) == blocks.wood))
        });
        assert!(wood, "no tree around the player");
        assert_eq!(r.world().block(BUILT), BlockId::AIR);
    }

    /// The milestones whose world of biomes an [`OlderBiomes`] game has.
    #[derive(Clone, Copy, PartialEq, PartialOrd)]
    enum Age {
        /// Before the sea.
        M21,
        /// With the sea, before the islands.
        M22a,
        /// With the islands, before the villages.
        M23a,
    }

    /// The world of biomes as an older milestone had it: its blocks, its biomes,
    /// trees and islands, which are those of today, and its sliders, all at
    /// their defaults. It asks for that world around the same player as
    /// [`BeforeTrees`], builds its brick and saves the state those did.
    struct OlderBiomes {
        age: Age,
        brick: BlockId,
        water: BlockId,
        sand: BlockId,
        /// From M23a on, once declared.
        islands: Option<Islands>,
    }

    impl OlderBiomes {
        fn new(age: Age) -> Self {
            Self {
                age,
                brick: BlockId::AIR,
                water: BlockId::AIR,
                sand: BlockId::AIR,
                islands: None,
            }
        }
    }

    /// The code of M23a's one stage.
    struct IslandsAlone(Islands);

    impl Stages for IslandsAlone {
        fn copy(&self) -> Box<dyn Stages> {
            Box::new(Self(self.0.copy()))
        }

        fn start(&mut self, world: &StageWorld) {
            self.0.start(world);
        }

        fn run(&mut self, _: StageId, chunk: &mut StageChunk<'_>) {
            self.0.run(chunk);
        }
    }

    impl Game for OlderBiomes {
        fn init(&mut self, setup: &mut Setup) -> Result<(), SetupError> {
            let mut block = |name: &str| {
                setup.block(&hive_api::BlockDef {
                    name: format!("sandbox:{name}"),
                    color: hive_api::Color::default(),
                    opaque: true,
                    textures: None,
                })
            };
            let blocks = Blocks {
                stone: block("stone")?,
                dirt: block("dirt")?,
                brick: block("brick")?,
                grass: block("grass")?,
                scorched: block("scorched")?,
                sand: block("sand")?,
                sandstone: block("sandstone")?,
                snow: block("snow")?,
                frost: block("frost")?,
                wood: block("wood")?,
                leaves: block("leaves")?,
                needles: block("needles")?,
                cactus: block("cactus")?,
                // M21 had no water, and neither its biomes nor its trees ask.
                water: if self.age > Age::M21 {
                    block("water")?
                } else {
                    BlockId::AIR
                },
            };
            (self.brick, self.water, self.sand) = (blocks.brick, blocks.water, blocks.sand);
            biomes::declare(setup, blocks)?;
            trees::declare(setup, blocks)?;
            setup.param("sandbox:seed", 0.0..=999.0, 7.0)?;
            setup.param("sandbox:biome_size", 256.0..=8192.0, 1024.0)?;
            setup.param("sandbox:biome_blend", 0.01..=0.5, 0.12)?;
            setup.param("sandbox:trees", 0.0..=2.0, 1.0)?;
            if self.age > Age::M21 {
                setup.param("sandbox:sea", 0.0..=0.95, 0.4)?;
                setup.param("sandbox:sea_level", 0.0..=128.0, 62.0)?;
                setup.param("sandbox:sea_size", 512.0..=8192.0, 3000.0)?;
            }
            if self.age > Age::M22a {
                setup.param("sandbox:islands", 0.0..=1.0, 1.0)?;
                // Written out, since a save has it.
                let stage = setup.stage(hive_api::StageDef {
                    name: "sandbox:islands".to_owned(),
                    version: 1,
                    values: vec!["amount".to_owned()],
                    ..hive_api::StageDef::default()
                })?;
                self.islands = Some(Islands::new(stage, blocks));
            }
            setup.param("sandbox:view_distance", 4.0..=16.0, 4.0)?;
            Ok(())
        }

        fn stages(&self) -> Option<Box<dyn Stages>> {
            let islands = self.islands.as_ref()?;
            Some(Box::new(IslandsAlone(islands.copy())))
        }

        fn tick(&mut self, _: &TickInput, world: &mut World) {
            let def = hive_api::WorldGenDef {
                seed: 7,
                land: hive_api::Land::Biomes(hive_api::BiomeLayout {
                    size: 1024.0,
                    blend: 0.12,
                    trees: 1.0,
                    sea: (self.age > Age::M21).then_some(hive_api::SeaDef {
                        level: 62.0,
                        share: 0.4,
                        size: 3000.0,
                        coast: 160.0,
                        depth: 30.0,
                        beach_height: 2,
                        water: self.water,
                        floor: self.sand,
                        beach: self.sand,
                    }),
                }),
                stages: self
                    .islands
                    .iter()
                    .map(|islands| hive_api::StageUse {
                        stage: islands.id,
                        place: hive_api::Place::AfterTrees,
                        values: vec![1.0],
                    })
                    .collect(),
            };
            let area = hive_api::StreamArea {
                center: WorldPos::new(-180, 100, 80),
                radius: 4,
            };
            world.stream(&def, &area).unwrap();
            if world.is_loaded(BUILT) {
                world.set_block(BUILT, self.brick).unwrap();
            }
        }

        fn present(&self, _: &PresentInput, _: &mut Frame) {}

        fn save(&self, out: &mut Vec<u8>) {
            BeforeTrees { brick: self.brick }.save(out);
        }
    }

    /// The save of the [`OlderBiomes`] game of `age` with its brick built, and the
    /// sandbox opened over it, after a tick, all loaded.
    fn opened_over_older(age: Age) -> Runner<Sandbox> {
        let rate = TickRate::new(HZ).unwrap();
        let mut older = Runner::new(OlderBiomes::new(age), rate).unwrap();
        older.step();
        older.finish_loading();
        older.step();
        assert_eq!(older.world().block(BUILT), older.simulation().game().brick);
        let mut files = Files::new();
        for file in older.save() {
            files.insert(
                file.name,
                file.parts.iter().flat_map(|part| part.to_vec()).collect(),
            );
        }

        let mut r = open(Sandbox::in_window(WorldKind::Biomes), HZ, &files);
        r.step();
        r.finish_loading();
        assert_eq!(
            r.simulation().game().position,
            Vec3::new(-180.0, 100.0, 80.0)
        );
        r
    }

    /// A save made before the sea opens: under the sea's default the ground is
    /// another, so what was built is not there, and with `sandbox:sea`,
    /// `sandbox:islands` and `sandbox:villages` at 0 the world of M21 is back with
    /// its brick.
    #[test]
    fn a_save_from_before_the_sea_has_its_brick_at_sea_zero() {
        let mut r = opened_over_older(Age::M21);
        let brick = r.simulation().game().blocks.unwrap().brick;
        assert_ne!(r.world().block(BUILT), brick);
        for name in ["sandbox:sea", "sandbox:islands", "sandbox:villages"] {
            r.input_param(id_of(&r, name), 0.0);
        }
        r.step();
        r.finish_loading();
        assert_eq!(r.world().block(BUILT), brick);
    }

    /// A save made before a stage opens with what it makes, which is another
    /// terrain, so what was built is not there; with the stage's slider at 0 the
    /// older world is back with its brick, which goes and comes again with the
    /// slider. A save of M22a has neither islands nor villages, and one of M23a
    /// the islands alone.
    #[test]
    fn an_older_save_has_its_brick_without_the_stages_made_since() {
        for (age, without, slider) in [
            (Age::M22a, Some("sandbox:villages"), "sandbox:islands"),
            (Age::M23a, None, "sandbox:villages"),
        ] {
            let mut r = opened_over_older(age);
            let brick = r.simulation().game().blocks.unwrap().brick;
            for name in ["sandbox:islands", "sandbox:villages"] {
                let value = r.param_value(id_of(&r, name));
                assert_eq!(value.to_bits(), 1.0_f32.to_bits(), "{name}");
            }
            assert_ne!(r.world().block(BUILT), brick);
            if let Some(name) = without {
                r.input_param(id_of(&r, name), 0.0);
            }
            for (amount, there) in [(0.0, true), (0.5, false), (0.0, true)] {
                r.input_param(id_of(&r, slider), amount);
                r.step();
                r.finish_loading();
                let found = r.world().block(BUILT) == brick;
                assert_eq!(found, there, "{slider} at {amount}");
            }
        }
    }

    /// The sandbox's `world` opened over a save whose game state is `state`.
    fn open_over(world: WorldKind, state: &[u8]) -> Result<Runner<Sandbox>, OpenError> {
        let mut forged = Runner::new(Forged(state.to_vec()), TickRate::DEFAULT).unwrap();
        let files = forged
            .save()
            .into_iter()
            .map(|file| (file.name, file.parts.concat()))
            .collect();
        Runner::open(Sandbox::new(world), TickRate::DEFAULT, files)
    }

    /// The state of a walking game in the shapes, as it saves it.
    fn state_of(r: &Runner<Sandbox>) -> Vec<u8> {
        let mut state = Vec::new();
        r.simulation().game().save(&mut state);
        state
    }

    /// The chosen block comes back by name; a name the keys do not choose
    /// comes back as stone, and so does a chosen block of another kind.
    #[test]
    fn the_chosen_block_comes_back_by_name() {
        let mut r = walking(HZ);
        let blocks = r.simulation().game().blocks.unwrap();
        for (button, block) in [
            (Button::Digit2, blocks.dirt),
            (Button::Digit3, blocks.brick),
            (Button::Digit4, blocks.grass),
            (Button::Digit1, blocks.stone),
        ] {
            tap(&mut r, button);
            let again = open_over(WorldKind::Shapes, &state_of(&r)).unwrap();
            assert_eq!(chosen(&again), block);
        }
        // The blocks without a key, which the middle button copies.
        for (name, block) in [
            ("sandbox:scorched", blocks.scorched),
            ("sandbox:sand", blocks.sand),
            ("sandbox:sandstone", blocks.sandstone),
            ("sandbox:snow", blocks.snow),
            ("sandbox:frost", blocks.frost),
            ("sandbox:wood", blocks.wood),
            ("sandbox:leaves", blocks.leaves),
            ("sandbox:needles", blocks.needles),
            ("sandbox:cactus", blocks.cactus),
            ("sandbox:water", blocks.water),
        ] {
            let mut state = state_of(&r);
            let filled = state.pop().unwrap();
            // Over the name of stone, the block chosen last, and its length.
            state.truncate(state.len() - 1 - "sandbox:stone".len());
            state.push(name.len() as u8);
            state.extend_from_slice(name.as_bytes());
            state.push(filled);
            let again = open_over(WorldKind::Shapes, &state).unwrap();
            assert_eq!(chosen(&again), block, "{name}");
            let mut saved = Vec::new();
            again.simulation().game().save(&mut saved);
            assert_eq!(saved, state, "{name}");
        }

        tap(&mut r, Button::Digit3);
        // The name is before the last byte, `filled`.
        let mut state = state_of(&r);
        let end = state.len() - 1;
        state[end - 1] = b'z';
        let again = open_over(WorldKind::Shapes, &state).unwrap();
        assert_eq!(chosen(&again), blocks.stone);

        let mut game = Sandbox::new(WorldKind::Shapes);
        game.blocks = Some(blocks);
        let mut unnamed = Vec::new();
        game.save(&mut unnamed);
        assert!(unnamed.windows(13).any(|bytes| bytes == b"sandbox:stone"));
    }

    /// Bytes of another version or world, cut, too long or with a number that
    /// is not finite are refused, leave the game as it was and keep the save
    /// from opening.
    #[test]
    fn bad_bytes_are_refused() {
        let state = state_of(&walking(HZ));
        let check = |bytes: &[u8], want: &str| {
            let mut game = Sandbox::new(WorldKind::Shapes);
            let refused = game.restore(bytes).unwrap_err().to_string();
            assert!(refused.contains(want), "{want}: {refused}");
            let new = Sandbox::new(WorldKind::Shapes);
            assert_eq!(
                (game.mode, game.body, game.position, game.yaw, game.hue),
                (new.mode, new.body, new.position, new.yaw, new.hue)
            );
        };
        for length in 0..state.len() {
            check(&state[..length], "cut short");
        }
        check(&[state.as_slice(), &[0]].concat(), "longer");
        let with = |at: usize, value: u8| {
            let mut bytes = state.clone();
            bytes[at] = value;
            bytes
        };
        check(&with(0, 2), "version 2");
        check(&with(1, 0), "another world");
        check(&with(2, 3), "way of moving");
        // Whether there is a body, after the position, yaw and pitch.
        check(&with(23, 2), "neither yes nor no");
        // Where the module's table puts each number of a state with a body.
        for at in [3, 7, 11, 15, 19, 24, 28, 32, 36, 40, 44, 49] {
            for number in [f32::NAN, f32::INFINITY] {
                let mut bytes = state.clone();
                bytes[at..at + 4].copy_from_slice(&number.to_le_bytes());
                check(&bytes, "not finite");
            }
        }
        let opened = open_over(WorldKind::Terrain, &state);
        assert!(matches!(opened, Err(OpenError::Game(_))), "{opened:?}");
    }
}
