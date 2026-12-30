#![feature(
    marked_unchecked_type_aliases,
    multiple_supertrait_upcastable,
    must_not_suspend,
    non_exhaustive_omitted_patterns_lint,
    strict_provenance_lints,
    supertrait_item_shadowing,
    unqualified_local_imports
)]
#![cfg_attr(doc, feature(rustdoc_missing_doc_code_examples))]
#![cfg_attr(doc, deny(rustdoc::missing_doc_code_examples))]
#![doc(test(attr(deny(warnings))))]
#![deny(unsafe_code, unused_crate_dependencies)]
//! Probe-only linker reservation and optional immutable source-identity generation.
#[path = "../pico2/defmt_checks.rs"]
pub mod defmt_checks;

use core::str;
use std::env::{self, VarError};
use std::fs;
use std::io::{self, Error, ErrorKind, Write as _};
use std::path::PathBuf;

/// Return success after copying the linker reservation and emitting the optional 32-byte source digest.
///
/// With no wrapper digest, the generated marker is zero and unavailable. A supplied
/// all-zero digest remains available, as checked by `tests::digest_admission`.
///
/// # Errors
///
/// Missing or malformed Cargo paths, invalid digest text and failed writes stop
/// the build. An earlier file may remain in `OUT_DIR` after a write failure.
fn main() -> io::Result<()> {
    let path = env::var("OUT_DIR").map_err(Error::other)?;
    if path.is_empty() || path.chars().any(char::is_control) {
        return Err(Error::new(ErrorKind::InvalidInput, "invalid OUT_DIR"));
    }
    let out = PathBuf::from(&path);
    defmt_checks::configure(
        io::stdout(),
        &["ble_probe", "ngm_identity", "ngm_collector"],
        &env::var("DEFMT_LOG").unwrap_or_default(),
    )?;
    let digest = source_digest(env::var("BLE_PROBE_SOURCE_DIGEST"))?;
    let bytes = digest.unwrap_or_default();
    fs::write(out.join("memory.x"), include_bytes!("memory.x"))?;
    let mut cargo = io::stdout();
    writeln!(cargo, "cargo:rustc-link-search={path}")?;
    writeln!(cargo, "cargo:rerun-if-changed=memory.x")?;
    writeln!(cargo, "cargo:rerun-if-env-changed=BLE_PROBE_SOURCE_DIGEST")?;
    fs::write(
        out.join("probe_identity.rs"),
        format!(
            "/// Build-wrapper source SHA-256 bytes; all zero when identity is \
             unavailable.\n#[used]\n#[unsafe(no_mangle)]\n#[unsafe(link_section = \".probe_identity\")]\npub static \
             BLE_PROBE_SOURCE_DIGEST: [u8;32] = {bytes:?};\n/// Whether the build wrapper supplied a validated \
             hexadecimal source digest.\npub const SOURCE_IDENTITY_AVAILABLE: bool = {};\n",
            digest.is_some()
        ),
    )
}

/// Decode the wrapper environment lookup `value` in byte order, or return `None` only for absence.
///
/// # Errors
///
/// Reject non-Unicode text, signs, separators and anything except 64 ASCII hex digits.
fn source_digest(value: Result<String, VarError>) -> io::Result<Option<[u8; 32]>> {
    let text = match value {
        Ok(valid) => valid,
        Err(VarError::NotPresent) => return Ok(None),
        Err(error @ VarError::NotUnicode(_)) => return Err(Error::new(ErrorKind::InvalidInput, error)),
    };
    if text.len() != 64 || !text.bytes().all(|digit| digit.is_ascii_hexdigit()) {
        return Err(Error::new(ErrorKind::InvalidInput, "invalid probe source digest"));
    }
    let mut bytes = [0_u8; 32];
    for (byte, pair) in bytes.iter_mut().zip(text.as_bytes().as_chunks::<2>().0) {
        *byte = u8::from_str_radix(str::from_utf8(pair).map_err(Error::other)?, 16).map_err(Error::other)?;
    }
    Ok(Some(bytes))
}

#[cfg(test)]
mod tests {
    //! Host-only digest admission. Run the build script as a Rust test executable.
    use super::{VarError, io, source_digest};

    #[test]
    /// Missing and explicitly zero identities must have different availability.
    ///
    /// # Panics
    ///
    /// Detect rejected valid inputs, changed marker bytes or accepted malformed text.
    fn digest_admission() {
        assert!(matches!(source_digest(Err(VarError::NotPresent)), Ok(None)), "absent");
        for (text, expected) in [("00", 0_u8), ("fA", 0xFA)] {
            assert!(
                matches!(source_digest(Ok(text.repeat(32))), Ok(Some(bytes)) if bytes == [expected; 32]),
                "digest pair {text}"
            );
        }
        for bad in [
            Err(VarError::NotUnicode("invalid".into())),
            Ok(String::new()),
            Ok("0".repeat(63)),
            Ok("0".repeat(65)),
            Ok(format!("+{}", "0".repeat(63))),
        ] {
            assert!(
                matches!(source_digest(bad), Err(error) if error.kind() == io::ErrorKind::InvalidInput),
                "malformed identity must fail the build"
            );
        }
    }
}
