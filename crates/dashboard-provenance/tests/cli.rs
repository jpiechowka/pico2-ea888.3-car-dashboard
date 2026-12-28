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
#![deny(
    clippy::big_endian_bytes,
    clippy::float_arithmetic,
    clippy::little_endian_bytes,
    clippy::print_stderr,
    clippy::print_stdout,
    unsafe_code
)]
//! Real CLI entry-point verification and strict option-shape regression.
#[cfg(test)]
mod tests {
    //! Exercise the real child process and preserve its exit status and diagnostics.
    use std::io::{self, Error};
    use std::path::Path;
    use std::process::Command;

    #[test]
    /// Return success when HAL and radio pass, and invalid commands emit usage on stderr.
    ///
    /// # Errors
    /// Report process launch errors and unexpected help text, verification output or exit codes.
    fn cli_checks_real_sources_and_rejects_unknown_or_missing_options() -> io::Result<()> {
        let exe = env!("CARGO_BIN_EXE_dashboard-provenance");
        let vendor = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../firmware/vendor");
        let help = Command::new(exe).arg("--help").output()?;
        if !help.status.success() || !help.stdout.starts_with(b"usage: dashboard-provenance") {
            return Err(Error::other(format!("help failed: {help:?}")));
        }
        for kind in ["hal", "radio"] {
            let output = Command::new(exe).arg(kind).arg("--vendor-root").arg(&vendor).output()?;
            let report = String::from_utf8_lossy(&output.stdout);
            if !output.status.success() || !(report.contains("verified") || report.contains("Verified")) {
                return Err(Error::other(format!("expected {kind} verification: {output:?}")));
            }
        }
        let wrong_archive = Command::new(exe)
            .args(["hal", "--vendor-root"])
            .arg(&vendor)
            .arg("--archive")
            .arg(vendor.join("embassy-rp-provenance.json"))
            .output()?;
        if wrong_archive.status.code() != Some(1_i32)
            || !wrong_archive
                .stderr
                .starts_with(b"provenance: archive checksum mismatch")
        {
            return Err(Error::other(format!("expected archive rejection: {wrong_archive:?}")));
        }
        for args in [
            vec![],
            vec!["other"],
            vec!["hal", "--vendor-root"],
            vec!["radio", "--archive", "x"],
            vec!["--help", "extra"],
            vec!["hal", "--vendor-root", ".", "--archive", "source.crate", "extra"],
        ] {
            let output = Command::new(exe).args(&args).output()?;
            if output.status.code() != Some(1_i32) || !output.stderr.starts_with(b"provenance: usage:") {
                return Err(Error::other(format!("expected usage for {args:?}: {output:?}")));
            }
        }
        Ok(())
    }
}
