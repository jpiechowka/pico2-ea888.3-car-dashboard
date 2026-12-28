//! Keep the V1 through V7 externally tagged fuel encoding stable across storage changes.
//!
//! The Postcard variant numbers and the field order below are part of the EAV format.
//! JSON also retains the old tag and field spellings. Validate admitted ranges after
//! decoding so the editor can still represent an invalid candidate.
//! See [Serde enums](https://serde.rs/enum-representations.html) and the
//! [Postcard wire format](https://postcard.jamesmunns.com/wire-format).

use core::fmt::{self, Debug, Formatter};

use serde::de::{EnumAccess, VariantAccess as _, Visitor};
use serde::ser::SerializeStructVariant as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::{Blend, BlendBasis, Fuel};

/// Match both numeric Postcard ordinals and exact JSON variant names.
#[derive(Deserialize)]
#[serde(variant_identifier)]
enum Tag {
    /// Index 0, no payload.
    EquivalentGasoline,
    /// Index 1, one named ratio.
    Stoichiometric,
    /// Index 2, all blend fields, including the basis.
    EthanolBlend,
}

/// Both the Postcard single-value sequence and JSON ratio object decode here.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ratio {
    /// Candidate air/fuel mass ratio before validation.
    ratio: f32,
}

impl Debug for Fuel {
    /// Keep diagnostic labels identical to JSON even when the memory layout differs.
    ///
    /// # Errors
    ///
    /// Return the write error if `f` rejects any part of the candidate.
    ///
    /// The board label, fuel spelling and unpublished progress summaries are checked in
    /// [`diagnostic_identifiers_and_decoder_progress_remain_visible`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/src/lib.rs).
    #[inline]
    fn fmt(
        &self,
        f: &mut Formatter<'_>,
    ) -> fmt::Result {
        match *self {
            Self::EquivalentGasoline => f.write_str("EquivalentGasoline"),
            Self::Stoichiometric { ratio } => f.debug_struct("Stoichiometric").field("ratio", &ratio).finish(),
            Self::MassBlend { origin, inputs } => {
                f.debug_tuple("EthanolBlend")
                    .field(&inputs.with_basis(BlendBasis::Mass, origin))
                    .finish()
            }
            Self::VolumeBlend { origin, inputs } => {
                f.debug_tuple("EthanolBlend")
                    .field(&inputs.with_basis(BlendBasis::Volume, origin))
                    .finish()
            }
        }
    }
}

impl Serialize for Fuel {
    /// Emit one legacy tag to `serializer` and return its result. Both blend modes
    /// retain index 2, with their basis in the payload.
    ///
    /// # Errors
    ///
    /// Propagates serialization and capacity failures, possibly after partial output.
    ///
    /// The historical blend tag and basis remain distinct in
    /// [`fuel_wire_contract`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/contracts.rs).
    #[inline]
    fn serialize<Encoder>(
        &self,
        serializer: Encoder,
    ) -> Result<Encoder::Ok, Encoder::Error>
    where
        Encoder: Serializer,
    {
        match *self {
            Self::EquivalentGasoline => serializer.serialize_unit_variant("Fuel", 0, "EquivalentGasoline"),
            Self::Stoichiometric { ratio } => {
                let mut object = serializer.serialize_struct_variant("Fuel", 1, "Stoichiometric", 1)?;
                object.serialize_field("ratio", &ratio)?;
                object.end()
            }
            Self::MassBlend { origin, inputs } => {
                serializer.serialize_newtype_variant(
                    "Fuel",
                    2,
                    "EthanolBlend",
                    &inputs.with_basis(BlendBasis::Mass, origin),
                )
            }
            Self::VolumeBlend { origin, inputs } => {
                serializer.serialize_newtype_variant(
                    "Fuel",
                    2,
                    "EthanolBlend",
                    &inputs.with_basis(BlendBasis::Volume, origin),
                )
            }
        }
    }
}

/// Read exactly one original externally tagged fuel payload without allocating.
struct FuelVisitor;

impl<'de> Visitor<'de> for FuelVisitor {
    /// The caller still needs to validate numeric fields and provenance.
    type Value = Fuel;

    /// Describe the expected enum to `formatter`, returning its write result.
    ///
    /// # Errors
    ///
    /// Propagates formatter errors.
    ///
    /// The historical blend tag and basis remain distinct in
    /// [`fuel_wire_contract`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/contracts.rs).
    fn expecting(
        &self,
        formatter: &mut Formatter<'_>,
    ) -> fmt::Result {
        formatter.write_str("enum Fuel")
    }

    /// Return the editable mode for the original variant in `data`, before validation.
    ///
    /// # Errors
    ///
    /// Unknown tags, absent or duplicate fields, and malformed payloads fail.
    ///
    /// The historical blend tag and basis remain distinct in
    /// [`fuel_wire_contract`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/contracts.rs).
    fn visit_enum<Access>(
        self,
        data: Access,
    ) -> Result<Self::Value, Access::Error>
    where
        Access: EnumAccess<'de>,
    {
        let (tag, payload) = data.variant::<Tag>()?;
        match tag {
            Tag::EquivalentGasoline => {
                payload.unit_variant()?;
                Ok(Fuel::EquivalentGasoline)
            }
            Tag::Stoichiometric => {
                let Ratio { ratio } = payload.newtype_variant()?;
                Ok(Fuel::Stoichiometric { ratio })
            }
            Tag::EthanolBlend => payload.newtype_variant::<Blend>().map(Fuel::ethanol_blend),
        }
    }
}

impl<'de> Deserialize<'de> for Fuel {
    /// Read a legacy or current fuel candidate from `deserializer`, without admission.
    ///
    /// # Errors
    ///
    /// Returns malformed tag, field and input errors without inventing a basis.
    ///
    /// The historical blend tag and basis remain distinct in
    /// [`fuel_wire_contract`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/contracts.rs).
    #[inline]
    fn deserialize<Decoder>(deserializer: Decoder) -> Result<Self, Decoder::Error>
    where
        Decoder: Deserializer<'de>,
    {
        deserializer.deserialize_enum(
            "Fuel",
            &["EquivalentGasoline", "Stoichiometric", "EthanolBlend"],
            FuelVisitor,
        )
    }
}
