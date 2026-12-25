//! Parameters: values a game declares and tools change, delivered on ticks (ADR 0007).

/// The number of parameters a game can declare, and the bits of a
/// [`ParamChanges`] mask.
pub const MAX_PARAMS: usize = 32;

/// A parameter as declared: its name, its range and its default.
#[derive(Clone, Debug, PartialEq)]
pub struct ParamDef {
    /// The name, `namespace:name`, in the same namespace as action names.
    pub name: String,
    /// The smallest value; finite.
    pub min: f32,
    /// The largest value; finite and not below `min`.
    pub max: f32,
    /// The value until a tool changes it; within `min..=max`.
    pub default: f32,
}

/// A handle to a parameter a game declared with [`Setup::param`](crate::Setup::param).
///
/// The engine hands them out in declaration order, from 0. One can be made
/// from any number; one of [`MAX_PARAMS`] or above names no parameter, and
/// reads as unchanged.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ParamId(u8);

impl ParamId {
    /// The handle of the parameter at position `index` of the declarations.
    pub const fn new(index: u8) -> Self {
        Self(index)
    }

    /// The position of the parameter in declaration order, from 0.
    pub const fn index(self) -> usize {
        self.0 as usize
    }
}

/// The parameters that changed since the previous tick, with their new values.
///
/// A 32-bit mask and 32 values, the latter stored as `f32` bits so that
/// [`TickInput`](crate::TickInput) keeps `Eq` (a float would not): fixed-size
/// plain data, 132 bytes, cheap to copy and to send.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ParamChanges {
    mask: u32,
    values: [u32; MAX_PARAMS],
}

impl ParamChanges {
    /// No parameter changed.
    pub const fn new() -> Self {
        Self {
            mask: 0,
            values: [0; MAX_PARAMS],
        }
    }

    /// The new value of `id`, or `None` if it did not change.
    pub fn get(&self, id: ParamId) -> Option<f32> {
        // The value first: an id past the last has no bit of the mask either.
        let value = *self.values.get(id.index())?;
        (self.mask & (1 << id.index()) != 0).then(|| f32::from_bits(value))
    }

    /// Whether no parameter changed.
    pub const fn is_empty(&self) -> bool {
        self.mask == 0
    }

    /// Marks `id` as changed to `value`. An id of [`MAX_PARAMS`] or above is
    /// ignored.
    pub fn set(&mut self, id: ParamId, value: f32) {
        if let Some(slot) = self.values.get_mut(id.index()) {
            *slot = value.to_bits();
            self.mask |= 1 << id.index();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_set_reads_back_at_the_word_edges() {
        for index in [0_u8, 1, 30, 31] {
            let id = ParamId::new(index);
            let mut changes = ParamChanges::new();
            assert!(changes.is_empty());
            assert_eq!(changes.get(id), None);
            changes.set(id, -1.5);
            assert!(!changes.is_empty());
            assert_eq!(changes.get(id), Some(-1.5));
            // No other parameter moved with it.
            for other in [0_u8, 1, 30, 31] {
                assert_eq!(changes.get(ParamId::new(other)).is_some(), other == index);
            }
        }
    }

    #[test]
    fn a_change_set_is_132_bytes_of_plain_data() {
        // ADR 0007: 32 values and a 32-bit mask.
        assert_eq!(size_of::<ParamChanges>(), 132);
        assert_eq!(ParamChanges::default(), ParamChanges::new());
    }

    #[test]
    fn an_id_past_the_last_parameter_is_ignored() {
        for index in [32_u8, 63, u8::MAX] {
            let id = ParamId::new(index);
            let mut changes = ParamChanges::new();
            changes.set(id, 1.0);
            assert!(changes.is_empty());
            assert_eq!(changes.get(id), None);
            // Nor does it read the parameter its bit would wrap onto.
            changes.set(ParamId::new(index % 32), 2.0);
            assert_eq!(changes.get(id), None);
        }
    }

    #[test]
    fn values_keep_their_exact_bits() {
        let id = ParamId::new(3);
        let mut changes = ParamChanges::new();
        changes.set(id, -0.0);
        assert_eq!(
            changes.get(id).map(f32::to_bits),
            Some((-0.0_f32).to_bits())
        );
    }
}
