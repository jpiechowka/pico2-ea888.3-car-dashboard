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
/// Copies memory.x into OUT_DIR and emits the optional 32-byte source digest.
/// An absent BLE_PROBE_SOURCE_DIGEST emits zero bytes plus an unavailable flag;
/// malformed hexadecimal, missing Cargo context and filesystem failures panic.
fn main() {
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    std::fs::write(out.join("memory.x"), include_bytes!("memory.x")).unwrap();
    println!("cargo:rustc-link-search={}", out.display());
    println!("cargo:rerun-if-changed=memory.x");
    println!("cargo:rerun-if-env-changed=BLE_PROBE_SOURCE_DIGEST");
    let digest = std::env::var("BLE_PROBE_SOURCE_DIGEST").ok();
    let mut bytes = [0u8; 32];
    if let Some(value) = &digest {
        assert!(
            value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit()),
            "invalid probe source digest"
        );
        for (out, text) in bytes.iter_mut().zip(value.as_bytes().as_chunks::<2>().0) {
            *out = u8::from_str_radix(std::str::from_utf8(text).unwrap(), 16).unwrap();
        }
    }
    std::fs::write(
        out.join("probe_identity.rs"),
        format!(
            "/// Build-wrapper source SHA-256 bytes; all zero when identity is \
             unavailable.\n#[used]\n#[unsafe(no_mangle)]\n#[unsafe(link_section = \".probe_identity\")]\npub static \
             BLE_PROBE_SOURCE_DIGEST: [u8;32] = {bytes:?};\n/// Whether the build wrapper supplied a validated \
             hexadecimal source digest.\npub const SOURCE_IDENTITY_AVAILABLE: bool = {};\n",
            digest.is_some()
        ),
    )
    .unwrap();
}
