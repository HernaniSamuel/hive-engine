//! What tells one terrain's edits from another's (ADR 0031): the id a save
//! gives a terrain and the record that describes it.

use hive_world::is_valid_name;

use crate::format::{self, Reader, Reason};

/// The terrain a chunk's edits belong to, as a number of one [`Save`]
/// (given by [`Save::terrain`]).
///
/// [`Save`]: crate::Save
/// [`Save::terrain`]: crate::Save::terrain
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TerrainId(pub(crate) u32);

impl TerrainId {
    /// The terrain of a world that never streamed: all its blocks were written
    /// by the game. It has no record.
    pub const WRITTEN: Self = Self(0);
}

/// The value of a terrain setting.
#[derive(Debug, Clone, PartialEq)]
pub enum Setting {
    /// A number with a fraction. Compared by its bits.
    F32(f32),
    /// A whole number.
    U32(u32),
    /// A block, by name.
    Block(String),
}

/// A terrain's definition, by names, so that it outlives run-time ids.
#[derive(Debug, Clone, PartialEq)]
pub struct TerrainRecord {
    /// The version of the generator that made the terrain first. It is kept
    /// with the terrain, and does not tell two terrains apart.
    pub generator: u32,
    /// The world's seed.
    pub seed: u64,
    /// The settings, by name, in any order.
    pub settings: Vec<(String, Setting)>,
}

/// Whether `name` may be saved as a block: `namespace:name`, and of the `hive`
/// namespace only `hive:air`, as the engine declares no other.
pub(crate) fn is_block_name(name: &str) -> bool {
    is_valid_name(name) && (!name.starts_with("hive:") || name == "hive:air")
}

impl TerrainRecord {
    /// Sorts the settings by name.
    ///
    /// # Panics
    ///
    /// If two settings have one name, or a block setting's value is not a block
    /// name.
    pub(crate) fn normalized(mut self) -> Self {
        self.settings.sort_by(|a, b| a.0.cmp(&b.0));
        assert!(
            self.settings.windows(2).all(|pair| pair[0].0 < pair[1].0),
            "a terrain setting is repeated"
        );
        for (name, value) in &self.settings {
            if let Setting::Block(block) = value {
                assert!(
                    is_block_name(block),
                    "setting {name:?} has the invalid block name {block:?}"
                );
            }
        }
        self
    }

    /// The same seed and settings, both with sorted settings.
    pub(crate) fn same_terrain(&self, other: &Self) -> bool {
        self.seed == other.seed
            && self.settings.len() == other.settings.len()
            && self
                .settings
                .iter()
                .zip(&other.settings)
                .all(|((a, x), (b, y))| a == b && x.same(y))
    }

    /// The payload of a `TERRAIN` record; the settings must be sorted.
    pub(crate) fn write(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.generator.to_le_bytes());
        out.extend_from_slice(&self.seed.to_le_bytes());
        format::count(out, self.settings.len(), "at most 65535 settings");
        for (name, value) in &self.settings {
            format::string(out, name);
            match value {
                Setting::F32(v) => {
                    out.push(0);
                    out.extend_from_slice(&v.to_le_bytes());
                }
                Setting::U32(v) => {
                    out.push(1);
                    out.extend_from_slice(&v.to_le_bytes());
                }
                Setting::Block(block) => {
                    out.push(2);
                    format::string(out, block);
                }
            }
        }
    }

    /// Reads a whole `TERRAIN` payload.
    pub(crate) fn read(payload: &[u8]) -> Result<Self, Reason> {
        let mut reader = Reader::new(payload);
        let generator = reader.u32()?;
        let seed = reader.u64()?;
        let count = reader.u16()?;
        let mut settings: Vec<(String, Setting)> = Vec::new();
        for _ in 0..count {
            let name = reader.string()?;
            if let Some((last, _)) = settings.last() {
                if name == last {
                    return Err("a setting is repeated");
                }
                if name < last.as_str() {
                    return Err("settings out of order");
                }
            }
            let value = match reader.u8()? {
                0 => Setting::F32(reader.f32()?),
                1 => Setting::U32(reader.u32()?),
                2 => {
                    let block = reader.string()?;
                    if !is_block_name(block) {
                        return Err("an invalid block name");
                    }
                    Setting::Block(block.to_owned())
                }
                _ => return Err("an unknown kind of setting"),
            };
            settings.push((name.to_owned(), value));
        }
        reader.end()?;
        Ok(Self {
            generator,
            seed,
            settings,
        })
    }
}

impl Setting {
    /// Equality that a saved value keeps: floats by their bits, so that a value
    /// is always equal to itself.
    fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::F32(a), Self::F32(b)) => a.to_bits() == b.to_bits(),
            _ => self == other,
        }
    }
}
