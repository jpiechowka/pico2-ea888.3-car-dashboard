//! Runtime-only exact identities. Never serialized or derived from an address.
use core::num::NonZeroU32;
use core::sync::atomic::{AtomicU32, Ordering};

#[cfg(not(target_has_atomic = "32"))]
compile_error!("configuration cache identities require 32-bit atomics");

/// Process-local immutable-configuration cache key; equality is exact, not a content hash.
/// Clones retain identity. Never serialize, reuse across processes or infer publication ordering.
///
/// # Examples
///
/// ```
/// use dashboard_config::{ConfigCacheIdentity, default_config, validate};
/// let settings = validate(default_config())?;
/// let key: Option<ConfigCacheIdentity> = settings.cache_identity();
/// assert_eq!(
///     key,
///     settings.clone().cache_identity(),
///     "cloning preserves identity"
/// );
/// # Ok::<(), dashboard_config::ValidationError>(())
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConfigCacheIdentity(
    /// Nonzero issued ordinal; `u32::MAX` remains the exhaustion sentinel.
    NonZeroU32,
);

/// Whether caching may use an exact issued configuration identity.
///
/// # Examples
///
/// ```
/// use dashboard_config::{CacheIdentityStatus, default_config, validate};
/// let settings = validate(default_config())?;
/// assert_eq!(
///     settings.cache_identity_status(),
///     CacheIdentityStatus::Tracked,
///     "fresh issuer"
/// );
/// # Ok::<(), dashboard_config::ValidationError>(())
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CacheIdentityStatus {
    /// A valid process-local key was issued.
    Tracked,
    /// No issuance has been attempted for this storage state.
    Untracked,
    /// Issuer exhausted permanently; configuration remains valid but caches must bypass.
    Exhausted,
}

/// Monotonic issuer; relaxed atomics ensure uniqueness only, not data publication.
struct Issuer(
    /// Next ordinal; starts at one and stops permanently at `u32::MAX`.
    AtomicU32,
);
/// Failure to allocate a fresh cache key; never a configuration-validation error.
#[derive(Debug, PartialEq, Eq)]
enum IssueError {
    /// No further ordinals can be issued without risking identity reuse.
    Exhausted,
}
impl Issuer {
    /// Construct an issuer with next ordinal `next`; returns private counter state.
    /// Only nonzero ordinals are issued; invalid zero is rejected.
    ///
    /// The terminal ordinal is issued only once in
    /// [`last_success_is_not_exhaustion_and_failure_is_permanent`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/src/cache_identity.rs).
    const fn new(next: u32) -> Self { Self(AtomicU32::new(next)) }

    /// Return a unique nonzero key or permanent exhaustion; never wraps or reuses keys.
    /// The final issued key is `u32::MAX - 1`. Does not publish associated configuration bytes.
    ///
    /// # Errors
    /// Returns exhaustion when the counter is zero or cannot advance.
    ///
    /// The terminal ordinal is issued only once in
    /// [`last_success_is_not_exhaustion_and_failure_is_permanent`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/src/cache_identity.rs).
    fn issue(&self) -> Result<ConfigCacheIdentity, IssueError> {
        let ordinal = self
            .0
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |next| {
                NonZeroU32::new(next)?.get().checked_add(1)
            })
            .map_err(|_terminal| IssueError::Exhausted)?;
        NonZeroU32::new(ordinal)
            .map(ConfigCacheIdentity)
            .ok_or(IssueError::Exhausted)
    }

    #[cfg(test)]
    /// Return isolated test state beginning at nonzero `next`, without exhausting the global issuer.
    const fn with_next_for_test(next: u32) -> Self { Self::new(next) }
}
/// Global process-lifetime identity source; zero is never an initial state.
static ISSUER: Issuer = Issuer::new(1);

impl ConfigCacheIdentity {
    /// Returns a fresh process key or `None` on permanent exhaustion.
    /// No configuration bytes are synchronized by this operation.
    ///
    /// The terminal ordinal is issued only once in
    /// [`last_success_is_not_exhaustion_and_failure_is_permanent`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/src/cache_identity.rs).
    pub(crate) fn issue() -> Option<Self> {
        // Exhaustion is the only issue error. Publication turns None into
        // CacheIdentityStatus::Exhausted and disables caching.
        ISSUER.issue().ok()
    }

    /// Returns the final two issuance results starting at `u32::MAX - 1`.
    /// The first contains a key and the second must indicate exhaustion.
    #[cfg(test)]
    pub(crate) fn terminal_issuance() -> [Option<Self>; 2] {
        let issuer = Issuer::with_next_for_test(u32::MAX - 1);
        [issuer.issue().ok(), issuer.issue().ok()]
    }
}

#[cfg(test)]
/// Counter-terminal-state regression independent of the global issuer.
mod tests {
    use super::*;
    #[test]
    /// The final valid ordinal succeeds exactly once; repeated later attempts remain errors.
    ///
    /// # Panics
    /// Panics if the final nonzero key is skipped or issued twice.
    fn last_success_is_not_exhaustion_and_failure_is_permanent() {
        let issuer = Issuer::with_next_for_test(u32::MAX - 1);
        assert_eq!(issuer.issue().map(|key| key.0.get()), Ok(u32::MAX - 1));
        assert_eq!(issuer.issue(), Err(IssueError::Exhausted));
        assert_eq!(issuer.issue(), Err(IssueError::Exhausted));
    }
}
