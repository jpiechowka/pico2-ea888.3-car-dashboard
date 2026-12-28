//! Private lossless storage for optional finite snapshot values.
use core::fmt;

/// One float's finite bits or a reserved NaN bit pattern for absence.
/// Candidate values and computed statistics must be finite. Signed zeros compare equal.
#[derive(Clone, Copy)]
pub(super) struct FiniteOptional {
    /// Original finite IEEE-754 bits, or `NONE.bits`; never another nonfinite pattern.
    bits: u32,
}

/// Checked conversion rejected a NaN or infinity instead of substituting absence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct NonFinite;

impl FiniteOptional {
    /// Absent measurement, distinct from every finite value including both zeros.
    pub(super) const NONE: Self = Self { bits: 0x7FC0_0000 };

    /// Returns lossless storage for optional `value`, preserving finite bits and absence.
    ///
    /// # Errors
    ///
    /// Returns `NonFinite` for either infinity or any NaN, without producing a replacement value.
    ///
    /// Even the reserved absence bit pattern is rejected when supplied as a number.
    /// See [`nonfinite_patterns_are_rejected`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/state/finite_optional.rs).
    pub(super) const fn try_from_option(value: Option<f32>) -> Result<Self, NonFinite> {
        match value {
            None => Ok(Self::NONE),
            Some(number) if number.is_finite() => Ok(Self { bits: number.to_bits() }),
            Some(_) => Err(NonFinite),
        }
    }

    /// Return the packed `value` produced by the owner's bounded statistics.
    /// Unlike candidate samples, nonfinite results here indicate broken internal state.
    ///
    /// # Panics
    ///
    /// Panics if a statistic is infinite or NaN. Never substitutes absence for corrupted state.
    ///
    /// A missing statistic stays absent and negative zero keeps its sign bit.
    /// See [`statistics_and_debug_preserve_absence_and_negative_zero`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/state/finite_optional.rs).
    pub(super) const fn statistic(value: Option<f32>) -> Self {
        let Some(number) = value else { return Self::NONE };
        assert!(number.is_finite(), "snapshot statistic must remain finite");
        Self { bits: number.to_bits() }
    }

    /// Returns the original finite bits as a value, or `None` for absence.
    ///
    /// The smallest positive subnormal preserves its single low bit.
    /// See [`compact_storage_preserves_absence_and_finite_boundary_bits`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/state/finite_optional.rs).
    pub(super) const fn get(self) -> Option<f32> {
        if self.bits == Self::NONE.bits {
            None
        } else {
            Some(f32::from_bits(self.bits))
        }
    }
}

impl PartialEq for FiniteOptional {
    /// Returns the same equality as `Option<f32>` with `other`, including equal signed zeros.
    ///
    /// Signed zeros compare equal, just as they do inside an option.
    /// See [`representative_patterns_match_optional_float_semantics`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/state/finite_optional.rs).
    fn eq(
        &self,
        other: &Self,
    ) -> bool {
        self.get() == other.get()
    }
}

impl fmt::Debug for FiniteOptional {
    /// Writes the public optional-value representation to `f`.
    ///
    /// # Errors
    ///
    /// Returns any failure writing the optional number.
    ///
    /// A missing value formats as None and a short sink returns an error.
    /// See [`statistics_and_debug_preserve_absence_and_negative_zero`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/state/finite_optional.rs).
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        self.get().fmt(f)
    }
}

#[cfg(test)]
mod tests {
    //! Bit-boundary and representative-pattern checks independent of scalar sensor admission.
    use super::{FiniteOptional, NonFinite};

    /// Detects loss of absence, finite endpoints, subnormals, either zero, or the four-byte storage bound.
    ///
    /// # Panics
    ///
    /// Panics if the packed width, absence or any accepted bit pattern changes.
    #[test]
    fn compact_storage_preserves_absence_and_finite_boundary_bits() {
        assert_eq!(size_of::<FiniteOptional>(), 4);
        assert_eq!(FiniteOptional::NONE.get(), None);
        assert_eq!(
            FiniteOptional::try_from_option(None).map(FiniteOptional::get),
            Ok(None),
            "absence survives admission"
        );
        for bits in [
            0,
            0x8000_0000,
            1,
            0x8000_0001,
            0x007F_FFFF,
            0x807F_FFFF,
            0x0080_0000,
            0x8080_0000,
            0x7F7F_FFFF,
            0xFF7F_FFFF,
            1_000_000.0_f32.to_bits(),
            (-1_000_000.0_f32).to_bits(),
        ] {
            let stored = FiniteOptional::try_from_option(Some(f32::from_bits(bits)));
            assert_eq!(
                stored.map(|number| number.get().map(f32::to_bits)),
                Ok(Some(bits)),
                "retain all bits"
            );
            assert_ne!(stored, Ok(FiniteOptional::NONE), "present value");
        }
    }

    /// Both infinities and quiet/signalling NaNs of either sign fail instead of becoming absent.
    ///
    /// # Panics
    ///
    /// Panics if any nonfinite pattern is accepted as a number or as absence.
    #[test]
    fn nonfinite_patterns_are_rejected() {
        for bits in [
            0x7F80_0000,
            0xFF80_0000,
            0x7FC0_0000,
            0xFFC0_0000,
            0x7F80_0001,
            0xFF80_0001,
            0x7FFF_FFFF,
            0xFFFF_FFFF,
        ] {
            assert_eq!(
                FiniteOptional::try_from_option(Some(f32::from_bits(bits))),
                Err(NonFinite),
                "invalid pattern {bits:x}"
            );
        }
    }

    /// Samples every sign/exponent with deterministic mantissas, comparing exact recovery and Option equality.
    ///
    /// # Panics
    ///
    /// Panics on unexpected admission, bit loss or a difference from optional numeric equality.
    #[test]
    fn representative_patterns_match_optional_float_semantics() {
        let zero = FiniteOptional::try_from_option(Some(0.0));
        assert_eq!(zero, FiniteOptional::try_from_option(Some(-0.0)));
        for sign_exponent in 0..512_u32 {
            for mantissa in [0_u32, 1, 0x0001_2345, 0x0040_0000, 0x007F_FFFF] {
                let bits = (sign_exponent << 23_u32) | mantissa;
                let value = f32::from_bits(bits);
                let stored = FiniteOptional::try_from_option(Some(value));
                if !value.is_finite() {
                    assert_eq!(stored, Err(NonFinite), "reject {bits:x}");
                    continue;
                }
                assert_eq!(
                    stored.map(|number| number.get().map(f32::to_bits)),
                    Ok(Some(bits)),
                    "lossless {bits:x}"
                );
                for other in [None, Some(0.0), Some(-0.0), Some(-value), Some(value), Some(1.0)] {
                    let packed_other = FiniteOptional::try_from_option(other);
                    let comparison = stored.and_then(|number| packed_other.map(|candidate| number == candidate));
                    assert_eq!(comparison, Ok(Some(value) == other), "numeric equality {bits:x}");
                }
            }
        }
    }

    /// Statistics and debug output retain present zero and never display the reserved NaN marker.
    ///
    /// # Panics
    ///
    /// Panics if a signed zero changes or absence is reported as a number.
    #[test]
    fn statistics_and_debug_preserve_absence_and_negative_zero() {
        use core::fmt::{Error, Write as _};

        use heapless::String;
        let number = FiniteOptional::statistic(Some(-0.0));
        let absent = FiniteOptional::statistic(None);
        assert_eq!(
            number.get().map(f32::to_bits),
            Some((-0.0_f32).to_bits()),
            "preserve negative zero"
        );
        assert_eq!(absent.get(), None, "reserved marker decodes as absent");
        let mut summary = String::<32>::new();
        assert_eq!(write!(summary, "{absent:?} {number:?}"), Ok(()), "bounded output");
        assert_eq!(summary.as_str(), "None Some(-0.0)", "separate zero and absence");
        let mut short = String::<3>::new();
        assert_eq!(write!(short, "{number:?}"), Err(Error), "propagate sink failure");
    }
}
