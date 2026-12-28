//! Studio adapter. Ui owns the mask across preview and editor replacement.
//!
//! # Examples
//!
//! ```rust
//! use dashboard_configurator::cache_reporting::report;
//! use dashboard_core::cache_diagnostics::{
//!     CacheExhaustionCause,
//!     CacheExhaustionSeen,
//!     CacheExhaustionStatus,
//! };
//! let mut seen = CacheExhaustionSeen::new();
//! let status = CacheExhaustionStatus::from_cause(CacheExhaustionCause::ConfigIssuer);
//! let mut visible = Vec::new();
//! let mut console = Vec::new();
//! assert_eq!(
//!     {
//!         report(
//!             &mut seen,
//!             status,
//!             |event| visible.push(event),
//!             |event| console.push(event),
//!         );
//!         visible.as_slice()
//!     },
//!     [CacheExhaustionCause::ConfigIssuer],
//!     "report the cause"
//! );
//! assert_eq!(console, visible, "same cause in both sinks");
//! ```
use dashboard_core::cache_diagnostics::{CacheExhaustionCause, CacheExhaustionSeen, CacheExhaustionStatus};

/// Observe `status` through persistent `seen` and invoke `visible_warning`, then
/// `console_warning`, once for each newly observed cause. Returns no value.
///
/// Replacing an editor must not reset `seen`.
///
/// # Panics
/// A callback panic interrupts delivery. The mask already includes all causes from this observation.
///
/// # Examples
///
/// ```
/// use dashboard_configurator::cache_reporting::report;
/// use dashboard_core::cache_diagnostics::{
///     CacheExhaustionCause,
///     CacheExhaustionSeen,
///     CacheExhaustionStatus,
/// };
/// let mut seen = CacheExhaustionSeen::new();
/// let cause = CacheExhaustionCause::ConfigIssuer;
/// let status = CacheExhaustionStatus::from_cause(cause);
/// let mut warnings = Vec::new();
/// let mut console = Vec::new();
/// let deliveries = [status, status].map(|observation| {
///     report(
///         &mut seen,
///         observation,
///         |event| warnings.push(event),
///         |event| console.push(event),
///     );
///     (warnings.len(), console.len())
/// });
/// assert_eq!(
///     deliveries,
///     [(1_usize, 1_usize); 2],
///     "repeat reports must reach neither sink"
/// );
/// assert_eq!(warnings, [cause], "one visible warning");
/// assert_eq!(console, [cause], "one console warning");
/// ```
#[inline]
pub fn report<Visible, Console>(
    seen: &mut CacheExhaustionSeen,
    status: CacheExhaustionStatus,
    mut visible_warning: Visible,
    mut console_warning: Console,
) where
    Visible: FnMut(CacheExhaustionCause),
    Console: FnMut(CacheExhaustionCause),
{
    for cause in seen.observe(status).causes() {
        visible_warning(cause);
        console_warning(cause);
    }
}
