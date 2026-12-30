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
#![deny(clippy::print_stderr, clippy::print_stdout, unsafe_code)]
//! Build-option normalization, frozen recipes and Windows script boundary regressions.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/fixtures.rs"]
mod fixtures;
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/mod.rs"]
pub mod support;

#[cfg(test)]
mod tests {
    //! Build-option normalization, frozen recipes and Windows script boundary regressions.
    #[cfg(windows)]
    use std::env::temp_dir;
    #[cfg(windows)]
    use std::fs;
    #[cfg(windows)]
    use std::io::ErrorKind;
    #[cfg(windows)]
    use std::path::Path;
    #[cfg(windows)]
    use std::path::PathBuf;
    #[cfg(windows)]
    use std::process::id as process_id;
    #[cfg(windows)]
    use std::thread::panicking;
    #[cfg(windows)]
    use std::time::SystemTime;
    #[cfg(windows)]
    use std::time::UNIX_EPOCH;

    use dashboard_config::startup_asset::{MAX_ASSET_BYTES, VERSION as STARTUP_ASSET_VERSION};
    extern crate alloc;
    use dashboard_build_profiles::{ClockSelection, CustomClock, ProfileId, Voltage, catalogue, resolve};
    use dashboard_configurator::build_flash::*;
    use dashboard_configurator::editor::{ActionBlock, Editor, PointerTarget};
    #[cfg(windows)]
    use dashboard_helper_protocol::{Mode, Optimization};

    use super::support::{Checked as _, check, check_eq};

    #[test]
    /// Every named profile uses shared actual divisors and Expert gating; unknown names preserve the previous
    /// selection.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn defaults_and_all_named_profiles_use_the_shared_resolver() -> Result<(), String> {
        let mut selection = BuildSelection::default();
        let stock = selection.normalized().checked()?;
        check_eq!(stock.clock.actual_cpu_hz, 150_000_000);
        check_eq!(stock.clock.actual_spi_hz, 37_500_000);
        check_eq!(stock.clock.cpsdvsr, 2);
        check_eq!(stock.clock.scr, 1);
        for profile in catalogue() {
            selection.options.expert = false;
            selection.select(profile.feature).checked()?;
            check_eq!(selection.normalized().is_err(), profile.requires_expert);
            selection.options.expert = true;
            let normalized = selection.normalized().checked()?;
            check_eq!(normalized.requested.clock, ClockSelection::named(profile.id));
            check_eq!(normalized.clock, resolve(ClockSelection::named(profile.id)).checked()?);
        }
        let previous = selection.selected_key();
        check_eq!(selection.select("$(bad)"), Err(BuildIssue::UnknownProfile));
        check_eq!(selection.selected_key(), previous);

        Ok(())
    }

    #[test]
    /// Expert clock profiles retain actual PLL/SPI values including legacy rounding; this is not electrical
    /// qualification.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn expert_gating_and_legacy_failure_settings_are_preserved() -> Result<(), String> {
        let mut selection = BuildSelection::default();
        selection.select("cpu280-spi70-1v30").checked()?;
        check_eq!(selection.normalized(), Err(BuildIssue::ExpertRequired));
        selection.options.expert = true;
        let working = selection.normalized().checked()?;
        check_eq!(working.clock.actual_cpu_hz, 280_000_000);
        check_eq!(working.clock.actual_spi_hz, 70_000_000);
        check_eq!(working.clock.voltage.millivolts(), 1300);
        selection.select("cpu290-spi72-1v30").checked()?;
        let failed = selection.normalized().checked()?;
        check_eq!(failed.clock.actual_cpu_hz, 290_400_000);
        check_eq!(failed.clock.actual_spi_hz, 48_400_000);
        check!(failed.clock.legacy_rounding);
        selection.options.expert = false;
        check_eq!(selection.normalized(), Err(BuildIssue::ExpertRequired));

        Ok(())
    }

    #[test]
    /// Strict decimal Hz parsing rejects signs/whitespace/overflow; shared PLL/divisor admission determines achievable
    /// SPI rates.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn custom_clocks_reject_invalid_text_overflow_and_unrepresentable_requests() -> Result<(), String> {
        let mut selection = BuildSelection::default();
        selection.select("custom").checked()?;
        selection.options.expert = true;
        for text in [
            "",
            "-1",
            "+150000000",
            " 150000000",
            "150000000 ",
            "1e8",
            "150.0",
            "\u{ff11}\u{ff12}",
            "4294967296",
            "1\n",
        ] {
            selection.cpu.set(text);
            check!(selection.normalized().is_err(), "accepted {text:?}");
        }
        selection.cpu.set("1500000000000000000000000000000000");
        check_eq!(selection.cpu.text().len(), CLOCK_TEXT_BYTES);
        check_eq!(selection.normalized(), Err(BuildIssue::TooLong("CPU frequency")));
        selection.cpu.set("150000001");
        check!(matches!(selection.normalized(), Err(BuildIssue::Clock(_))));
        selection.cpu.set("12000000");
        selection.spi.set("75000000");
        check!(matches!(selection.normalized(), Err(BuildIssue::Clock(_))));
        selection.cpu.set("280000000");
        selection.spi.set("69000000");
        let rounded = selection.normalized().checked()?;
        check_eq!(rounded.clock.actual_spi_hz, 46_666_666);
        selection.spi.set("70000000");
        check_eq!(selection.normalized().checked()?.clock.actual_spi_hz, 70_000_000);

        Ok(())
    }

    #[test]
    /// Oversized custom clock input remains invalid across named-profile switching until explicitly replaced.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn overlong_browser_input_stays_invalid_until_replaced() -> Result<(), String> {
        let mut selection = BuildSelection::default();
        selection.select("custom").checked()?;
        selection.options.expert = true;
        selection.cpu.reject_oversize();
        check!(matches!(selection.normalized(), Err(BuildIssue::TooLong(_))));
        selection.select("cpu150-spi15-1v10").checked()?;
        check!(selection.normalized().is_ok());
        selection.select("custom").checked()?;
        check!(selection.normalized().is_err());
        selection.cpu.set("150000000");
        check!(selection.normalized().is_ok());
        selection.cpu.set(&"\u{e9}".repeat(1000));
        check_eq!(selection.cpu.text().len(), 32);
        check!(matches!(selection.normalized(), Err(BuildIssue::TooLong(_))));

        Ok(())
    }

    #[test]
    /// Payload-only transfer estimates use exact divisors and reject malformed clocks; no scanout/FPS evidence is
    /// produced.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn full_frame_estimate_uses_exact_dividers_not_truncated_spi_hz() -> Result<(), String> {
        let clock = resolve(ClockSelection::named(ProfileId::Cpu280Spi70)).checked()?;
        check_eq!(
            transfer_estimate(&clock),
            Some(TransferEstimate {
                divisor: 4,
                payload_us: 17_555,
                payloads_per_second_milli: 56_966,
            })
        );
        let custom_clock = resolve(ClockSelection::custom(CustomClock {
            cpu_hz: 280_000_000,
            spi_max_hz: 69_000_000,
            voltage: Voltage::V1_10,
        }))
        .checked()?;
        check_eq!(transfer_estimate(&custom_clock).checked()?.payload_us, 26_332);
        let mut malformed = custom_clock;
        malformed.actual_cpu_hz = 0;
        check!(transfer_estimate(&malformed).is_none());
        malformed.actual_cpu_hz = 280_000_000;
        malformed.cpsdvsr = 3;
        check!(transfer_estimate(&malformed).is_none());

        Ok(())
    }

    #[test]
    /// Recipe capture matches accepted binary bytes and denies an active pointer until cancellation.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn recipe_captures_only_a_ready_accepted_configuration() -> Result<(), String> {
        let selection = BuildSelection::default();
        let mut editor = Editor::try_default().checked()?;
        let recipe = selection.prepare(&editor).checked()?;
        check_eq!(recipe.config_bytes(), editor.export_binary().checked()?);
        let pointer = editor.begin_pointer(1, PointerTarget::Widget(1)).checked()?;
        check!(matches!(
            selection.prepare(&editor),
            Err(BuildIssue::Editor(ActionBlock::PointerActive))
        ));
        editor.cancel_pointer(pointer).checked()?;
        check!(selection.prepare(&editor).is_ok());
        Ok(())
    }

    #[test]
    /// Startup profile bytes are frozen after shared validation; durations over ten seconds fail.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn recipe_carries_validated_startup_pixels_settings() -> Result<(), String> {
        use dashboard_config::startup::{StartupProfile, StartupTheme};
        let profile = StartupProfile {
            theme: StartupTheme::Turbo,
            duration_ms: 10_000,
            ..StartupProfile::default()
        };
        let recipe = BuildSelection::default()
            .prepare(&Editor::try_default().checked()?)
            .checked()?
            .with_startup(profile)
            .checked()?;
        check_eq!(recipe.startup_bytes(), &profile.encode().checked()?);
        let invalid = StartupProfile {
            duration_ms: 10_001,
            ..profile
        };
        check!(matches!(
            BuildSelection::default()
                .prepare(&Editor::try_default().checked()?)
                .checked()?
                .with_startup(invalid),
            Err(BuildIssue::Startup)
        ));
        Ok(())
    }

    #[cfg(windows)]
    /// Install a recording build wrapper in the temporary checkout at `dir`.
    /// Reject ambient startup selectors and read the actual files from explicit paths.
    ///
    /// See [`powershell_recipe_preserves_configuration_flags_and_failure_boundaries`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/build_flash.rs).
    ///
    /// # Errors
    /// Return the file creation or write error.
    fn write_recorder(dir: &Path) -> Result<(), String> {
        fs::write(
            dir.join("firmware/scripts/Build-Dashboard.ps1"),
            "
param([string]$Name,[string]$Config,[string]$Mode,[string]$Profile,[string]$CpuHz,[string]$SpiHz,[string]$VselMv,\
             [string]$Optimization,[bool]$FrameTrace,[bool]$TeTrace,[switch]$SerialDisplay,[switch]$FullOutline,\
             [switch]$FullFrame,[switch]$Expert,[string]$StartupProfile,[string]$StartupAsset)
if ((Test-Path Env:DASHBOARD_STARTUP_PROFILE) -or (Test-Path Env:DASHBOARD_STARTUP_ASSET)) {
    throw 'The Rust builder rejects ambient startup inputs'
}
if (-not [IO.Path]::IsPathFullyQualified($StartupProfile)) { throw 'Expected an explicit startup profile' }
if ($PSBoundParameters.ContainsKey('StartupAsset') -and -not [IO.Path]::IsPathFullyQualified($StartupAsset)) {
    throw 'Expected an absolute artwork path or no asset argument'
}
$data = @{ Name=$Name; Hex=[Convert]::ToHexString([IO.File]::ReadAllBytes($Config)); Mode=$Mode; Profile=$Profile; \
             CpuHz=$CpuHz; SpiHz=$SpiHz; VselMv=$VselMv; Optimization=$Optimization; FrameTrace=$FrameTrace; \
             TeTrace=$TeTrace; SerialDisplay=$SerialDisplay.IsPresent; FullOutline=$FullOutline.IsPresent; \
             FullFrame=$FullFrame.IsPresent; Expert=$Expert.IsPresent; Toolchain=$env:RUSTUP_TOOLCHAIN; \
             StartupHex=[Convert]::ToHexString([IO.File]::ReadAllBytes($StartupProfile)); AssetHex=if ($StartupAsset) \
             {[Convert]::ToHexString([IO.File]::ReadAllBytes($StartupAsset))} else { $null } }
$data | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $PSScriptRoot '../../observed.json')
",
        )
        .checked()
    }

    // Executes the exported recipe against a boundary fixture, without Cargo/USB.
    // The fixture records the real script's bytes/options; it does not emulate its logic.
    #[cfg(windows)]
    #[test]
    /// Runs exported PowerShell against a temporary recording build-script boundary.
    ///
    /// Checks explicit startup paths, exact bytes and options, environment restoration,
    /// duplicate-name and toolchain rejection and failure propagation. Requires pwsh.
    /// The fixture never invokes Cargo or accesses a device.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn powershell_recipe_preserves_configuration_flags_and_failure_boundaries() -> Result<(), String> {
        use std::process::Command;
        let dir = temp_dir().join(format!(
            "studio-recipe-{}-{}",
            process_id(),
            SystemTime::now().duration_since(UNIX_EPOCH).checked()?.as_nanos()
        ));
        fs::create_dir_all(dir.join("firmware/scripts")).checked()?;
        let _cleanup = Cleanup(dir.clone());
        let toolchain = format!("[toolchain]\nchannel = \"{}\"\n", repository_toolchain().checked()?);
        fs::write(dir.join("rust-toolchain.toml"), &toolchain).checked()?;
        fs::write(dir.join("firmware/rust-toolchain.toml"), &toolchain).checked()?;
        write_recorder(&dir)?;
        let selection = custom_selection()?;
        let mut editor = Editor::try_default().checked()?;
        let art = artwork()?;
        check_eq!(
            editor.set_artwork_if_current(editor.stamp(), Arc::clone(&art)),
            Ok(editor.revision())
        );
        let recipe = selection.prepare(&editor).checked()?;
        let script = dir.join("recipe.ps1");
        fs::write(&script, recipe.powershell()).checked()?;
        let harness = dir.join("harness.ps1");
        fs::write(
            &harness,
            "
param([string]$Recipe,[string]$Repository,[string]$Name)
$ErrorActionPreference='Stop'
$env:RUSTUP_TOOLCHAIN='prior-toolchain'
$env:DASHBOARD_STARTUP_PROFILE='prior-profile'
$env:DASHBOARD_STARTUP_ASSET='prior-asset'
try { & $Recipe -Repository $Repository -Name $Name }
finally {
    @{ Toolchain=$env:RUSTUP_TOOLCHAIN; Startup=$env:DASHBOARD_STARTUP_PROFILE; Asset=$env:DASHBOARD_STARTUP_ASSET } | \
             ConvertTo-Json | Set-Content -LiteralPath (Join-Path $Repository 'restored.json')
}
",
        )
        .checked()?;
        let run = |name: &str| {
            Command::new("pwsh")
                .args(["-NoProfile", "-NonInteractive", "-File"])
                .arg(&harness)
                .arg("-Recipe")
                .arg(&script)
                .arg("-Repository")
                .arg(&dir)
                .arg("-Name")
                .arg(name)
                .output()
                .checked()
        };
        let result = run("test-capture")?;
        check!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
        check_capture(&dir, &recipe, &art)?;
        check!(
            !run("test-capture")?.status.success(),
            "duplicate name overwrote a prior configuration"
        );
        fs::write(dir.join("rust-toolchain.toml"), "channel = \"changed-toolchain\"\n").checked()?;
        check!(!run("changed")?.status.success());
        check!(!dir.join("target/studio-exports/changed.eav").exists());
        fs::write(dir.join("rust-toolchain.toml"), &toolchain).checked()?;
        let procedural = selection.prepare(&Editor::try_default().checked()?).checked()?;
        fs::write(&script, procedural.powershell()).checked()?;
        check!(run("procedural")?.status.success());
        let procedural_observed: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.join("observed.json")).checked()?).checked()?;
        check!(procedural_observed.get("AssetHex").checked()?.is_null());
        check_eq!(
            procedural_observed.get("StartupHex").checked()?.as_str().checked()?,
            hex_bytes(procedural.startup_bytes()).to_ascii_uppercase()
        );
        check!(!dir.join("target/studio-exports/procedural.easa").exists());
        fs::write(
            dir.join("firmware/scripts/Build-Dashboard.ps1"),
            "throw 'fixture build failed'\n",
        )
        .checked()?;
        let failed = run("failed")?;
        check!(!failed.status.success());
        let restored_after_error: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.join("restored.json")).checked()?).checked()?;
        check_eq!(*restored_after_error.get("Toolchain").checked()?, "prior-toolchain");
        check_eq!(*restored_after_error.get("Startup").checked()?, "prior-profile");
        check_eq!(*restored_after_error.get("Asset").checked()?, "prior-asset");
        check!(!String::from_utf8_lossy(&failed.stdout).contains("Build wrapper completed"));
        Ok(())
    }

    #[test]
    /// A prepared recipe retains accepted startup settings even after editor undo.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn recipe_snapshots_accepted_startup_instead_of_defaults() -> Result<(), String> {
        use dashboard_config::startup::{StartupProfile, StartupTheme};
        let mut editor = Editor::try_default().checked()?;
        let profile = StartupProfile {
            theme: StartupTheme::Turbo,
            duration_ms: 1234,
            ..StartupProfile::default()
        };
        check_eq!(editor.set_startup_profile(profile), Ok(editor.revision()));
        let recipe = BuildSelection::default().prepare(&editor).checked()?;
        check_eq!(recipe.startup_bytes(), &profile.encode().checked()?);
        check_eq!(editor.undo(), Ok(editor.revision()));
        check_eq!(recipe.startup_bytes(), &profile.encode().checked()?);
        Ok(())
    }

    use alloc::sync::Arc;

    use dashboard_config_tools::hex_bytes;
    use dashboard_config_tools::project::*;
    /// Returns a valid red landscape RLE asset with synthetic PNG-signature original identity;
    /// source is not a decodable PNG. Fixture CRC/recipe admission failures return errors.
    ///
    /// Only converted bytes reach the exported script. See
    /// [`recipe_freezes_converted_asset_and_never_embeds_original`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/build_flash.rs).
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn artwork() -> Result<Arc<Artwork>, String> {
        use dashboard_config::startup_asset::{MAGIC, asset_crc32, crc32};
        let mut asset = vec![0; 52];
        asset.get_mut(..8).checked()?.copy_from_slice(MAGIC);
        asset
            .get_mut(8..10)
            .checked()?
            .copy_from_slice(&STARTUP_ASSET_VERSION.to_le_bytes());
        asset.get_mut(10..12).checked()?.copy_from_slice(&32_u16.to_le_bytes());
        asset.get_mut(16..18).checked()?.copy_from_slice(&320_u16.to_le_bytes());
        asset.get_mut(18..20).checked()?.copy_from_slice(&240_u16.to_le_bytes());
        asset.get_mut(20..22).checked()?.copy_from_slice(&1_u16.to_le_bytes());
        asset.get_mut(24..28).checked()?.copy_from_slice(&100_u32.to_le_bytes());
        asset.get_mut(32..36).checked()?.copy_from_slice(&100_u32.to_le_bytes());
        asset.get_mut(36..40).checked()?.copy_from_slice(&52_u32.to_le_bytes());
        let mut payload = Vec::new();
        for _ in 0_i32..240_i32 {
            payload.extend_from_slice(&0x813F_u16.to_le_bytes());
            payload.extend_from_slice(&[0xF8, 0]);
        }
        asset
            .get_mut(40..44)
            .checked()?
            .copy_from_slice(&(u32::try_from(payload.len()).checked()?).to_le_bytes());
        asset
            .get_mut(44..48)
            .checked()?
            .copy_from_slice(&crc32(&payload).to_le_bytes());
        *asset.get_mut(48).checked()? = 1;
        asset.extend(payload);
        let len = u32::try_from(asset.len()).checked()?;
        asset.get_mut(12..16).checked()?.copy_from_slice(&len.to_le_bytes());
        let crc = asset_crc32(&asset).checked()?;
        asset.get_mut(28..32).checked()?.copy_from_slice(&crc.to_le_bytes());
        let source: Arc<[u8]> = Arc::from(&b"\x89PNG\r\n\x1a\nsynthetic-original"[..]);
        let recipe = Recipe {
            geometry: dashboard_config::Geometry::Landscape,
            version: 2,
            converter: CONVERTER.into(),
            label: "Example".into(),
            source_kind: SourceKind::Png,
            source_sha256: digest(&source),
            source_length: u32::try_from(source.len()).checked()?,
            original_included: true,
            asset_sha256: digest(&asset),
            fit: Fit::Contain,
            matte_rgb: [0; 3],
            sample_fps: 20,
            trim_start_ms: 0,
            trim_end_ms: 100,
            sheet: None,
            gif_background: GifBackground::Logical,
        };
        Ok(Arc::new(Artwork::new(asset.into(), recipe, Some(source)).checked()?))
    }

    #[test]
    /// Build recipes freeze converted pixels and all digests while excluding original bytes, even after editor undo.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn recipe_freezes_converted_asset_and_never_embeds_original() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        let art = artwork()?;
        check_eq!(
            editor.set_artwork_if_current(editor.stamp(), Arc::clone(&art)),
            Ok(editor.revision())
        );
        let recipe = BuildSelection::default().prepare(&editor).checked()?;
        check_eq!(recipe.artwork_bytes(), Some(art.converted()));
        check_eq!(recipe.artwork_sha256(), Some(digest(art.converted())));
        check_eq!(recipe.startup_sha256(), digest(recipe.startup_bytes()));
        check_eq!(recipe.config_sha256(), digest(recipe.config_bytes()));
        let original_hex = hex_bytes(art.original().checked()?);
        let script = recipe.powershell();
        check!(!script.contains(&original_hex));
        check!(!script.contains("@@"));
        check!(script.contains("StartupProfile = $startupPath"));
        check!(script.contains("$buildOptions.StartupAsset = $assetPath"));
        for (digest, limit) in [
            (recipe.config_sha256(), dashboard_config::MAX_FILE_BYTES),
            (recipe.artwork_sha256().checked()?, MAX_ASSET_BYTES),
        ] {
            check!(script.contains(&format!(" {limit} '{}'", hex_bytes(&digest))));
        }
        check_eq!(editor.undo(), Ok(editor.revision()));
        check_eq!(recipe.artwork_bytes(), Some(art.converted()));
        check!(
            BuildSelection::default()
                .prepare(&editor)
                .checked()?
                .artwork_bytes()
                .is_none()
        );
        Ok(())
    }

    #[cfg(windows)]
    /// Removes only the unique temporary recipe fixture directory on scope exit.
    struct Cleanup(
        /// Owned temporary repository root created by this test.
        PathBuf,
    );
    #[cfg(windows)]
    impl Drop for Cleanup {
        /// Remove the fixture tree. Report unexpected cleanup failures without
        /// panicking a second time during unwinding.
        ///
        /// Both successful and rejected exports share this temporary checkout. See
        /// [`powershell_recipe_preserves_configuration_flags_and_failure_boundaries`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/build_flash.rs).
        fn drop(&mut self) {
            if let Err(error) = fs::remove_dir_all(&self.0) {
                assert!(
                    panicking() || error.kind() == ErrorKind::NotFound,
                    "fixture cleanup: {error}"
                );
            }
        }
    }
    #[cfg(windows)]
    /// Prepare a vehicle selection with custom clocks and non-default flags.
    ///
    /// Verify the actual wrapper receives every clock and flag in
    /// [`powershell_recipe_preserves_configuration_flags_and_failure_boundaries`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/build_flash.rs).
    ///
    /// # Errors
    /// Returns a rejected clock selection.
    fn custom_selection() -> Result<BuildSelection, String> {
        let mut selection = BuildSelection::default();
        selection.options.mode = Mode::Vehicle;
        selection.options.optimization = Optimization::SizeS;
        selection.options.simple_outline = false.into();
        selection.options.serial_display = true.into();
        selection.options.full_frame = true.into();
        selection.options.frame_trace = false;
        selection.options.te_trace = false;
        selection.options.expert = true;
        selection.select("custom").checked()?;
        selection.cpu.set("280000000");
        selection.spi.set("70000000");
        selection.voltage = Voltage::V1_30;
        Ok(selection)
    }
    #[cfg(windows)]
    /// Compare the exported bytes and environment in `dir` against `recipe` and `art`.
    ///
    /// Record the assets at the PowerShell boundary before checking restoration. See
    /// [`powershell_recipe_preserves_configuration_flags_and_failure_boundaries`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/build_flash.rs).
    ///
    /// # Errors
    /// Returns I/O, JSON, toolchain, flag or byte mismatches.
    fn check_capture(
        dir: &Path,
        recipe: &BuildRecipe,
        art: &Artwork,
    ) -> Result<(), String> {
        let observed: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.join("observed.json")).checked()?).checked()?;
        check_eq!(
            fs::read(dir.join("target/studio-exports/test-capture.easa")).checked()?,
            art.converted()
        );
        check_eq!(
            observed.get("StartupHex").checked()?.as_str().checked()?,
            hex_bytes(recipe.startup_bytes()).to_ascii_uppercase()
        );
        check_eq!(
            observed.get("AssetHex").checked()?.as_str().checked()?,
            hex_bytes(art.converted()).to_ascii_uppercase()
        );
        let restored: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.join("restored.json")).checked()?).checked()?;
        check_eq!(*restored.get("Toolchain").checked()?, "prior-toolchain");
        check_eq!(*restored.get("Startup").checked()?, "prior-profile");
        check_eq!(*restored.get("Asset").checked()?, "prior-asset");
        check_eq!(*observed.get("Mode").checked()?, "Vehicle");
        check_eq!(*observed.get("Profile").checked()?, "");
        check_eq!(*observed.get("CpuHz").checked()?, "280000000");
        check_eq!(*observed.get("SpiHz").checked()?, "70000000");
        check_eq!(*observed.get("VselMv").checked()?, "1300");
        check_eq!(*observed.get("Optimization").checked()?, "s");
        check_eq!(*observed.get("FrameTrace").checked()?, false);
        check_eq!(*observed.get("TeTrace").checked()?, false);
        check_eq!(*observed.get("SerialDisplay").checked()?, true);
        check_eq!(*observed.get("FullOutline").checked()?, true);
        check_eq!(*observed.get("FullFrame").checked()?, true);
        check_eq!(*observed.get("Expert").checked()?, true);
        check_eq!(*observed.get("Toolchain").checked()?, repository_toolchain().checked()?);
        check_eq!(
            fs::read(dir.join("target/studio-exports/test-capture.easp")).checked()?,
            recipe.startup_bytes()
        );
        check_eq!(
            fs::read(dir.join("target/studio-exports/test-capture.eav")).checked()?,
            recipe.config_bytes()
        );
        Ok(())
    }
}
