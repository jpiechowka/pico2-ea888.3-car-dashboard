//! In-place boot admission without a second full-size configuration temporary.
use core::fmt::{self, Debug, Formatter};

use super::ValidatedConfig;
use crate::codec::decode_current_into;
use crate::{BootConfig, Config, ConfigError};

/// Initialized, unpublished storage for one bounded configuration.
///
/// Loading fills this storage directly. Only a complete, canonical and
/// semantically validated document (or the reviewed default) is published.
/// The current envelope is required even when host JSON migration is enabled.
/// Place `ConfigSlot::new()` in constant static storage for firmware; a local
/// slot still occupies a full configuration on its caller's stack.
///
/// # Examples
///
/// ```
/// use dashboard_config::{ConfigError, ConfigSlot, default_config};
///
/// let mut slot = ConfigSlot::new();
/// let boot = slot.load_at_boot(b"");
/// assert_eq!(boot.fault, Some(ConfigError::Length), "missing header");
/// assert_eq!(boot.config.config(), &default_config(), "complete fallback");
/// ```
///
/// The unpublished storage remains private.
/// ```compile_fail,E0616
/// let slot = dashboard_config::ConfigSlot::new();
/// let config = slot.storage;
/// ```
/// A published borrow prevents reloading until its last use.
/// ```compile_fail,E0499
/// let mut slot = dashboard_config::ConfigSlot::new();
/// let first = slot.load_at_boot(b"");
/// let second = slot.load_at_boot(b"");
/// assert_eq!(first.fault, second.fault);
/// ```
pub struct ConfigSlot {
    /// Legally initialized unpublished storage; failed partial decode refills every field
    /// before this wrapper is exposed through a validated borrow.
    storage: BootConfig,
}

impl Debug for ConfigSlot {
    /// Report the last boot fault to `f`. Keep unpublished settings private
    /// even if decoding stopped halfway through a record.
    ///
    /// # Errors
    ///
    /// Return the sink error if either the structure name or fault cannot be written.
    ///
    /// The board label, fuel spelling and unpublished progress summaries are checked in
    /// [`diagnostic_identifiers_and_decoder_progress_remain_visible`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/src/lib.rs).
    #[inline]
    fn fmt(
        &self,
        f: &mut Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("ConfigSlot")
            .field("fault", &self.storage.fault)
            .finish_non_exhaustive()
    }
}

impl ConfigSlot {
    /// Returns an owned admitted fallback carrying `fault` after the host decoder fails.
    ///
    /// # Panics
    /// Panics if built-in settings no longer meet their storage or validation contract.
    ///
    /// Truncation preserves the fault alongside the full default in
    /// [`startup_loads_one_whole_document_or_persists_the_default_fault`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/boot.rs).
    pub(crate) fn into_default(
        mut self,
        fault: ConfigError,
    ) -> BootConfig {
        self.restore_default(fault);
        self.storage.config.publish_identity();
        self.storage
    }

    /// Replaces all draft settings and records `fault` without issuing a cache identity.
    ///
    /// # Panics
    /// Panics if the reviewed default exceeds a field capacity or fails admission.
    ///
    /// Every field is replaced on failed boot in
    /// [`failure_replaces_every_field_with_the_reviewed_default`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/slot.rs).
    fn restore_default(
        &mut self,
        fault: ConfigError,
    ) {
        self.storage.config.config.fill_default_config();
        let admission = ValidatedConfig::validate_ref(&self.storage.config.config)
            .map(|stoich| self.storage.config.stoich = stoich);
        assert_eq!(admission, Ok(()), "reviewed default configuration must validate");
        self.storage.fault = Some(fault);
    }

    /// Return initialized unpublished storage suitable for a firmware `static` initializer.
    /// The placeholder is intentionally invalid and has no public accessor until admission.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{ConfigError, ConfigSlot};
    /// let mut slot = ConfigSlot::new();
    /// assert_eq!(
    ///     slot.load_at_boot(&[]).fault,
    ///     Some(ConfigError::Length),
    ///     "empty storage selects the default"
    /// );
    /// ```
    #[inline]
    #[must_use = "retain the slot to load and borrow admitted settings"]
    pub const fn new() -> Self {
        Self {
            storage: BootConfig {
                config: ValidatedConfig {
                    config: Config::empty_config(),
                    stoich: 0.0,
                    cache_identity: None,
                    cache_status: crate::CacheIdentityStatus::Untracked,
                },
                fault: None,
            },
        }
    }

    /// Admit current-format `bytes` directly into the slot and return a borrow of the result.
    /// Any decode/canonical/validation failure completely restores reviewed defaults and
    /// retains the fault. Reload needs exclusive access; old borrows cannot survive it.
    /// Fresh cache issuance follows success/fallback; exhaustion preserves validity.
    ///
    /// # Panics
    /// Panics only if reviewed defaults violate validation; no host legacy migration occurs.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{ConfigError, ConfigSlot, default_config};
    /// let mut slot = ConfigSlot::new();
    /// let boot = slot.load_at_boot(&[1, 2]);
    /// assert_eq!(boot.fault, Some(ConfigError::Length), "truncated header");
    /// assert_eq!(boot.config.config(), &default_config(), "complete fallback");
    /// ```
    #[inline(never)]
    pub fn load_at_boot(
        &mut self,
        bytes: &[u8],
    ) -> &BootConfig {
        match decode_current_into(bytes, &mut self.storage.config.config) {
            Ok(stoich) => {
                self.storage.config.stoich = stoich;
                self.storage.fault = None;
            }
            Err(fault) => self.restore_default(fault),
        }
        self.storage.config.publish_identity();
        &self.storage
    }
}

impl Default for ConfigSlot {
    /// Return fresh unpublished storage, equivalent to [`Self::new`].
    ///
    /// Every field is replaced on failed boot in
    /// [`failure_replaces_every_field_with_the_reviewed_default`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/slot.rs).
    #[inline]
    fn default() -> Self { Self::new() }
}

// Config plus proof/fault metadata; whole-image RAM/stack checks run separately.
#[cfg(target_pointer_width = "32")]
/// Target slot storage ceiling; stack placement and whole-image headroom need separate checks.
const _: () = assert!(size_of::<ConfigSlot>() <= 14_620, "slot exceeds the boot budget");
