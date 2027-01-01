//! Bounded EAV1 configuration files with canonical Postcard payloads.
//!
//! The envelope checksum detects accidental damage. [`decode`] also checks the
//! payload against the [Postcard wire format](https://postcard.jamesmunns.com/wire-format)
//! and validates the migrated settings. Establish file provenance separately.
//!
//! # Examples
//!
//! ```
//! use dashboard_config::codec::{ConfigError, decode, encode};
//! use dashboard_config::{MAX_FILE_BYTES, default_config, validate};
//!
//! let model = validate(default_config()).map_err(ConfigError::Validation)?;
//! let mut storage = [0_u8; MAX_FILE_BYTES];
//! let file = encode(&model, &mut storage)?;
//! assert_eq!(
//!     decode(file)?,
//!     model,
//!     "the admitted settings survive a round trip"
//! );
//! let (_, prefix) = file.split_last().ok_or(ConfigError::Length)?;
//! assert_eq!(
//!     decode(prefix),
//!     Err(ConfigError::Length),
//!     "the declared length includes the last byte"
//! );
//! # Ok::<(), ConfigError>(())
//! ```

#[cfg(feature = "json")]
#[path = "legacy.rs"]
mod legacy;
#[cfg(feature = "json")]
#[path = "legacy_v3.rs"]
mod legacy_v3;
#[cfg(feature = "json")]
#[path = "legacy_v4.rs"]
mod legacy_v4;
#[cfg(feature = "json")]
#[path = "legacy_v5.rs"]
mod legacy_v5;
#[cfg(feature = "json")]
#[path = "legacy_v6.rs"]
mod legacy_v6;
#[cfg(feature = "json")]
#[path = "legacy_widget_v6.rs"]
mod legacy_widget_v6;

#[cfg(feature = "json")]
use alloc::string::String;

use postcard::ser_flavors::Flavor;
use postcard::{Deserializer, Error as PostcardError};
use serde::Serialize;
use serde::de::{DeserializeOwned, DeserializeSeed};

#[cfg(feature = "json")]
use self::legacy::{LegacyConfig, LegacyConfigV2};
#[cfg(feature = "json")]
use self::legacy_v3::LegacyConfigV3;
#[cfg(feature = "json")]
use self::legacy_v4::LegacyConfigV4;
#[cfg(feature = "json")]
use self::legacy_v5::LegacyConfigV5;
#[cfg(feature = "json")]
use self::legacy_v6::LegacyConfigV6;
#[cfg(feature = "json")]
use crate::MAX_JSON_BYTES;
#[path = "decode_in_place.rs"]
mod decode_in_place;
use self::decode_in_place::ConfigSeed;
use crate::{Config, MAX_FILE_BYTES, VERSION, ValidatedConfig, ValidationError, validate};

/// Header length in bytes, including magic, little-endian schema and length, and CRC-32.
///
/// # Examples
///
/// ```
/// use dashboard_config::{ConfigError, HEADER_BYTES, decode};
///
/// let truncated = [0_u8; HEADER_BYTES - 1];
/// assert_eq!(
///     decode(&truncated),
///     Err(ConfigError::Length),
///     "a partial header must fail first"
/// );
/// ```
pub const HEADER_BYTES: usize = 12;

/// A failed import or export never publishes a partially admitted configuration.
///
/// # Examples
///
/// ```
/// use dashboard_config::{ConfigError, HEADER_BYTES, decode};
///
/// assert_eq!(
///     decode(&[]),
///     Err(ConfigError::Length),
///     "empty input has no header"
/// );
/// assert_eq!(
///     decode(&[0_u8; HEADER_BYTES]),
///     Err(ConfigError::Header),
///     "invalid EAV signature"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfigError {
    /// Wrong four-byte EAV1 magic.
    Header,
    /// Unsupported envelope or JSON schema version.
    Version,
    /// Source/file length exceeds bounds or disagrees with the envelope.
    Length,
    /// Stored CRC differs from header-prefix plus payload bytes.
    Checksum,
    /// Postcard shape, trailing bytes or canonical byte representation rejected.
    Payload,
    /// Binary destination lacks capacity or payload serialization fails.
    Output,
    /// Structurally decoded candidate violates shared semantic admission.
    Validation(
        /// First precise model validation error.
        ValidationError,
    ),
    /// JSON parser/serializer diagnostic without retaining raw private content.
    Json {
        /// Parser line coordinate; follows `serde_json`'s diagnostic conventions.
        line: usize,
        /// Parser column coordinate; can be zero where no character coordinate is available.
        column: usize,
    },
}

/// Return the CRC-32/ISO-HDLC checksum of `bytes` using reflected input and output.
///
/// # Examples
///
/// ```
/// use dashboard_config::crc32;
///
/// assert_eq!(crc32(b"123456789"), 0xCBF4_3926, "standard check value");
/// assert_eq!(
///     crc32(b""),
///     0,
///     "initial and final inversion cancel on empty input"
/// );
/// ```
#[must_use = "compare or store the checksum to check for accidental damage"]
#[inline]
pub fn crc32(bytes: &[u8]) -> u32 { !crc_update(u32::MAX, bytes) }

/// Return the four-bit contribution of low `nibble` (0..=15) for the reflected ISO-HDLC polynomial.
///
/// Every contribution is exercised by the full byte sweep in
/// [`crc_matches_bitwise_oracle_at_all_page_splits_for_four_seeds`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/settings_journal.rs).
const fn crc_nibble(nibble: u8) -> u32 {
    let mut remainder = u32::from_le_bytes([nibble, 0, 0, 0]);
    let mut bits = 4_u8;
    while bits != 0 {
        remainder = (remainder >> 1_u32) ^ (0xEDB8_8320 & 0_u32.wrapping_sub(remainder & 1));
        bits = bits.strict_sub(1);
    }
    remainder
}

/// Four reflected bit steps per entry. Generate the 64-byte table once at compile time.
const CRC_NIBBLES: [u32; 16] = {
    let mut table = [0; 16];
    let mut entries: &mut [u32] = &mut table;
    let mut nibble = 0_u8;
    while let Some((entry, tail)) = entries.split_first_mut() {
        *entry = crc_nibble(nibble);
        entries = tail;
        nibble = nibble.strict_add(1);
    }
    table
};

/// Extend an unfinalized reflected CRC-32/ISO-HDLC `crc` with `bytes` and return
/// the new state. Start with all ones, complement only after the final segment.
/// Empty input leaves the state unchanged.
///
/// # Examples
///
/// ```
/// use dashboard_config::crc_update;
/// let prefix = crc_update(u32::MAX, b"1234");
/// assert_eq!(
///     !crc_update(prefix, b"56789"),
///     0xCBF4_3926,
///     "segmented check vector"
/// );
/// ```
#[inline]
#[must_use = "retain unfinalized state across segments and complement once at the end"]
pub fn crc_update(
    mut crc: u32,
    bytes: &[u8],
) -> u32 {
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..2_u8 {
            let nibble = crc.to_le_bytes()[0] & 15;
            let contribution = CRC_NIBBLES
                .get(usize::from(nibble))
                .copied()
                .unwrap_or_else(|| crc_nibble(nibble));
            crc = (crc >> 4_u32) ^ contribution;
        }
    }
    crc
}

/// Return the CRC over concatenated `parts` without allocating or inserting separators.
///
/// Empty input returns zero. See [`crc_known_answers_and_independently_built_golden_v7`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/codec.rs).
fn crc_parts(parts: &[&[u8]]) -> u32 {
    let mut crc = u32::MAX;
    for bytes in parts {
        crc = crc_update(crc, bytes);
    }
    crc ^ u32::MAX
}

/// Return one fully validated dashboard from at most [`MAX_FILE_BYTES`] EAV1 `bytes`.
///
/// The `json` feature accepts frozen v1 through v6 payloads and migrates them to the
/// current schema. Other builds accept only the current schema. This route owns
/// the decoded model on the stack. Firmware uses [`crate::ConfigSlot`] for in-place boot admission.
///
/// # Errors
///
/// Returns [`ConfigError`] for a bad envelope, noncanonical payload, failed migration
/// or invalid model. No partial model escapes on error.
///
/// # Examples
///
/// ```
/// use dashboard_config::{ConfigError, MAX_FILE_BYTES, decode, default_config, encode, validate};
///
/// let model = validate(default_config()).map_err(ConfigError::Validation)?;
/// let mut storage = [0_u8; MAX_FILE_BYTES];
/// let admitted = decode(encode(&model, &mut storage)?)?;
/// assert_eq!(admitted, model, "encoding preserves every admitted setting");
/// assert_eq!(
///     decode(b"EAV1"),
///     Err(ConfigError::Length),
///     "magic alone is incomplete"
/// );
/// # Ok::<(), ConfigError>(())
/// ```
#[inline]
pub fn decode(bytes: &[u8]) -> Result<ValidatedConfig, ConfigError> {
    let (version, payload) = inspect_envelope(bytes, cfg!(feature = "json"))?;
    match version {
        #[cfg(feature = "json")]
        1 => decode_payload(payload, LegacyConfig::upgrade),
        #[cfg(feature = "json")]
        2 => decode_payload(payload, LegacyConfigV2::upgrade),
        #[cfg(feature = "json")]
        3 => decode_payload(payload, LegacyConfigV3::upgrade),
        #[cfg(feature = "json")]
        4 => decode_payload(payload, LegacyConfigV4::upgrade),
        #[cfg(feature = "json")]
        5 => decode_payload(payload, LegacyConfigV5::upgrade),
        #[cfg(feature = "json")]
        6 => decode_payload(payload, LegacyConfigV6::upgrade),
        VERSION => decode_payload(payload, |config| validate(config).map_err(ConfigError::Validation)),
        _ => Err(ConfigError::Version),
    }
}

/// Check EAV1 `bytes` and return the schema and borrowed payload.
///
/// `allow_legacy` additionally admits v1 through v6. The CRC skips the stored checksum.
/// A wrong signature fails before the CRC, as tested by
/// [`envelope_fields_have_distinct_failure_paths_and_size_bound`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/codec.rs).
///
/// # Errors
///
/// Rejects a missing or oversized header and payload, unknown magic or schema,
/// mismatched declared length or incorrect checksum, in that order.
fn inspect_envelope(
    bytes: &[u8],
    allow_legacy: bool,
) -> Result<(u16, &[u8]), ConfigError> {
    if bytes.len() > MAX_FILE_BYTES {
        return Err(ConfigError::Length);
    }
    let (prefix, rest) = bytes.split_first_chunk::<8>().ok_or(ConfigError::Length)?;
    let (checksum, payload) = rest.split_first_chunk::<4>().ok_or(ConfigError::Length)?;
    let [magic @ .., version_lo, version_hi, length_lo, length_hi] = *prefix;
    if magic != *b"EAV1" {
        return Err(ConfigError::Header);
    }
    let version = u16::from_le_bytes([version_lo, version_hi]);
    if version != VERSION && !(allow_legacy && matches!(version, 1..=6)) {
        return Err(ConfigError::Version);
    }
    let length = usize::from(u16::from_le_bytes([length_lo, length_hi]));
    if length != payload.len() {
        return Err(ConfigError::Length);
    }
    if u32::from_le_bytes(*checksum) != crc_parts(&[prefix, payload]) {
        return Err(ConfigError::Checksum);
    }
    Ok((version, payload))
}

/// Decode one schema's `payload` and return the validated result of `admit`.
///
/// Each schema has its own frame, so the dispatcher never reserves all seven
/// owned models. Only the original wire type can establish canonical bytes.
/// A 64-widget v6 document migrates on the bounded worker in
/// [`owned_decode_fits_one_schema_stack`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/codec_stack.rs).
///
/// # Errors
///
/// Rejects malformed, trailing or noncanonical bytes as [`ConfigError::Payload`]
/// before calling `admit`. Otherwise propagates its migration or validation error.
#[inline(never)]
fn decode_payload<Model, Admit>(
    payload: &[u8],
    admit: Admit,
) -> Result<ValidatedConfig, ConfigError>
where
    Model: DeserializeOwned + Serialize,
    Admit: FnOnce(Model) -> Result<ValidatedConfig, ConfigError>,
{
    let Ok((config, remainder)) = postcard::take_from_bytes::<Model>(payload) else {
        return Err(ConfigError::Payload);
    };
    if !remainder.is_empty() {
        return Err(ConfigError::Payload);
    }
    compare_canonical(&config, payload)?;
    admit(config)
}

/// Require `config` to serialize to exactly `payload` without allocating a second buffer.
///
/// A 64-bit host can accept wider Postcard lengths than the 32-bit device or Wasm.
/// The streaming comparison rejects overlong forms in
/// [`canonical_bytes_precede_semantic_admission`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/codec_stack.rs).
///
/// # Errors
///
/// Returns [`ConfigError::Payload`] for any different byte, length or serialization failure.
fn compare_canonical<Model>(
    config: &Model,
    payload: &[u8],
) -> Result<(), ConfigError>
where
    Model: Serialize,
{
    postcard::serialize_with_flavor(config, Compare { remaining: payload }).map_err(|_mismatch| ConfigError::Payload)
}

/// Decode current EAV1 `bytes` into private candidate `config` and return its stoichiometric ratio.
///
/// This issues no cache key. Discard or refill the candidate on every failure.
/// A valid legacy envelope leaves storage untouched in
/// [`slot_always_rejects_legacy_envelopes_and_current_envelope_legacy_payloads`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/slot.rs).
///
/// # Errors
///
/// Envelope rejection precedes mutation. A malformed, noncanonical or semantically
/// invalid payload may leave partially replaced fields and is never published.
pub(super) fn decode_current_into(
    bytes: &[u8],
    config: &mut Config,
) -> Result<f32, ConfigError> {
    let (_, payload) = inspect_envelope(bytes, false)?;
    let mut deserializer = Deserializer::from_bytes(payload);
    DeserializeSeed::deserialize(ConfigSeed::new(config), &mut deserializer)
        .map_err(|_invalid| ConfigError::Payload)?;
    let remainder = deserializer.finalize().map_err(|_trailing| ConfigError::Payload)?;
    if !remainder.is_empty() {
        return Err(ConfigError::Payload);
    }
    compare_canonical(config, payload)?;
    ValidatedConfig::validate_ref(config).map_err(ConfigError::Validation)
}

/// Serialization sink comparing one canonical byte stream to a borrowed payload suffix.
struct Compare<'payload> {
    /// Bytes not yet matched. Successful finalization requires an empty suffix.
    remaining: &'payload [u8],
}

impl Flavor for Compare<'_> {
    /// Successful comparison has no output buffer or allocated value.
    type Output = ();

    /// Consume the next payload byte if it matches `data`.
    ///
    /// # Errors
    ///
    /// Return `SerializeBufferFull` without advancing for an empty or mismatched suffix.
    ///
    /// A noncanonical length must fail before semantic checks in
    /// [`canonical_bytes_precede_semantic_admission`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/codec_stack.rs).
    fn try_push(
        &mut self,
        data: u8,
    ) -> postcard::Result<()> {
        self.try_extend(&[data])
    }

    /// Return success and advance only if the entire `data` slice matches.
    ///
    /// # Errors
    ///
    /// A short or different prefix returns `SerializeBufferFull` without consuming bytes.
    ///
    /// A noncanonical length must fail before semantic checks in
    /// [`canonical_bytes_precede_semantic_admission`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/codec_stack.rs).
    fn try_extend(
        &mut self,
        data: &[u8],
    ) -> postcard::Result<()> {
        self.remaining = self
            .remaining
            .strip_prefix(data)
            .ok_or(PostcardError::SerializeBufferFull)?;
        Ok(())
    }

    /// Return success after exact consumption of the candidate payload.
    ///
    /// # Errors
    ///
    /// Return `SerializeBufferFull` if any candidate payload bytes remain.
    ///
    /// A noncanonical length must fail before semantic checks in
    /// [`canonical_bytes_precede_semantic_admission`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/codec_stack.rs).
    fn finalize(self) -> postcard::Result<()> {
        if self.remaining.is_empty() {
            Ok(())
        } else {
            Err(PostcardError::SerializeBufferFull)
        }
    }
}

/// Write admitted `config` into `out` and return its complete EAV1 prefix.
///
/// Capacity is capped at [`MAX_FILE_BYTES`]. A successful write leaves any
/// bytes beyond the returned prefix untouched.
///
/// # Errors
///
/// Returns [`ConfigError::Output`] for insufficient space, failed serialization or an
/// unrepresentable payload length. Discard the destination on failure because
/// Postcard may already have written some payload bytes.
///
/// # Examples
///
/// ```
/// use dashboard_config::{
///     ConfigError,
///     HEADER_BYTES,
///     MAX_FILE_BYTES,
///     default_config,
///     encode,
///     validate,
/// };
///
/// let model = validate(default_config()).map_err(ConfigError::Validation)?;
/// let mut storage = [0_u8; MAX_FILE_BYTES];
/// let file = encode(&model, &mut storage)?;
/// assert!(
///     file.starts_with(b"EAV1"),
///     "the envelope begins with its format signature"
/// );
/// let mut short = [0_u8; HEADER_BYTES];
/// assert_eq!(
///     encode(&model, &mut short),
///     Err(ConfigError::Output),
///     "no room for payload"
/// );
/// # Ok::<(), ConfigError>(())
/// ```
#[inline]
pub fn encode<'output>(
    config: &ValidatedConfig,
    out: &'output mut [u8],
) -> Result<&'output [u8], ConfigError> {
    let capacity = out.len().min(MAX_FILE_BYTES);
    let bounded = out.get_mut(..capacity).ok_or(ConfigError::Output)?;
    let (magic, metadata) = bounded.split_first_chunk_mut::<4>().ok_or(ConfigError::Output)?;
    let (schema, length_and_body) = metadata.split_first_chunk_mut::<2>().ok_or(ConfigError::Output)?;
    let (length, checked_body) = length_and_body
        .split_first_chunk_mut::<2>()
        .ok_or(ConfigError::Output)?;
    let (checksum, destination) = checked_body.split_first_chunk_mut::<4>().ok_or(ConfigError::Output)?;
    let payload = postcard::to_slice(config.config(), destination).map_err(|_encoding| ConfigError::Output)?;
    let payload_len = u16::try_from(payload.len()).map_err(|_overflow| ConfigError::Output)?;
    *magic = *b"EAV1";
    *schema = VERSION.to_le_bytes();
    *length = payload_len.to_le_bytes();
    *checksum = crc_parts(&[magic, schema, length, payload]).to_le_bytes();
    let end = HEADER_BYTES.checked_add(payload.len()).ok_or(ConfigError::Output)?;
    out.get(..end).ok_or(ConfigError::Output)
}

/// Return the required schema in bounded JSON `bytes` without building a widget model.
///
/// A duplicate version is rejected during preflight. Unknown fields are left
/// for the selected schema to check against the original input. See
/// [`json_nested_unknown_duplicate_enum_and_collection_overflow_are_rejected`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/codec.rs).
///
/// # Errors
///
/// Returns [`ConfigError::Length`] for oversized input or parser coordinates
/// for malformed JSON, including missing or duplicate version fields.
#[cfg(feature = "json")]
fn json_version(bytes: &[u8]) -> Result<u16, ConfigError> {
    /// Minimal selector for the full parser that receives the same unmodified bytes.
    #[derive(serde::Deserialize)]
    struct Schema {
        /// Required schema version, independent of the order of object properties.
        version: u16,
    }

    if bytes.len() > MAX_JSON_BYTES {
        return Err(ConfigError::Length);
    }
    let schema = serde_json::from_slice::<Schema>(bytes).map_err(|error| json_error(&error))?;
    Ok(schema.version)
}

/// Convert `error` to public line and column coordinates without retaining input text.
///
/// A syntax error returns [`ConfigError::Json`] as in
/// [`json_nested_unknown_duplicate_enum_and_collection_overflow_are_rejected`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/codec.rs).
#[cfg(feature = "json")]
fn json_error(error: &serde_json::Error) -> ConfigError {
    ConfigError::Json {
        line: error.line(),
        column: error.column(),
    }
}

/// Return an editable current-schema candidate from JSON `bytes` without semantic admission.
///
/// Only [`from_json_bytes`] performs historical migration. Use [`validate()`]
/// before publishing or exporting a repaired candidate.
///
/// # Errors
///
/// Rejects input larger than [`MAX_JSON_BYTES`], unsupported versions and malformed
/// or unknown fields. Invalid settings that fit the schema remain editable.
///
/// # Examples
///
/// ```
/// use dashboard_config::{
///     ConfigError,
///     default_config,
///     parse_current_json_candidate,
///     to_json,
///     validate,
/// };
///
/// let model = validate(default_config()).map_err(ConfigError::Validation)?;
/// let text = to_json(&model)?;
/// let draft = parse_current_json_candidate(text.as_bytes())?;
/// assert_eq!(&draft, model.config(), "editable settings survive export");
/// assert_eq!(
///     parse_current_json_candidate(br#"{"version":1}"#),
///     Err(ConfigError::Version),
///     "legacy input needs migration"
/// );
/// # Ok::<(), ConfigError>(())
/// ```
#[cfg(feature = "json")]
#[inline]
pub fn parse_current_json_candidate(bytes: &[u8]) -> Result<Config, ConfigError> {
    if json_version(bytes)? != VERSION {
        return Err(ConfigError::Version);
    }
    serde_json::from_slice(bytes).map_err(|error| json_error(&error))
}

/// Return one validated dashboard from JSON `bytes`, migrating versions 1 through 6.
///
/// The schema preflight chooses a closed wire type. The full parser receives
/// the original input and still rejects unknown and duplicate fields.
///
/// # Errors
///
/// Rejects input larger than [`MAX_JSON_BYTES`], unsupported versions, malformed
/// fields, failed migrations and semantically invalid settings.
///
/// # Examples
///
/// ```
/// use dashboard_config::{ConfigError, default_config, from_json_bytes, to_json, validate};
///
/// let model = validate(default_config()).map_err(ConfigError::Validation)?;
/// let imported = from_json_bytes(to_json(&model)?.as_bytes())?;
/// assert_eq!(imported, model, "reimport retains all settings");
/// assert_eq!(
///     from_json_bytes(br#"{"version":0}"#),
///     Err(ConfigError::Version),
///     "schema zero is reserved"
/// );
/// # Ok::<(), ConfigError>(())
/// ```
#[cfg(feature = "json")]
#[inline]
pub fn from_json_bytes(bytes: &[u8]) -> Result<ValidatedConfig, ConfigError> {
    match json_version(bytes)? {
        1 => read_json(bytes, LegacyConfig::upgrade),
        2 => read_json(bytes, LegacyConfigV2::upgrade),
        3 => read_json(bytes, LegacyConfigV3::upgrade),
        4 => read_json(bytes, LegacyConfigV4::upgrade),
        5 => read_json(bytes, LegacyConfigV5::upgrade),
        6 => read_json(bytes, LegacyConfigV6::upgrade),
        VERSION => read_json(bytes, |config| validate(config).map_err(ConfigError::Validation)),
        _ => Err(ConfigError::Version),
    }
}

/// Deserialize bounded `bytes` into the selected type and return the result of `upgrade`.
///
/// One frame per model avoids reserving every schema's temporaries on the
/// Windows stack. A v1 object with only a version still fails in
/// [`json_nested_unknown_duplicate_enum_and_collection_overflow_are_rejected`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/codec.rs).
///
/// # Errors
///
/// JSON errors retain coordinates. Migration and validation errors propagate.
#[cfg(feature = "json")]
#[inline(never)]
fn read_json<Model, Upgrade>(
    bytes: &[u8],
    upgrade: Upgrade,
) -> Result<ValidatedConfig, ConfigError>
where
    Model: DeserializeOwned,
    Upgrade: FnOnce(Model) -> Result<ValidatedConfig, ConfigError>,
{
    let config = serde_json::from_slice(bytes).map_err(|error| json_error(&error))?;
    upgrade(config)
}

/// Return compact current-schema JSON for admitted `config`.
///
/// The owned string is allocated before checking the output length. Admission
/// excludes nonfinite numbers that `serde_json` would otherwise encode as null.
///
/// # Errors
///
/// Returns [`ConfigError::Json`] on serialization failure or [`ConfigError::Length`]
/// when the encoded document exceeds [`MAX_JSON_BYTES`].
///
/// # Examples
///
/// ```
/// use dashboard_config::{ConfigError, default_config, from_json_bytes, to_json, validate};
///
/// let model = validate(default_config()).map_err(ConfigError::Validation)?;
/// let mut text = to_json(&model)?;
/// assert_eq!(
///     from_json_bytes(text.as_bytes())?,
///     model,
///     "the export is complete"
/// );
/// text.push('!');
/// assert!(
///     matches!(
///         from_json_bytes(text.as_bytes()),
///         Err(ConfigError::Json { .. })
///     ),
///     "trailing input must be rejected"
/// );
/// # Ok::<(), ConfigError>(())
/// ```
#[cfg(feature = "json")]
#[inline]
pub fn to_json(config: &ValidatedConfig) -> Result<String, ConfigError> {
    let text = serde_json::to_string(config.config()).map_err(|error| json_error(&error))?;
    if text.len() > MAX_JSON_BYTES {
        return Err(ConfigError::Length);
    }
    Ok(text)
}

/// Frozen payload evidence before and after the same candidate is upgraded.
#[derive(Debug, PartialEq, Eq)]
#[cfg(all(test, feature = "json"))]
pub(super) struct Migration {
    /// Trailing bytes after decoding a complete Postcard model.
    pub trailing: usize,
    /// Widget count in the frozen schema.
    pub before: usize,
    /// Pretty-printed historical JSON when the corresponding fixture exists.
    pub json: Option<String>,
    /// Widget count in the validated current model.
    pub after: usize,
    /// Migrated schema version.
    pub version: u16,
}

/// Check the canonical payload in `bytes` and return its migration counts and schema.
/// `with_json` requests a pretty-printed copy before migration.
///
/// # Errors
///
/// Propagate missing header, malformed or noncanonical payload, serialization
/// and migration failures from either fixture.
#[cfg(all(test, feature = "json"))]
pub(super) fn inspect_v3(
    bytes: &[u8],
    with_json: bool,
) -> Result<Migration, ConfigError> {
    let payload = bytes.get(HEADER_BYTES..).ok_or(ConfigError::Length)?;
    let (model, rest) =
        postcard::take_from_bytes::<LegacyConfigV3>(payload).map_err(|_invalid| ConfigError::Payload)?;
    compare_canonical(&model, payload)?;
    let before = model.widget_count();
    let json = with_json
        .then(|| serde_json::to_string_pretty(&model))
        .transpose()
        .map_err(|_serialization| ConfigError::Output)?;
    let upgraded = model.upgrade()?;
    Ok(Migration {
        trailing: rest.len(),
        before,
        json,
        after: upgraded.config().widgets.len(),
        version: upgraded.config().version,
    })
}

/// Decode `widget` using the historical reader. For the positive scalar
/// control only, `remove_selector` strips the final schema-seven popup byte.
///
/// # Errors
///
/// Return the actual Postcard failure on serialization, an absent required
/// selector, or a rejected legacy discriminant. The inner result retains
/// any subsequent migration failure separately.
#[cfg(all(test, feature = "json"))]
pub(super) fn read_frozen(
    widget: &crate::Widget,
    remove_selector: bool,
) -> postcard::Result<Result<crate::Widget, ConfigError>> {
    let mut buffer = [0; 1024];
    let bytes = postcard::to_slice(widget, &mut buffer)?;
    let payload = if remove_selector {
        bytes.split_last().ok_or(postcard::Error::DeserializeUnexpectedEnd)?.1
    } else {
        bytes
    };
    postcard::from_bytes(payload).map(legacy_widget_v6::LegacyWidget::upgrade)
}
