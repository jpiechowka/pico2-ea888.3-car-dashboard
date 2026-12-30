//! Build selection and an explicit local fallback. No browser process or USB access.
//!
//! # Examples
//!
//! ```rust
//! use dashboard_configurator::build_flash::BuildSelection;
//! use dashboard_configurator::editor::Editor;
//! let selection = BuildSelection::default();
//! let initial = Editor::try_default();
//! assert!(initial.is_ok(), "default editor admitted");
//! if let Ok(editor) = initial {
//!     assert_eq!(editor.revision().get(), 0, "fresh editor");
//!     let prepared = selection.prepare(&editor);
//!     assert!(
//!         prepared.is_ok_and(|recipe| recipe.powershell().contains("Profile = 'stock'")),
//!         "review the stock recipe offline"
//!     );
//! }
//! ```
use dashboard_build_profiles::{ClockError, ClockSelection, CustomClock, Profile, ProfileId, ResolvedClock, Voltage};
use dashboard_config::MAX_FILE_BYTES;
use dashboard_config::startup::{StartupProfile, StartupTheme};
use dashboard_config::startup_asset::MAX_ASSET_BYTES;
use dashboard_config_tools::hex_bytes;
use dashboard_config_tools::project::digest;
use dashboard_helper_protocol::{BuildOptions, Mode, NormalizedBuildOptions, normalize};

use crate::editor::{ActionBlock, Editor};

/// Maximum retained UTF-8 bytes for each raw CPU/SPI frequency control.
pub const CLOCK_TEXT_BYTES: usize = 32;
/// Complete 320×240 RGB565 payload bytes; portrait has the same area.
pub const FULL_FRAME_BYTES: u64 = 320 * 240 * 2;

/// Preserve rejected text without retaining an unbounded paste.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::build_flash::ClockText;
/// let mut clock = ClockText::new("150000000");
/// assert_eq!(clock.text(), "150000000", "Hz digits");
/// clock.set("70000000");
/// assert_eq!(clock.text(), "70000000", "replaced");
/// ```
#[derive(Clone, Debug)]
pub struct ClockText {
    /// Visible input prefix, never split inside a UTF-8 scalar.
    text: heapless::String<CLOCK_TEXT_BYTES>,
    /// Original input exceeded capacity; a retained numeric prefix is not admissible.
    too_long: bool,
}
impl ClockText {
    /// Returns bounded raw `text`, retaining an oversize rejection flag when truncated.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::build_flash::ClockText;
    /// let mut clock = ClockText::new("150000000");
    /// assert_eq!(clock.text(), "150000000", "Hz digits");
    /// clock.set("70000000");
    /// assert_eq!(clock.text(), "70000000", "replaced");
    /// ```
    #[must_use = "validate the retained clock text"]
    #[inline]
    pub fn new(text: &str) -> Self {
        let mut result = Self {
            text: heapless::String::new(),
            too_long: false,
        };
        result.set(text);
        result
    }

    /// Replace the visible prefix with `text` and recompute the oversize flag.
    /// Retains invalid syntax for repair; parsing is deferred to normalization.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::build_flash::ClockText;
    /// let mut clock = ClockText::new("150000000");
    /// assert_eq!(clock.text(), "150000000", "Hz digits");
    /// clock.set("70000000");
    /// assert_eq!(clock.text(), "70000000", "replaced");
    /// ```
    #[inline]
    pub fn set(
        &mut self,
        text: &str,
    ) {
        self.text.clear();
        self.too_long = text.len() > CLOCK_TEXT_BYTES;
        for ch in text.chars() {
            if self.text.push(ch).is_err() {
                break;
            }
        }
    }

    /// Latch browser-side oversize rejection without replacing the retained visible text.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::build_flash::{BuildIssue, BuildSelection, ClockText};
    /// let mut selection = BuildSelection::default();
    /// assert!(selection.select("custom").is_ok(), "custom clock");
    /// selection.options.expert = true;
    /// assert_eq!(
    ///     {
    ///         ClockText::reject_oversize(&mut selection.cpu);
    ///         selection.normalized()
    ///     },
    ///     Err(BuildIssue::TooLong("CPU frequency")),
    ///     "reject truncated input"
    /// );
    /// ```
    #[inline]
    pub const fn reject_oversize(&mut self) { self.too_long = true; }

    /// Returns the retained UTF-8 prefix; numeric-looking text may still be oversized.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::build_flash::ClockText;
    /// let mut clock = ClockText::new("150000000");
    /// assert_eq!(clock.text(), "150000000", "Hz digits");
    /// clock.set("70000000");
    /// assert_eq!(clock.text(), "70000000", "replaced");
    /// ```
    #[must_use = "display the retained clock input"]
    #[inline]
    pub fn text(&self) -> &str { &self.text }

    /// Returns exact unsigned decimal Hz, using `field` in diagnostics. Oversize,
    /// empty/non-ASCII-digit/whitespace text or `u32` overflow is rejected.
    ///
    /// # Errors
    ///
    /// Rejects overlong text, missing digits, nondecimal input or overflow.
    ///
    /// A 32-byte decimal one parses, but an extra digit rejects even the same retained prefix.
    /// See [`decimal_clock_boundaries`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/build_flash.rs).
    fn number(
        &self,
        field: &'static str,
    ) -> Result<u32, BuildIssue> {
        if self.too_long {
            return Err(BuildIssue::TooLong(field));
        }
        if self.text.is_empty() || !self.text.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(BuildIssue::Integer(field));
        }
        self.text.parse().map_err(|_cause| BuildIssue::Integer(field))
    }
}

#[derive(Clone, Debug)]
/// Browser build settings with independent retained raw custom clock inputs.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::build_flash::{BuildIssue, BuildSelection};
/// let mut selection = BuildSelection::default();
/// assert!(
///     selection.select("cpu280-spi70-1v30").is_ok(),
///     "known profile"
/// );
/// assert_eq!(
///     selection.normalized(),
///     Err(BuildIssue::ExpertRequired),
///     "explicit consent required"
/// );
/// assert_eq!(
///     selection.select("missing"),
///     Err(BuildIssue::UnknownProfile),
///     "unknown name"
/// );
/// assert_eq!(
///     selection.selected_key(),
///     "cpu280-spi70-1v30",
///     "previous selection retained"
/// );
/// ```
pub struct BuildSelection {
    /// Requested mode/profile/compiler/diagnostic options before normalization.
    pub options: BuildOptions,
    /// Whether raw CPU/SPI/voltage controls override the options' clock selector.
    pub custom: bool,
    /// Requested CPU frequency text in Hz, requiring an exact supported PLL solution.
    pub cpu: ClockText,
    /// Requested maximum SPI frequency text in Hz; attainable rate can round downward.
    pub spi: ClockText,
    /// Discrete regulator setpoint for custom mode, not measured device voltage.
    pub voltage: Voltage,
}
impl Default for BuildSelection {
    /// Returns shared default options with custom mode off and 150 MHz/37.5 MHz/1.10 V text.
    ///
    /// Stock resolves to 150 MHz CPU and 37.5 MHz SPI. See
    /// [`build_diagnostics_track_cached_content`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/state_contracts.rs).
    #[inline]
    fn default() -> Self {
        Self {
            options: BuildOptions::default(),
            custom: false,
            cpu: ClockText::new("150000000"),
            spi: ClockText::new("37500000"),
            voltage: Voltage::V1_10,
        }
    }
}
impl BuildSelection {
    /// Select `key` as `custom` or an exact catalogue feature name; returns `Ok(())`
    /// on selection. Unknown keys return `UnknownProfile` without changing state.
    /// Raw custom values survive named-profile selection for later repair/reuse.
    ///
    /// # Errors
    ///
    /// An unknown key leaves the previous selection unchanged.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::build_flash::{BuildIssue, BuildSelection};
    /// let mut selection = BuildSelection::default();
    /// assert!(
    ///     selection.select("cpu280-spi70-1v30").is_ok(),
    ///     "known profile"
    /// );
    /// assert_eq!(
    ///     selection.normalized(),
    ///     Err(BuildIssue::ExpertRequired),
    ///     "explicit consent required"
    /// );
    /// assert_eq!(
    ///     selection.select("missing"),
    ///     Err(BuildIssue::UnknownProfile),
    ///     "unknown name"
    /// );
    /// assert_eq!(
    ///     selection.selected_key(),
    ///     "cpu280-spi70-1v30",
    ///     "previous selection retained"
    /// );
    /// ```
    #[inline]
    pub fn select(
        &mut self,
        key: &str,
    ) -> Result<(), BuildIssue> {
        if key == "custom" {
            self.custom = true;
        } else {
            let profile = dashboard_build_profiles::catalogue()
                .iter()
                .find(|profile| profile.feature == key)
                .ok_or(BuildIssue::UnknownProfile)?;
            self.options.clock = ClockSelection::named(profile.id);
            self.custom = false;
        }
        Ok(())
    }

    /// Returns `custom`, the selected named feature key, or `""` for unmatched options.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::build_flash::{BuildIssue, BuildSelection};
    /// let mut selection = BuildSelection::default();
    /// assert!(
    ///     selection.select("cpu280-spi70-1v30").is_ok(),
    ///     "known profile"
    /// );
    /// assert_eq!(
    ///     selection.normalized(),
    ///     Err(BuildIssue::ExpertRequired),
    ///     "explicit consent required"
    /// );
    /// assert_eq!(
    ///     selection.select("missing"),
    ///     Err(BuildIssue::UnknownProfile),
    ///     "unknown name"
    /// );
    /// assert_eq!(
    ///     selection.selected_key(),
    ///     "cpu280-spi70-1v30",
    ///     "previous selection retained"
    /// );
    /// ```
    #[must_use = "use the current catalogue selection"]
    #[inline]
    pub fn selected_key(&self) -> &'static str {
        if self.custom {
            return "custom";
        }
        dashboard_build_profiles::catalogue()
            .iter()
            .find(|profile| self.options.clock.profile_id() == Some(profile.id))
            .map_or("", |profile| profile.feature)
    }

    /// Returns shared resolved build options, parsing raw Hz only in custom mode.
    /// Reports text/integer, Expert, clock or option failures without mutation.
    /// Successful resolution proves representability, not electrical qualification.
    ///
    /// # Errors
    ///
    /// Invalid text, unavailable clock settings and missing Expert consent block the build.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::build_flash::{BuildIssue, BuildSelection};
    /// let mut selection = BuildSelection::default();
    /// assert!(
    ///     selection.select("cpu280-spi70-1v30").is_ok(),
    ///     "known profile"
    /// );
    /// assert_eq!(
    ///     selection.normalized(),
    ///     Err(BuildIssue::ExpertRequired),
    ///     "explicit consent required"
    /// );
    /// assert_eq!(
    ///     selection.select("missing"),
    ///     Err(BuildIssue::UnknownProfile),
    ///     "unknown name"
    /// );
    /// assert_eq!(
    ///     selection.selected_key(),
    ///     "cpu280-spi70-1v30",
    ///     "previous selection retained"
    /// );
    /// ```
    #[inline]
    pub fn normalized(&self) -> Result<NormalizedBuildOptions, BuildIssue> {
        let mut options = self.options;
        if self.custom {
            options.clock = ClockSelection::custom(CustomClock {
                cpu_hz: self.cpu.number("CPU frequency")?,
                spi_max_hz: self.spi.number("SPI frequency")?,
                voltage: self.voltage,
            });
        }
        normalize(&options).map_err(|error| {
            match error {
                dashboard_helper_protocol::Error::ExpertRequired => BuildIssue::ExpertRequired,
                dashboard_helper_protocol::Error::Clock => {
                    dashboard_build_profiles::resolve(options.clock)
                        .err()
                        .map_or(BuildIssue::Options, BuildIssue::Clock)
                }
                dashboard_helper_protocol::Error::Schema
                | dashboard_helper_protocol::Error::Bounds
                | dashboard_helper_protocol::Error::InvalidState
                | dashboard_helper_protocol::Error::Busy
                | dashboard_helper_protocol::Error::Expired
                | dashboard_helper_protocol::Error::NotFoundOrUnavailable
                | dashboard_helper_protocol::Error::Closed
                | dashboard_helper_protocol::Error::SequenceExhausted => BuildIssue::Options,
            }
        })
    }

    /// Capture the current accepted configuration synchronously at export time.
    /// Returns a frozen recipe from ready `editor` and normalized settings, including
    /// accepted startup/artwork. Readiness, encoding, startup or embedded toolchain
    /// failures return `BuildIssue`; no process, file write or device operation occurs.
    ///
    /// # Errors
    ///
    /// Pending edits, invalid options, project export errors or an unsupported toolchain prevent a recipe.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::build_flash::{BuildIssue, BuildSelection};
    /// use dashboard_configurator::editor::Editor;
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let mut selection = BuildSelection::default();
    ///     assert!(selection.prepare(&editor).is_ok(), "default ready");
    ///     assert!(selection.select("custom").is_ok(), "custom settings");
    ///     selection.cpu.set("-1");
    ///     assert!(
    ///         matches!(
    ///             selection.prepare(&editor),
    ///             Err(BuildIssue::Integer("CPU frequency"))
    ///         ),
    ///         "unsigned Hz required"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn prepare(
        &self,
        editor: &Editor,
    ) -> Result<BuildRecipe, BuildIssue> {
        if let Some(block) = editor.action_readiness().block {
            return Err(BuildIssue::Editor(block));
        }
        let normalized = self.normalized()?;
        let project = editor.accepted_project().map_err(|_cause| BuildIssue::Configuration)?;
        Ok(BuildRecipe {
            normalized,
            eav: project.dashboard_bytes().to_vec(),
            startup: project.profile().encode().ok_or(BuildIssue::Startup)?,
            artwork: project.artwork().map(|artwork| artwork.converted().to_vec()),
            toolchain: repository_toolchain().ok_or(BuildIssue::Toolchain)?,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Admission failure while normalizing settings or capturing an exportable recipe.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::build_flash::{BuildIssue, BuildSelection};
/// let mut selection = BuildSelection::default();
/// assert!(
///     selection.select("cpu280-spi70-1v30").is_ok(),
///     "known profile"
/// );
/// assert_eq!(
///     selection.normalized(),
///     Err(BuildIssue::ExpertRequired),
///     "explicit consent required"
/// );
/// assert_eq!(
///     selection.select("missing"),
///     Err(BuildIssue::UnknownProfile),
///     "unknown name"
/// );
/// assert_eq!(
///     selection.selected_key(),
///     "cpu280-spi70-1v30",
///     "previous selection retained"
/// );
/// ```
pub enum BuildIssue {
    /// Named frequency input exceeded its UTF-8 text bound.
    TooLong(
        /// UI field label identifying the oversized frequency input.
        &'static str,
    ),
    /// Named frequency input is not a complete decimal `u32` Hz value.
    Integer(
        /// UI field label identifying malformed or overflowing Hz text.
        &'static str,
    ),
    /// Requested profile/custom settings require explicit Expert selection.
    ExpertRequired,
    /// Profile key is absent from the shared catalogue.
    UnknownProfile,
    /// Shared clock resolver rejected the requested clock configuration.
    Clock(
        /// Exact shared clock-resolver rejection.
        ClockError,
    ),
    /// Shared build-option normalization rejected the combination.
    Options,
    /// Editor has a pending/invalid operation or exhausted identity.
    Editor(
        /// Current editor readiness blocker.
        ActionBlock,
    ),
    /// Accepted project could not be captured/encoded.
    Configuration,
    /// Startup profile is invalid or requires unavailable converted artwork.
    Startup,
    /// Embedded repository toolchain declaration is unsupported or ambiguous.
    Toolchain,
}
impl BuildIssue {
    /// Returns actionable UI text for this failure, preserving the failed field/clock cause.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::build_flash::BuildIssue;
    /// assert!(
    ///     BuildIssue::ExpertRequired.message().contains("Expert"),
    ///     "identify the control"
    /// );
    /// ```
    #[must_use = "show the build issue"]
    #[inline]
    pub fn message(self) -> String {
        match self {
            Self::TooLong(field) => format!("{field} exceeds 32 bytes. Replace it with an integer in Hz."),
            Self::Integer(field) => format!("{field} must be a whole number in Hz, using digits only."),
            Self::ExpertRequired => "Enable Expert mode to use this profile or a custom clock.".into(),
            Self::UnknownProfile => "Select a profile from the catalogue.".into(),
            Self::Clock(error) => {
                match error {
                    ClockError::CpuOutOfRange => "CPU frequency must be between 12,000,000 and 300,000,000 Hz.",
                    ClockError::SpiOutOfRange => "SPI request must be between 1,000,000 and 75,000,000 Hz.",
                    ClockError::SpiAbovePeripheralLimit => "SPI request cannot exceed half the resolved CPU clock.",
                    ClockError::NoExactPll => {
                        "This CPU frequency cannot be generated exactly by the supported PLL settings."
                    }
                    ClockError::SpiTooLow | ClockError::ArithmeticOverflow | ClockError::InvalidDivider => {
                        "The clock divisors cannot represent this request."
                    }
                }
                .into()
            }
            Self::Options => "These build options are not supported.".into(),
            Self::Editor(block) => {
                match block {
                    ActionBlock::InvalidDraft => {
                        "Correct or discard invalid configuration edits before exporting a build recipe."
                    }
                    ActionBlock::StartupPending => "Apply or discard startup timing before preparing a build.",
                    ActionBlock::JsonPending => "Apply or discard the JSON edit before exporting a build recipe.",
                    ActionBlock::PointerActive => "Finish the drag before exporting a build recipe.",
                    ActionBlock::ImportPending => "Finish or cancel the import before exporting a build recipe.",
                    ActionBlock::IdentityExhausted => "Reopen Studio before exporting another build recipe.",
                }
                .into()
            }
            Self::Configuration => "The accepted configuration could not be exported.".into(),
            Self::Startup => "The startup profile is invalid. Correct it before exporting a recipe.".into(),
            Self::Toolchain => "The repository toolchain declaration is not supported.".into(),
        }
    }
}

/// Repository expectation, never presented as a detected local installation.
///
/// Returns the single quoted embedded `channel` value if nonempty, at most 64 bytes
/// and restricted to ASCII alphanumerics/hyphens; otherwise `None`. Does not read disk.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::build_flash::repository_toolchain;
/// let channel = repository_toolchain();
/// assert_ne!(channel, None, "channel present");
/// assert!(
///     channel.is_some_and(|pin| pin.starts_with("nightly-")),
///     "dated repository pin"
/// );
/// ```
#[must_use = "check the pinned channel before preparing a build"]
#[inline]
pub fn repository_toolchain() -> Option<&'static str> {
    let mut channels = include_str!("../../rust-toolchain.toml").lines().filter_map(|line| {
        let (key, value) = line.split_once('=')?;
        (key.trim() == "channel").then_some(value.trim())
    });
    let value = channels.next()?.strip_prefix('"')?.strip_suffix('"')?;
    (channels.next().is_none()
        && !value.is_empty()
        && value.len() <= 64
        && value.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-'))
    .then_some(value)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Ideal full-payload wire lower bound from resolved clocks, excluding all overhead.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::build_flash::{
///     BuildSelection,
///     TransferEstimate,
///     transfer_estimate,
/// };
/// let options = BuildSelection::default().normalized();
/// assert!(options.is_ok(), "stock profile resolves");
/// if let Ok(mut stock) = options {
///     assert_eq!(
///         transfer_estimate(&stock.clock),
///         Some(TransferEstimate {
///             divisor: 4,
///             payload_us: 0x8000, // 32,768 microseconds
///             payloads_per_second_milli: 30_517
///         }),
///         "wire payload only"
///     );
///     stock.clock.actual_cpu_hz = 0;
///     assert_eq!(transfer_estimate(&stock.clock), None, "no clock");
/// }
/// ```
pub struct TransferEstimate {
    /// Product of SPI prescaler and serial-clock divider.
    pub divisor: u32,
    /// Full RGB565 payload duration in microseconds, rounded up.
    pub payload_us: u64,
    /// Ideal complete payloads per second multiplied by 1000, rounded down.
    pub payloads_per_second_milli: u64,
}
/// Ideal full RGB565 payload only. Uses the rational divider, not rounded Hz.
///
/// Returns timing derived from `clock`'s actual CPU/peripheral rate and SPI divisors,
/// or `None` for zero clock, invalid prescaler or checked arithmetic overflow.
/// Assumes the resolved peripheral rate equals actual CPU rate; not physical FPS.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::build_flash::{
///     BuildSelection,
///     TransferEstimate,
///     transfer_estimate,
/// };
/// let options = BuildSelection::default().normalized();
/// assert!(options.is_ok(), "stock profile resolves");
/// if let Ok(mut stock) = options {
///     assert_eq!(
///         transfer_estimate(&stock.clock),
///         Some(TransferEstimate {
///             divisor: 4,
///             payload_us: 0x8000, // 32,768 microseconds
///             payloads_per_second_milli: 30_517
///         }),
///         "wire payload only"
///     );
///     stock.clock.actual_cpu_hz = 0;
///     assert_eq!(transfer_estimate(&stock.clock), None, "no clock");
/// }
/// ```
#[must_use = "report only representable transfer estimates"]
#[inline]
pub fn transfer_estimate(clock: &ResolvedClock) -> Option<TransferEstimate> {
    if clock.actual_cpu_hz == 0 || !(2..=254).contains(&clock.cpsdvsr) || !clock.cpsdvsr.is_multiple_of(2) {
        return None;
    }
    let divisor = u32::from(clock.cpsdvsr).checked_mul(u32::from(clock.scr).checked_add(1)?)?;
    let cycles = FULL_FRAME_BYTES.checked_mul(8)?.checked_mul(u64::from(divisor))?;
    Some(TransferEstimate {
        divisor,
        payload_us: cycles.checked_mul(1_000_000)?.div_ceil(u64::from(clock.actual_cpu_hz)),
        payloads_per_second_milli: u64::from(clock.actual_cpu_hz).checked_mul(1000)?.checked_div(cycles)?,
    })
}

#[derive(Debug)]
/// Immutable exported build inputs plus normalized options; never a device-write capability.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::build_flash::{BuildRecipe, BuildSelection};
/// use dashboard_configurator::editor::Editor;
/// let initial = Editor::try_default();
/// assert!(initial.is_ok(), "default editor admitted");
/// if let Ok(editor) = initial {
///     assert_eq!(editor.revision().get(), 0, "fresh editor");
///     let prepared = BuildSelection::default().prepare(&editor);
///     assert!(prepared.is_ok(), "accepted default project");
///     if let Ok(recipe) = prepared {
///         assert!(
///             BuildRecipe::powershell(&recipe).contains("Profile = 'stock'"),
///             "stock selection"
///         );
///     }
/// }
/// ```
pub struct BuildRecipe {
    /// Shared requested/resolved build options captured at recipe creation.
    normalized: NormalizedBuildOptions,
    /// Bounded accepted dashboard binary.
    eav: Vec<u8>,
    /// Encoded accepted startup profile, exactly 16 bytes.
    startup: [u8; 16],
    /// Optional bounded converted artwork; original source files are excluded.
    artwork: Option<Vec<u8>>,
    /// Compiler channel embedded from this Studio build's repository pin.
    toolchain: &'static str,
}
impl BuildRecipe {
    /// Returns a reference to the requested and resolved build options frozen with these accepted bytes.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::build_flash::{BuildRecipe, BuildSelection};
    /// use dashboard_configurator::editor::Editor;
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let selection = BuildSelection::default();
    ///     let prepared = selection.prepare(&editor);
    ///     assert!(prepared.is_ok(), "stock recipe");
    ///     if let Ok(recipe) = prepared {
    ///         assert_eq!(
    ///             Some(BuildRecipe::normalized(&recipe)),
    ///             selection.normalized().ok().as_ref(),
    ///             "captured options"
    ///         );
    ///     }
    /// }
    /// ```
    #[must_use = "Read the captured state."]
    #[inline]
    pub const fn normalized(&self) -> &NormalizedBuildOptions { &self.normalized }

    /// Returns the frozen dashboard configuration bytes.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::build_flash::{BuildRecipe, BuildSelection};
    /// use dashboard_configurator::editor::Editor;
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let prepared = BuildSelection::default().prepare(&editor);
    ///     assert!(prepared.is_ok(), "accepted default project");
    ///     if let Ok(recipe) = prepared {
    ///         assert_eq!(
    ///             editor.export_binary().as_deref(),
    ///             Ok(BuildRecipe::config_bytes(&recipe)),
    ///             "frozen dashboard"
    ///         );
    ///     }
    /// }
    /// ```
    #[must_use = "use the frozen dashboard bytes"]
    #[inline]
    pub fn config_bytes(&self) -> &[u8] { &self.eav }

    /// Returns the frozen 16-byte startup profile encoding.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::build_flash::{BuildRecipe, BuildSelection};
    /// use dashboard_configurator::editor::Editor;
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let prepared = BuildSelection::default().prepare(&editor);
    ///     assert!(prepared.is_ok(), "accepted default project");
    ///     if let Ok(recipe) = prepared {
    ///         assert_eq!(
    ///             Some(*BuildRecipe::startup_bytes(&recipe)),
    ///             editor.startup_profile().encode(),
    ///             "encoded profile"
    ///         );
    ///     }
    /// }
    /// ```
    #[must_use = "use the frozen startup profile"]
    #[inline]
    pub const fn startup_bytes(&self) -> &[u8; 16] { &self.startup }

    /// Returns converted artwork bytes, or `None` when the recipe carries no asset.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::build_flash::{BuildRecipe, BuildSelection};
    /// use dashboard_configurator::editor::Editor;
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let prepared = BuildSelection::default().prepare(&editor);
    ///     assert!(prepared.is_ok(), "accepted default project");
    ///     if let Ok(recipe) = prepared {
    ///         assert_eq!(
    ///             BuildRecipe::artwork_bytes(&recipe),
    ///             None,
    ///             "procedural splash"
    ///         );
    ///     }
    /// }
    /// ```
    #[must_use = "check for attached artwork"]
    #[inline]
    pub fn artwork_bytes(&self) -> Option<&[u8]> { self.artwork.as_deref() }

    /// Returns SHA256 of the exact frozen dashboard bytes.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_config_tools::project::digest;
    /// use dashboard_configurator::build_flash::{BuildRecipe, BuildSelection};
    /// use dashboard_configurator::editor::Editor;
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let prepared = BuildSelection::default().prepare(&editor);
    ///     assert!(prepared.is_ok(), "accepted default project");
    ///     if let Ok(recipe) = prepared {
    ///         assert_eq!(
    ///             BuildRecipe::config_sha256(&recipe),
    ///             digest(recipe.config_bytes()),
    ///             "exact dashboard bytes"
    ///         );
    ///     }
    /// }
    /// ```
    #[must_use = "compare the dashboard digest"]
    #[inline]
    pub fn config_sha256(&self) -> [u8; 32] { digest(&self.eav) }

    /// Returns SHA256 of the exact frozen startup profile encoding.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_config_tools::project::digest;
    /// use dashboard_configurator::build_flash::{BuildRecipe, BuildSelection};
    /// use dashboard_configurator::editor::Editor;
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let prepared = BuildSelection::default().prepare(&editor);
    ///     assert!(prepared.is_ok(), "accepted default project");
    ///     if let Ok(recipe) = prepared {
    ///         assert_eq!(
    ///             BuildRecipe::startup_sha256(&recipe),
    ///             digest(recipe.startup_bytes()),
    ///             "exact startup profile bytes"
    ///         );
    ///     }
    /// }
    /// ```
    #[must_use = "compare the startup profile digest"]
    #[inline]
    pub const fn startup_sha256(&self) -> [u8; 32] { digest(&self.startup) }

    /// Returns the converted asset SHA256, or `None` when no artwork is included.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::build_flash::{BuildRecipe, BuildSelection};
    /// use dashboard_configurator::editor::Editor;
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let prepared = BuildSelection::default().prepare(&editor);
    ///     assert!(prepared.is_ok(), "accepted default project");
    ///     if let Ok(recipe) = prepared {
    ///         assert_eq!(
    ///             BuildRecipe::artwork_sha256(&recipe),
    ///             None,
    ///             "no artwork digest for a procedural theme"
    ///         );
    ///     }
    /// }
    /// ```
    #[inline]
    pub fn artwork_sha256(&self) -> Option<[u8; 32]> { self.artwork_bytes().map(digest) }

    /// Consume this recipe and return it with encoded `profile`. Custom startup
    /// requires existing artwork; a procedural theme removes recipe artwork.
    /// Invalid/missing-custom startup returns `Startup`; the editor is unaffected.
    ///
    /// # Errors
    ///
    /// An invalid profile or custom theme without converted artwork rejects the replacement.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::build_flash::{BuildIssue, BuildRecipe, BuildSelection};
    /// use dashboard_configurator::editor::Editor;
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let prepared = BuildSelection::default().prepare(&editor);
    ///     assert!(prepared.is_ok(), "default recipe");
    ///     if let Ok(recipe) = prepared {
    ///         let mut profile = editor.startup_profile();
    ///         profile.duration_ms = 10_001;
    ///         assert!(
    ///             matches!(
    ///                 BuildRecipe::with_startup(recipe, profile),
    ///                 Err(BuildIssue::Startup)
    ///             ),
    ///             "over ten seconds"
    ///         );
    ///     }
    /// }
    /// ```
    #[inline]
    pub fn with_startup(
        mut self,
        profile: StartupProfile,
    ) -> Result<Self, BuildIssue> {
        if profile.theme == StartupTheme::Custom && self.artwork.is_none() {
            return Err(BuildIssue::Startup);
        }
        self.startup = profile.encode().ok_or(BuildIssue::Startup)?;
        if profile.theme != StartupTheme::Custom {
            self.artwork = None;
        }
        Ok(self)
    }

    /// Returns the standalone PowerShell build recipe with hex-encoded inputs,
    /// digests, pinned compiler and normalized arguments; does not execute it.
    /// Missing named aliases produce a script that stops before any build.
    /// The script passes new snapshot paths explicitly and restores the environment in `finally`.
    /// Failed builds can leave partial files. Use a fresh name on retry.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::build_flash::{BuildRecipe, BuildSelection};
    /// use dashboard_configurator::editor::Editor;
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let prepared = BuildSelection::default().prepare(&editor);
    ///     assert!(prepared.is_ok(), "accepted default project");
    ///     if let Ok(recipe) = prepared {
    ///         assert!(
    ///             {
    ///                 let script = BuildRecipe::powershell(&recipe);
    ///                 script.contains("Profile = 'stock'") && !script.contains("@@EAV@@")
    ///             },
    ///             "stock selected, configuration substituted"
    ///         );
    ///     }
    /// }
    /// ```
    #[must_use = "inspect the recipe before any manual build"]
    #[inline]
    pub fn powershell(&self) -> String {
        let opts = &self.normalized.requested;
        let options = format!(
            "    Mode = '{}'\n    Optimization = '{}'\n    FrameTrace = ${}\n    TeTrace = ${}\n    SerialDisplay = \
             ${}\n    FullOutline = ${}\n    FullFrame = ${}\n    Expert = ${}\n",
            match opts.mode {
                Mode::Demo => "Demo",
                Mode::Vehicle => "Vehicle",
            },
            opts.optimization.cargo_value(),
            opts.frame_trace,
            opts.te_trace,
            bool::from(opts.serial_display),
            !bool::from(opts.simple_outline),
            bool::from(opts.full_frame),
            opts.expert,
        );
        let arguments = if let Some(id) = opts.clock.profile_id() {
            let Some(alias) = id.profile().aliases.first() else {
                return "throw 'Named clock profile has no build alias'\n".into();
            };
            format!("{options}    Profile = '{alias}'\n")
        } else {
            let clock = opts.clock.requested();
            format!(
                "{options}    CpuHz = '{}'\n    SpiHz = '{}'\n    VselMv = '{}'\n",
                clock.cpu_hz,
                clock.spi_max_hz,
                clock.voltage.millivolts()
            )
        };
        include_str!("build_flash/recipe.ps1.in")
            .replace("@@TOOLCHAIN@@", self.toolchain)
            .replace("@@EAV_LIMIT@@", &MAX_FILE_BYTES.to_string())
            .replace("@@ASSET_LIMIT@@", &MAX_ASSET_BYTES.to_string())
            .replace("@@EAV@@", &hex_bytes(&self.eav))
            .replace("@@STARTUP@@", &hex_bytes(&self.startup))
            .replace("@@ASSET@@", &hex_bytes(self.artwork_bytes().unwrap_or_default()))
            .replace("@@EAV_SHA@@", &hex_bytes(&self.config_sha256()))
            .replace("@@STARTUP_SHA@@", &hex_bytes(&self.startup_sha256()))
            .replace(
                "@@ASSET_SHA@@",
                &self.artwork_sha256().map_or_else(String::new, |hash| hex_bytes(&hash)),
            )
            .replace("@@OPTIONS@@", &arguments)
    }
}

/// Returns `selection`'s named catalogue profile, or `None` for custom/unmatched settings.
///
/// # Examples
///
/// ```rust
/// use dashboard_build_profiles::ProfileId;
/// use dashboard_configurator::build_flash::{BuildSelection, selected_profile};
/// let mut selection = BuildSelection::default();
/// assert_eq!(
///     selected_profile(&selection).map(|profile| profile.id),
///     Some(ProfileId::Stock),
///     "named stock"
/// );
/// assert!(selection.select("custom").is_ok(), "custom selected");
/// assert!(selected_profile(&selection).is_none(), "no named profile");
/// ```
#[must_use = "distinguish named and custom clocks"]
#[inline]
pub fn selected_profile(selection: &BuildSelection) -> Option<&'static Profile> {
    if selection.custom {
        return None;
    }
    selection.options.clock.profile_id().map(ProfileId::profile)
}

/// Returns the canonical catalogue entry for `id`.
///
/// # Examples
///
/// ```rust
/// use dashboard_build_profiles::ProfileId;
/// use dashboard_configurator::build_flash::profile_by_id;
/// assert_eq!(
///     profile_by_id(ProfileId::Stock).feature,
///     "cpu150-spi62-1v10",
///     "firmware feature"
/// );
/// ```
#[must_use = "use the canonical profile"]
#[inline]
pub const fn profile_by_id(id: ProfileId) -> &'static Profile { id.profile() }

#[cfg(test)]
mod tests {
    //! Offline build selection and clock text boundaries.
    use dashboard_build_profiles::catalogue;

    use super::{BuildIssue, BuildSelection, ClockText};
    use crate::editor::Editor;
    use crate::fixture_checks::{Checked as _, check, check_eq};

    /// Returns unit when the text limit applies before parsing and overflow never wraps.
    ///
    /// # Errors
    /// Return the first unexpected admission or field label.
    #[test]
    fn decimal_clock_boundaries() -> Result<(), String> {
        let mut clock = ClockText::new("4294967295");
        check_eq!(clock.number("CPU"), Ok(u32::MAX));
        clock.set("4294967296");
        check_eq!(clock.number("CPU"), Err(BuildIssue::Integer("CPU")));
        let exact = "00000000000000000000000000000001";
        clock.set(exact);
        check_eq!(clock.number("CPU"), Ok(1));
        clock.set(&format!("{exact}0"));
        check_eq!(clock.text(), exact);
        check_eq!(clock.number("CPU"), Err(BuildIssue::TooLong("CPU")));
        Ok(())
    }

    /// Returns unit when each exported named recipe keeps the canonical alias and no custom override.
    ///
    /// # Errors
    /// Return an invalid catalogue, unresolved profile or mismatched script text.
    #[test]
    fn every_named_alias_is_exported_verbatim() -> Result<(), String> {
        let editor = Editor::try_default().checked()?;
        for profile in catalogue() {
            let mut selected = BuildSelection::default();
            selected.options.expert = profile.requires_expert;
            selected.select(profile.feature).checked()?;
            let alias = profile.aliases.first().checked()?;
            let script = selected.prepare(&editor).checked()?.powershell();
            check!(script.lines().any(|line| line == format!("    Profile = '{alias}'")));
            check!(!script.contains("    CpuHz = "));
        }
        Ok(())
    }
}
