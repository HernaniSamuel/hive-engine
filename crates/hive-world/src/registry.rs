//! The block registry: the names a game declares for its blocks and textures,
//! and the run-time ids and properties the engine reads them by (ADR 0012,
//! ADR 0016).
//!
//! A [`RegistryBuilder`] takes declarations in order; [`RegistryBuilder::build`]
//! freezes them into a [`BlockRegistry`], which has no way to add to it. A
//! texture is only a name here: the pictures are not this crate's.

use std::collections::BTreeMap;
use std::fmt;

use crate::name::is_valid_name;

/// The most textures a registry holds (ADR 0016): the texture array layers
/// WebGPU guarantees (`maxTextureArrayLayers`), so a game runs on every device.
pub const MAX_TEXTURES: usize = 256;

/// The namespace of names that only the engine may declare (ADR 0012).
const RESERVED_NAMESPACE: &str = "hive";

/// The most blocks a registry holds, `hive:air` included: ids are a `u16`.
const MAX_BLOCKS: usize = u16::MAX as usize + 1;

/// A block type, as a number assigned at run time.
///
/// Ids follow the order of declaration, so two runs of a changed game can give
/// a block different ids: an id is never written to disk or sent without the
/// name table that explains it (ADR 0004). Only a registry gives new ids, so
/// one names a block of the registry that gave it; the id of another registry
/// may name nothing here, or another block. [`BlockId::to_bits`] and
/// [`BlockId::from_bits`] carry an id to a copy of the program and back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BlockId(u16);

impl BlockId {
    /// `hive:air`, the empty block. Always id 0, in every registry.
    pub const AIR: Self = Self(0);

    /// The id as an index, for tables a game or a system keeps per block.
    pub const fn index(self) -> usize {
        self.0 as usize
    }

    /// The id as a number, to send to another copy of the program (ADR 0043).
    /// It is not for disk or the network: see [`BlockId`].
    pub const fn to_bits(self) -> u16 {
        self.0
    }

    /// The id that [`to_bits`](Self::to_bits) gave. Only for the bits of an id
    /// of the same registry, inside one running program: any other number is
    /// an id that may name nothing, which a [`World`](crate::World) refuses.
    pub const fn from_bits(bits: u16) -> Self {
        Self(bits)
    }
}

/// A texture, as a number assigned at run time.
///
/// Ids follow the order of declaration, from 0, and name a layer of the
/// texture array. Only a registry makes them, so, as with [`BlockId`], the id
/// of another registry may name nothing here, or another texture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TextureId(u16);

impl TextureId {
    /// The id as an index, below [`MAX_TEXTURES`].
    pub const fn index(self) -> usize {
        self.0 as usize
    }
}

/// The texture of each face of a block, named by the direction the face looks
/// towards.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BlockTextures {
    /// The face towards +X.
    pub pos_x: TextureId,
    /// The face towards −X.
    pub neg_x: TextureId,
    /// The face towards +Y: the top.
    pub pos_y: TextureId,
    /// The face towards −Y: the bottom.
    pub neg_y: TextureId,
    /// The face towards +Z.
    pub pos_z: TextureId,
    /// The face towards −Z.
    pub neg_z: TextureId,
}

impl BlockTextures {
    /// The same texture on all six faces.
    pub const fn all(id: TextureId) -> Self {
        Self::column(id, id, id)
    }

    /// One texture on top (+Y), one on the four sides and one on the bottom
    /// (−Y), as grass or a log has.
    pub const fn column(top: TextureId, side: TextureId, bottom: TextureId) -> Self {
        Self {
            pos_x: side,
            neg_x: side,
            pos_y: top,
            neg_y: bottom,
            pos_z: side,
            neg_z: side,
        }
    }

    /// The six textures in the order +X, −X, +Y, −Y, +Z, −Z: that of
    /// [`Face::ALL`](crate::Face::ALL), so `Face::index` indexes the array.
    pub const fn by_face(&self) -> [TextureId; 6] {
        [
            self.pos_x, self.neg_x, self.pos_y, self.neg_y, self.pos_z, self.neg_z,
        ]
    }
}

/// What the engine's systems read about a block (the "engine properties" of
/// ADR 0012). It grows with the milestones that need more. Game rules are not
/// here.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BlockProperties {
    /// The block's debug color in linear RGB, each channel in `0.0..=1.0`:
    /// what a block without textures is drawn with. When drawn, a channel
    /// outside the range is clamped to it (NaN is 0), and the color is rounded
    /// to 256 steps a channel of its sRGB encoding (ADR 0042).
    pub color: [f32; 3],
    /// Whether the block hides the faces of its neighbours that touch it. A
    /// mesher leaves out a face when the block across it is opaque. `hive:air`
    /// is not. A non-opaque block still has its own faces drawn.
    pub opaque: bool,
    /// The textures of the block's faces, or `None` for a block drawn with its
    /// [`color`](Self::color). The ids must be of the registry that the block
    /// is registered in.
    pub textures: Option<BlockTextures>,
}

/// Why a block or a texture could not be registered.
/// [`RegistryBuilder::register`] and [`RegistryBuilder::register_texture`]
/// each check in the order of the variants.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RegistryError {
    /// The name is not `namespace:name` with both parts non-empty and made of
    /// `[a-z0-9_]`, or is longer than 128 bytes
    /// ([`is_valid_name`](crate::is_valid_name)).
    InvalidName(String),
    /// The name is in the `hive` namespace, which only the engine may use
    /// (`hive:air` is the one block it declares).
    ReservedNamespace(String),
    /// A block with this name is already registered.
    DuplicateName(String),
    /// The registry holds 65 536 blocks, `hive:air` included, the most that
    /// 16-bit ids can name.
    TooManyBlocks,
    /// The block with this name has, on some face, a [`TextureId`] that this
    /// builder did not give.
    UnknownTexture(String),
    /// A texture with this name is already registered.
    DuplicateTexture(String),
    /// The registry holds [`MAX_TEXTURES`] textures already.
    TooManyTextures,
}

impl fmt::Display for RegistryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidName(name) => write!(
                f,
                "invalid name {name:?}: expected `namespace:name`, \
                 both parts non-empty and made of a-z, 0-9 and _, \
                 at most 128 bytes in all"
            ),
            Self::ReservedNamespace(name) => write!(
                f,
                "name {name:?} is in the `{RESERVED_NAMESPACE}` namespace, \
                 which is reserved for the engine"
            ),
            Self::DuplicateName(name) => write!(f, "block {name:?} is declared twice"),
            Self::TooManyBlocks => {
                write!(f, "more than {} blocks declared", MAX_BLOCKS - 1)
            }
            Self::UnknownTexture(name) => {
                write!(f, "block {name:?} names a texture that was not declared")
            }
            Self::DuplicateTexture(name) => write!(f, "texture {name:?} is declared twice"),
            Self::TooManyTextures => {
                write!(f, "more than {MAX_TEXTURES} textures declared")
            }
        }
    }
}

impl std::error::Error for RegistryError {}

/// The blocks and textures declared so far, before the registry is frozen.
///
/// Starts with `hive:air` as [`BlockId::AIR`]; every [`register`] gives the next
/// id.
///
/// [`register`]: RegistryBuilder::register
#[derive(Clone)]
pub struct RegistryBuilder {
    /// Name and properties by id: the index is the id.
    blocks: Vec<(String, BlockProperties)>,
    by_name: BTreeMap<String, BlockId>,
    /// Texture names by id: the index is the id. Searched in order, as there
    /// are at most [`MAX_TEXTURES`] and only declarations search it.
    textures: Vec<String>,
}

impl RegistryBuilder {
    /// A builder holding only `hive:air`, black and never drawn.
    pub fn new() -> Self {
        let air = "hive:air".to_owned();
        Self {
            blocks: vec![(
                air.clone(),
                BlockProperties {
                    color: [0.0; 3],
                    opaque: false,
                    textures: None,
                },
            )],
            by_name: BTreeMap::from([(air, BlockId::AIR)]),
            textures: Vec::new(),
        }
    }

    /// Declares a block and gives its id: 1 for the first, then in order.
    ///
    /// # Errors
    ///
    /// [`RegistryError::InvalidName`] if `name` is not `namespace:name`;
    /// [`RegistryError::ReservedNamespace`] if its namespace is `hive`;
    /// [`RegistryError::DuplicateName`] if it is already registered;
    /// [`RegistryError::TooManyBlocks`] if 65 535 blocks besides `hive:air`
    /// are registered already;
    /// [`RegistryError::UnknownTexture`] if a face names a texture this
    /// builder did not give. Checked in that order; the builder is unchanged
    /// on error.
    pub fn register(
        &mut self,
        name: &str,
        properties: BlockProperties,
    ) -> Result<BlockId, RegistryError> {
        check_name(name)?;
        if self.by_name.contains_key(name) {
            return Err(RegistryError::DuplicateName(name.to_owned()));
        }
        if self.blocks.len() >= MAX_BLOCKS {
            return Err(RegistryError::TooManyBlocks);
        }
        // An id of a builder with no more textures than this one passes: it is
        // only a number, as a `BlockId` is.
        let known = |id: TextureId| id.index() < self.textures.len();
        if let Some(textures) = properties.textures
            && !textures.by_face().into_iter().all(known)
        {
            return Err(RegistryError::UnknownTexture(name.to_owned()));
        }
        // The length is below 65 536 by the check above.
        let id = BlockId(self.blocks.len() as u16);
        self.blocks.push((name.to_owned(), properties));
        self.by_name.insert(name.to_owned(), id);
        Ok(id)
    }

    /// Declares a texture and gives its id: 0 for the first, then in order.
    ///
    /// Textures have their own names: one may share its name with a block.
    ///
    /// # Errors
    ///
    /// [`RegistryError::InvalidName`] if `name` is not `namespace:name`;
    /// [`RegistryError::ReservedNamespace`] if its namespace is `hive`;
    /// [`RegistryError::DuplicateTexture`] if a texture has it already;
    /// [`RegistryError::TooManyTextures`] if [`MAX_TEXTURES`] are registered
    /// already. Checked in that order; the builder is unchanged on error.
    pub fn register_texture(&mut self, name: &str) -> Result<TextureId, RegistryError> {
        check_name(name)?;
        if self.textures.iter().any(|texture| texture == name) {
            return Err(RegistryError::DuplicateTexture(name.to_owned()));
        }
        if self.textures.len() >= MAX_TEXTURES {
            return Err(RegistryError::TooManyTextures);
        }
        // The length is below 256 by the check above.
        let id = TextureId(self.textures.len() as u16);
        self.textures.push(name.to_owned());
        Ok(id)
    }

    /// Freezes the declarations: the registry it returns cannot take another
    /// block or texture (ADR 0012).
    pub fn build(self) -> BlockRegistry {
        BlockRegistry {
            blocks: self.blocks,
            by_name: self.by_name,
            textures: self.textures,
        }
    }
}

/// The checks a block's name and a texture's share: the shape of the name,
/// then the namespace.
fn check_name(name: &str) -> Result<(), RegistryError> {
    if !is_valid_name(name) {
        return Err(RegistryError::InvalidName(name.to_owned()));
    }
    // `is_valid_name` guarantees the `:`.
    if name.split_once(':').map(|(ns, _)| ns) == Some(RESERVED_NAMESPACE) {
        return Err(RegistryError::ReservedNamespace(name.to_owned()));
    }
    Ok(())
}

impl Default for RegistryBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for RegistryBuilder {
    // Not the blocks: there can be 65 536.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RegistryBuilder")
            .field("len", &self.blocks.len())
            .finish_non_exhaustive()
    }
}

/// The frozen set of blocks of a game, their names, ids and properties, and
/// the names of its textures.
///
/// Made by [`RegistryBuilder::build`]; there is no way to add to it after
/// that. `hive:air` is always [`BlockId::AIR`].
#[derive(Clone)]
pub struct BlockRegistry {
    blocks: Vec<(String, BlockProperties)>,
    by_name: BTreeMap<String, BlockId>,
    textures: Vec<String>,
}

impl BlockRegistry {
    /// The name of a block, or `None` if `id` is not one of this registry's.
    pub fn name(&self, id: BlockId) -> Option<&str> {
        self.blocks.get(id.index()).map(|(name, _)| name.as_str())
    }

    /// The properties of a block, or `None` if `id` is not one of this
    /// registry's.
    pub fn properties(&self, id: BlockId) -> Option<&BlockProperties> {
        self.blocks.get(id.index()).map(|(_, props)| props)
    }

    /// The id of the block called `name`, or `None` if there is none.
    pub fn id(&self, name: &str) -> Option<BlockId> {
        self.by_name.get(name).copied()
    }

    /// The id of the block at position `index`, where 0 is `hive:air`, or
    /// `None` past the last: how a number from outside the engine, such as a
    /// game's id, becomes a [`BlockId`] of this registry.
    pub fn id_at(&self, index: usize) -> Option<BlockId> {
        // Below `len`, which is at most 65 536, so it fits.
        (index < self.blocks.len()).then_some(BlockId(index as u16))
    }

    /// The name of a texture, or `None` if `id` is not one of this
    /// registry's.
    pub fn texture_name(&self, id: TextureId) -> Option<&str> {
        self.textures.get(id.index()).map(String::as_str)
    }

    /// How many textures the registry holds: from 0 to [`MAX_TEXTURES`].
    pub fn texture_count(&self) -> usize {
        self.textures.len()
    }

    /// Every id the registry gave, in order: `hive:air` first, then the
    /// blocks in declaration order. For a system that keeps a table per block
    /// (`BlockId::index`) and must fill it for all of them.
    pub fn ids(&self) -> impl Iterator<Item = BlockId> + '_ {
        // `register` refuses a 65 537th block, so every index fits a `u16`.
        (0..self.blocks.len()).map(|i| BlockId(i as u16))
    }

    /// How many blocks the registry holds, `hive:air` included: at least 1.
    // A registry is never empty, so there is no `is_empty`.
    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> usize {
        self.blocks.len()
    }
}

impl fmt::Debug for BlockRegistry {
    // Not the blocks: there can be 65 536.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BlockRegistry")
            .field("len", &self.blocks.len())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: BlockProperties = BlockProperties {
        color: [1.0, 0.0, 0.0],
        opaque: true,
        textures: None,
    };
    const GREEN: BlockProperties = BlockProperties {
        color: [0.0, 1.0, 0.0],
        opaque: false,
        textures: None,
    };

    #[test]
    fn a_new_registry_holds_air_as_id_zero() {
        let registry = RegistryBuilder::new().build();
        assert_eq!(registry.len(), 1);
        assert_eq!(BlockId::AIR.index(), 0);
        assert_eq!(registry.id("hive:air"), Some(BlockId::AIR));
        assert_eq!(registry.name(BlockId::AIR), Some("hive:air"));
        assert_eq!(
            registry.properties(BlockId::AIR),
            Some(&BlockProperties {
                color: [0.0; 3],
                opaque: false,
                textures: None,
            })
        );
    }

    #[test]
    fn air_is_not_opaque() {
        let registry = RegistryBuilder::new().build();
        assert!(!registry.properties(BlockId::AIR).unwrap().opaque);
    }

    #[test]
    fn a_block_keeps_the_opacity_it_was_declared_with() {
        let mut builder = RegistryBuilder::new();
        let solid = builder.register("game:solid", RED).unwrap();
        let glassy = builder.register("game:glassy", GREEN).unwrap();
        let registry = builder.build();
        assert!(registry.properties(solid).unwrap().opaque);
        assert!(!registry.properties(glassy).unwrap().opaque);
    }

    #[test]
    fn ids_follow_declaration_order() {
        let mut builder = RegistryBuilder::new();
        let stone = builder.register("game:stone", RED).unwrap();
        let dirt = builder.register("game:dirt", GREEN).unwrap();
        assert_eq!((stone.index(), dirt.index()), (1, 2));
        assert_eq!(builder.build().len(), 3);
    }

    #[test]
    fn an_id_is_given_for_a_number_of_a_block_and_no_other() {
        let registry = RegistryBuilder::new().build();
        assert_eq!(registry.id_at(0), Some(BlockId::AIR));
        assert_eq!(registry.id_at(1), None);
        assert_eq!(registry.id_at(usize::MAX), None);
    }

    #[test]
    fn ids_lists_every_block_in_order() {
        let mut builder = RegistryBuilder::new();
        let stone = builder.register("game:stone", RED).unwrap();
        let dirt = builder.register("game:dirt", GREEN).unwrap();
        let registry = builder.build();
        assert_eq!(
            registry.ids().collect::<Vec<_>>(),
            [BlockId::AIR, stone, dirt]
        );
        assert_eq!(
            RegistryBuilder::new().build().ids().collect::<Vec<_>>(),
            [BlockId::AIR]
        );
    }

    #[test]
    fn names_properties_and_ids_come_back() {
        let mut builder = RegistryBuilder::new();
        let stone = builder.register("game:stone", RED).unwrap();
        let dirt = builder.register("game:dirt", GREEN).unwrap();
        let registry = builder.build();
        assert_eq!(registry.name(stone), Some("game:stone"));
        assert_eq!(registry.name(dirt), Some("game:dirt"));
        assert_eq!(registry.properties(stone), Some(&RED));
        assert_eq!(registry.properties(dirt), Some(&GREEN));
        assert_eq!(registry.id("game:stone"), Some(stone));
        assert_eq!(registry.id("game:dirt"), Some(dirt));
        assert_eq!(registry.id("game:grass"), None);
    }

    #[test]
    fn an_id_the_registry_did_not_give_has_no_name_or_properties() {
        let mut big = RegistryBuilder::new();
        big.register("game:a", RED).unwrap();
        let late = big.register("game:b", RED).unwrap();
        let small = RegistryBuilder::new().build();
        assert_eq!(small.name(late), None);
        assert_eq!(small.properties(late), None);
    }

    #[test]
    fn an_invalid_name_is_refused() {
        let mut builder = RegistryBuilder::new();
        for name in ["", "stone", "Game:stone", "game:", ":stone", "game:a:b"] {
            assert_eq!(
                builder.register(name, RED),
                Err(RegistryError::InvalidName(name.to_owned())),
                "{name:?}"
            );
        }
        assert_eq!(builder.build().len(), 1);
    }

    #[test]
    fn the_hive_namespace_is_reserved() {
        let mut builder = RegistryBuilder::new();
        for name in ["hive:stone", "hive:air"] {
            assert_eq!(
                builder.register(name, RED),
                Err(RegistryError::ReservedNamespace(name.to_owned())),
                "{name:?}"
            );
        }
        // Only the namespace is reserved, not the prefix.
        assert!(builder.register("hivemind:stone", RED).is_ok());
        assert!(builder.register("game:hive", RED).is_ok());
    }

    #[test]
    fn a_repeated_name_is_refused_and_changes_nothing() {
        let mut builder = RegistryBuilder::new();
        let stone = builder.register("game:stone", RED).unwrap();
        assert_eq!(
            builder.register("game:stone", GREEN),
            Err(RegistryError::DuplicateName("game:stone".to_owned()))
        );
        let registry = builder.build();
        assert_eq!(registry.len(), 2);
        assert_eq!(registry.properties(stone), Some(&RED));
    }

    #[test]
    fn errors_are_checked_in_order() {
        // Reserved before duplicate: `hive:air` is registered, yet the error
        // says the namespace is reserved.
        let mut builder = RegistryBuilder::new();
        assert_eq!(
            builder.register("hive:air", RED),
            Err(RegistryError::ReservedNamespace("hive:air".to_owned()))
        );
        // Invalid before reserved.
        assert_eq!(
            builder.register("hive:Air", RED),
            Err(RegistryError::InvalidName("hive:Air".to_owned()))
        );
    }

    #[test]
    fn the_last_id_is_65535_and_one_more_block_is_refused() {
        let mut builder = RegistryBuilder::new();
        for n in 1..=65_535usize {
            let id = builder.register(&format!("game:b{n}"), RED).unwrap();
            assert_eq!(id.index(), n);
        }
        assert_eq!(
            builder.register("game:one_too_many", RED),
            Err(RegistryError::TooManyBlocks)
        );
        // A name error still comes first when the registry is full.
        assert_eq!(
            builder.register("game:b1", RED),
            Err(RegistryError::DuplicateName("game:b1".to_owned()))
        );
        let registry = builder.build();
        assert_eq!(registry.len(), 65_536);
        assert_eq!(registry.name(BlockId(65_535)), Some("game:b65535"));
        assert_eq!(registry.id("game:b65535"), Some(BlockId(65_535)));
        // `ids` reaches the last one without wrapping.
        assert_eq!(registry.ids().count(), 65_536);
        assert_eq!(registry.ids().last(), Some(BlockId(65_535)));
    }

    #[test]
    fn debug_does_not_print_the_blocks() {
        let mut builder = RegistryBuilder::new();
        builder.register("game:stone", RED).unwrap();
        assert_eq!(format!("{builder:?}"), "RegistryBuilder { len: 2, .. }");
        assert_eq!(
            format!("{:?}", builder.build()),
            "BlockRegistry { len: 2, .. }"
        );
    }

    /// A builder with the textures `game:t0` to `game:t{n - 1}`.
    fn textured(n: usize) -> (RegistryBuilder, Vec<TextureId>) {
        let mut builder = RegistryBuilder::new();
        let ids = (0..n)
            .map(|i| builder.register_texture(&format!("game:t{i}")).unwrap())
            .collect();
        (builder, ids)
    }

    fn with_textures(textures: BlockTextures) -> BlockProperties {
        BlockProperties {
            textures: Some(textures),
            ..RED
        }
    }

    #[test]
    fn texture_ids_follow_declaration_order_from_0() {
        let (builder, ids) = textured(3);
        let registry = builder.build();
        assert_eq!(
            ids.iter().map(|id| id.index()).collect::<Vec<_>>(),
            [0, 1, 2]
        );
        assert_eq!(registry.texture_count(), 3);
        for (i, &id) in ids.iter().enumerate() {
            assert_eq!(
                registry.texture_name(id),
                Some(format!("game:t{i}").as_str())
            );
        }
        // Textures are not blocks.
        assert_eq!(registry.len(), 1);
    }

    #[test]
    fn a_registry_without_textures_names_none() {
        let registry = RegistryBuilder::new().build();
        assert_eq!(registry.texture_count(), 0);
        assert_eq!(registry.texture_name(TextureId(0)), None);
    }

    #[test]
    fn a_bad_reserved_or_repeated_texture_name_is_refused_and_changes_nothing() {
        let (mut builder, _) = textured(1);
        for name in ["", "stone", "Game:stone", "game:", "game:a:b"] {
            assert_eq!(
                builder.register_texture(name),
                Err(RegistryError::InvalidName(name.to_owned())),
                "{name:?}"
            );
        }
        assert_eq!(
            builder.register_texture("hive:stone"),
            Err(RegistryError::ReservedNamespace("hive:stone".to_owned()))
        );
        assert_eq!(
            builder.register_texture("game:t0"),
            Err(RegistryError::DuplicateTexture("game:t0".to_owned()))
        );
        assert_eq!(builder.register_texture("game:next").unwrap().index(), 1);
        assert_eq!(builder.build().texture_count(), 2);
    }

    #[test]
    fn the_257th_texture_is_refused_and_changes_nothing() {
        let (mut builder, ids) = textured(MAX_TEXTURES);
        assert_eq!(ids.last().unwrap().index(), 255);
        assert_eq!(
            builder.register_texture("game:one_too_many"),
            Err(RegistryError::TooManyTextures)
        );
        // A name error still comes first when the registry is full.
        assert_eq!(
            builder.register_texture("game:t0"),
            Err(RegistryError::DuplicateTexture("game:t0".to_owned()))
        );
        let registry = builder.build();
        assert_eq!(registry.texture_count(), 256);
        assert_eq!(registry.texture_name(ids[255]), Some("game:t255"));
    }

    #[test]
    fn a_block_may_share_a_textures_name() {
        let mut builder = RegistryBuilder::new();
        let texture = builder.register_texture("game:stone").unwrap();
        let properties = with_textures(BlockTextures::all(texture));
        let block = builder.register("game:stone", properties).unwrap();
        // ...and the other way round.
        builder.register("game:dirt", RED).unwrap();
        assert!(builder.register_texture("game:dirt").is_ok());
        let registry = builder.build();
        assert_eq!(registry.properties(block), Some(&properties));
    }

    #[test]
    fn a_block_naming_a_texture_of_a_larger_builder_is_refused() {
        let (mut builder, ids) = textured(1);
        let (_, larger) = textured(2);
        // Every face is checked, not only the first.
        for face in 0..6 {
            let mut faces = [ids[0]; 6];
            faces[face] = larger[1];
            let [pos_x, neg_x, pos_y, neg_y, pos_z, neg_z] = faces;
            let textures = BlockTextures {
                pos_x,
                neg_x,
                pos_y,
                neg_y,
                pos_z,
                neg_z,
            };
            assert_eq!(
                builder.register("game:block", with_textures(textures)),
                Err(RegistryError::UnknownTexture("game:block".to_owned())),
                "face {face}"
            );
        }
        // Nothing was taken: not the name, not the id.
        let id = builder
            .register("game:block", with_textures(BlockTextures::all(ids[0])))
            .unwrap();
        assert_eq!(id.index(), 1);
    }

    #[test]
    fn by_face_is_in_the_order_x_y_z_positive_first() {
        let (_, ids) = textured(6);
        let textures = BlockTextures {
            pos_x: ids[0],
            neg_x: ids[1],
            pos_y: ids[2],
            neg_y: ids[3],
            pos_z: ids[4],
            neg_z: ids[5],
        };
        assert_eq!(textures.by_face().to_vec(), ids);
        assert_eq!(BlockTextures::all(ids[3]).by_face(), [ids[3]; 6]);
        let [top, side, bottom] = [ids[0], ids[1], ids[2]];
        assert_eq!(
            BlockTextures::column(top, side, bottom).by_face(),
            [side, side, top, bottom, side, side]
        );
    }

    #[test]
    fn error_messages_name_the_block() {
        let msg = RegistryError::ReservedNamespace("hive:stone".to_owned()).to_string();
        assert!(
            msg.contains("hive:stone") && msg.contains("reserved"),
            "{msg}"
        );
        let msg = RegistryError::UnknownTexture("game:stone".to_owned()).to_string();
        assert!(msg.contains("game:stone"), "{msg}");
        // Messages a texture can raise do not speak of blocks.
        for error in [
            RegistryError::InvalidName("a".to_owned()),
            RegistryError::ReservedNamespace("hive:a".to_owned()),
            RegistryError::DuplicateTexture("game:a".to_owned()),
            RegistryError::TooManyTextures,
        ] {
            let msg = error.to_string();
            assert!(!msg.contains("block"), "{msg}");
        }
    }
}
