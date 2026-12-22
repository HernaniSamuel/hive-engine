//! The block registry: the names a game declares, and the run-time ids and
//! properties the engine reads them by (ADR 0012).
//!
//! A [`RegistryBuilder`] takes declarations in order; [`RegistryBuilder::build`]
//! freezes them into a [`BlockRegistry`], which has no way to add a block.

use std::collections::BTreeMap;
use std::fmt;

use crate::name::is_valid_name;

/// The namespace of names that only the engine may declare (ADR 0012).
const RESERVED_NAMESPACE: &str = "hive";

/// The most blocks a registry holds, `hive:air` included: ids are a `u16`.
const MAX_BLOCKS: usize = u16::MAX as usize + 1;

/// A block type, as a number assigned at run time.
///
/// Ids follow the order of declaration, so two runs of a changed game can give
/// a block different ids: an id is never written to disk or sent without the
/// name table that explains it (ADR 0004). Only a registry makes ids, so one
/// always names a block of the registry that gave it; the id of another
/// registry may name nothing here, or another block.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BlockId(u16);

impl BlockId {
    /// `hive:air`, the empty block. Always id 0, in every registry.
    pub const AIR: Self = Self(0);

    /// The id as an index, for tables a game or a system keeps per block.
    pub const fn index(self) -> usize {
        self.0 as usize
    }
}

/// What the engine's systems read about a block (the "engine properties" of
/// ADR 0012). It grows with the milestones that need more: M5 adds textures.
/// Game rules are not here.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BlockProperties {
    /// The block's debug color in linear RGB, each channel in `0.0..=1.0`:
    /// what M3 draws the block with, before textures (M5).
    pub color: [f32; 3],
    /// Whether the block hides the faces of its neighbours that touch it. A
    /// mesher leaves out a face when the block across it is opaque. `hive:air`
    /// is not. A non-opaque block still has its own faces drawn.
    pub opaque: bool,
}

/// Why a block could not be registered. [`RegistryBuilder::register`] checks
/// in the order of the variants.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RegistryError {
    /// The name is not `namespace:name` with both parts non-empty and made of
    /// `[a-z0-9_]`.
    InvalidName(String),
    /// The name is in the `hive` namespace, which only the engine may use
    /// (`hive:air` is the one block it declares).
    ReservedNamespace(String),
    /// A block with this name is already registered.
    DuplicateName(String),
    /// The registry holds 65 536 blocks, `hive:air` included, the most that
    /// 16-bit ids can name.
    TooManyBlocks,
}

impl fmt::Display for RegistryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidName(name) => write!(
                f,
                "invalid block name {name:?}: expected `namespace:name`, \
                 both parts non-empty and made of a-z, 0-9 and _"
            ),
            Self::ReservedNamespace(name) => write!(
                f,
                "block name {name:?} is in the `{RESERVED_NAMESPACE}` namespace, \
                 which is reserved for the engine"
            ),
            Self::DuplicateName(name) => write!(f, "block {name:?} is declared twice"),
            Self::TooManyBlocks => {
                write!(f, "more than {} blocks declared", MAX_BLOCKS - 1)
            }
        }
    }
}

impl std::error::Error for RegistryError {}

/// The blocks declared so far, before the registry is frozen.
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
                },
            )],
            by_name: BTreeMap::from([(air, BlockId::AIR)]),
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
    /// are registered already. Checked in that order; the builder is
    /// unchanged on error.
    pub fn register(
        &mut self,
        name: &str,
        properties: BlockProperties,
    ) -> Result<BlockId, RegistryError> {
        if !is_valid_name(name) {
            return Err(RegistryError::InvalidName(name.to_owned()));
        }
        // `is_valid_name` guarantees the `:`.
        if name.split_once(':').map(|(ns, _)| ns) == Some(RESERVED_NAMESPACE) {
            return Err(RegistryError::ReservedNamespace(name.to_owned()));
        }
        if self.by_name.contains_key(name) {
            return Err(RegistryError::DuplicateName(name.to_owned()));
        }
        if self.blocks.len() >= MAX_BLOCKS {
            return Err(RegistryError::TooManyBlocks);
        }
        // The length is below 65 536 by the check above.
        let id = BlockId(self.blocks.len() as u16);
        self.blocks.push((name.to_owned(), properties));
        self.by_name.insert(name.to_owned(), id);
        Ok(id)
    }

    /// Freezes the declarations: the registry it returns cannot take another
    /// block (ADR 0012).
    pub fn build(self) -> BlockRegistry {
        BlockRegistry {
            blocks: self.blocks,
            by_name: self.by_name,
        }
    }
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

/// The frozen set of blocks of a game: their names, ids and properties.
///
/// Made by [`RegistryBuilder::build`]; there is no way to add a block after
/// that. `hive:air` is always [`BlockId::AIR`].
#[derive(Clone)]
pub struct BlockRegistry {
    blocks: Vec<(String, BlockProperties)>,
    by_name: BTreeMap<String, BlockId>,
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
    };
    const GREEN: BlockProperties = BlockProperties {
        color: [0.0, 1.0, 0.0],
        opaque: false,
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
                opaque: false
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

    #[test]
    fn error_messages_name_the_block() {
        let msg = RegistryError::ReservedNamespace("hive:stone".to_owned()).to_string();
        assert!(
            msg.contains("hive:stone") && msg.contains("reserved"),
            "{msg}"
        );
    }
}
