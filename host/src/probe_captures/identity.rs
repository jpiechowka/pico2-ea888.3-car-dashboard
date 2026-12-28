//! Human-readable labels for saved evidence, never authenticated device identity.
use core::str::from_utf8;

use dashboard_core::discovery::capture::CaptureView;
use dashboard_core::discovery::names::capture_name;
use serde_json::{Value, json};

use super::{PublishedCapture, hex};

/// Returns at most 32 ASCII lowercase letters/digits/separators from untrusted `name`.
/// Missing or unusable names become `unnamed`; separators collapse and trailing separators are removed.
///
/// All 256 possible middle bytes of a three-byte name keep their original hex in the export.
/// See [`every_name_byte_and_slug_boundary_remain_portable_and_lossless`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/probe_capture_identity.rs).
fn slug(name: Option<&str>) -> String {
    let mut slug = String::with_capacity(32);
    for character in name.unwrap_or("").chars() {
        if slug.len() == 32 {
            break;
        }
        if character.is_ascii_alphanumeric() {
            slug.push(character.to_ascii_lowercase());
        } else {
            if slug.is_empty() || slug.ends_with('-') {
                continue;
            }
            slug.push('-');
        }
    }
    if let Some(trimmed) = slug.strip_suffix('-') {
        slug.truncate(trimmed.len());
    }
    if slug.is_empty() {
        slug.push_str("unnamed");
    }
    slug
}

/// `digest` is the complete lowercase SHA256 of the admitted binary, including
/// frozen metadata. The short suffix is a label; use the full ID for comparison.
///
/// Returns JSON identity and portable artifact names from validated `view`, preserving raw name provenance.
/// The label uses the first 16 digits of the supplied 64-digit hash.
///
/// The observed name `NEEWER-TL21C` yields a `blecap-neewer-tl21c-` filename prefix.
/// See [`name_address_and_full_content_id_are_derived_from_validated_bytes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/probe_capture_identity.rs).
pub(super) fn derive(
    view: &CaptureView<'_>,
    digest: &str,
) -> (Value, PublishedCapture) {
    let peer = view.metadata().peer;
    let name = capture_name(view);
    let utf8 = name.as_ref().and_then(|observed| from_utf8(observed.bytes).ok());
    let device_key = format!("{}-{}", if peer.random { "r" } else { "p" }, hex(&peer.address));
    let short_id: String = digest.chars().take(16).collect();
    let capture_id = format!("sha256:{digest}");
    // Fixed prefix and ASCII slug avoid reserved Windows names, path separators,
    // controls and trailing dots/spaces, including names such as CON or ../NUL.
    let file_stem = format!("blecap-{}-{device_key}-{short_id}", slug(utf8));
    let identity = json!({
        "version": 1_u8, "capture_id": capture_id, "short_id": short_id,
        "device_key": device_key, "file_stem": file_stem,
        "device_name": name.as_ref().map(|observed| json!({
            "source": observed.source.label(), "raw_hex": hex(observed.bytes), "utf8": utf8,
            "complete": observed.complete, "truncated": observed.truncated, "record_index": observed.record_index,
            "cached": observed.cached, "observed_at_boot_ms": observed.observed_at_ms,
        })),
        "scope": "Observed address and advertised/read name are untrusted labels, not permanent physical identity. The content hash identifies captured bytes, not authenticity."
    });
    (identity, PublishedCapture { file_stem, capture_id })
}
