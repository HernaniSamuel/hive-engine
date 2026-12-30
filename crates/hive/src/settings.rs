//! The values of the engine's settings a game asked for (ADR 0038). Nothing
//! here applies them: a headless build has all of it.

use hive_api::{Setting, SettingError};

/// What was asked for of each [`Setting`] since [`reset`](Self::reset), or its
/// default, and what had been before it.
#[derive(Debug)]
pub(crate) struct SettingRequests {
    /// One value per setting, at its place in [`Setting::ALL`], each finite and
    /// in its range.
    values: [f32; Setting::ALL.len()],
    /// `values` as the last [`reset`](Self::reset) found them: the tick before,
    /// which the sky is glided from (ADR 0048).
    before: [f32; Setting::ALL.len()],
}

impl Default for SettingRequests {
    fn default() -> Self {
        let defaults = Setting::ALL.map(Setting::default_value);
        Self {
            values: defaults,
            before: defaults,
        }
    }
}

impl SettingRequests {
    pub(crate) fn get(&self, setting: Setting) -> f32 {
        self.values[setting as usize]
    }

    /// What [`get`](Self::get) gave before the last [`reset`](Self::reset).
    // Only the client (feature `client`) reads it outside the tests.
    #[cfg_attr(not(feature = "client"), allow(dead_code))]
    pub(crate) fn before(&self, setting: Setting) -> f32 {
        self.before[setting as usize]
    }

    /// Takes `values` in order, each clamped to its range.
    ///
    /// # Errors
    ///
    /// [`SettingError::NotFinite`] with the first setting whose value is not
    /// finite; nothing is taken.
    pub(crate) fn set(&mut self, values: &[(Setting, f32)]) -> Result<(), SettingError> {
        if let Some(&(setting, _)) = values.iter().find(|(_, value)| !value.is_finite()) {
            return Err(SettingError::NotFinite(setting));
        }
        for &(setting, value) in values {
            let range = setting.range();
            self.values[setting as usize] = value.clamp(*range.start(), *range.end());
        }
        Ok(())
    }

    /// Puts every default back, keeping what was there as
    /// [`before`](Self::before).
    pub(crate) fn reset(&mut self) {
        *self = Self {
            before: self.values,
            ..Self::default()
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(requests: &SettingRequests) -> [u32; Setting::ALL.len()] {
        Setting::ALL.map(|setting| requests.get(setting).to_bits())
    }

    fn defaults() -> [u32; Setting::ALL.len()] {
        Setting::ALL.map(|setting| setting.default_value().to_bits())
    }

    #[test]
    fn each_value_is_clamped_to_its_range_and_a_reset_gives_the_defaults() {
        let mut requests = SettingRequests::default();
        assert_eq!(all(&requests), defaults());
        for setting in Setting::ALL {
            let range = setting.range();
            for (asked, kept) in [(f32::MAX, range.end()), (f32::MIN, range.start())] {
                requests.set(&[(setting, asked)]).unwrap();
                assert_eq!(requests.get(setting).to_bits(), kept.to_bits());
            }
        }
        requests.reset();
        assert_eq!(all(&requests), defaults());
    }

    #[test]
    fn a_reset_keeps_the_values_of_the_tick_before() {
        let mut requests = SettingRequests::default();
        let amount = Setting::SkyAmount;
        assert_eq!(requests.before(amount).to_bits(), 0.0_f32.to_bits());
        requests.set(&[(amount, 0.5)]).unwrap();
        requests.reset();
        assert_eq!(requests.before(amount).to_bits(), 0.5_f32.to_bits());
        assert_eq!(requests.get(amount).to_bits(), 0.0_f32.to_bits());
        requests.set(&[(amount, 1.0)]).unwrap();
        requests.reset();
        assert_eq!(requests.before(amount).to_bits(), 1.0_f32.to_bits());
    }

    #[test]
    fn a_batch_applies_in_order_and_one_that_is_not_finite_takes_nothing() {
        let mut requests = SettingRequests::default();
        let level = Setting::EchoLevel;
        requests.set(&[(level, 0.5), (level, 1.5)]).unwrap();
        assert_eq!(requests.get(level).to_bits(), 1.5_f32.to_bits());
        let before = all(&requests);
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let batch = [
                (level, 0.5),
                (Setting::GameVolume, bad),
                (Setting::SaveInterval, f32::NAN),
            ];
            assert_eq!(
                requests.set(&batch),
                Err(SettingError::NotFinite(Setting::GameVolume))
            );
            assert_eq!(all(&requests), before);
        }
    }
}
