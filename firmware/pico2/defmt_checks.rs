//! Mirror defmt-macros 1.2's crate-wide filter *emission* test for local lint
//! expectations only.
//!
//! The original macros still own all filtering and encoding.
//! A disabled level generates no path comparisons, so an unconditional expectation
//! would fail with `DEFMT_LOG=off`. See the [upstream filter](https://github.com/knurling-rs/defmt/blob/719491ca3529abd07205165b9b10e4d988552bc2/macros/src/function_like/log/env_filter.rs).

extern crate alloc;
use std::io::{self, Write};

use self::alloc::collections::BTreeMap;

/// Return the most verbose level whose generated filter has a path in `binary`.
///
/// `filter` accepts last-wins global, crate and submodule entries. The default
/// is error, and an unqualified module enables trace. Defmt rejects invalid levels.
/// [`tests::level_selection`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/firmware/pico2/defmt_checks.rs)
/// covers the suppressed root with one active module.
fn emitted(
    binary: &str,
    filter: &str,
) -> usize {
    let levels = ["off", "error", "warn", "info", "debug", "trace"];
    let mut fallback = 1;
    let mut paths = BTreeMap::new();
    for entry in filter.split(',').filter(|text| !text.is_empty()) {
        let (path, level) = if let Some((path, value)) = entry.rsplit_once('=') {
            (path, levels.iter().position(|name| *name == value).unwrap_or_default())
        } else if let Some(global) = levels.iter().position(|name| *name == entry) {
            fallback = global;
            continue;
        } else {
            (entry, 5)
        };
        if path.split("::").next() == Some(binary) {
            // Later directives replace earlier ones for this exact path.
            let _earlier: Option<usize> = paths.insert(path, level);
        }
    }
    let root = paths.get(binary).copied().unwrap_or(fallback);
    paths.into_values().fold(root, usize::max)
}

/// Write Cargo directives to `cargo` for the fixed `binaries` using the `DEFMT_LOG` value in `filter`.
///
/// Returns success after registering all check-cfg names and the environment dependency.
/// [`tests::level_selection`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/firmware/pico2/defmt_checks.rs)
/// checks per-binary selection before any log statement is compiled.
///
/// # Errors
/// Return the first Cargo output failure. Callers pass an empty filter for absent or non-Unicode input.
#[inline]
pub fn configure<W>(
    mut cargo: W,
    binaries: &[&str],
    filter: &str,
) -> io::Result<()>
where
    W: Write,
{
    writeln!(cargo, "cargo:rerun-if-changed=../pico2/defmt_checks.rs")?;
    writeln!(cargo, "cargo:rerun-if-env-changed=DEFMT_LOG")?;
    for binary in binaries {
        let limit = emitted(binary, filter);
        for (index, level) in ["error", "warn", "info"].into_iter().enumerate() {
            writeln!(cargo, "cargo:rustc-check-cfg=cfg(filter_{binary}_{level})")?;
            if index < limit {
                writeln!(cargo, "cargo:rustc-cfg=filter_{binary}_{level}")?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    //! Exercise the build-side mirror on the host without changing process variables.
    use std::io::ErrorKind;

    use super::{configure, emitted};

    /// Check that each binary gets its own filter and short writers fail the build.
    ///
    /// # Panics
    /// Fails on a missing or unexpected directive, write failure or ignored short write.
    #[test]
    fn cargo_directives() {
        let binaries = ["ble_probe", "ngm_identity"];
        let mut bytes = Vec::new();
        assert!(
            configure(&mut bytes, &binaries, "off,ngm_identity=warn").is_ok(),
            "memory sink"
        );
        let text = String::from_utf8_lossy(&bytes);
        let emitted: Vec<_> = text
            .lines()
            .filter_map(|line| line.strip_prefix("cargo:rustc-cfg="))
            .collect();
        assert_eq!(
            emitted,
            ["filter_ngm_identity_error", "filter_ngm_identity_warn"],
            "level ordering"
        );
        assert_eq!(text.matches("cargo:rustc-check-cfg=").count(), 6, "registered names");
        let mut short = [0; 8];
        let result = configure(short.as_mut_slice(), &binaries, "info");
        assert!(
            result.is_err_and(|error| error.kind() == ErrorKind::WriteZero),
            "short output"
        );
    }

    /// A module can cause indexing even when the crate default is off.
    ///
    /// # Panics
    /// Fails if root precedence, repeated paths or exact crate matching drift.
    #[test]
    fn level_selection() {
        for (text, expected) in [
            ("", 1),
            ("off", 0),
            ("trace,off", 0),
            ("off,info", 3),
            ("trace,ble_probe=warn", 2),
            ("off,ble_probe::usb=info", 3),
            ("off,ble_probe::usb=info,ble_probe::usb=off", 0),
            ("off,ble_probe2=debug", 0),
            ("off,ble_probe::radio", 5),
            ("off,ngm_collector=info", 0),
            ("info,trouble_host=warn,cyw43=warn", 3),
        ] {
            assert_eq!(emitted("ble_probe", text), expected, "filter {text}");
        }
    }
}
