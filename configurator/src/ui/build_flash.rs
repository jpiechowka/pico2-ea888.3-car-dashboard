//! Persistent profile choices; recipe export captures accepted state at click time.
use dashboard_build_profiles::{ProfileKind, ResolvedClock, UserObservation, Voltage};
use dashboard_configurator::build_flash::{
    BuildIssue,
    BuildSelection,
    repository_toolchain,
    selected_profile,
    transfer_estimate,
};
use dashboard_configurator::events::Severity;
use dashboard_helper_protocol::{BuildOptions, Mode, Optimization};
use num_traits::ToPrimitive as _;

use super::{
    AriaAttributes as _,
    Category,
    ClassAttribute as _,
    CollectView as _,
    ElementChild as _,
    GlobalAttributes as _,
    IntoView,
    Notice,
    OnAttribute as _,
    PropAttribute as _,
    Ui,
    Update as _,
    With as _,
    WithUntracked as _,
    component,
    event_target,
    event_target_checked,
    event_target_value,
    helper,
    io,
    view,
};

/// Invalidates `ui`'s helper option-bound state before applying `change` to build
/// selection. Raw invalid custom values stay inspectable until normalization succeeds.
fn edit(
    ui: &Ui,
    change: impl FnOnce(&mut BuildSelection),
) {
    helper::options_changed(ui);
    ui.build.update(change);
}
/// Returns `hz` in MHz with three decimal places; input is an integer frequency in hertz.
fn mhz(hz: u32) -> String { format!("{:.3} MHz", f64::from(hz) / 1_000_000.) }
/// Returns the first build-recipe blocking message from `ui`'s editor readiness or
/// option normalization, or `None` when local recipe preparation may proceed.
fn issue(ui: &Ui) -> Option<String> {
    if ui.project_store.restoring() {
        return Some("Wait for browser storage to finish restoring your project.".into());
    }
    if let Some(block) = ui.editor.with(|editor| editor.action_readiness().block) {
        return Some(BuildIssue::Editor(block).message());
    }
    ui.build
        .with(|selection| selection.normalized().err().map(BuildIssue::message))
}
/// Captures `ui`'s current accepted project and normalized options, then requests a browser download of its
/// PowerShell build recipe.
///
/// Admission/download errors emit bounded events; this neither runs the script nor builds or flashes a
/// device.
fn export_recipe(ui: &Ui) {
    if !ui.project_store.ready() {
        return;
    }
    let prepared = ui
        .build
        .with_untracked(|selection| ui.editor.with_untracked(|editor| selection.prepare(editor)));
    match prepared {
        Ok(recipe) => {
            let script = recipe.powershell();
            if io::download(
                ui,
                io::Download::Recipe,
                "Build-StudioDashboard.ps1",
                "text/plain;charset=utf-8",
                script.as_bytes(),
            )
            .is_ok()
            {
                ui.notice
                    .success("Build recipe download started. Run it locally to build.".into());
                ui.event(&Notice::info(
                    Category::HostTools,
                    "build.recipe_exported",
                    None,
                    format!(
                        "Build recipe downloaded with {} bytes of accepted configuration; run it locally to build.",
                        recipe.config_bytes().len()
                    ),
                ));
            } else {
                ui.notice
                    .error("Recipe download failed. Check browser permissions.".into());
                ui.event(&Notice {
                    severity: Severity::Error,
                    ..Notice::info(
                        Category::HostTools,
                        "build.recipe_failed",
                        None,
                        "The browser could not download the recipe. Try again.",
                    )
                });
            }
        }
        Err(failure) => {
            ui.notice.error(failure.message());
            ui.event(&Notice {
                severity: Severity::Warn,
                ..Notice::info(Category::HostTools, "build.recipe_blocked", None, failure.message())
            });
        }
    }
}
/// Returns shared-catalogue observation guidance for `selection`, or custom-clock validation
/// limits when no catalogue profile is selected; observations do not establish safety.
fn profile_note(selection: &BuildSelection) -> &'static str {
    let Some(profile) = selected_profile(selection) else {
        return "Custom clocks use the firmware's exact PLL and SPI checks. Validation does not establish hardware \
                stability.";
    };
    match (profile.observation, profile.kind) {
        (Some(UserObservation::Working), _) => {
            "Reported working on this owner's device. Stability and display timing are not qualified for other boards."
        }
        (Some(UserObservation::Failed), _) => {
            "Reported failed on this owner's device. Retained for reproducibility; resolves to 290.4 MHz CPU and 48.4 \
             MHz SPI."
        }
        (_, ProfileKind::Candidate) => {
            "Bus-efficiency candidate: a lower CPU clock can still produce faster SPI through a different divisor. \
             Hardware validation is pending."
        }
        (_, ProfileKind::TimingReference) => {
            "Display timing reference for comparison. Build success does not verify wiring, signal quality or board \
             stability."
        }
        (_, ProfileKind::Default) => {
            "Stock CPU. SPI rounds down to a supported rate: 62.5 MHz requested becomes 37.5 MHz actual."
        }
        _ => "Experimental profile. Hardware stability and display timing remain unverified.",
    }
}

/// Private `BuildFlash` builder and its mount call.
// CLIPPY-LOCAL V189 — BuildFlash has both inherent and Leptos trait builder methods.
#[expect(
    clippy::same_name_method,
    reason = "BuildFlash has both inherent and Leptos trait builder methods"
)]
// CLIPPY-LOCAL V190 — TypedBuilder emits an uninhabited missing-prop marker for BuildFlash.
#[expect(
    clippy::empty_enums,
    reason = "TypedBuilder emits an uninhabited missing-prop marker for BuildFlash"
)]
// CLIPPY-LOCAL V191 — Leptos rebinds the BuildFlash props while unpacking the generated builder.
#[expect(
    clippy::shadow_reuse,
    reason = "Leptos rebinds the BuildFlash props while unpacking the generated builder"
)]
mod build_flash_view {
    use super::*;
    /// Returns `ui`'s build selection, normalization diagnostics, recipe export and helper
    /// controls. Build/flash callbacks recheck accepted-project and device authority;
    /// displaying this workspace starts no build, USB inspection or flash operation.
    #[component]
    fn BuildFlash(
        /// Shared build selection, accepted project and helper authorization state.
        ui: Ui
    ) -> impl IntoView {
        // CLIPPY-LOCAL V186 — ClockFacts has both inherent and Leptos trait builder methods.
        #[expect(
            clippy::same_name_method,
            reason = "ClockFacts has both inherent and Leptos trait builder methods"
        )]
        // CLIPPY-LOCAL V187 — TypedBuilder emits an uninhabited missing-prop marker for ClockFacts.
        #[expect(
            clippy::empty_enums,
            reason = "TypedBuilder emits an uninhabited missing-prop marker for ClockFacts"
        )]
        // CLIPPY-LOCAL V188 — Leptos rebinds the ClockFacts props while unpacking the generated builder.
        #[expect(
            clippy::shadow_reuse,
            reason = "Leptos rebinds the ClockFacts props while unpacking the generated builder"
        )]
        {
            /// Returns normalized `clock` frequencies/divisors, voltage setpoint and ideal
            /// RGB565 payload estimates. Labels distinguish requested/actual rates and keep
            /// payload ceilings separate from rendering, scanout and measured FPS.
            #[component]
            fn ClockFacts(
                /// Normalized requested/actual clocks, divisors and voltage setpoint; no measured timing data.
                clock: ResolvedClock
            ) -> impl IntoView {
                let estimate = transfer_estimate(&clock).and_then(|transfer| {
                    Some((
                        transfer.payload_us.to_f64()? / 1_000.0_f64,
                        transfer.payloads_per_second_milli.to_f64()? / 1_000.0_f64,
                    ))
                });
                let voltage = clock.voltage.millivolts();
                // CLIPPY-LOCAL V009 — The view macro qualifies its generated HTML paths.
                #[expect(
                    clippy::absolute_paths,
                    reason = "Leptos emits absolute element constructors for ClockFacts (16 tags)"
                )]
                {
                    view! {
                            <div class="build-clock-grid">
                                <div><span>"CPU · actual"</span><strong>{mhz(clock.actual_cpu_hz)}</strong><small>{format!("Requested {}",mhz(clock.requested_cpu_hz))}</small></div>
                                <div><span>"DISPLAY SPI · actual"</span><strong>{mhz(clock.actual_spi_hz)}</strong><small>{format!("Requested maximum {}",mhz(clock.requested_spi_hz))}</small></div>
                                <div><span>"CORE VOLTAGE · selected"</span><strong>{format!("{:.2} V",f64::from(voltage)/1000.)}</strong><small>"Setpoint, not a measurement"</small></div>
                            </div>
                            <div class="build-caution" hidden=voltage<=1200><strong>"Above the RP2350 voltage rating"</strong><p>"1.25 V and 1.30 V exceed the documented 1.21 V absolute maximum. Expert mode permits these profiles; it does not make them safe."</p></div>
                            {estimate.map(|(payload_ms, payload_rate)|{
                    // CLIPPY-LOCAL V010 — The view macro qualifies its generated HTML paths.
                    #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for ClockFacts (5 tags)")]
                    { view!{<div class="build-throughput"><div><span>"Full RGB565 payload"</span><strong>{format!("{payload_ms:.2} ms")}</strong></div><div><span>"Payload-only ceiling"</span><strong>{format!("{payload_rate:.2} / s")}</strong></div><p>"Ideal transfer of 153,600 bytes. Rendering, commands, synchronization and scanout are excluded. This is not measured FPS; partial updates have different costs."</p></div>} }
                    })}
                            <details class="build-disclosure"><summary>"Clock divisors and neighboring rates"</summary><p>{format!("SPI = CPU / ({} × ({} + 1)). A lower request can cross a divider boundary and sharply reduce the actual rate.",clock.cpsdvsr,clock.scr)}</p>
                                <dl><dt>"At or below request"</dt><dd>{clock.spi_neighbors.below_or_equal.map_or_else(||"Unavailable".into(),|frequency|mhz(frequency.actual_hz))}</dd><dt>"Next faster rate"</dt><dd>{clock.spi_neighbors.above.map_or_else(||"None within supported range".into(),|frequency|format!("{} (request at least {} Hz)",mhz(frequency.actual_hz),frequency.request_hz))}</dd><dt>"PLL"</dt><dd>{format!("{:?}",clock.pll)}</dd></dl>
                                <p>"132/66 and 140/70 use CPU ÷ 2 for SPI; 280/70 uses CPU ÷ 4. Equal bus rates do not imply equal rendering performance."</p>
                                <a href="https://datasheets.raspberrypi.com/rp2350/rp2350-datasheet.pdf" target="_blank" rel="noopener noreferrer">"RP2350 clock and electrical reference ↗"</a>
                            </details>
                        }
                }
            }

            // CLIPPY-LOCAL V183 — BuildToggle has both inherent and Leptos trait builder methods.
            #[expect(
                clippy::same_name_method,
                reason = "BuildToggle has both inherent and Leptos trait builder methods"
            )]
            // CLIPPY-LOCAL V184 — TypedBuilder emits an uninhabited missing-prop marker for BuildToggle.
            #[expect(
                clippy::empty_enums,
                reason = "TypedBuilder emits an uninhabited missing-prop marker for BuildToggle"
            )]
            // CLIPPY-LOCAL V185 — Leptos rebinds the BuildToggle props while unpacking the generated builder.
            #[expect(
                clippy::shadow_reuse,
                reason = "Leptos rebinds the BuildToggle props while unpacking the generated builder"
            )]
            {
                /// Returns a build-option checkbox in `ui` with visible `label` and explanatory `help`.
                /// `read` projects the current option; `write` mutates it after helper authority invalidation.
                #[component]
                fn BuildToggle(
                    /// Shared build selection, accepted project and helper authorization state.
                    ui: Ui,
                    /// Visible option label.
                    label: &'static str,
                    /// Explanation of the option's build/runtime effect.
                    help: &'static str,
                    /// Pure projection of the current option value.
                    read: fn(&BuildOptions) -> bool,
                    /// Mutation of the selected option using the requested boolean.
                    write: fn(&mut BuildOptions, bool),
                ) -> impl IntoView {
                    // CLIPPY-LOCAL V008 — The view macro qualifies its generated HTML paths.
                    #[expect(
                        clippy::absolute_paths,
                        reason = "Leptos emits absolute element constructors for BuildToggle (5 tags)"
                    )]
                    {
                        view! { <label class="build-toggle"><input type="checkbox" prop:checked=move ||ui.build.with(|selection|read(&selection.options)) on:change=move |event|{let checked=event_target_checked(&event);edit(&ui,|selection|write(&mut selection.options,checked));}/><span><strong>{label}</strong><small>{help}</small></span></label> }
                    }
                }

                // CLIPPY-LOCAL V011 — The view macro qualifies its generated HTML paths.
                #[expect(
                    clippy::absolute_paths,
                    reason = "Leptos emits absolute element constructors for BuildFlash (29 tags)"
                )]
                {
                    view! {
                            <div class="build-studio">
                                <div class="section-heading"><div><p class="eyebrow">"YOUR PICO 2 W"</p><h1>"Build & Flash"</h1></div><span class="chip">"LOCAL BUILD"</span></div>
                                <p class="build-intro">"Choose your firmware and clock profile, build the accepted project, then inspect a connected Pico 2 W and flash the matching firmware. A downloadable PowerShell recipe is also available."</p>
                                {helper::panel(&ui)}
                                <section class="build-card" aria-labelledby="build-profile-title"><div class="build-section-title"><span>"01"</span><h2 id="build-profile-title">"Firmware & profile"</h2></div>
                                    <label class="build-field">"Firmware mode"<select prop:value=move ||ui.build.with(|selection|match selection.options.mode{Mode::Demo=>"demo",Mode::Vehicle=>"vehicle"}) on:change=move |event|{
                                        let proposed_mode=match event_target_value(&event).as_str(){"demo"=>Some(Mode::Demo),"vehicle"=>Some(Mode::Vehicle),_=>None};if let Some(mode)=proposed_mode{edit(&ui,|selection|selection.options.mode=mode);}
                                    }><option value="demo">"Demo · synthetic engine values"</option><option value="vehicle">"BLE prototype · wireless adapter"</option></select><small>"Both use the same layout and renderer. Configure the peer under Device → Bluetooth connection. Real MC+/CX profiles initialize and identify the adapter only; exact ECU polling remains unqualified. TestPeer uses synthetic data on a separate service."</small></label>
                                    <label class="build-field">"Clock profile"<select prop:value=move ||ui.build.with(BuildSelection::selected_key) on:change=move |event|{let key=event_target_value(&event);edit(&ui,|selection|{if let Err(issue)=selection.select(&key){ui.notice.set(issue.message());}});}>{dashboard_build_profiles::catalogue().iter().map(|current_profile|{
                    // CLIPPY-LOCAL V012 — The view macro qualifies its generated HTML paths.
                    #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for BuildFlash (1 tag)")]
                    { view!{<option value=current_profile.feature>{current_profile.label}</option>} }
                    }).collect_view()}<option value="custom">"Custom · exact frequencies and voltage"</option></select></label>
                                    <p class="build-note">{move ||ui.build.with(profile_note)}</p>
                                    <div class="build-custom" hidden=move ||!ui.build.with(|selection|selection.custom)>
                                        <label class="build-field">"CPU frequency \u{b7} Hz"<input inputmode="numeric" autocomplete="off" spellcheck="false" prop:value=move ||ui.build.with(|selection|selection.cpu.text().to_owned()) on:input=move |event|{
                                            let input=event_target::<web_sys::HtmlInputElement>(&event);let text=io::bounded_input(&input,32);edit(&ui,|selection|match text{Some(current_text)=>selection.cpu.set(&current_text),None=>selection.cpu.reject_oversize()});
                                        }/><small>"12–300 MHz; requires an exact supported PLL solution."</small></label>
                                        <label class="build-field">"SPI maximum \u{b7} Hz"<input inputmode="numeric" autocomplete="off" spellcheck="false" prop:value=move ||ui.build.with(|selection|selection.spi.text().to_owned()) on:input=move |event|{
                                            let input=event_target::<web_sys::HtmlInputElement>(&event);let text=io::bounded_input(&input,32);edit(&ui,|selection|match text{Some(current_text)=>selection.spi.set(&current_text),None=>selection.spi.reject_oversize()});
                                        }/><small>"1–75 MHz; at most CPU ÷ 2. Actual rate may round down."</small></label>
                                        <label class="build-field">"Core voltage setpoint"<select prop:value=move ||ui.build.with(|selection|selection.voltage.millivolts().to_string()) on:change=move |event|{
                                            let candidate_voltage=match event_target_value(&event).as_str(){"1100"=>Some(Voltage::V1_10),"1150"=>Some(Voltage::V1_15),"1200"=>Some(Voltage::V1_20),"1250"=>Some(Voltage::V1_25),"1300"=>Some(Voltage::V1_30),_=>None};if let Some(voltage)=candidate_voltage{edit(&ui,|selection|selection.voltage=voltage);}
                                        }><option value="1100">"1.10 V"</option><option value="1150">"1.15 V"</option><option value="1200">"1.20 V"</option><option value="1250">"1.25 V · above rating"</option><option value="1300">"1.30 V · above rating"</option></select></label>
                                    </div>
                                    <BuildToggle ui label="Expert mode" help="Required for custom and experimental profiles. Off by default on each page load." read=|options|options.expert write=|options,checked|options.expert=checked/>
                                    <div class="build-error" role="status" hidden=move ||ui.build.with(|selection|selection.normalized().is_ok())>{move ||ui.build.with(|selection|selection.normalized().err().map_or_default(BuildIssue::message))}</div>
                                </section>
                                <section class="build-card" aria-labelledby="build-clocks-title"><div class="build-section-title"><span>"02"</span><h2 id="build-clocks-title">"Resolved hardware settings"</h2></div>
                                    {move ||ui.build.with(|selection|selection.normalized().ok().map(|normalized|view!{<ClockFacts clock=normalized.clock/>}))}<p hidden=move ||ui.build.with(|selection|selection.normalized().is_ok())>"Resolve the profile above to inspect its clock and transfer details."</p>
                                </section>
                                <section class="build-card" aria-labelledby="build-options-title"><div class="build-section-title"><span>"03"</span><h2 id="build-options-title">"Compiler & options"</h2></div>
                                    <dl class="build-toolchain"><dt>"Repository toolchain"</dt><dd><code>{repository_toolchain().unwrap_or("Unknown")}</code><small>"Expected by this Studio build. Run the local check to detect installed tools."</small></dd><dt>"Target"</dt><dd><code>"thumbv8m.main-none-eabihf"</code><small>"Pico 2 W / RP2350 · Cortex-M33 · hardware float"</small></dd></dl>
                                    <label class="build-field">"Optimization"<select prop:value=move ||ui.build.with(|selection|selection.options.optimization.cargo_value()) on:change=move |event|{
                                        let proposed_optimization=match event_target_value(&event).as_str(){"3"=>Some(Optimization::Speed3),"2"=>Some(Optimization::Speed2),"s"=>Some(Optimization::SizeS),"z"=>Some(Optimization::SizeZ),_=>None};if let Some(optimization)=proposed_optimization{edit(&ui,|selection|selection.options.optimization=optimization);}
                                    }><option value="3">"3 · favor speed (default)"</option><option value="2">"2 · balanced optimization"</option><option value="s">"s · favor size"</option><option value="z">"z · minimize size"</option></select><small>"Compare performance with the same final firmware workload."</small></label>
                                    <details class="build-disclosure"><summary>"Rendering and diagnostic options"</summary>
                                        <BuildToggle ui label="Simple outline" help="Use two shadow offsets instead of eight. Preview and the next simulator frame follow this choice." read=|options|bool::from(options.simple_outline) write=|options,enabled|options.simple_outline=enabled.into()/>
                                        <BuildToggle ui label="Serial display path" help="Diagnostic alternative to the pipelined display path." read=|options|bool::from(options.serial_display) write=|options,enabled|options.serial_display=enabled.into()/>
                                        <BuildToggle ui label="Full-frame transfer" help="Diagnostic mode: send all pixels instead of dirty regions." read=|options|bool::from(options.full_frame) write=|options,enabled|options.full_frame=enabled.into()/>
                                        <BuildToggle ui label="Frame timing trace" help="Include software frame timing diagnostics." read=|options|options.frame_trace write=|options,checked|options.frame_trace=checked/>
                                        <BuildToggle ui label="TE timing trace" help="Include display synchronization diagnostics." read=|options|options.te_trace write=|options,checked|options.te_trace=checked/>
                                    </details>
                                    <p class="build-note">{move ||ui.editor.with(|editor|format!("Accepted BLE configuration: {} · {:?}. Physical connection status is unavailable in Studio.",if editor.preview().config().ble.enabled{"enabled"}else{"disabled; radio remains idle"},editor.preview().config().ble.profile))}</p>
                                    <details class="build-disclosure"><summary>"Exact normalized build options"</summary><pre class="build-json">{move ||ui.build.with(|selection|match selection.normalized(){Ok(current_normalized)=>serde_json::to_string_pretty(&current_normalized).unwrap_or_else(|_|"Options unavailable".into()),Err(failure)=>failure.message()})}</pre></details>
                                </section>
                                <section class="build-card" aria-labelledby="build-run-title"><div class="build-section-title"><span>"04"</span><h2 id="build-run-title">"Build on this computer"</h2></div>
                                    <p>"Build the accepted dashboard, startup profile and converted artwork with the selected settings. Local builds run the firmware-image checks and can take several minutes. Original artwork stays in your Studio project."</p>
                                    {helper::build_button(&ui)}
                                    <p class="build-note">"Connect the helper above before building. Edits made during upload require a new build; an already running job keeps its frozen input. Watch its stages and logs in Computer & devices."</p>
                                    {io::Download::Recipe.button(&ui,"Download build recipe \u{2197}",move ||issue(&ui).is_some(),move ||export_recipe(&ui))}
                                    <p class="build-error" role="status" hidden=move ||issue(&ui).is_none()>{move ||issue(&ui).unwrap_or_default()}</p>
                                    <ol class="build-steps"><li><strong>"Prepare tools once"</strong><code>".\\configurator\\Studio.ps1 -Setup"</code></li><li><strong>"Inspect installed prerequisites"</strong><code>".\\configurator\\Studio.ps1 -Check"</code></li><li><strong>"Run the downloaded recipe"</strong><code>".\\Build-StudioDashboard.ps1 -Repository 'D:\\path\\to\\repository'"</code></li></ol>
                                    <p class="build-note">"Every run gets a new output name. Reusing a name is rejected to protect existing captures. A changed repository toolchain requires a newly exported recipe."</p>
                                    <div class="build-connection"><span class="chip">"EXPLICIT FLASH"</span><p>"After a successful build, scan for BOOTSEL devices, inspect your Pico 2 W and confirm its board type. Choose Flash on a firmware file matching the current accepted project and options. Transfer, payload verification and reboot are separate stages in the job log."</p><p>"The downloaded recipe builds only. The helper never resumes interrupted programming automatically. A completed reboot request does not prove that the dashboard has started; confirm that on the device."</p></div>
                                </section>
                            </div>
                        }
                }
            }
        }
    }

    /// Return the `BuildFlash` view with `ui` bound to this mount.
    pub(in super::super) fn build_flash(ui: &Ui) -> impl IntoView + use<> {
        view! { <BuildFlash ui=*ui/> }
    }
}
pub(super) use self::build_flash_view::build_flash;
