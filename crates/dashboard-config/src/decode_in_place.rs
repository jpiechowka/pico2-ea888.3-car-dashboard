//! Private seeds for the current Postcard sequence representation only.
//! JSON retains derived serde. Field order must match `model::Config`.
use core::fmt;

use heapless::Vec;
use serde::de::{DeserializeSeed, Error as _, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};

use crate::Config;

/// Current Config declaration order; additions/reordering must match model, codec and migration tests.
const FIELDS: &[&str] = &[
    "version",
    "catalogue_version",
    "boot_view",
    "views",
    "widgets",
    "sources",
    "warnings",
    "fuel",
    "warning_colors",
    "controls",
    "history_seconds",
    "reduced_motion",
    "led",
    "orientation",
    "ble",
];

/// In-place sequence seed; errors may leave partial mutation, so storage must remain unpublished.
pub(super) struct ConfigSeed<'storage>(
    /// Exclusively borrowed initialized candidate, not necessarily valid.
    &'storage mut Config,
);

impl<'storage> ConfigSeed<'storage> {
    /// Returns an exclusive seed for unpublished `config`; failure can leave a partial draft.
    ///
    /// Truncated sequences are rejected without publishing partially written fields in
    /// [`current_corpus_matches_owned_decode_and_every_truncated_prefix`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/slot.rs).
    pub(super) const fn new(config: &'storage mut Config) -> Self { Self(config) }
}

impl<'de> DeserializeSeed<'de> for ConfigSeed<'_> {
    /// Decoding mutates borrowed storage rather than returning another full model.
    type Value = ();

    /// Decode from sequence-capable `deserializer`; returns its shape/field errors with possible partial writes.
    ///
    /// Truncated sequences are rejected without publishing partially written fields in
    /// [`current_corpus_matches_owned_decode_and_every_truncated_prefix`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/slot.rs).
    fn deserialize<D>(
        self,
        deserializer: D,
    ) -> Result<(), D::Error>
    where
        D: Deserializer<'de>,
    {
        deserializer.deserialize_struct("Config", FIELDS, self)
    }
}

impl<'de> Visitor<'de> for ConfigSeed<'_> {
    /// Successful in-place mutation has no owned model result.
    type Value = ();

    /// Write the required wire-shape description to `formatter`; returns formatting sink errors.
    ///
    /// Truncated sequences are rejected without publishing partially written fields in
    /// [`current_corpus_matches_owned_decode_and_every_truncated_prefix`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/slot.rs).
    fn expecting(
        &self,
        formatter: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        formatter.write_str("the current Postcard Config sequence")
    }

    /// Fill fields in declaration order from `seq`, returning the first decode/missing-field error.
    /// Prior writes remain on error; envelope consumption/canonicalization and validation occur afterward.
    ///
    /// Truncated sequences are rejected without publishing partially written fields in
    /// [`current_corpus_matches_owned_decode_and_every_truncated_prefix`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/slot.rs).
    fn visit_seq<A>(
        self,
        mut seq: A,
    ) -> Result<(), A::Error>
    where
        A: SeqAccess<'de>,
    {
        self.0.version = next(&mut seq, "version")?;
        self.0.catalogue_version = next(&mut seq, "catalogue_version")?;
        self.0.boot_view = next(&mut seq, "boot_view")?;
        seq.next_element_seed(VecSeed(&mut self.0.views))?
            .ok_or_else(|| A::Error::missing_field("views"))?;
        seq.next_element_seed(VecSeed(&mut self.0.widgets))?
            .ok_or_else(|| A::Error::missing_field("widgets"))?;
        self.0.sources = next(&mut seq, "sources")?;
        self.0.warnings = next(&mut seq, "warnings")?;
        self.0.fuel = next(&mut seq, "fuel")?;
        self.0.warning_colors = next(&mut seq, "warning_colors")?;
        self.0.controls = next(&mut seq, "controls")?;
        self.0.history_seconds = next(&mut seq, "history_seconds")?;
        self.0.reduced_motion = next(&mut seq, "reduced_motion")?;
        self.0.led = next(&mut seq, "led")?;
        self.0.orientation = next(&mut seq, "orientation")?;
        self.0.ble = next(&mut seq, "ble")?;
        Ok(())
    }
}

/// Return the next `T` from `seq`; absence is reported with the exact static `field` name.
/// Underlying decoding errors propagate unchanged.
///
/// # Errors
/// Propagates missing fields and element decoding errors after possible input consumption.
///
/// Truncated sequences are rejected without publishing partially written fields in
/// [`current_corpus_matches_owned_decode_and_every_truncated_prefix`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/slot.rs).
fn next<'de, T, A>(
    seq: &mut A,
    field: &'static str,
) -> Result<T, A::Error>
where
    T: Deserialize<'de>,
    A: SeqAccess<'de>,
{
    seq.next_element()?.ok_or_else(|| A::Error::missing_field(field))
}

/// Shared bounded View/Widget seed; serde returns one `T` at a time, never a full vector temporary.
struct VecSeed<'storage, T, const N: usize>(
    /// Initialized destination with capacity `N`; decoding may clear/fill it before failure.
    &'storage mut Vec<T, N>,
);

impl<'de, T: Deserialize<'de>, const N: usize> DeserializeSeed<'de> for VecSeed<'_, T, N> {
    /// No owned vector is returned.
    type Value = ();

    /// Decode a sequence through `deserializer`, returning its errors with possible destination mutation.
    ///
    /// Truncated sequences are rejected without publishing partially written fields in
    /// [`current_corpus_matches_owned_decode_and_every_truncated_prefix`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/slot.rs).
    fn deserialize<D>(
        self,
        deserializer: D,
    ) -> Result<(), D::Error>
    where
        D: Deserializer<'de>,
    {
        deserializer.deserialize_seq(self)
    }
}

impl<'de, T: Deserialize<'de>, const N: usize> Visitor<'de> for VecSeed<'_, T, N> {
    /// Success leaves the decoded elements in the borrowed vector.
    type Value = ();

    /// Write the bounded-sequence expectation to `formatter`; returns formatting errors.
    ///
    /// Truncated sequences are rejected without publishing partially written fields in
    /// [`current_corpus_matches_owned_decode_and_every_truncated_prefix`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/slot.rs).
    fn expecting(
        &self,
        formatter: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        formatter.write_str("a bounded sequence")
    }

    /// Replace the vector from `seq`, returning decode/capacity errors rather than truncating.
    /// Oversized size hints reject before clearing. Otherwise old contents are cleared and
    /// a valid prefix can remain on failure; a missing/lying hint never bypasses capacity checks.
    ///
    /// Truncated sequences are rejected without publishing partially written fields in
    /// [`current_corpus_matches_owned_decode_and_every_truncated_prefix`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/slot.rs).
    fn visit_seq<A>(
        self,
        mut seq: A,
    ) -> Result<(), A::Error>
    where
        A: SeqAccess<'de>,
    {
        if seq.size_hint().is_some_and(|len| len > N) {
            return Err(A::Error::custom("sequence exceeds capacity"));
        }
        self.0.clear();
        while let Some(element) = seq.next_element()? {
            self.0
                .push(element)
                .map_err(|_overflow| A::Error::custom("sequence exceeds capacity"))?;
        }
        Ok(())
    }
}
