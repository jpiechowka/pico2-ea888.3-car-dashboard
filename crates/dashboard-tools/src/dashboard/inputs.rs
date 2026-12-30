//! Fixed option selection and snapshot ownership before Cargo sees any paths.
use alloc::collections::BTreeMap;
use std::env;
use std::ffi::OsString;
use std::fs::DirBuilder;
use std::path::{Path, PathBuf};

use dashboard_config::MAX_FILE_BYTES;
use dashboard_config::startup::StartupProfile;
use dashboard_config::startup_asset::MAX_ASSET_BYTES;
use dashboard_config_tools::build_options::{self, CaptureOptions};
use serde_json::{Value, json};

use super::{io, path_text};
use crate::{bench, build_tools, files, image, sha};

/// One preflighted build intent. Ambient clock or backend changes cannot enter this value.
pub(super) struct Request {
    /// Portable single-use attempt directory.
    pub name: String,
    /// Typed selections with historical feature adaptations.
    pub options: CaptureOptions,
    /// Exact host arguments retained for reproducing option normalization.
    pub arguments: Vec<OsString>,
    /// Native helper scratch must be a dedicated sibling of the frozen checkout.
    pub native: bool,
    /// Optional EAV, with relative paths resolved by the firmware crate.
    pub config: Option<OsString>,
    /// Optional startup profile resolved against the invoking directory.
    pub profile: Option<OsString>,
    /// Optional already converted startup artwork.
    pub asset: Option<OsString>,
}

/// Return the option producer arguments after consuming the legacy overrides in `fields`.
///
/// Conflicting selectors must fail before any compiler launch. See
/// [`dashboard::tests::selectors`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard/tests.rs).
///
/// # Errors
/// Return a conflict for mixed raw and normalized options.
fn options(fields: &mut BTreeMap<String, OsString>) -> Result<Vec<OsString>, String> {
    let mut raw = Vec::new();
    if let Some(value) = fields.remove("--options-json") {
        raw.extend([OsString::from("--normalized-json"), value]);
    } else {
        let features = fields
            .remove("--features")
            .unwrap_or_else(|| OsString::from("target-bench,ble-obd,frame-trace,te-trace"));
        raw.extend([OsString::from("--features"), features]);
        for key in ["--no-default-features", "--expert"] {
            raw.extend([
                OsString::from(key),
                OsString::from(fields.remove(key).is_some().to_string()),
            ]);
        }
        for key in ["--optimization", "--cpu-hz", "--spi-hz", "--vsel-mv"] {
            if let Some(value) = fields.remove(key) {
                raw.extend([OsString::from(key), value]);
            }
        }
    }
    if !fields.is_empty() {
        return Err("unknown arguments or mixed raw and normalized options".into());
    }
    Ok(raw)
}

/// Return the single dashboard build selected by `args`. Default to the traced vehicle benchmark.
///
/// Conflicting selectors must fail before any compiler launch. See
/// [`dashboard::tests::selectors`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard/tests.rs).
///
/// # Errors
/// Reject argument duplication, unknown gates, clock conflicts and missing benchmark opt-out.
pub(super) fn parse(args: &[OsString]) -> Result<Request, String> {
    let mut words = args.iter();
    let name = words
        .next()
        .and_then(|word| word.to_str())
        .ok_or("dashboard-build requires NAME")?;
    bench::simple(name)?;
    let mut fields = BTreeMap::new();
    while let Some(word) = words.next() {
        let key = word.to_str().ok_or("non-UTF8 option")?;
        let data = match key {
            "--expert" | "--no-default-features" | "--native-scratch" | "--firmware" => OsString::new(),
            "--dashboard-config" | "--startup-profile" | "--startup-asset" | "--features" | "--cpu-hz" | "--spi-hz"
            | "--vsel-mv" | "--optimization" | "--options-json" | "--image-gate" => {
                let value = words
                    .next()
                    .filter(|arg| !arg.as_encoded_bytes().starts_with(b"--"))
                    .ok_or("missing dashboard argument")?;
                if value.is_empty() && key != "--features" {
                    return Err("empty dashboard argument".into());
                }
                value.clone()
            }
            _ => return Err("unknown dashboard-build option".into()),
        };
        if fields.insert(key.to_owned(), data).is_some() {
            return Err("repeated dashboard-build option".into());
        }
    }
    if fields.remove("--image-gate").is_some_and(|gate| gate != "practical") {
        return Err(
            "only practical admission is available here, use the separate instruction research entry point".into(),
        );
    }
    let native = fields.remove("--native-scratch").is_some();
    let firmware = fields.remove("--firmware").is_some();
    let config = fields
        .remove("--dashboard-config")
        .or_else(|| env::var_os("DASHBOARD_CONFIG"));
    let profile = fields.remove("--startup-profile");
    let asset = fields.remove("--startup-asset");
    if profile.is_none() && asset.is_some() {
        return Err("startup asset requires explicit profile".into());
    }
    let arguments = options(&mut fields)?;
    let selected = build_options::capture_options(&arguments)?;
    if !firmware && !selected.benchmark {
        return Err("select target-bench or explicitly request --firmware".into());
    }
    let bytes = build_options::bounded_json(&selected, build_options::CAPTURE_LIMIT)?;
    if serde_json::from_slice::<CaptureOptions>(&bytes).map_err(|error| error.to_string())? != selected {
        return Err("capture options did not round-trip".into());
    }
    Ok(Request {
        name: name.to_owned(),
        options: selected,
        arguments,
        native,
        config,
        profile,
        asset,
    })
}

/// Return a fresh build directory path for `request` relative to `repo` and reserved `out`.
///
/// An occupied or misplaced scratch directory must fail. See
/// [`dashboard::tests::private_target`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard/tests.rs).
///
/// # Errors
/// Reject native directory changes, stale contents and MSVC path overruns.
pub(super) fn target(
    repo: &Path,
    out: &Path,
    request: &Request,
) -> Result<PathBuf, String> {
    let path = if request.native {
        if repo.file_name().is_none_or(|name| name != "source")
            || request.name != "native"
            || out != repo.join("firmware/target/bench-captures/native")
        {
            return Err("native scratch requires the frozen source layout".into());
        }
        let scratch = repo.parent().ok_or("missing attempt directory")?.join("b");
        if !build_tools::ordinary_directory(&scratch)? || !bench::sources::entries(&scratch)?.is_empty() {
            return Err("native scratch must be an empty owned directory".into());
        }
        scratch.join("f")
    } else {
        out.join("build")
    };
    if cfg!(windows) && path_text(&path)?.encode_utf16().count().saturating_add(145) >= 260 {
        return Err("MSVC target path too long, choose a shorter checkout or attempt".into());
    }
    DirBuilder::new().create(&path).map_err(io)?;
    Ok(path)
}

/// Immutable startup, raw configuration and its canonical upgrade.
#[derive(PartialEq, Eq)]
pub(super) struct Project {
    /// Explicit source path and original pre-upgrade file bytes, when selected.
    pub selected: Option<(PathBuf, Vec<u8>)>,
    /// Validated EAV, re-encoded in the current schema.
    pub eav: Vec<u8>,
    /// Effective 16-byte startup profile, including the default.
    pub profile: Vec<u8>,
    /// Raw converted artwork, empty for built-in themes.
    pub asset: Vec<u8>,
}

impl Project {
    /// Return the project selected by `request` under `firmware`. Decode the held
    /// bytes exactly once and use the same validators as the configuration tool.
    ///
    /// Legacy upgrades retain the user's original bytes and startup profile. See
    /// [`dashboard::tests::migration`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard/tests.rs).
    ///
    /// # Errors
    /// Reject malformed or oversize files, unsupported versions and mismatched startup geometry.
    pub(super) fn read(
        firmware: &Path,
        request: &Request,
    ) -> Result<Self, String> {
        let (selected, eav) = if let Some(input) = request.config.as_ref() {
            let path = firmware.join("pico2").join(input);
            if input.is_empty() || path_text(&path)?.chars().any(char::is_control) {
                return Err("invalid dashboard configuration path".into());
            }
            let raw = files::read(&path, MAX_FILE_BYTES, "selected EAV")?;
            let config = dashboard_config::decode(&raw).map_err(|_error| "selected EAV decoding failed")?;
            let canonical = dashboard_config_tools::compile(&config).map_err(|error| error.to_string())?;
            (Some((path, raw)), canonical)
        } else {
            (
                None,
                dashboard_config_tools::prepare(None, firmware)
                    .map_err(|error| error.to_string())?
                    .bytes()
                    .to_vec(),
            )
        };
        let profile = if let Some(path) = request.profile.as_ref() {
            files::read(Path::new(path), 16, "startup profile")?
        } else {
            StartupProfile::DEFAULT
                .encode()
                .ok_or("invalid default startup")?
                .to_vec()
        };
        let asset = request
            .asset
            .as_deref()
            .map(|path| files::read(Path::new(path), MAX_ASSET_BYTES, "startup artwork"))
            .transpose()?
            .unwrap_or_default();
        image::linked::validate_startup(image::linked::orientation(&eav)?, &profile, &asset)?;
        Ok(Self {
            selected,
            eav,
            profile,
            asset,
        })
    }

    /// Return the configuration receipt for the exact original selection and canonical bytes.
    ///
    /// Legacy upgrades retain the user's original bytes and startup profile. See
    /// [`dashboard::tests::migration`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard/tests.rs).
    pub(super) fn config(&self) -> Value {
        let embedded = sha(&self.eav);
        self.selected.as_ref().map_or_else(||json!({"selection":"default","embedded_sha256":embedded}), |selection| {
            let path = &selection.0;
            let bytes = &selection.1;
            json!({"selection":"explicit","source":path,"sha256":sha(bytes),"embedded_sha256":embedded,
              "normalized_sha256":embedded,"normalization_command":["dashboard-config-tools","compile","selected.eav","normalized.eav"]})
        })
    }

    /// Return both independent startup input identities for the manifest.
    ///
    /// Legacy upgrades retain the user's original bytes and startup profile. See
    /// [`dashboard::tests::migration`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard/tests.rs).
    pub(super) fn startup(&self) -> Value {
        json!({"startup_profile.bin":{"bytes":self.profile.len(),"sha256":sha(&self.profile)},
        "startup_asset.bin":{"bytes":self.asset.len(),"sha256":sha(&self.asset)}})
    }

    /// Return exact build files, including unmodified originals for a migrated EAV.
    ///
    /// Legacy upgrades retain the user's original bytes and startup profile. See
    /// [`dashboard::tests::migration`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard/tests.rs).
    pub(super) fn members(&self) -> BTreeMap<String, Vec<u8>> {
        let mut result = BTreeMap::from([
            ("dashboard.eav".to_owned(), self.eav.clone()),
            ("startup_profile.bin".to_owned(), self.profile.clone()),
            ("startup_asset.bin".to_owned(), self.asset.clone()),
        ]);
        if let Some(selection) = self.selected.as_ref() {
            let bytes = &selection.1;
            let _old = result.insert("selected.eav".into(), bytes.clone());
            let _normalized = result.insert("normalized.eav".into(), self.eav.clone());
        }
        result
    }

    /// Return an explicit build environment under `out`. Keep custom artwork absent for empty input.
    ///
    /// Legacy upgrades retain the user's original bytes and startup profile. See
    /// [`dashboard::tests::migration`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard/tests.rs).
    ///
    /// # Errors
    /// Return path encoding errors without changing the parent environment.
    pub(super) fn variables(
        &self,
        out: &Path,
    ) -> Result<BTreeMap<String, String>, String> {
        let mut vars = BTreeMap::new();
        for (key, name, needed) in [
            ("DASHBOARD_CONFIG", "selected.eav", self.selected.is_some()),
            ("DASHBOARD_STARTUP_PROFILE", "startup_profile.bin", true),
            ("DASHBOARD_STARTUP_ASSET", "startup_asset.bin", !self.asset.is_empty()),
        ] {
            if needed {
                let _previous = vars.insert(key.to_owned(), path_text(&out.join(name))?.to_owned());
            }
        }
        Ok(vars)
    }
}
