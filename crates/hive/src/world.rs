//! The world as a game sees it: blocks read and written by position, in
//! [`Game::tick`](crate::Game::tick) only (ADR 0013).

use hive_world::{BlockId, BlockRegistry, WorldError, WorldPos};

/// The blocks of the game's world, which the engine owns.
///
/// A game gets it as `&mut World` in [`Game::tick`](crate::Game::tick) and
/// nowhere else: [`Game::present`](crate::Game::present) draws from the
/// game's own state, and the engine draws the world itself. It wraps
/// [`hive_world::World`] and offers only what the Game API allows (ADR 0003):
/// blocks named by [`WorldPos`] and [`BlockId`], plain values, and writes one
/// at a time or in batches, which is one call per batch across the future
/// module boundary (M12). The world's chunks, registry and versions stay
/// behind it, for engine systems.
///
/// Reading a position no write has reached gives [`BlockId::AIR`]; the world
/// has no edge (every `i32` coordinate is valid).
#[derive(Debug)]
pub struct World {
    inner: hive_world::World,
}

impl World {
    /// An empty world of the blocks in `registry`; the simulation builds it
    /// after `init`, when the registry is frozen (ADR 0012).
    pub(crate) fn new(registry: BlockRegistry) -> Self {
        Self {
            inner: hive_world::World::new(registry),
        }
    }

    /// The world `hive-world` stores, for engine systems inside this crate
    /// (presentation reads chunks through it; ADR 0013). Not part of the Game
    /// API.
    // Only the client (feature `client`) reads it outside the tests.
    #[cfg_attr(not(feature = "client"), allow(dead_code))]
    pub(crate) fn inner(&self) -> &hive_world::World {
        &self.inner
    }

    /// The block at `pos`: [`BlockId::AIR`] where nothing was ever written.
    pub fn block(&self, pos: WorldPos) -> BlockId {
        self.inner.block(pos)
    }

    /// Writes one block.
    ///
    /// # Errors
    ///
    /// [`WorldError::UnknownBlock`] if `id` is not a block this game declared;
    /// nothing is written.
    pub fn set_block(&mut self, pos: WorldPos, id: BlockId) -> Result<(), WorldError> {
        self.inner.set_block(pos, id)
    }

    /// Writes many blocks in order, so a later entry for a position wins. One
    /// batch is cheaper than as many [`set_block`](Self::set_block) calls, and
    /// the engine sees it as one change.
    ///
    /// # Errors
    ///
    /// [`WorldError::UnknownBlock`] if any id is not a block this game
    /// declared; the batch is checked whole first, so nothing is written.
    pub fn set_blocks(&mut self, edits: &[(WorldPos, BlockId)]) -> Result<(), WorldError> {
        self.inner.set_blocks(edits)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hive_world::{BlockProperties, RegistryBuilder};

    fn world() -> (World, BlockId) {
        let mut builder = RegistryBuilder::new();
        let stone = builder
            .register(
                "test:stone",
                BlockProperties {
                    color: [0.5; 3],
                    opaque: true,
                    textures: None,
                },
            )
            .unwrap();
        (World::new(builder.build()), stone)
    }

    #[test]
    fn writes_are_read_back_and_the_rest_is_air() {
        let (mut world, stone) = world();
        let at = WorldPos::new(-1, 40, 7);
        assert_eq!(world.block(at), BlockId::AIR);
        world.set_block(at, stone).unwrap();
        assert_eq!(world.block(at), stone);
        assert_eq!(world.block(WorldPos::new(0, 40, 7)), BlockId::AIR);
        // The wrapped world holds the same block, for the engine's systems.
        assert_eq!(world.inner().block(at), stone);
    }

    #[test]
    fn a_batch_applies_in_order_and_an_unknown_id_writes_nothing() {
        let (mut world, stone) = world();
        let at = WorldPos::new(3, 3, 3);
        world
            .set_blocks(&[
                (at, stone),
                (at, BlockId::AIR),
                (WorldPos::new(4, 3, 3), stone),
            ])
            .unwrap();
        assert_eq!(world.block(at), BlockId::AIR);
        assert_eq!(world.block(WorldPos::new(4, 3, 3)), stone);

        // An id of a larger registry names nothing here.
        let mut other = RegistryBuilder::new();
        let mut foreign = BlockId::AIR;
        for name in ["a:a", "a:b", "a:c"] {
            foreign = other
                .register(
                    name,
                    BlockProperties {
                        color: [0.0; 3],
                        opaque: true,
                        textures: None,
                    },
                )
                .unwrap();
        }
        let result = world.set_blocks(&[(at, stone), (WorldPos::new(5, 3, 3), foreign)]);
        assert_eq!(result, Err(WorldError::UnknownBlock(foreign)));
        assert_eq!(world.block(at), BlockId::AIR);
    }
}
