//! The sandbox: HIVE's test game, which runs on desktop and in the browser.
//!
//! One chunk of test shapes, lit by the fixed sun of the renderer's shaders: a
//! checkerboard floor of stone and dirt, a staircase of brick and a sphere of
//! grass, with the chunk's edges drawn over them. Each block has 16×16
//! textures, the PNGs in `assets/textures/` (ADR 0016): the same one on every
//! face, except for grass, with a green top, a grass-over-dirt side and a dirt
//! bottom. Each block also has a color of its own, shown when the panel's
//! `textures` toggle is off. The game declares the five textures and the four
//! blocks in `init` and fills the chunk in one batch on its first tick (ADR
//! 0012, 0013). The engine meshes the chunk and
//! draws the mesh of the face-culling mesher (ADR 0014); the `chunks` group of
//! the debug panel switches live between three ways of drawing it, which look
//! the same: `cubes` (one instanced cube per block, M3), `naive` (a mesh with
//! every face of every block) and `culling` (a mesh without the faces that
//! blocks hide), and its `remesh every frame` toggle makes the engine build the
//! chunk again in every frame, as editing blocks does. The game knows none of
//! this: it only places blocks. Behind it is a background whose
//! hue turns once every 10 seconds, and a camera to fly around the chunk. The
//! simulation computes the hue at the tick rate and the
//! presentation interpolates it between ticks, so the color glides at any
//! frame rate; at a low tick rate (`--tick-rate 2`) the difference between the
//! two is easy to see. P pauses and resumes the turning, and I switches
//! interpolation off and on: both are actions, applied on a tick (ADR 0004,
//! 0005).
//!
//! The camera flies with W/A/S/D along the view, Space and Left Shift up and
//! down, Left Control four times faster; the mouse turns it once the window has
//! captured it (a left click; ADR 0009). The tick turns first and then moves,
//! both in the game's state; `present` shows the latest orientation plus the
//! motion still pending through the same clamp, so the view follows the mouse
//! before the next tick has seen it, and interpolates only the position.
//!
//! The saturation and the value of the color, the flying speed and the mouse
//! sensitivity are parameters (`sandbox:saturation`, `sandbox:value`,
//! `sandbox:speed`, `sandbox:sensitivity`, ADR 0007): the debug panel shows a
//! slider for each, and a change reaches the game on the next tick.
//!
//! `cargo run -p sandbox -- --screenshot chunk` renders the scene `chunk` (the
//! start view after a fixed number of ticks, the culling mesh, chunk borders on) to
//! `target/screenshots/chunk.png` without opening a window, and exits: how
//! agents see what a step draws. The scene `panel` is the same with the debug
//! panel; `wireframe` is the same as `chunk` with the edges of every visible
//! triangle drawn over the faces, and `xray` is the naive mesh with the edges of
//! the hidden faces too (the panel's `wireframe` choice, `on` and `x-ray`). It is
//! desktop only and takes no other argument.
//!
//! It depends only on `hive` (layer 5 of `docs/ARCHITECTURE.md`) and has no
//! `cfg` for the platform: `hive::run` and `hive::screenshot` do that work.

use std::error::Error;
use std::f32::consts::TAU;
use std::fmt;
use std::fs;
use std::io::Write as _;
use std::path::PathBuf;

use hive::math::{Quat, Vec3};
use hive::{
    ActionId, BlockDef, BlockId, BlockTextures, Button, Camera, ChunkDrawing, Color, Config, Frame,
    Game, Look, ParamId, PresentInput, Screenshot, Setup, SetupError, TickInput, TickRate,
    Wireframe, World, WorldPos,
};

/// Seconds the hue takes to turn once, at any tick rate.
const TURN_SECONDS: u32 = 10;

/// What the camera looks at to start with: near the middle of the chunk,
/// (16, 16, 16), a little lower so that the floor takes more of the picture
/// than the empty air above the shapes.
const START_TARGET: Vec3 = Vec3::new(16.0, 10.0, 16.0);

/// Where the camera starts: above, in front of and to the left of the chunk.
/// With the default 70 degree field of view and a 16:9 picture, the whole
/// chunk is in view, with the background in the picture's corners (looked at in
/// the `chunk` screenshot).
const START_POSITION: Vec3 = Vec3::new(-14.0, 34.0, 54.0);

/// The pitch limit, 89 degrees: short of straight up or down, where yaw and
/// pitch stop being independent and the view could flip over.
const MAX_PITCH: f32 = 89.0_f32.to_radians();

/// Defaults and ranges of `sandbox:speed` (metres per second) and
/// `sandbox:sensitivity` (radians per unit of mouse motion). Chosen by eye: 10
/// m/s crosses the 32-block chunk in about 3 seconds; 0.002 rad per unit turns
/// about 11 degrees per 100 units, a usual mouse feel. The ranges are 1 to 50
/// m/s and 0.0001 to 0.01 rad per unit: each spans a factor of 50 or 100 from
/// end to end, with the default inside it.
const DEFAULT_SPEED: f32 = 10.0;
const DEFAULT_SENSITIVITY: f32 = 0.002;

/// How much faster Left Control flies.
const FAST_FACTOR: f32 = 4.0;

/// Defaults of the parameters `sandbox:saturation` and `sandbox:value`, the HSV
/// saturation and value of the clear color. Chosen by eye: a color that is
/// clearly not grey, and not so bright that it hurts on a dark desktop. Both
/// parameters range over `0..=1`, the whole range of an HSV component.
const DEFAULT_SATURATION: f32 = 0.6;
const DEFAULT_VALUE: f32 = 0.8;

/// The actions the game declares in `init`.
#[derive(Clone, Copy, Debug)]
struct Actions {
    pause: ActionId,
    interpolate: ActionId,
    forward: ActionId,
    back: ActionId,
    left: ActionId,
    right: ActionId,
    up: ActionId,
    down: ActionId,
    fast: ActionId,
}

/// The parameters the game declares in `init`.
#[derive(Clone, Copy, Debug)]
struct Params {
    saturation: ParamId,
    value: ParamId,
    speed: ParamId,
    sensitivity: ParamId,
}

/// The blocks the game declares in `init`, in this order, so their ids are 1 to
/// 4 (0 is `hive:air`).
#[derive(Clone, Copy, Debug)]
struct Blocks {
    /// The floor, where `x + z` is even.
    stone: BlockId,
    /// The floor, where `x + z` is odd.
    dirt: BlockId,
    /// The stairs.
    brick: BlockId,
    /// The sphere.
    grass: BlockId,
}

/// The sphere's centre, doubled: the block corner (20, 12, 20). Everything is
/// doubled so that a block's middle (`2x + 1`), the centre and the radius are
/// all integers.
const SPHERE_CENTRE_X2: (i32, i32, i32) = (40, 24, 40);

/// The sphere's radius, doubled: 8 blocks.
const SPHERE_RADIUS_X2: i32 = 16;

/// Every block of the test shapes, in the order of the fill, each with the
/// block it is. All in integer math, every range half-open:
///
/// - the floor, at y = 0 over x and z in 0..32: stone where `x + z` is even,
///   dirt elsewhere;
/// - the stairs, 8 steps: step `i` (0..8) fills x in `2 + 2i..4 + 2i`, z in
///   2..8 and y in `1..i + 2`;
/// - the sphere, radius 8 around the block corner (20, 12, 20): the blocks with
///   `(2x + 1 - 40)² + (2y + 1 - 24)² + (2z + 1 - 40)² <= 16²`, which span x
///   and z in 12..28 and y in 4..20, clear of the floor and the stairs (the
///   stairs end at z = 8, the sphere starts at z = 12).
fn shapes(blocks: Blocks) -> Vec<(WorldPos, BlockId)> {
    let mut edits = Vec::new();
    for x in 0..32 {
        for z in 0..32 {
            let floor = if (x + z) % 2 == 0 {
                blocks.stone
            } else {
                blocks.dirt
            };
            edits.push((WorldPos::new(x, 0, z), floor));
        }
    }
    for step in 0..8 {
        for x in 2 + 2 * step..4 + 2 * step {
            for z in 2..8 {
                for y in 1..step + 2 {
                    edits.push((WorldPos::new(x, y, z), blocks.brick));
                }
            }
        }
    }
    let (cx, cy, cz) = SPHERE_CENTRE_X2;
    for x in 12..28 {
        for y in 4..20 {
            for z in 12..28 {
                let (dx, dy, dz) = (2 * x + 1 - cx, 2 * y + 1 - cy, 2 * z + 1 - cz);
                if dx * dx + dy * dy + dz * dz <= SPHERE_RADIUS_X2 * SPHERE_RADIUS_X2 {
                    edits.push((WorldPos::new(x, y, z), blocks.grass));
                }
            }
        }
    }
    edits
}

/// The game: a hue that advances one step per tick, and a camera that flies.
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
    /// HSV saturation of the clear color, as of the last tick that changed it.
    saturation: f32,
    /// HSV value of the clear color, as of the last tick that changed it.
    value: f32,
    /// Where the camera is, as of the last tick.
    position: Vec3,
    /// `position` of the tick before, what the presentation interpolates from.
    previous_position: Vec3,
    /// Heading in radians, about +Y; positive turns left, as in glam.
    yaw: f32,
    /// Elevation in radians, about the camera's X; positive looks up. Always
    /// within `MAX_PITCH`.
    pitch: f32,
    /// Flying speed in metres per second, as of the last tick that changed it.
    speed: f32,
    /// Radians per unit of mouse motion, as of the last tick that changed it.
    sensitivity: f32,
    /// Ticks per second, set by `init`; the distance one tick flies is
    /// `speed / tick_hz`.
    tick_hz: u32,
    /// Declared by `init`; `None` before it.
    actions: Option<Actions>,
    /// Declared by `init`; `None` before it.
    params: Option<Params>,
    /// Declared by `init`; `None` before it.
    blocks: Option<Blocks>,
    /// Whether the first tick has filled the chunk.
    filled: bool,
}

impl Sandbox {
    fn new() -> Self {
        // The start view looks at `START_TARGET`. For the rotation
        // `orientation` builds, the view direction is `(-sin(yaw) cos(pitch),
        // sin(pitch), -cos(yaw) cos(pitch))`; this inverts it.
        let toward_target = (START_TARGET - START_POSITION).normalize();
        Self {
            position: START_POSITION,
            previous_position: START_POSITION,
            yaw: (-toward_target.x).atan2(-toward_target.z),
            pitch: toward_target.y.asin(),
            speed: DEFAULT_SPEED,
            sensitivity: DEFAULT_SENSITIVITY,
            tick_hz: TickRate::DEFAULT.hz(),
            hue: 0,
            previous_hue: 0,
            // Overwritten by `init`, which knows the tick rate; never zero, so
            // a `Sandbox` is valid before it.
            turn: TURN_SECONDS * TickRate::DEFAULT.hz(),
            paused: false,
            interpolate: true,
            // The defaults declared in `init`, so the first frame, which may
            // be presented before the first tick, has the color the first
            // tick will confirm.
            saturation: DEFAULT_SATURATION,
            value: DEFAULT_VALUE,
            actions: None,
            params: None,
            blocks: None,
            filled: false,
        }
    }
}

impl Game for Sandbox {
    fn init(&mut self, setup: &mut Setup) -> Result<(), SetupError> {
        self.tick_hz = setup.tick_rate().hz();
        self.turn = TURN_SECONDS * self.tick_hz;
        self.actions = Some(Actions {
            pause: setup.action("sandbox:pause", Button::P)?,
            interpolate: setup.action("sandbox:interpolate", Button::I)?,
            forward: setup.action("sandbox:forward", Button::W)?,
            back: setup.action("sandbox:back", Button::S)?,
            left: setup.action("sandbox:left", Button::A)?,
            right: setup.action("sandbox:right", Button::D)?,
            up: setup.action("sandbox:up", Button::Space)?,
            down: setup.action("sandbox:down", Button::LeftShift)?,
            fast: setup.action("sandbox:fast", Button::LeftControl)?,
        });
        self.params = Some(Params {
            saturation: setup.param("sandbox:saturation", 0.0..=1.0, DEFAULT_SATURATION)?,
            value: setup.param("sandbox:value", 0.0..=1.0, DEFAULT_VALUE)?,
            speed: setup.param("sandbox:speed", 1.0..=50.0, DEFAULT_SPEED)?,
            sensitivity: setup.param("sandbox:sensitivity", 0.0001..=0.01, DEFAULT_SENSITIVITY)?,
        });
        let stone = setup.texture(&hive::texture!(
            "sandbox:stone",
            "assets/textures/stone.png"
        ))?;
        let dirt = setup.texture(&hive::texture!("sandbox:dirt", "assets/textures/dirt.png"))?;
        let brick = setup.texture(&hive::texture!(
            "sandbox:brick",
            "assets/textures/brick.png"
        ))?;
        let grass_top = setup.texture(&hive::texture!(
            "sandbox:grass_top",
            "assets/textures/grass_top.png"
        ))?;
        let grass_side = setup.texture(&hive::texture!(
            "sandbox:grass_side",
            "assets/textures/grass_side.png"
        ))?;
        // The colors are what the blocks show with textures off. Chosen by
        // eye, in sRGB, clearly apart from each other and from the orange of
        // the first sector of the background.
        let mut block = |name: &str, (r, g, b): (f32, f32, f32), textures: BlockTextures| {
            setup.block(&BlockDef {
                name: name.to_owned(),
                color: Color::from_srgb(r, g, b),
                opaque: true,
                textures: Some(textures),
            })
        };
        self.blocks = Some(Blocks {
            stone: block(
                "sandbox:stone",
                (0.55, 0.55, 0.58),
                BlockTextures::all(stone),
            )?,
            dirt: block("sandbox:dirt", (0.40, 0.26, 0.15), BlockTextures::all(dirt))?,
            brick: block(
                "sandbox:brick",
                (0.70, 0.18, 0.18),
                BlockTextures::all(brick),
            )?,
            grass: block(
                "sandbox:grass",
                (0.25, 0.65, 0.20),
                BlockTextures::column(grass_top, grass_side, dirt),
            )?,
        });
        Ok(())
    }

    fn tick(&mut self, input: &TickInput, world: &mut World) {
        if !self.filled
            && let Some(blocks) = self.blocks
        {
            // One batch, so the engine sees one change and the chunk is
            // uploaded once. Every id is one `init` declared, which is the
            // only error a batch has.
            let written = world.set_blocks(&shapes(blocks));
            debug_assert!(written.is_ok(), "{written:?}");
            self.filled = true;
        }
        self.previous_hue = self.hue;
        self.previous_position = self.position;
        if let Some(actions) = self.actions {
            if input.pressed(actions.pause) {
                self.paused = !self.paused;
            }
            if input.pressed(actions.interpolate) {
                self.interpolate = !self.interpolate;
            }
        }
        // `param` is `Some` on the first tick (the defaults) and on the tick
        // that follows a change; the game keeps the value in between.
        if let Some(params) = self.params {
            if let Some(saturation) = input.param(params.saturation) {
                self.saturation = saturation;
            }
            if let Some(value) = input.param(params.value) {
                self.value = value;
            }
            if let Some(speed) = input.param(params.speed) {
                self.speed = speed;
            }
            if let Some(sensitivity) = input.param(params.sensitivity) {
                self.sensitivity = sensitivity;
            }
        }
        if !self.paused {
            self.hue = (self.hue + 1) % self.turn;
        }
        // Turn before moving: the keys act on the view the mouse has just
        // produced, as the player sees it.
        (self.yaw, self.pitch) = turned(self.yaw, self.pitch, input.look, self.sensitivity);
        if let Some(actions) = self.actions {
            let wish = wish_direction(input, actions, orientation(self.yaw, self.pitch));
            let fast = if input.down(actions.fast) {
                FAST_FACTOR
            } else {
                1.0
            };
            self.position += wish * (self.speed * fast / self.tick_hz as f32);
        }
    }

    fn present(&self, input: &PresentInput, frame: &mut Frame) {
        let alpha = input.alpha;
        // The view is the latest orientation plus the motion not yet ticked,
        // not interpolated: the mouse must not lag a tick. The position is
        // interpolated like the hue.
        let (yaw, pitch) = turned(self.yaw, self.pitch, input.look, self.sensitivity);
        frame.camera = Camera {
            position: if self.interpolate {
                self.previous_position.lerp(self.position, alpha)
            } else {
                self.position
            },
            rotation: orientation(yaw, pitch),
            ..Camera::default()
        };
        // No cubes: the engine draws the world's chunks itself.
        let ticks = if self.interpolate {
            // The short way round: from `turn - 1` to 0 is one step forward,
            // not a trip back through the whole turn.
            let step = (self.hue + self.turn - self.previous_hue) % self.turn;
            (self.previous_hue as f32 + step as f32 * alpha).rem_euclid(self.turn as f32)
        } else {
            self.hue as f32
        };
        frame.clear_color = hue_color(ticks / self.turn as f32, self.saturation, self.value);
    }
}

/// The camera's rotation for a heading and an elevation: yaw about +Y, then
/// pitch about the camera's own X, no roll (ADR 0010).
fn orientation(yaw: f32, pitch: f32) -> Quat {
    Quat::from_euler(hive::math::EulerRot::YXZ, yaw, pitch, 0.0)
}

/// `yaw` and `pitch` after mouse motion `look`: motion to the right (+x) turns
/// right, which is a smaller yaw, and motion down (+y) looks down, a smaller
/// pitch, by `sensitivity` radians per unit. The pitch stops at `MAX_PITCH`.
/// Both the tick and `present` call this, so a view shown from pending motion
/// is the view the tick that absorbs it produces, even past the clamp.
fn turned(yaw: f32, pitch: f32, look: Look, sensitivity: f32) -> (f32, f32) {
    let delta = look.delta();
    (
        // Wrapped so that a long session does not lose precision.
        (yaw - delta.x * sensitivity).rem_euclid(TAU),
        (pitch - delta.y * sensitivity).clamp(-MAX_PITCH, MAX_PITCH),
    )
}

/// The direction the held movement keys ask for, as a unit vector, or zero:
/// W/S along the full view, A/D along the camera's X, Space and Left Shift
/// along world Y. The sum is normalized so a diagonal is no faster, and
/// opposite keys cancel exactly into no movement.
fn wish_direction(input: &TickInput, actions: Actions, rotation: Quat) -> Vec3 {
    let axis = |plus: ActionId, minus: ActionId, direction: Vec3| {
        let sign = f32::from(u8::from(input.down(plus))) - f32::from(u8::from(input.down(minus)));
        direction * sign
    };
    (axis(actions.forward, actions.back, rotation * Vec3::NEG_Z)
        + axis(actions.right, actions.left, rotation * Vec3::X)
        + axis(actions.up, actions.down, Vec3::Y))
    .normalize_or_zero()
}

/// The color at `turn`, a fraction of a full turn of the hue, with this
/// saturation and value. HSV is taken as sRGB, as color pickers do.
fn hue_color(turn: f32, saturation: f32, value: f32) -> Color {
    let sector = turn.rem_euclid(1.0) * 6.0;
    let chroma = value * saturation;
    let second = chroma * (1.0 - (sector % 2.0 - 1.0).abs());
    let (r, g, b) = match sector as u32 {
        0 => (chroma, second, 0.0),
        1 => (second, chroma, 0.0),
        2 => (0.0, chroma, second),
        3 => (0.0, second, chroma),
        4 => (second, 0.0, chroma),
        _ => (chroma, 0.0, second),
    };
    let floor = value - chroma;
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
    /// The chunk seen from the start view after `SCENE_TICKS` ticks, borders
    /// on, no panel.
    Chunk,
    /// The same, with the debug panel over it.
    Panel,
    /// The same as `Chunk`, with the edges of every visible triangle drawn
    /// over the faces (`Wireframe::On`).
    Wireframe,
    /// The chunk as the naive mesh, with the edges of the hidden faces too
    /// (`Wireframe::XRay`): the faces between blocks show through.
    XRay,
}

/// Ticks of the scenes `chunk` and `panel`, at `SCREENSHOT_HZ`; the first one
/// fills the chunk. The picture is drawn with `alpha` 0, so it shows the hue
/// of the tick before the last: 25 of a turn of 300, the middle of the first
/// sector (`sector` = 0.5 in `hue_color`), whose color is orange, sRGB (0.8,
/// 0.56, 0.32). A hue in the middle of a sector keeps one ulp of float error
/// from flipping the color into the next sector. Nothing moves the camera, so
/// it is at the start view.
const SCENE_TICKS: u32 = 26;

/// Tick rate of the scenes: the default, written out so that a scene does not
/// change if the default does.
const SCREENSHOT_HZ: u32 = 30;

/// Size of a screenshot: large enough to read a panel, small enough to open
/// quickly.
const SCREENSHOT_SIZE: (u32, u32) = (1280, 720);

/// Where screenshots go, `target/screenshots`, relative to the current
/// directory (agents run from the repository root). `target/` is not
/// committed. Built from its components, so that the path printed on Windows
/// has one kind of separator.
fn screenshot_dir() -> PathBuf {
    ["target", "screenshots"].iter().collect()
}

impl Scene {
    const ALL: [Self; 4] = [Self::Chunk, Self::Panel, Self::Wireframe, Self::XRay];

    /// The name on the command line and in the file name.
    fn name(self) -> &'static str {
        match self {
            Self::Chunk => "chunk",
            Self::Panel => "panel",
            Self::Wireframe => "wireframe",
            Self::XRay => "xray",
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
        // A constant out of range is a bug to see, not to replace quietly with
        // the default (the scene tests run this).
        let tick_rate = TickRate::new(SCREENSHOT_HZ).expect("SCREENSHOT_HZ is a valid tick rate");
        Screenshot {
            width,
            height,
            tick_rate,
            ticks: SCENE_TICKS,
            debug_panel: self == Self::Panel,
            // On in every profile, so that a picture does not depend on the
            // build (`RenderSettings::chunk_borders` is on in debug only).
            chunk_borders: true,
            // What the window starts with, stated so that a change of the
            // default does not change the scenes. `xray` is the naive mesh,
            // whose faces between blocks the x-ray shows.
            chunk_drawing: match self {
                Self::XRay => ChunkDrawing::NaiveMesh,
                _ => ChunkDrawing::CullingMesh,
            },
            // Off unless the scene is about the edges, stated like the two
            // above.
            wireframe: match self {
                Self::Wireframe => Wireframe::On,
                Self::XRay => Wireframe::XRay,
                _ => Wireframe::Off,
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

/// Renders `scene` and writes it to `<screenshot_dir()>/<scene>.png`,
/// returning the path.
fn take_screenshot(scene: Scene) -> Result<PathBuf, Box<dyn Error>> {
    let image = hive::screenshot(Sandbox::new(), &scene.spec())?;
    let png = image.to_png()?;
    let dir = screenshot_dir();
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{}.png", scene.name()));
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
                ..Config::default()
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
    use hive::math::Vec2;
    use hive::{Runner, Simulation};

    use super::*;

    /// A present with no pending look.
    fn at(alpha: f32) -> PresentInput {
        PresentInput {
            alpha,
            ..PresentInput::default()
        }
    }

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

    /// `hue_color` with the default saturation and value.
    fn default_color(turn: f32) -> Color {
        hue_color(turn, DEFAULT_SATURATION, DEFAULT_VALUE)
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
    fn p_pauses_and_resumes() {
        let mut r = runner(30);
        r.frame(TickRate::DEFAULT.tick_duration());
        assert_eq!(r.simulation().game().hue, 1);

        tap(&mut r, 30, Button::P);
        assert!(r.simulation().game().paused);
        let held = r.simulation().game().hue;
        r.frame(TickRate::DEFAULT.tick_duration() * 3);
        assert_eq!(r.simulation().game().hue, held);

        tap(&mut r, 30, Button::P);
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
        sim.present(&at(0.5), &mut frame);
        assert_close(frame.clear_color, default_color(299.5 / 300.0));
        // Not the long way round (149.5 of 300).
        let long_way = default_color(149.5 / 300.0);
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
        r.simulation().present(&at(0.5), &mut frame);
        assert_close(frame.clear_color, default_color(8.0 / 300.0));
    }

    #[test]
    fn hue_color_hits_the_primaries() {
        // Full turn is red again; a third and two thirds are green and blue.
        let red = Color::from_srgb(0.8, 0.32, 0.32);
        assert_close(default_color(0.0), red);
        assert_close(default_color(1.0), red);
        assert_close(default_color(1.0 / 3.0), Color::from_srgb(0.32, 0.8, 0.32));
        assert_close(default_color(2.0 / 3.0), Color::from_srgb(0.32, 0.32, 0.8));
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
            parse_command(args(&["--screenshot", "chunk"])).unwrap(),
            Command::Screenshot(Scene::Chunk)
        );
        assert_eq!(
            parse_command(args(&["--screenshot", "panel"])).unwrap(),
            Command::Screenshot(Scene::Panel)
        );
        assert_eq!(
            parse_command(args(&["--screenshot", "wireframe"])).unwrap(),
            Command::Screenshot(Scene::Wireframe)
        );
        assert_eq!(
            parse_command(args(&["--screenshot", "xray"])).unwrap(),
            Command::Screenshot(Scene::XRay)
        );
    }

    /// Every scene states its drawing, wireframe and borders, so none depends on
    /// a default: `wireframe` is the culling mesh with `on`, `xray` the naive
    /// mesh with `x-ray`, and the others have it `off`; the borders are on in all.
    #[test]
    fn the_scenes_carry_their_drawing_and_wireframe() {
        for (scene, drawing, wireframe) in [
            (Scene::Chunk, ChunkDrawing::CullingMesh, Wireframe::Off),
            (Scene::Panel, ChunkDrawing::CullingMesh, Wireframe::Off),
            (Scene::Wireframe, ChunkDrawing::CullingMesh, Wireframe::On),
            (Scene::XRay, ChunkDrawing::NaiveMesh, Wireframe::XRay),
        ] {
            let spec = scene.spec();
            assert_eq!(spec.chunk_drawing, drawing, "{}", scene.name());
            assert_eq!(spec.wireframe, wireframe, "{}", scene.name());
            assert!(spec.chunk_borders, "{}", scene.name());
        }
    }

    #[test]
    fn an_unknown_or_missing_scene_names_the_scenes() {
        let message = |a: &[&str]| parse_command(args(a)).unwrap_err().to_string();
        let unknown = message(&["--screenshot", "nope"]);
        assert!(
            ["\"nope\"", "chunk", "panel", "wireframe", "xray"]
                .iter()
                .all(|name| unknown.contains(name)),
            "{unknown}"
        );
        let missing = message(&["--screenshot"]);
        assert!(
            missing.contains("expects a scene") && missing.contains("chunk"),
            "{missing}"
        );
    }

    #[test]
    fn a_screenshot_takes_no_other_argument() {
        for mixed in [
            &["--screenshot", "chunk", "--tick-rate", "2"][..],
            &["--tick-rate", "2", "--screenshot", "chunk"],
            &["--screenshot", "chunk", "extra"],
            &["--screenshot", "--tick-rate", "2"],
        ] {
            let message = parse_command(args(mixed)).unwrap_err().to_string();
            assert!(message.contains("no other argument"), "{message}");
        }
        // Without `--screenshot`, an unknown argument is still refused.
        assert!(parse_command(args(&["chunk"])).is_err());
    }

    #[test]
    fn scene_names_round_trip() {
        for scene in Scene::ALL {
            assert_eq!(Scene::from_name(scene.name()), Some(scene));
        }
        assert_eq!(Scene::from_name("Chunk"), None);
        // The scene `clear` of M1 became `cube`, which became `chunk` in M3.
        assert_eq!(Scene::from_name("clear"), None);
        assert_eq!(Scene::from_name("cube"), None);
    }

    /// The ids the game got from `init`.
    fn params_of(r: &Runner<Sandbox>) -> Params {
        r.simulation().game().params.unwrap()
    }

    #[test]
    fn the_game_declares_its_parameters_with_their_ranges_and_defaults() {
        let r = runner(30);
        let params = r.simulation().params();
        assert_eq!(params.len(), 4);
        for (def, name, range, default) in [
            (&params[0], "sandbox:saturation", (0.0, 1.0), 0.6),
            (&params[1], "sandbox:value", (0.0, 1.0), 0.8),
            (&params[2], "sandbox:speed", (1.0, 50.0), 10.0),
            (&params[3], "sandbox:sensitivity", (0.0001, 0.01), 0.002),
        ] {
            assert_eq!(def.name, name);
            assert_eq!((def.min, def.max, def.default), (range.0, range.1, default));
        }
    }

    #[test]
    fn the_defaults_reach_the_game_on_the_first_tick() {
        // The game starts from other values, so only the tick can set these.
        let mut game = Sandbox::new();
        (game.saturation, game.value) = (0.0, 0.0);
        let mut r = Runner::new(game, TickRate::DEFAULT).unwrap();
        assert_eq!(
            (
                r.simulation().game().saturation,
                r.simulation().game().value
            ),
            (0.0, 0.0)
        );
        r.step();
        let game = r.simulation().game();
        assert_eq!((game.saturation, game.value), (0.6, 0.8));
    }

    #[test]
    fn zero_saturation_gives_a_grey_clear_color_on_the_next_tick() {
        let mut r = runner(30);
        r.step();
        let saturation = params_of(&r).saturation;
        r.input_param(saturation, 0.0);
        // Not before the tick that sees the change.
        let mut frame = Frame::default();
        r.simulation().present(&at(0.0), &mut frame);
        assert!((frame.clear_color.r - frame.clear_color.g).abs() > 1e-2);
        r.step();
        r.simulation().present(&at(0.0), &mut frame);
        let Color { r, g, b, .. } = frame.clear_color;
        assert!(
            (r - g).abs() < 1e-6 && (g - b).abs() < 1e-6,
            "not grey: {:?}",
            frame.clear_color
        );
        // Value 0.8 stays, so the grey is not black.
        assert_close(frame.clear_color, Color::from_srgb(0.8, 0.8, 0.8));
    }

    #[test]
    fn the_value_scales_the_color() {
        let mut r = runner(30);
        let value = params_of(&r).value;
        r.input_param(value, 0.0);
        r.step();
        let mut frame = Frame::default();
        r.simulation().present(&at(0.0), &mut frame);
        assert_close(frame.clear_color, Color::from_srgb(0.0, 0.0, 0.0));
    }

    /// GPU tests of this binary take turns: many wgpu devices created at once
    /// intermittently deadlock on some machines (see `hive`'s screenshot
    /// tests, which guard the same way).
    static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn shoot(scene: Scene) -> hive::Image {
        let _turn = ONE_AT_A_TIME
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        hive::screenshot(Sandbox::new(), &scene.spec()).unwrap()
    }

    /// The pixel where `point` is seen from `camera` in a picture of `width` by
    /// `height`: the pinhole projection of `Camera`, with its vertical field of
    /// view and the picture's aspect ratio.
    fn pixel_of(camera: &Camera, point: Vec3, width: u32, height: u32) -> (u32, u32) {
        let to_point = camera.rotation.inverse() * (point - camera.position);
        // Camera space looks down -Z, with +X right and +Y up.
        let half_height = (camera.fov_y / 2.0).tan();
        let ndc_x = to_point.x / -to_point.z / (half_height * width as f32 / height as f32);
        let ndc_y = to_point.y / -to_point.z / half_height;
        (
            (f32::midpoint(ndc_x, 1.0) * width as f32) as u32,
            (f32::midpoint(-ndc_y, 1.0) * height as f32) as u32,
        )
    }

    /// The corners of the `chunk` scene are the orange of the middle of the
    /// first hue sector, the background of M1's `clear`: the whole chunk is in
    /// view. The sphere's blocks show their textures: green on a top face, and
    /// on a side face green along the top and dirt below. A GPU test: it
    /// renders offscreen, so it needs an adapter (ADR 0004: a software adapter
    /// will do).
    #[test]
    fn the_chunk_scene_has_a_green_sphere_on_an_orange_background() {
        let image = shoot(Scene::Chunk);
        assert_eq!((image.width, image.height), (1280, 720));
        for (x, y) in [(0, 0), (1279, 0), (0, 719), (1279, 719)] {
            let pixel = image.pixel(x, y);
            for (got, want) in pixel.into_iter().zip([204, 143, 82, 255]) {
                assert!(got.abs_diff(want) <= 1, "pixel ({x}, {y}) is {pixel:?}");
            }
        }
        let camera = camera_of(&runner(SCREENSHOT_HZ), 0.0, Vec2::ZERO);
        // Whether the texel seen at `point` is grass rather than dirt.
        let is_green = |point: Vec3| {
            let (col, row) = pixel_of(&camera, point, 1280, 720);
            assert!(col < 1280 && row < 720, "{point} is out of the picture");
            let [red, green, _, _] = image.pixel(col, row);
            assert_ne!(red, green, "({col}, {row}) is neither grass nor dirt");
            green > red
        };
        // The top of the sphere's highest block layer (y 19).
        assert!(is_green(Vec3::new(20.5, 20.0, 20.5)));
        // The -X face of (12, 14, 20), the top block of the sphere's leftmost
        // column at z = 20: nothing covers it, so no point of it is near a
        // neighbour's face. The grass hangs 3 to 6 of the 16 rows from the
        // top, so 0.85 of the way up is grass and 0.3 is dirt.
        assert!(is_green(Vec3::new(12.0, 14.85, 20.5)));
        assert!(!is_green(Vec3::new(12.0, 14.3, 20.5)));
    }

    /// The `panel` scene is the `chunk` one with the panel over it: the same
    /// size, and at least 1% of the pixels differ (enough that the panel is
    /// visibly there, not a rounding difference).
    #[test]
    fn the_panel_scene_differs_from_chunk() {
        let chunk = shoot(Scene::Chunk);
        let panel = shoot(Scene::Panel);
        assert_eq!((panel.width, panel.height), (chunk.width, chunk.height));
        let differing = chunk
            .rgba
            .chunks_exact(4)
            .zip(panel.rgba.chunks_exact(4))
            .filter(|(a, b)| a != b)
            .count();
        let pixels = chunk.rgba.len() / 4;
        assert!(
            differing * 100 >= pixels,
            "only {differing} of {pixels} pixels differ"
        );
        // The panel is in the top-left corner; the opposite corner is clear.
        assert_ne!(chunk.pixel(20, 20), panel.pixel(20, 20));
        assert_eq!(chunk.pixel(1279, 719), panel.pixel(1279, 719));
    }

    /// The wireframe scenes render the textured world too, each with its edges
    /// over it. With `chunk` and `panel` above, every scene has decoded the
    /// textures and drawn.
    #[test]
    fn the_wireframe_scenes_render_with_their_edges() {
        let chunk = shoot(Scene::Chunk);
        for scene in [Scene::Wireframe, Scene::XRay] {
            let image = shoot(scene);
            assert_eq!((image.width, image.height), (chunk.width, chunk.height));
            assert_ne!(image.rgba, chunk.rgba, "{}", scene.name());
        }
    }

    /// The five textures, in the order of their ids, are 16×16 PNGs, each with
    /// the path of its file for hot reload.
    #[test]
    fn the_game_declares_five_textures() {
        let r = runner(30);
        let textures = r.simulation().textures();
        let names: Vec<&str> = textures.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "sandbox:stone",
                "sandbox:dirt",
                "sandbox:brick",
                "sandbox:grass_top",
                "sandbox:grass_side",
            ]
        );
        for texture in textures {
            // A PNG starts with its signature and the `IHDR` chunk, whose
            // width and height are the big-endian words at bytes 16 and 20.
            assert_eq!(&texture.png[..8], b"\x89PNG\r\n\x1a\n", "{}", texture.name);
            assert_eq!(
                texture.png[16..24],
                [0, 0, 0, 16, 0, 0, 0, 16],
                "{}",
                texture.name
            );
            let path = texture.path.as_deref().unwrap();
            assert!(std::path::Path::new(path).is_file(), "{path}");
        }
    }

    /// The blocks `init` declares have the ids 1 to 4 (0 is `hive:air`), in the
    /// order stone, dirt, brick, grass.
    #[test]
    fn the_game_declares_four_blocks() {
        let r = runner(30);
        let blocks = r.simulation().game().blocks.unwrap();
        let ids = [blocks.stone, blocks.dirt, blocks.brick, blocks.grass].map(BlockId::index);
        assert_eq!(ids, [1, 2, 3, 4]);
    }

    /// The world before the first tick is empty and after it holds the shapes:
    /// the checkerboard, the top of the stairs and the sphere's extremes, with
    /// air just outside each.
    #[test]
    fn the_first_tick_fills_the_chunk_with_the_shapes() {
        let mut r = runner(30);
        let blocks = r.simulation().game().blocks.unwrap();
        let at = |r: &Runner<Sandbox>, x, y, z| r.world().block(WorldPos::new(x, y, z));
        assert_eq!(at(&r, 0, 0, 0), BlockId::AIR);
        r.step();
        for ((x, y, z), want) in [
            // The floor alternates with x + z, up to the far corner.
            ((0, 0, 0), blocks.stone),
            ((1, 0, 0), blocks.dirt),
            ((0, 0, 1), blocks.dirt),
            ((31, 0, 31), blocks.stone),
            ((31, 0, 30), blocks.dirt),
            ((0, 1, 0), BlockId::AIR),
            // The stairs: step 7 is the highest, at x 16..18.
            ((16, 8, 2), blocks.brick),
            ((16, 9, 2), BlockId::AIR),
            ((2, 1, 2), blocks.brick),
            ((2, 2, 2), BlockId::AIR),
            ((17, 8, 7), blocks.brick),
            ((16, 8, 8), BlockId::AIR),
            // The sphere, from its top to its bottom.
            ((20, 12, 20), blocks.grass),
            ((20, 19, 20), blocks.grass),
            ((20, 20, 20), BlockId::AIR),
            ((20, 4, 20), blocks.grass),
            ((20, 3, 20), BlockId::AIR),
            ((12, 12, 20), blocks.grass),
            ((11, 12, 20), BlockId::AIR),
            // A corner of the sphere's bounding box is outside the sphere.
            ((12, 4, 12), BlockId::AIR),
        ] {
            assert_eq!(at(&r, x, y, z), want, "({x}, {y}, {z})");
        }
    }

    /// The fill is one chunk: nothing is written outside (0, 0, 0), and no
    /// position is written twice, so the shapes do not overlap.
    #[test]
    fn the_shapes_stay_in_the_chunk_and_do_not_overlap() {
        let r = runner(30);
        let blocks = r.simulation().game().blocks.unwrap();
        let edits = shapes(blocks);
        let mut seen = std::collections::BTreeSet::new();
        for (pos, _) in &edits {
            assert!(
                (0..32).contains(&pos.x) && (0..32).contains(&pos.y) && (0..32).contains(&pos.z),
                "{pos:?}"
            );
            assert!(seen.insert((pos.x, pos.y, pos.z)), "{pos:?} written twice");
        }
        // The floor is 32 x 32, half of each; the stairs are 8 steps of 2 x 6
        // columns, 1 to 8 blocks high; a sphere of radius 8 has about
        // 4/3 * pi * 8^3 = 2145 blocks.
        let count = |block: BlockId| edits.iter().filter(|(_, id)| *id == block).count();
        assert_eq!((count(blocks.stone), count(blocks.dirt)), (512, 512));
        assert_eq!(count(blocks.brick), 2 * 6 * (1..=8).sum::<usize>());
        assert!(
            (2000..2300).contains(&count(blocks.grass)),
            "{}",
            count(blocks.grass)
        );
    }

    // Flying. `fly` runs one tick with `buttons` held and `look` moved.

    const HZ: u32 = 30;

    /// Holds `buttons`, moves the mouse by `look`, runs one tick and releases.
    fn fly(r: &mut Runner<Sandbox>, buttons: &[Button], look: Vec2) {
        for &button in buttons {
            r.input_button(button, true, false);
        }
        r.input_look(look);
        r.step();
        for &button in buttons {
            r.input_button(button, false, false);
        }
    }

    /// The camera `present` builds at `alpha` with `look` pending.
    fn camera_of(r: &Runner<Sandbox>, alpha: f32, look: Vec2) -> Camera {
        let mut frame = Frame::default();
        let input = PresentInput {
            alpha,
            look: Look::new(look),
        };
        r.simulation().present(&input, &mut frame);
        frame.camera
    }

    /// A runner after its first tick, so the parameters have their defaults in
    /// the game and the camera has not moved.
    fn started() -> Runner<Sandbox> {
        let mut r = runner(HZ);
        fly(&mut r, &[], Vec2::ZERO);
        r
    }

    /// Whether two rotations are the same one. `Quat::angle_between` is no use
    /// here: near zero its `acos` turns a rounding error of 1e-7 into 5e-4.
    fn same_view(a: Quat, b: Quat) -> bool {
        a.dot(b).abs() > 1.0 - 1e-6
    }

    /// The angle in radians of the rotation from `a` to `b`, for angles well
    /// above zero (see `same_view`).
    fn turn_angle(a: Quat, b: Quat) -> f32 {
        a.angle_between(b)
    }

    fn assert_near(a: Vec3, b: Vec3) {
        assert!((a - b).length() < 1e-4, "{a} is not {b}");
    }

    #[test]
    fn the_start_view_looks_at_the_chunk() {
        let r = runner(HZ);
        let camera = camera_of(&r, 0.0, Vec2::ZERO);
        assert_eq!(camera.position, START_POSITION);
        assert_near(
            camera.forward(),
            (START_TARGET - START_POSITION).normalize(),
        );
        assert!(camera.forward().y < 0.0, "looks down at the chunk");
        // The target is inside the chunk, 0..32 on every axis.
        assert!((0.0..32.0).contains(&START_TARGET.x));
        assert!((0.0..32.0).contains(&START_TARGET.y));
        assert!((0.0..32.0).contains(&START_TARGET.z));
        // The game draws no cubes of its own: the world is the engine's.
        let mut frame = Frame::default();
        r.simulation().present(&at(0.0), &mut frame);
        assert!(frame.cubes.is_empty());
    }

    #[test]
    fn w_for_one_tick_flies_speed_over_tick_rate_along_the_view() {
        let mut r = started();
        let view = camera_of(&r, 1.0, Vec2::ZERO).forward();
        fly(&mut r, &[Button::W], Vec2::ZERO);
        let moved = r.simulation().game().position - START_POSITION;
        assert_near(moved, view * (DEFAULT_SPEED / HZ as f32));
        // The pitch counts: the chunk is below, so W goes down.
        assert!(moved.y < 0.0);
    }

    #[test]
    fn a_diagonal_is_no_faster() {
        let distance = |buttons: &[Button]| {
            let mut r = started();
            fly(&mut r, buttons, Vec2::ZERO);
            (r.simulation().game().position - START_POSITION).length()
        };
        let straight = distance(&[Button::W]);
        assert!((straight - DEFAULT_SPEED / HZ as f32).abs() < 1e-5);
        for pair in [
            [Button::W, Button::D],
            [Button::W, Button::A],
            [Button::S, Button::D],
            [Button::W, Button::Space],
        ] {
            assert!((distance(&pair) - straight).abs() < 1e-5, "{pair:?}");
        }
    }

    #[test]
    fn opposite_keys_cancel() {
        for pair in [
            [Button::W, Button::S],
            [Button::A, Button::D],
            [Button::Space, Button::LeftShift],
        ] {
            let mut r = started();
            fly(&mut r, &pair, Vec2::ZERO);
            assert_eq!(r.simulation().game().position, START_POSITION, "{pair:?}");
        }
    }

    #[test]
    fn the_strafe_and_the_vertical_keys_follow_their_axes() {
        let mut r = started();
        let rotation = camera_of(&r, 1.0, Vec2::ZERO).rotation;
        let step = DEFAULT_SPEED / HZ as f32;
        for (buttons, direction) in [
            (&[Button::D][..], rotation * Vec3::X),
            (&[Button::A], rotation * Vec3::NEG_X),
            (&[Button::S], rotation * Vec3::Z),
            // World Y, whatever the pitch.
            (&[Button::Space], Vec3::Y),
            (&[Button::LeftShift], Vec3::NEG_Y),
        ] {
            let before = r.simulation().game().position;
            fly(&mut r, buttons, Vec2::ZERO);
            assert_near(r.simulation().game().position - before, direction * step);
        }
    }

    #[test]
    fn left_control_flies_four_times_faster() {
        let mut r = started();
        fly(&mut r, &[Button::W, Button::LeftControl], Vec2::ZERO);
        let fast = (r.simulation().game().position - START_POSITION).length();
        assert!((fast - 4.0 * DEFAULT_SPEED / HZ as f32).abs() < 1e-5);
    }

    #[test]
    fn the_speed_parameter_scales_the_flight() {
        let mut r = started();
        let speed = params_of(&r).speed;
        r.input_param(speed, 20.0);
        fly(&mut r, &[Button::W], Vec2::ZERO);
        let moved = (r.simulation().game().position - START_POSITION).length();
        assert!((moved - 20.0 / HZ as f32).abs() < 1e-5);
    }

    #[test]
    fn motion_to_the_right_turns_right_and_down_looks_down() {
        let r = started();
        let before = camera_of(&r, 0.0, Vec2::ZERO);
        let right = before.rotation * Vec3::X;
        let sensitivity = DEFAULT_SENSITIVITY;

        // +x: the view turns toward what was on its right, by x * sensitivity.
        let turned = camera_of(&r, 0.0, Vec2::new(100.0, 0.0));
        assert!(turned.forward().dot(right) > 0.0);
        assert!((turn_angle(before.rotation, turned.rotation) - 100.0 * sensitivity).abs() < 1e-3);
        // +y: the view tips down.
        let tipped = camera_of(&r, 0.0, Vec2::new(0.0, 100.0));
        assert!(tipped.forward().y < before.forward().y);
        assert!((turn_angle(before.rotation, tipped.rotation) - 100.0 * sensitivity).abs() < 1e-3);
    }

    #[test]
    fn a_long_turn_wraps_the_yaw_and_keeps_the_view() {
        // 5000 units at the default sensitivity is 10 radians, more than a
        // whole turn: the yaw comes back into 0..TAU, and the view is the one
        // the unwrapped angle gives.
        let start = 1.0;
        let delta = 5000.0;
        let (yaw, pitch) = turned(
            start,
            0.0,
            Look::new(Vec2::new(delta, 0.0)),
            DEFAULT_SENSITIVITY,
        );
        assert!((0.0..TAU).contains(&yaw), "{yaw}");
        assert_eq!(
            pitch.to_bits(),
            0.0_f32.to_bits(),
            "a sideways turn leaves the pitch"
        );
        let unwrapped = start - delta * DEFAULT_SENSITIVITY;
        assert!(unwrapped < -TAU, "the turn must wrap: {unwrapped}");
        assert!(same_view(
            orientation(yaw, 0.0),
            orientation(unwrapped, 0.0)
        ));
    }

    #[test]
    fn the_sensitivity_parameter_scales_the_turn() {
        let mut r = started();
        let sensitivity = params_of(&r).sensitivity;
        r.input_param(sensitivity, 0.01);
        let before = camera_of(&r, 0.0, Vec2::ZERO).forward();
        fly(&mut r, &[], Vec2::new(0.0, 10.0));
        let after = camera_of(&r, 0.0, Vec2::ZERO).forward();
        assert!((before.angle_between(after) - 0.1).abs() < 1e-4);
    }

    #[test]
    fn the_tick_absorbs_what_present_showed() {
        let mut r = started();
        for look in [Vec2::new(37.0, -12.0), Vec2::new(-500.0, 60.0)] {
            let shown = camera_of(&r, 0.0, look);
            fly(&mut r, &[], look);
            let ticked = camera_of(&r, 0.0, Vec2::ZERO);
            assert!(
                same_view(shown.rotation, ticked.rotation),
                "the view jumped"
            );
        }
    }

    #[test]
    fn pitch_stops_at_89_degrees_in_tick_and_present_alike() {
        let max = 89.0_f32.to_radians();
        for sign in [1.0, -1.0] {
            // Far past the limit: 100 000 units is 200 radians.
            let look = Vec2::new(0.0, sign * 100_000.0);
            let mut r = started();
            // Present, from pending motion.
            let shown = camera_of(&r, 0.0, look);
            assert!((shown.forward().y.asin() + sign * max).abs() < 1e-4);
            // Tick, and the jump the clamp is there to prevent.
            fly(&mut r, &[], look);
            assert!((r.simulation().game().pitch + sign * max).abs() < 1e-6);
            let ticked = camera_of(&r, 0.0, Vec2::ZERO);
            assert!(same_view(shown.rotation, ticked.rotation));
            // More motion in the same direction changes nothing.
            let more = camera_of(&r, 0.0, look);
            assert!(same_view(more.rotation, ticked.rotation));
        }
    }

    #[test]
    fn the_tick_turns_before_it_moves() {
        let mut r = started();
        // A quarter turn to the right, level: from the start heading, which is
        // some yaw, W must go along the new view, not the old one.
        let quarter = std::f32::consts::FRAC_PI_2 / DEFAULT_SENSITIVITY;
        let old = camera_of(&r, 0.0, Vec2::ZERO).forward();
        let new = camera_of(&r, 0.0, Vec2::new(quarter, 0.0)).forward();
        assert!(
            old.angle_between(new) > 0.5,
            "the turn is too small to tell"
        );
        fly(&mut r, &[Button::W], Vec2::new(quarter, 0.0));
        let moved = (r.simulation().game().position - START_POSITION).normalize();
        assert_near(moved, new);
    }

    #[test]
    fn present_interpolates_the_position_and_not_the_view() {
        let mut r = started();
        fly(&mut r, &[Button::W], Vec2::new(40.0, 0.0));
        let game = r.simulation().game();
        let (from, to) = (game.previous_position, game.position);
        assert_ne!(from, to);
        assert_near(camera_of(&r, 0.0, Vec2::ZERO).position, from);
        assert_near(camera_of(&r, 0.5, Vec2::ZERO).position, (from + to) / 2.0);
        assert_near(camera_of(&r, 1.0, Vec2::ZERO).position, to);
        // The view is the latest orientation at any alpha.
        let at_0 = camera_of(&r, 0.0, Vec2::ZERO).rotation;
        let at_half = camera_of(&r, 0.5, Vec2::ZERO).rotation;
        assert!(same_view(at_0, at_half));

        // With interpolation off, the position is the latest one.
        tap(&mut r, HZ, Button::I);
        assert!(!r.simulation().game().interpolate);
        fly(&mut r, &[Button::W], Vec2::ZERO);
        let game = r.simulation().game();
        assert_ne!(game.previous_position, game.position);
        assert_near(camera_of(&r, 0.5, Vec2::ZERO).position, game.position);
    }
}
