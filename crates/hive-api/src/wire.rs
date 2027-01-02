//! The encoding of everything that crosses between the engine and a game
//! module, both ways (ADR 0033): field by field, little-endian, in the order
//! the types declare their fields.
//!
//! - Integers are little-endian; an `f32` is its bits, so a NaN and a -0.0
//!   arrive as they left.
//! - A `bool`, an `Option` and a `Result` start with one byte, 0 (`false`,
//!   `None`, `Ok`) or 1; an enum with one byte that numbers its variants.
//! - A string, a list and a file are a `u32` count followed by their items. A
//!   `[u8; 2]` is its two bytes, with no count.
//! - [`TextureDef::path`] is left out and comes back as `None`: a module could
//!   otherwise have the engine read any file.
//! - A [`ChunkGround`] is its 1024 columns with no count, x fastest, then z: the
//!   height and the water, `i32` each, the biome and the surface, `u16` each,
//!   with `i32::MIN` for no water and `u16::MAX` for no biome.
//! - The blocks of a [`StageReply`] are the 65 536 bytes of a chunk
//!   ([`StageHost::blocks`](crate::StageHost::blocks)), with no count.
//! - The ground of the columns of a [`Grid`] is each in the bytes it has in a
//!   [`ChunkGround`], with no count: whoever asked knows it.
//! - A [`MapPart`] is the region's length, a `u32`, and then the bytes of the
//!   piece up to the end, with no count.
//! - A [`ShapeReply`] is one byte, 0 if it set nothing, or 1 and then, for the
//!   1024 columns, x fastest, then z: a bit each that it was set and a bit each
//!   that it names a top block, the lowest of a byte first, the heights, `i32`
//!   each, and the blocks, `u16` each, with 0 in what a clear bit leaves out.
//! - A [`ParamChanges`] is its mask and then only the values the mask names.
//!
//! The bytes are those of [`ABI`]: a change to them needs another number.
//!
//! Decoding trusts nothing: whatever the bytes, it gives a value or a
//! [`WireError`], never a panic, and never reserves what a count claims before
//! the items are there. It checks form only; whether an id exists or a number
//! makes sense is for whoever is given the value.

use std::fmt;

use glam::{Quat, Vec2, Vec3};

use crate::stage::{CHUNK_BYTES, Grounds};
use crate::{
    ActionDef, ActionSet, BiomeDef, BiomeId, BiomeLayout, BlockDef, BlockId, BlockTextures,
    BoxMove, Button, Camera, ChunkGround, ChunkPos, Climate, Color, Crown, CrownShape, Cube,
    Declarations, EditError, Fill, FillError, Frame, Grid, Ground, Growth, HighGround, KnownNames,
    Land, Look, Loudness, MAX_PARAMS, MapPart, MoveStart, Moved, Options, Over, ParamChanges,
    ParamDef, ParamId, Place, PlayError, PresentInput, Ray, RayHit, RestoreError, SeaDef, Setting,
    SettingError, SetupError, Shape, ShapeReply, SoundDef, SoundId, SoundPlay, StageDef, StageId,
    StageReply, StageStart, StageUse, StageWorld, StreamArea, StreamError, Target, TerrainDef,
    TextureDef, TextureId, Tick, TickInput, TickRate, TreeDef, WorldGenDef, WorldPos,
};

/// The number of the module's ABI (ADR 0033): the engine refuses a module with
/// another one.
///
/// Adding an import leaves it alone. Any other change, to these bytes above
/// all, raises it.
pub const ABI: u32 = 6;

/// The most items a list reserves room for before reading them, so that a
/// count a module made up reserves little. A longer list grows as it is read.
const MAX_RESERVE: usize = 1024;

/// The table of [`BUTTONS`] from a list of the variants of [`Button`], and a
/// `match` over the same list with no other arm: a variant left out of it does
/// not compile.
macro_rules! buttons {
    ($($button:ident),* $(,)?) => {
        /// Every button, in the order of [`Button`]'s variants: a button
        /// crosses as its position here, so a new one goes at the end.
        const BUTTONS: &[Button] = &[$(Button::$button),*];

        const _: fn(Button) = |button| match button {
            $(Button::$button => {})*
        };
    };
}

buttons![
    A,
    B,
    C,
    D,
    E,
    F,
    G,
    H,
    I,
    J,
    K,
    L,
    M,
    N,
    O,
    P,
    Q,
    R,
    S,
    T,
    U,
    V,
    W,
    X,
    Y,
    Z,
    Digit0,
    Digit1,
    Digit2,
    Digit3,
    Digit4,
    Digit5,
    Digit6,
    Digit7,
    Digit8,
    Digit9,
    Space,
    Enter,
    Escape,
    Tab,
    Backspace,
    ArrowUp,
    ArrowDown,
    ArrowLeft,
    ArrowRight,
    LeftShift,
    RightShift,
    LeftControl,
    RightControl,
    LeftAlt,
    RightAlt,
    F1,
    F2,
    F3,
    F4,
    F5,
    F6,
    F7,
    F8,
    F9,
    F10,
    F11,
    F12,
    MouseLeft,
    MouseRight,
    MouseMiddle,
];

/// Why bytes could not be decoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WireError {
    /// The bytes end before the value does.
    Truncated,
    /// Bytes are left over after the value.
    TrailingBytes,
    /// A byte that names a variant, or says yes or no, names none.
    BadTag,
    /// A string is not UTF-8.
    NotUtf8,
    /// A number is not one its type can hold.
    BadValue,
}

impl fmt::Display for WireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Truncated => "the bytes end early",
            Self::TrailingBytes => "there are bytes after the value",
            Self::BadTag => "a byte that picks a variant picks none",
            Self::NotUtf8 => "a string is not UTF-8",
            Self::BadValue => "a number is out of the range of its type",
        })
    }
}

impl std::error::Error for WireError {}

/// The bytes not yet decoded.
#[derive(Debug)]
pub struct Reader<'a> {
    rest: &'a [u8],
}

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8], WireError> {
        let (taken, rest) = self
            .rest
            .split_at_checked(len)
            .ok_or(WireError::Truncated)?;
        self.rest = rest;
        Ok(taken)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], WireError> {
        let mut array = [0; N];
        array.copy_from_slice(self.take(N)?);
        Ok(array)
    }

    /// A `u32` count and as many bytes.
    fn bytes(&mut self) -> Result<&'a [u8], WireError> {
        let len = u32::read(self)?;
        self.take(usize::try_from(len).map_err(|_| WireError::Truncated)?)
    }

    /// Every byte left, for a type that ends with the message.
    fn rest(&mut self) -> &'a [u8] {
        std::mem::take(&mut self.rest)
    }

    fn value<T: Wire>(&mut self) -> Result<T, WireError> {
        T::read(self)
    }
}

/// A type with an encoding: see the [module](self) for its rules.
///
/// The ABI's messages are the implementations of this crate. A [`Reader`] has
/// no public method, so one written elsewhere can only read them in turn.
pub trait Wire: Sized {
    /// Appends the bytes of the value to `out`.
    ///
    /// # Panics
    ///
    /// If a string, list or file has more than `u32::MAX` items.
    fn encode(&self, out: &mut Vec<u8>);

    /// Reads a value from the front of `input`.
    ///
    /// # Errors
    ///
    /// The [`WireError`] of the first thing wrong in the bytes.
    fn read(input: &mut Reader<'_>) -> Result<Self, WireError>;

    /// The value `bytes` holds, all of them.
    ///
    /// # Errors
    ///
    /// Those of [`read`](Self::read), and [`WireError::TrailingBytes`] if the
    /// value ends before the bytes do.
    fn decode(bytes: &[u8]) -> Result<Self, WireError> {
        let mut input = Reader { rest: bytes };
        let value = Self::read(&mut input)?;
        if input.rest.is_empty() {
            Ok(value)
        } else {
            Err(WireError::TrailingBytes)
        }
    }
}

/// The count of a list or of the bytes of a file.
fn encode_len(len: usize, out: &mut Vec<u8>) {
    u32::try_from(len)
        .expect("no list of the Game API has 2^32 items")
        .encode(out);
}

fn encode_bytes(bytes: &[u8], out: &mut Vec<u8>) {
    encode_len(bytes.len(), out);
    out.extend_from_slice(bytes);
}

/// A list, as [`Vec`] encodes it, from a slice.
pub(crate) fn encode_slice<T: Wire>(items: &[T], out: &mut Vec<u8>) {
    encode_len(items.len(), out);
    for item in items {
        item.encode(out);
    }
}

macro_rules! number_wire {
    ($($type:ty),*) => {$(
        impl Wire for $type {
            fn encode(&self, out: &mut Vec<u8>) {
                out.extend_from_slice(&self.to_le_bytes());
            }

            fn read(input: &mut Reader<'_>) -> Result<Self, WireError> {
                input.array().map(Self::from_le_bytes)
            }
        }
    )*};
}

number_wire!(u8, u16, u32, u64, i32, i64, f32);

/// The encoding of a struct of public fields: each field, in the order listed.
/// A field missing from the list does not compile.
macro_rules! struct_wire {
    ($type:ident { $($field:ident),* }) => {
        impl Wire for $type {
            fn encode(&self, out: &mut Vec<u8>) {
                let Self { $($field),* } = self;
                $($field.encode(out);)*
            }

            fn read(input: &mut Reader<'_>) -> Result<Self, WireError> {
                // Fields are read in the order written here.
                Ok(Self { $($field: input.value()?),* })
            }
        }
    };
}

struct_wire!(WorldPos { x, y, z });
struct_wire!(Color { r, g, b });
struct_wire!(Camera {
    position,
    rotation,
    fov_y
});
struct_wire!(Cube {
    center,
    size,
    color
});
struct_wire!(Target { reach, color });
struct_wire!(Frame {
    clear_color,
    camera,
    cubes,
    target,
    crosshair
});
struct_wire!(PresentInput { alpha, look });
struct_wire!(TickInput {
    tick,
    down,
    pressed,
    released,
    params,
    look,
    voice
});
struct_wire!(ActionDef { name, default });
struct_wire!(ParamDef {
    name,
    min,
    max,
    default
});
struct_wire!(BlockDef {
    name,
    color,
    opaque,
    textures
});
struct_wire!(BlockTextures {
    pos_x,
    neg_x,
    pos_y,
    neg_y,
    pos_z,
    neg_z
});
struct_wire!(KnownNames { blocks, textures });
struct_wire!(Declarations {
    actions,
    params,
    textures,
    blocks,
    sounds,
    biomes,
    trees,
    stages
});
struct_wire!(Ray {
    origin,
    direction,
    reach
});
struct_wire!(RayHit {
    block,
    before,
    distance
});
struct_wire!(BoxMove {
    position,
    size,
    motion
});
struct_wire!(Moved {
    position,
    stopped_x,
    stopped_y,
    stopped_z,
    on_ground,
    start
});
struct_wire!(WorldGenDef { seed, land, stages });
struct_wire!(StageDef {
    name,
    version,
    values,
    map,
    ground
});
struct_wire!(StageUse {
    stage,
    place,
    values
});
struct_wire!(StageWorld {
    seed,
    biomes,
    stages
});
struct_wire!(StageStart {
    stage,
    seed,
    values
});
struct_wire!(Ground {
    height,
    biome,
    water,
    surface
});
struct_wire!(Grid {
    x,
    z,
    step,
    columns,
    rows
});
struct_wire!(BiomeLayout {
    size,
    blend,
    trees,
    sea
});
struct_wire!(SeaDef {
    level,
    share,
    size,
    coast,
    depth,
    beach_height,
    water,
    floor,
    beach
});
struct_wire!(TreeDef {
    name,
    trunk,
    height,
    crown,
    spacing,
    on,
    grows
});
struct_wire!(Crown { leaves, shape });
struct_wire!(Growth { biome, density });
struct_wire!(Climate {
    temperature,
    humidity
});
struct_wire!(HighGround {
    from,
    surface,
    soil
});
struct_wire!(BiomeDef {
    name,
    color,
    climate,
    land,
    high
});
struct_wire!(TerrainDef {
    base_height,
    amplitude,
    wavelength,
    octaves,
    roughness,
    soil_depth,
    surface,
    soil,
    rock
});
struct_wire!(StreamArea { center, radius });
struct_wire!(Fill { shape, block, over });
struct_wire!(SoundPlay {
    sound,
    position,
    volume,
    pitch
});

impl Wire for Land {
    fn encode(&self, out: &mut Vec<u8>) {
        match self {
            Self::Hills(terrain) => {
                0_u8.encode(out);
                terrain.encode(out);
            }
            Self::Biomes(layout) => {
                1_u8.encode(out);
                layout.encode(out);
            }
            Self::Empty => 2_u8.encode(out),
        }
    }

    fn read(input: &mut Reader<'_>) -> Result<Self, WireError> {
        match input.value::<u8>()? {
            0 => Ok(Self::Hills(input.value()?)),
            1 => Ok(Self::Biomes(input.value()?)),
            2 => Ok(Self::Empty),
            _ => Err(WireError::BadTag),
        }
    }
}

impl Wire for Place {
    fn encode(&self, out: &mut Vec<u8>) {
        let tag: u8 = match self {
            Self::BeforeTrees => 0,
            Self::AfterTrees => 1,
        };
        tag.encode(out);
    }

    fn read(input: &mut Reader<'_>) -> Result<Self, WireError> {
        match input.value::<u8>()? {
            0 => Ok(Self::BeforeTrees),
            1 => Ok(Self::AfterTrees),
            _ => Err(WireError::BadTag),
        }
    }
}

impl Wire for StageId {
    fn encode(&self, out: &mut Vec<u8>) {
        // Made from a `u8`, so it fits.
        (self.index() as u8).encode(out);
    }

    fn read(input: &mut Reader<'_>) -> Result<Self, WireError> {
        input.value().map(Self::new)
    }
}

impl Wire for BiomeId {
    fn encode(&self, out: &mut Vec<u8>) {
        // Made from a `u16`, so it fits.
        (self.index() as u16).encode(out);
    }

    fn read(input: &mut Reader<'_>) -> Result<Self, WireError> {
        input.value().map(Self::new)
    }
}

impl Wire for ChunkPos {
    fn encode(&self, out: &mut Vec<u8>) {
        for coordinate in [self.x(), self.y(), self.z()] {
            coordinate.encode(out);
        }
    }

    fn read(input: &mut Reader<'_>) -> Result<Self, WireError> {
        Self::new(input.value()?, input.value()?, input.value()?).ok_or(WireError::BadValue)
    }
}

impl Wire for ChunkGround {
    fn encode(&self, out: &mut Vec<u8>) {
        self.write(out);
    }

    fn read(input: &mut Reader<'_>) -> Result<Self, WireError> {
        input.take(Self::BYTES).map(Self::from_bytes)
    }
}

impl Wire for Grounds {
    fn encode(&self, out: &mut Vec<u8>) {
        self.write(out);
    }

    fn read(input: &mut Reader<'_>) -> Result<Self, WireError> {
        Self::from_bytes(input.rest()).ok_or(WireError::Truncated)
    }
}

impl Wire for MapPart {
    fn encode(&self, out: &mut Vec<u8>) {
        self.len.encode(out);
        out.extend_from_slice(&self.bytes);
    }

    fn read(input: &mut Reader<'_>) -> Result<Self, WireError> {
        Ok(Self {
            len: input.value()?,
            bytes: input.rest().to_vec(),
        })
    }
}

impl Wire for ShapeReply {
    fn encode(&self, out: &mut Vec<u8>) {
        let touched = !self.is_untouched();
        touched.encode(out);
        if touched {
            self.write(out);
        }
    }

    fn read(input: &mut Reader<'_>) -> Result<Self, WireError> {
        if input.value()? {
            Self::from_bytes(input.take(Self::BYTES)?).ok_or(WireError::BadValue)
        } else {
            Ok(Self::untouched())
        }
    }
}

impl Wire for StageReply {
    /// # Panics
    ///
    /// If the blocks are not the bytes of a chunk, which
    /// [`StageChunk::into_reply`](crate::StageChunk::into_reply) always gives.
    fn encode(&self, out: &mut Vec<u8>) {
        match self {
            Self::Untouched => 0_u8.encode(out),
            Self::Filled(id) => {
                1_u8.encode(out);
                id.encode(out);
            }
            Self::Blocks(bytes) => {
                assert_eq!(bytes.len(), CHUNK_BYTES, "the blocks of a chunk");
                2_u8.encode(out);
                out.extend_from_slice(bytes);
            }
        }
    }

    fn read(input: &mut Reader<'_>) -> Result<Self, WireError> {
        match input.value::<u8>()? {
            0 => Ok(Self::Untouched),
            1 => Ok(Self::Filled(input.value()?)),
            2 => Ok(Self::Blocks(input.take(CHUNK_BYTES)?.to_vec())),
            _ => Err(WireError::BadTag),
        }
    }
}

impl Wire for CrownShape {
    fn encode(&self, out: &mut Vec<u8>) {
        match *self {
            Self::Ball { radius } => {
                0_u8.encode(out);
                radius.encode(out);
            }
            Self::Cone { radius, height } => {
                1_u8.encode(out);
                radius.encode(out);
                height.encode(out);
            }
        }
    }

    fn read(input: &mut Reader<'_>) -> Result<Self, WireError> {
        match input.value::<u8>()? {
            0 => Ok(Self::Ball {
                radius: input.value()?,
            }),
            1 => Ok(Self::Cone {
                radius: input.value()?,
                height: input.value()?,
            }),
            _ => Err(WireError::BadTag),
        }
    }
}

/// Two bytes, such as a tree's lowest and highest trunk, with no count.
impl Wire for [u8; 2] {
    fn encode(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(self);
    }

    fn read(input: &mut Reader<'_>) -> Result<Self, WireError> {
        input.array()
    }
}

impl Wire for () {
    fn encode(&self, _: &mut Vec<u8>) {}

    fn read(_: &mut Reader<'_>) -> Result<Self, WireError> {
        Ok(())
    }
}

impl Wire for bool {
    fn encode(&self, out: &mut Vec<u8>) {
        u8::from(*self).encode(out);
    }

    fn read(input: &mut Reader<'_>) -> Result<Self, WireError> {
        match input.value::<u8>()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(WireError::BadTag),
        }
    }
}

impl<T: Wire> Wire for Option<T> {
    fn encode(&self, out: &mut Vec<u8>) {
        self.is_some().encode(out);
        if let Some(value) = self {
            value.encode(out);
        }
    }

    fn read(input: &mut Reader<'_>) -> Result<Self, WireError> {
        Ok(if input.value()? {
            Some(input.value()?)
        } else {
            None
        })
    }
}

impl<T: Wire, E: Wire> Wire for Result<T, E> {
    fn encode(&self, out: &mut Vec<u8>) {
        self.is_err().encode(out);
        match self {
            Ok(value) => value.encode(out),
            Err(error) => error.encode(out),
        }
    }

    fn read(input: &mut Reader<'_>) -> Result<Self, WireError> {
        Ok(if input.value()? {
            Err(input.value()?)
        } else {
            Ok(input.value()?)
        })
    }
}

impl<A: Wire, B: Wire> Wire for (A, B) {
    fn encode(&self, out: &mut Vec<u8>) {
        self.0.encode(out);
        self.1.encode(out);
    }

    fn read(input: &mut Reader<'_>) -> Result<Self, WireError> {
        Ok((input.value()?, input.value()?))
    }
}

impl<T: Wire> Wire for Vec<T> {
    fn encode(&self, out: &mut Vec<u8>) {
        encode_slice(self, out);
    }

    fn read(input: &mut Reader<'_>) -> Result<Self, WireError> {
        let count = usize::try_from(input.value::<u32>()?).map_err(|_| WireError::Truncated)?;
        // Every item here takes at least a byte, so a larger count cannot be
        // true. (`()`, which takes none, is never listed.)
        if count > input.rest.len() {
            return Err(WireError::Truncated);
        }
        let mut items = Vec::with_capacity(count.min(MAX_RESERVE));
        for _ in 0..count {
            items.push(input.value()?);
        }
        Ok(items)
    }
}

impl Wire for String {
    fn encode(&self, out: &mut Vec<u8>) {
        encode_bytes(self.as_bytes(), out);
    }

    fn read(input: &mut Reader<'_>) -> Result<Self, WireError> {
        std::str::from_utf8(input.bytes()?)
            .map(str::to_owned)
            .map_err(|_| WireError::NotUtf8)
    }
}

impl Wire for Vec2 {
    fn encode(&self, out: &mut Vec<u8>) {
        self.x.encode(out);
        self.y.encode(out);
    }

    fn read(input: &mut Reader<'_>) -> Result<Self, WireError> {
        Ok(Self::new(input.value()?, input.value()?))
    }
}

impl Wire for Vec3 {
    fn encode(&self, out: &mut Vec<u8>) {
        self.x.encode(out);
        self.y.encode(out);
        self.z.encode(out);
    }

    fn read(input: &mut Reader<'_>) -> Result<Self, WireError> {
        Ok(Self::new(input.value()?, input.value()?, input.value()?))
    }
}

impl Wire for Quat {
    fn encode(&self, out: &mut Vec<u8>) {
        for part in self.to_array() {
            part.encode(out);
        }
    }

    fn read(input: &mut Reader<'_>) -> Result<Self, WireError> {
        // As it is, without normalizing: the engine gets the bits the game set.
        Ok(Self::from_xyzw(
            input.value()?,
            input.value()?,
            input.value()?,
            input.value()?,
        ))
    }
}

impl Wire for Tick {
    fn encode(&self, out: &mut Vec<u8>) {
        self.0.encode(out);
    }

    fn read(input: &mut Reader<'_>) -> Result<Self, WireError> {
        input.value().map(Self)
    }
}

impl Wire for TickRate {
    fn encode(&self, out: &mut Vec<u8>) {
        self.hz().encode(out);
    }

    fn read(input: &mut Reader<'_>) -> Result<Self, WireError> {
        Self::new(input.value()?).ok_or(WireError::BadValue)
    }
}

impl Wire for Button {
    fn encode(&self, out: &mut Vec<u8>) {
        (*self as u8).encode(out);
    }

    fn read(input: &mut Reader<'_>) -> Result<Self, WireError> {
        BUTTONS
            .get(usize::from(input.value::<u8>()?))
            .copied()
            .ok_or(WireError::BadTag)
    }
}

impl Wire for Setting {
    fn encode(&self, out: &mut Vec<u8>) {
        (*self as u8).encode(out);
    }

    fn read(input: &mut Reader<'_>) -> Result<Self, WireError> {
        Self::ALL
            .get(usize::from(input.value::<u8>()?))
            .copied()
            .ok_or(WireError::BadTag)
    }
}

impl Wire for ActionSet {
    fn encode(&self, out: &mut Vec<u8>) {
        for word in self.words() {
            word.encode(out);
        }
    }

    fn read(input: &mut Reader<'_>) -> Result<Self, WireError> {
        Ok(Self::from_words([
            input.value()?,
            input.value()?,
            input.value()?,
            input.value()?,
        ]))
    }
}

// The mask of the changed parameters is a `u32`.
const _: () = assert!(MAX_PARAMS <= u32::BITS as usize);

/// The ids of the parameters, one per bit of the mask.
fn param_ids() -> impl Iterator<Item = (u32, ParamId)> {
    (0..MAX_PARAMS as u8).map(|index| (1 << index, ParamId::new(index)))
}

impl Wire for ParamChanges {
    fn encode(&self, out: &mut Vec<u8>) {
        let mask = param_ids()
            .filter(|&(_, id)| self.get(id).is_some())
            .fold(0_u32, |mask, (bit, _)| mask | bit);
        mask.encode(out);
        for (_, id) in param_ids() {
            if let Some(value) = self.get(id) {
                value.encode(out);
            }
        }
    }

    fn read(input: &mut Reader<'_>) -> Result<Self, WireError> {
        let mask: u32 = input.value()?;
        let mut changes = Self::new();
        for (bit, id) in param_ids() {
            if mask & bit != 0 {
                changes.set(id, input.value()?);
            }
        }
        Ok(changes)
    }
}

impl Wire for Look {
    fn encode(&self, out: &mut Vec<u8>) {
        self.delta().encode(out);
    }

    fn read(input: &mut Reader<'_>) -> Result<Self, WireError> {
        input.value().map(Self::new)
    }
}

impl Wire for Loudness {
    fn encode(&self, out: &mut Vec<u8>) {
        self.get().encode(out);
    }

    fn read(input: &mut Reader<'_>) -> Result<Self, WireError> {
        input.value().map(Self::new)
    }
}

impl Wire for BlockId {
    fn encode(&self, out: &mut Vec<u8>) {
        // Made from a `u16`, so it fits.
        (self.index() as u16).encode(out);
    }

    fn read(input: &mut Reader<'_>) -> Result<Self, WireError> {
        input.value().map(Self::new)
    }
}

impl Wire for TextureId {
    fn encode(&self, out: &mut Vec<u8>) {
        (self.index() as u16).encode(out);
    }

    fn read(input: &mut Reader<'_>) -> Result<Self, WireError> {
        input.value().map(Self::new)
    }
}

impl Wire for SoundId {
    fn encode(&self, out: &mut Vec<u8>) {
        (self.index() as u16).encode(out);
    }

    fn read(input: &mut Reader<'_>) -> Result<Self, WireError> {
        input.value().map(Self::new)
    }
}

impl Wire for TextureDef {
    fn encode(&self, out: &mut Vec<u8>) {
        let Self { name, png, path: _ } = self;
        name.encode(out);
        encode_bytes(png, out);
    }

    fn read(input: &mut Reader<'_>) -> Result<Self, WireError> {
        Ok(Self {
            name: input.value()?,
            png: input.bytes()?.to_vec(),
            path: None,
        })
    }
}

impl Wire for SoundDef {
    fn encode(&self, out: &mut Vec<u8>) {
        let Self { name, wav } = self;
        name.encode(out);
        encode_bytes(wav, out);
    }

    fn read(input: &mut Reader<'_>) -> Result<Self, WireError> {
        Ok(Self {
            name: input.value()?,
            wav: input.bytes()?.to_vec(),
        })
    }
}

impl Wire for Options {
    fn encode(&self, out: &mut Vec<u8>) {
        encode_slice(self.pairs(), out);
    }

    fn read(input: &mut Reader<'_>) -> Result<Self, WireError> {
        let pairs: Vec<(String, String)> = input.value()?;
        Ok(pairs.iter().fold(Self::new(), |options, (name, text)| {
            options.with(name, text)
        }))
    }
}

impl Wire for MoveStart {
    fn encode(&self, out: &mut Vec<u8>) {
        let tag: u8 = match self {
            Self::Free => 0,
            Self::InsideBlock => 1,
            Self::NotLoaded => 2,
            Self::Invalid => 3,
        };
        tag.encode(out);
    }

    fn read(input: &mut Reader<'_>) -> Result<Self, WireError> {
        match input.value::<u8>()? {
            0 => Ok(Self::Free),
            1 => Ok(Self::InsideBlock),
            2 => Ok(Self::NotLoaded),
            3 => Ok(Self::Invalid),
            _ => Err(WireError::BadTag),
        }
    }
}

impl Wire for EditError {
    fn encode(&self, out: &mut Vec<u8>) {
        match self {
            Self::UnknownBlock(id) => {
                0_u8.encode(out);
                id.encode(out);
            }
            Self::NotLoaded(pos) => {
                1_u8.encode(out);
                pos.encode(out);
            }
        }
    }

    fn read(input: &mut Reader<'_>) -> Result<Self, WireError> {
        match input.value::<u8>()? {
            0 => Ok(Self::UnknownBlock(input.value()?)),
            1 => Ok(Self::NotLoaded(input.value()?)),
            _ => Err(WireError::BadTag),
        }
    }
}

impl Wire for Shape {
    fn encode(&self, out: &mut Vec<u8>) {
        match self {
            Self::Box { from, to } => {
                0_u8.encode(out);
                from.encode(out);
                to.encode(out);
            }
            Self::Ball { center, radius } => {
                1_u8.encode(out);
                center.encode(out);
                radius.encode(out);
            }
        }
    }

    fn read(input: &mut Reader<'_>) -> Result<Self, WireError> {
        match input.value::<u8>()? {
            0 => Ok(Self::Box {
                from: input.value()?,
                to: input.value()?,
            }),
            1 => Ok(Self::Ball {
                center: input.value()?,
                radius: input.value()?,
            }),
            _ => Err(WireError::BadTag),
        }
    }
}

impl Wire for Over {
    fn encode(&self, out: &mut Vec<u8>) {
        match self {
            Self::Any => 0_u8.encode(out),
            Self::Only(blocks) => {
                1_u8.encode(out);
                blocks.encode(out);
            }
            Self::Except(blocks) => {
                2_u8.encode(out);
                blocks.encode(out);
            }
        }
    }

    fn read(input: &mut Reader<'_>) -> Result<Self, WireError> {
        match input.value::<u8>()? {
            0 => Ok(Self::Any),
            1 => Ok(Self::Only(input.value()?)),
            2 => Ok(Self::Except(input.value()?)),
            _ => Err(WireError::BadTag),
        }
    }
}

impl Wire for FillError {
    fn encode(&self, out: &mut Vec<u8>) {
        match self {
            Self::UnknownBlock(id) => {
                0_u8.encode(out);
                id.encode(out);
            }
            Self::TooLarge => 1_u8.encode(out),
        }
    }

    fn read(input: &mut Reader<'_>) -> Result<Self, WireError> {
        match input.value::<u8>()? {
            0 => Ok(Self::UnknownBlock(input.value()?)),
            1 => Ok(Self::TooLarge),
            _ => Err(WireError::BadTag),
        }
    }
}

impl Wire for StreamError {
    fn encode(&self, out: &mut Vec<u8>) {
        match self {
            Self::UnknownBlock(id) => {
                0_u8.encode(out);
                id.encode(out);
            }
            Self::RadiusTooLarge => 1_u8.encode(out),
            Self::NoBiomes => 2_u8.encode(out),
            Self::Stage(id) => {
                3_u8.encode(out);
                id.encode(out);
            }
        }
    }

    fn read(input: &mut Reader<'_>) -> Result<Self, WireError> {
        match input.value::<u8>()? {
            0 => Ok(Self::UnknownBlock(input.value()?)),
            1 => Ok(Self::RadiusTooLarge),
            2 => Ok(Self::NoBiomes),
            3 => Ok(Self::Stage(input.value()?)),
            _ => Err(WireError::BadTag),
        }
    }
}

impl Wire for PlayError {
    fn encode(&self, out: &mut Vec<u8>) {
        match self {
            Self::UnknownSound(id) => {
                0_u8.encode(out);
                id.encode(out);
            }
            Self::NotFinite => 1_u8.encode(out),
        }
    }

    fn read(input: &mut Reader<'_>) -> Result<Self, WireError> {
        match input.value::<u8>()? {
            0 => Ok(Self::UnknownSound(input.value()?)),
            1 => Ok(Self::NotFinite),
            _ => Err(WireError::BadTag),
        }
    }
}

impl Wire for SettingError {
    fn encode(&self, out: &mut Vec<u8>) {
        match self {
            Self::NotFinite(setting) => {
                0_u8.encode(out);
                setting.encode(out);
            }
        }
    }

    fn read(input: &mut Reader<'_>) -> Result<Self, WireError> {
        match input.value::<u8>()? {
            0 => Ok(Self::NotFinite(input.value()?)),
            _ => Err(WireError::BadTag),
        }
    }
}

impl Wire for SetupError {
    fn encode(&self, out: &mut Vec<u8>) {
        let (tag, name): (u8, Option<&String>) = match self {
            Self::InvalidName(name) => (0, Some(name)),
            Self::DuplicateName(name) => (1, Some(name)),
            Self::ReservedNamespace(name) => (2, Some(name)),
            Self::DuplicateButton(_) => (3, None),
            Self::TooManyActions => (4, None),
            Self::InvalidRange(name) => (5, Some(name)),
            Self::TooManyParams => (6, None),
            Self::TooManyBlocks => (7, None),
            Self::TooManyTextures => (8, None),
            Self::TooManySounds => (9, None),
            Self::UnknownTexture(name) => (10, Some(name)),
            Self::TooManyBiomes => (11, None),
            Self::UnknownBlock(name) => (12, Some(name)),
            Self::TooManyTrees => (13, None),
            Self::TreeTooLarge(name) => (14, Some(name)),
            Self::TooManyStages => (15, None),
            Self::TooManyValues(name) => (16, Some(name)),
            Self::InvalidValue(name) => (17, Some(name)),
            Self::NoStages => (18, None),
            Self::InvalidMap(name) => (19, Some(name)),
            Self::InvalidGround(name) => (20, Some(name)),
        };
        tag.encode(out);
        if let Some(name) = name {
            name.encode(out);
        }
        if let Self::DuplicateButton(button) = self {
            button.encode(out);
        }
    }

    fn read(input: &mut Reader<'_>) -> Result<Self, WireError> {
        Ok(match input.value::<u8>()? {
            0 => Self::InvalidName(input.value()?),
            1 => Self::DuplicateName(input.value()?),
            2 => Self::ReservedNamespace(input.value()?),
            3 => Self::DuplicateButton(input.value()?),
            4 => Self::TooManyActions,
            5 => Self::InvalidRange(input.value()?),
            6 => Self::TooManyParams,
            7 => Self::TooManyBlocks,
            8 => Self::TooManyTextures,
            9 => Self::TooManySounds,
            10 => Self::UnknownTexture(input.value()?),
            11 => Self::TooManyBiomes,
            12 => Self::UnknownBlock(input.value()?),
            13 => Self::TooManyTrees,
            14 => Self::TreeTooLarge(input.value()?),
            15 => Self::TooManyStages,
            16 => Self::TooManyValues(input.value()?),
            17 => Self::InvalidValue(input.value()?),
            18 => Self::NoStages,
            19 => Self::InvalidMap(input.value()?),
            20 => Self::InvalidGround(input.value()?),
            _ => return Err(WireError::BadTag),
        })
    }
}

impl Wire for RestoreError {
    fn encode(&self, out: &mut Vec<u8>) {
        self.0.encode(out);
    }

    fn read(input: &mut Reader<'_>) -> Result<Self, WireError> {
        input.value().map(Self)
    }
}

#[cfg(test)]
mod tests;
