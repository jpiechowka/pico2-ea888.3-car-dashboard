//! In-place boot admission without a second full-size configuration temporary.
use super::{ValidatedConfig, validate_ref};
use crate::BootConfig;
use crate::codec::decode_current_into;
use crate::defaults::{empty_config, fill_default_config};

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

impl core::fmt::Debug for ConfigSlot {
    /// Report the last boot fault to `formatter`. Keep unpublished settings private
    /// even if decoding stopped halfway through a record.
    ///
    /// # Errors
    ///
    /// Return the sink error if either the structure name or fault cannot be written.
    #[inline]
    fn fmt(
        &self,
        formatter: &mut core::fmt::Formatter<'_>,
    ) -> core::fmt::Result {
        formatter
            .debug_struct("ConfigSlot")
            .field("fault", &self.storage.fault)
            .finish_non_exhaustive()
    }
}

impl ConfigSlot {
    /// Return initialized unpublished storage suitable for a firmware `static` initializer.
    /// The placeholder is intentionally invalid and has no public accessor until admission.
    pub const fn new() -> Self {
        Self {
            storage: BootConfig {
                config: ValidatedConfig {
                    config: empty_config(),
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
    /// Panics only if reviewed defaults violate validation; no host legacy migration occurs.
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
            Err(fault) => {
                fill_default_config(&mut self.storage.config.config);
                self.storage.config.stoich =
                    validate_ref(&self.storage.config.config).expect("reviewed default configuration");
                self.storage.fault = Some(fault);
            }
        }
        self.storage.config.publish_identity();
        &self.storage
    }
}

impl Default for ConfigSlot {
    /// Return fresh unpublished storage, equivalent to [`Self::new`].
    fn default() -> Self { Self::new() }
}

// Config plus proof/fault metadata; whole-image RAM/stack checks run separately.
#[cfg(target_pointer_width = "32")]
/// Target slot storage ceiling; stack placement and whole-image headroom need separate checks.
const _: () = assert!(size_of::<ConfigSlot>() <= 14_620);
