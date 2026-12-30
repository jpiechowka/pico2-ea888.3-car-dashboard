//! Standalone procedural startup profile. Legacy EAV remains dashboard-only.
//!
//! # Examples
//!
//! ```
//! use dashboard_config::startup::StartupProfile;
//! assert_eq!(
//!     StartupProfile::default().total_duration(),
//!     3100,
//!     "default milliseconds"
//! );
//! ```
pub use self::settings::*;
use crate::Orientation;

/// Editing model and wire admission for status and splash settings.
mod settings {
    use serde::{Deserialize, Serialize};

    use super::{decode_orientation, encode_orientation};
    use crate::Orientation;

    /// Splash selection with stable tags. Keep declaration order for existing serialized projects.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::startup::StartupTheme;
    /// assert!(
    ///     !StartupTheme::ALL.contains(&StartupTheme::Custom),
    ///     "procedural picker excludes uploads"
    /// );
    /// ```
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
    pub enum StartupTheme {
        /// Default AEZAKMI procedural artwork, wire tag zero.
        #[default]
        Aezakmi,
        /// SUTUTU turbo artwork.
        Turbo,
        /// GOTTA GO FAST artwork.
        Sanic,
        /// HOW MUCH BOOST BRO artwork.
        BoostBro,
        /// Retired tag 4. Preserve saved binary and Serde identities without offering the artwork.
        #[serde(rename = "WhereLambo")]
        Retired4,
        /// Separately admitted EASA artwork; not included in the procedural picker.
        Custom,
        /// Retired tag 6. Preserve saved binary and Serde identities without offering the artwork.
        #[serde(rename = "MachineSpirit")]
        Retired6,
        /// Retired tag 7. Preserve saved binary and Serde identities without offering the artwork.
        #[serde(rename = "RitualDiagnostics")]
        Retired7,
        /// Retired tag 8. Preserve saved binary and Serde identities without offering the artwork.
        #[serde(rename = "RedGoesFasta")]
        Retired8,
        /// Retired tag 9. Preserve saved binary and Serde identities without offering the artwork.
        #[serde(rename = "BoostPadawan")]
        Retired9,
        /// OOGA BOOGA: SMOL SNAIL artwork.
        TurboBrainlet,
    }
    impl StartupTheme {
        /// Five active procedural choices in picker order. Custom and retired tags stay outside this list.
        pub const ALL: [Self; 5] = [
            Self::Aezakmi,
            Self::Turbo,
            Self::Sanic,
            Self::BoostBro,
            Self::TurboBrainlet,
        ];

        /// Return the native capture basename for a current built-in scene.
        /// Custom artwork and preserved legacy selections have no gallery entry.
        ///
        /// # Examples
        ///
        /// ```
        /// use dashboard_config::startup::StartupTheme;
        /// assert_eq!(
        ///     StartupTheme::TurboBrainlet.gallery_name(),
        ///     Some("turbo-brainlet")
        /// );
        /// assert_eq!(StartupTheme::Custom.gallery_name(), None);
        /// ```
        #[inline]
        #[must_use = "only export active procedural themes"]
        pub const fn gallery_name(self) -> Option<&'static str> {
            match self {
                Self::Aezakmi => Some("aezakmi"),
                Self::Turbo => Some("turbo"),
                Self::Sanic => Some("sanic"),
                Self::BoostBro => Some("boost-bro"),
                Self::TurboBrainlet => Some("turbo-brainlet"),
                Self::Custom | Self::Retired4 | Self::Retired6 | Self::Retired7 | Self::Retired8 | Self::Retired9 => {
                    None
                }
            }
        }

        /// Return true for a preserved legacy ID that displays AEZAKMI until explicitly replaced.
        ///
        /// # Examples
        ///
        /// ```
        /// use dashboard_config::startup::StartupTheme;
        /// assert!(StartupTheme::from_wire_tag(4).is_some_and(StartupTheme::is_retired));
        /// assert!(!StartupTheme::Custom.is_retired());
        /// ```
        #[inline]
        #[must_use = "show the fallback when a saved selection is retired"]
        pub const fn is_retired(self) -> bool {
            matches!(
                self,
                Self::Retired4 | Self::Retired6 | Self::Retired7 | Self::Retired8 | Self::Retired9
            )
        }

        /// Return the stable EASP identity, independent of the procedural picker order.
        ///
        /// # Examples
        ///
        /// ```
        /// use dashboard_config::startup::StartupTheme;
        /// assert_eq!(
        ///     StartupTheme::Custom.wire_tag(),
        ///     5,
        ///     "reserved artwork selection"
        /// );
        /// ```
        #[inline]
        #[must_use = "use the stable wire tag instead of the picker index"]
        pub const fn wire_tag(self) -> u8 {
            match self {
                Self::Aezakmi => 0,
                Self::Turbo => 1,
                Self::Sanic => 2,
                Self::BoostBro => 3,
                Self::Retired4 => 4,
                Self::Custom => 5,
                Self::Retired6 => 6,
                Self::Retired7 => 7,
                Self::Retired8 => 8,
                Self::Retired9 => 9,
                Self::TurboBrainlet => 10,
            }
        }

        /// Decode `tag` in the current zero-through-ten vocabulary; returns `None` for every other byte.
        /// Version-one admission separately rejects tags above five.
        ///
        /// # Examples
        ///
        /// ```
        /// use dashboard_config::startup::StartupTheme;
        /// assert_eq!(
        ///     StartupTheme::from_wire_tag(5),
        ///     Some(StartupTheme::Custom),
        ///     "custom artwork"
        /// );
        /// assert_eq!(StartupTheme::from_wire_tag(11), None, "unknown tag");
        /// ```
        #[inline]
        #[must_use = "reject an unknown theme tag"]
        pub const fn from_wire_tag(tag: u8) -> Option<Self> {
            Some(match tag {
                0 => Self::Aezakmi,
                1 => Self::Turbo,
                2 => Self::Sanic,
                3 => Self::BoostBro,
                4 => Self::Retired4,
                5 => Self::Custom,
                6 => Self::Retired6,
                7 => Self::Retired7,
                8 => Self::Retired8,
                9 => Self::Retired9,
                10 => Self::TurboBrainlet,
                _ => return None,
            })
        }

        /// Return the static picker label; it is descriptive text, not a serialization key.
        ///
        /// # Examples
        ///
        /// ```
        /// use dashboard_config::startup::StartupTheme;
        /// assert_eq!(StartupTheme::Turbo.label(), "SUTUTU", "picker text");
        /// ```
        #[inline]
        #[must_use = "use the artwork name in the picker"]
        pub const fn label(self) -> &'static str {
            match self {
                Self::Aezakmi => "AEZAKMI",
                Self::Turbo => "SUTUTU",
                Self::Sanic => "GOTTA GO FAST",
                Self::BoostBro => "HOW MUCH BOOST BRO",
                Self::Custom => "Custom artwork",
                Self::Retired4 | Self::Retired6 | Self::Retired7 | Self::Retired8 | Self::Retired9 => {
                    "Retired (shows AEZAKMI)"
                }
                Self::TurboBrainlet => "OOGA BOOGA: SMOL SNAIL",
            }
        }
    }
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
    /// Boot-information presentation before the splash; declaration order is its EASP wire tag.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::startup::{StartupProfile, StartupStatus};
    /// assert_eq!(
    ///     StartupProfile::default().status,
    ///     StartupStatus::Brief,
    ///     "short boot information"
    /// );
    /// ```
    pub enum StartupStatus {
        /// Skip status even when a nonzero status duration is stored.
        Off,
        /// Compact status presentation.
        #[default]
        Brief,
        /// Detailed status presentation using the same duration bound.
        Detailed,
    }
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    /// Independent startup policy; construction/serde does not validate durations or custom assets.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::startup::StartupProfile;
    /// let profile = StartupProfile::default();
    /// assert!(
    ///     profile.loop_animation && profile.warning_led,
    ///     "animation and warning LED"
    /// );
    /// assert!(
    ///     !profile.interrupt_on_attention,
    ///     "warnings let the default splash finish"
    /// );
    /// ```
    pub struct StartupProfile {
        /// Procedural choice or request for independently validated custom artwork.
        pub theme: StartupTheme,
        /// Boot-information density; Off suppresses its effective duration.
        pub status: StartupStatus,
        /// Stored status dwell in milliseconds, zero through 2000 even when status is Off.
        pub status_ms: u16,
        /// Splash dwell in milliseconds, zero through 10000; zero skips the splash.
        pub duration_ms: u16,
        /// Repeat animation during the splash; false uses the renderer's non-looping presentation.
        pub loop_animation: bool,
        /// Permit qualified attention to exit startup early; recovery/fault exits are independent.
        pub interrupt_on_attention: bool,
        /// Permit dashboard warning LED signaling while startup is presented.
        pub warning_led: bool,
        /// Status mounting override; None inherits the device orientation.
        pub status_orientation: Option<Orientation>,
        /// Splash mounting override; None inherits the device orientation independently of Status.
        pub splash_orientation: Option<Orientation>,
    }
    impl Default for StartupProfile {
        /// Return the same deterministic policy as [`Self::DEFAULT`].
        ///
        /// Distinct status and splash overrides survive binary conversion in
        /// [`every_override_pair_roundtrips_and_inheritance_resolves_independently`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/startup_profile.rs).
        #[inline]
        fn default() -> Self { Self::DEFAULT }
    }
    impl StartupProfile {
        /// 600 ms brief status then 2500 ms looping AEZAKMI; attention does not interrupt by default.
        /// Warning LED signaling remains enabled and both screens inherit mounting orientation.
        pub const DEFAULT: Self = Self {
            theme: StartupTheme::Aezakmi,
            status: StartupStatus::Brief,
            status_ms: 600,
            duration_ms: 2500,
            loop_animation: true,
            interrupt_on_attention: false,
            warning_led: true,
            status_orientation: None,
            splash_orientation: None,
        };

        /// Return whether both stored durations meet their limits, including disabled status.
        /// This does not establish custom-asset presence, geometry or hardware readiness.
        ///
        /// # Examples
        ///
        /// ```
        /// use dashboard_config::startup::StartupProfile;
        /// let mut profile = StartupProfile {
        ///     duration_ms: 10_000,
        ///     ..StartupProfile::DEFAULT
        /// };
        /// assert!(profile.valid(), "ten seconds fit");
        /// profile.duration_ms = 10_001;
        /// assert!(!profile.valid(), "longer durations fail");
        /// ```
        #[inline]
        #[must_use = "reject invalid startup durations"]
        pub const fn valid(self) -> bool { self.status_ms <= 2000 && self.duration_ms <= 10000 }

        /// Return effective status milliseconds, zero for Off; does not perform validation.
        ///
        /// # Examples
        ///
        /// ```
        /// use dashboard_config::startup::{StartupProfile, StartupStatus};
        /// let profile = StartupProfile {
        ///     status: StartupStatus::Off,
        ///     ..StartupProfile::DEFAULT
        /// };
        /// assert_eq!(profile.status_duration(), 0, "off suppresses stored dwell");
        /// ```
        #[inline]
        #[must_use = "respect disabled status before scheduling the splash"]
        pub fn status_duration(self) -> u64 {
            if matches!(self.status, StartupStatus::Off) {
                0
            } else {
                u64::from(self.status_ms)
            }
        }

        /// Return nominal status-plus-splash milliseconds, at most 12000 after admission.
        /// Actual presentation also depends on completed frames and early-exit policy.
        ///
        /// # Examples
        ///
        /// ```
        /// use dashboard_config::startup::StartupProfile;
        /// assert_eq!(
        ///     StartupProfile::default().total_duration(),
        ///     3100,
        ///     "600 ms status and 2500 ms splash"
        /// );
        /// ```
        #[inline]
        #[must_use = "use the nominal duration for the preview timeline"]
        pub fn total_duration(self) -> u64 { self.status_duration().saturating_add(u64::from(self.duration_ms)) }

        /// Return the status override or `default`; splash overrides do not participate.
        ///
        /// # Examples
        ///
        /// ```
        /// use dashboard_config::Orientation;
        /// use dashboard_config::startup::StartupProfile;
        /// let profile = StartupProfile::default();
        /// assert_eq!(
        ///     profile.effective_status_orientation(Orientation::Portrait),
        ///     Orientation::Portrait,
        ///     "inherit mounting"
        /// );
        /// ```
        #[inline]
        #[must_use = "use the resolved boot information orientation"]
        pub fn effective_status_orientation(
            self,
            default: Orientation,
        ) -> Orientation {
            self.status_orientation.unwrap_or(default)
        }

        /// Return the splash override or `default`; status overrides do not participate.
        ///
        /// # Examples
        ///
        /// ```
        /// use dashboard_config::Orientation;
        /// use dashboard_config::startup::StartupProfile;
        /// let profile = StartupProfile {
        ///     splash_orientation: Some(Orientation::Portrait),
        ///     ..StartupProfile::DEFAULT
        /// };
        /// assert_eq!(
        ///     profile.effective_splash_orientation(Orientation::Landscape),
        ///     Orientation::Portrait,
        ///     "explicit override"
        /// );
        /// ```
        #[inline]
        #[must_use = "use the resolved artwork orientation"]
        pub fn effective_splash_orientation(
            self,
            default: Orientation,
        ) -> Orientation {
            self.splash_orientation.unwrap_or(default)
        }

        /// Fixed 16-byte v2 profile. Tags 6..10 extend v2; old readers reject them.
        /// Legacy v1 keeps its frozen theme vocabulary 0..5. The last two bytes remain reserved and zero.
        /// Returns `None` for invalid durations; this format has no checksum or authenticity guarantee.
        ///
        /// # Examples
        ///
        /// ```
        /// use dashboard_config::startup::StartupProfile;
        /// let mut profile = StartupProfile::DEFAULT;
        /// assert_eq!(
        ///     profile.encode().map(|bytes| bytes.len()),
        ///     Some(16),
        ///     "fixed profile"
        /// );
        /// profile.status_ms = 2001;
        /// assert_eq!(StartupProfile::encode(profile), None, "status limit");
        /// ```
        #[inline]
        #[must_use = "invalid durations do not produce a profile"]
        pub fn encode(self) -> Option<[u8; 16]> {
            if !self.valid() {
                return None;
            }
            let mut bytes = [0; 16];
            bytes[..4].copy_from_slice(b"EASP");
            bytes[4] = 2;
            bytes[5] = self.theme.wire_tag();
            bytes[6] = match self.status {
                StartupStatus::Off => 0,
                StartupStatus::Brief => 1,
                StartupStatus::Detailed => 2,
            };
            bytes[7] = u8::from(self.loop_animation)
                | (u8::from(self.warning_led) << 1_u8)
                | (u8::from(self.interrupt_on_attention) << 2_u8);
            bytes[8..10].copy_from_slice(&self.status_ms.to_le_bytes());
            bytes[10..12].copy_from_slice(&self.duration_ms.to_le_bytes());
            bytes[12] = encode_orientation(self.status_orientation);
            bytes[13] = encode_orientation(self.splash_orientation);
            Some(bytes)
        }

        /// Admit exactly sixteen `bytes` of EASP v1/v2 and return a valid profile.
        /// Rejects trailing/truncated data, unknown tags/flags, reserved bytes and out-of-range timing.
        /// V1 permits only themes zero through five and inherited orientations; no asset is inspected.
        ///
        /// # Examples
        ///
        /// ```
        /// use dashboard_config::startup::StartupProfile;
        /// let profile = StartupProfile::DEFAULT;
        /// assert_eq!(
        ///     profile
        ///         .encode()
        ///         .and_then(|bytes| StartupProfile::decode(&bytes)),
        ///     Some(profile),
        ///     "round trip"
        /// );
        /// assert_eq!(StartupProfile::decode(&[]), None, "truncated input");
        /// ```
        #[inline]
        #[must_use = "reject malformed startup profiles"]
        pub fn decode(bytes: &[u8]) -> Option<Self> {
            let &[
                b'E',
                b'A',
                b'S',
                b'P',
                version @ (1 | 2),
                theme,
                status,
                flags,
                status_low,
                status_high,
                splash_low,
                splash_high,
                status_tag,
                splash_tag,
                0,
                0,
            ] = bytes
            else {
                return None;
            };
            if flags & !7 != 0 || (version == 1 && (status_tag != 0 || splash_tag != 0 || theme > 5)) {
                return None;
            }
            let profile = Self {
                theme: StartupTheme::from_wire_tag(theme)?,
                status: match status {
                    0 => StartupStatus::Off,
                    1 => StartupStatus::Brief,
                    2 => StartupStatus::Detailed,
                    _ => return None,
                },
                status_ms: u16::from_le_bytes([status_low, status_high]),
                duration_ms: u16::from_le_bytes([splash_low, splash_high]),
                loop_animation: flags & 1 != 0,
                warning_led: flags & 2 != 0,
                interrupt_on_attention: flags & 4 != 0,
                status_orientation: decode_orientation(status_tag).ok()?,
                splash_orientation: decode_orientation(splash_tag).ok()?,
            };
            profile.valid().then_some(profile)
        }
    }
}
/// Return the explicit EASP byte for `orientation`; zero means inheritance, one through four mounting.
///
/// Distinct status and splash overrides survive binary conversion in
/// [`every_override_pair_roundtrips_and_inheritance_resolves_independently`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/startup_profile.rs).
const fn encode_orientation(orientation: Option<Orientation>) -> u8 {
    match orientation {
        None => 0,
        Some(Orientation::Landscape) => 1,
        Some(Orientation::Portrait) => 2,
        Some(Orientation::LandscapeInverted) => 3,
        Some(Orientation::PortraitInverted) => 4,
    }
}

/// Returns the EASP orientation override for `value`, or inherited orientation for zero.
///
/// # Errors
/// Returns the unknown byte unchanged when it is outside 0..=4.
///
/// Distinct status and splash overrides survive binary conversion in
/// [`every_override_pair_roundtrips_and_inheritance_resolves_independently`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/startup_profile.rs).
const fn decode_orientation(value: u8) -> Result<Option<Orientation>, u8> {
    match value {
        0 => Ok(None),
        1 => Ok(Some(Orientation::Landscape)),
        2 => Ok(Some(Orientation::Portrait)),
        3 => Ok(Some(Orientation::LandscapeInverted)),
        4 => Ok(Some(Orientation::PortraitInverted)),
        _ => Err(value),
    }
}
