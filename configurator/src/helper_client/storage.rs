//! Storage observations do not confer deletion or firmware authority.
use dashboard_helper_protocol::{AttemptId, BuildAttemptState, BuildStorage, Wire as _};
use serde::Deserialize;

#[derive(Clone, Debug)]
/// Validated storage snapshot or the helper's bounded conflict/unavailability result.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::helper_client::BuildStorageView;
/// let response = BuildStorageView::decode(br#"{"error":"BuildStorageBusy"}"#);
/// assert!(response.is_ok(), "recognized conflict");
/// if let Ok(view) = response {
///     assert!(
///         BuildStorageView::explanation(&view).contains("Refresh"),
///         "wait for the active job"
///     );
///     assert!(
///         BuildStorageView::cleanup_id(&view, &"a".repeat(32)).is_none(),
///         "no current storage evidence"
///     );
/// }
/// assert!(BuildStorageView::decode(b"{}").is_err(), "missing report");
/// ```
pub enum BuildStorageView {
    /// Complete validated report with unique attempt IDs.
    Ready(
        /// Validated metadata snapshot; eligibility still needs server rechecking.
        BuildStorage,
    ),
    /// An active helper operation prevents a current storage snapshot.
    Busy,
    /// Storage identity/content needs manual review and must remain intact.
    Quarantined,
    /// Inspection failed without establishing storage contents.
    Unavailable,
}
impl BuildStorageView {
    /// Returns a validated storage view from JSON `bytes`, enforcing the protocol
    /// byte bound and unique attempt IDs. Recognizes only the three exact conflict
    /// tags; malformed, oversized, invalid or unknown responses return diagnostics.
    ///
    /// # Errors
    ///
    /// Malformed or oversized reports, repeated attempt identities and unknown conflicts are rejected.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::helper_client::BuildStorageView;
    /// let response = BuildStorageView::decode(br#"{"error":"BuildStorageBusy"}"#);
    /// assert!(response.is_ok(), "recognized conflict");
    /// if let Ok(view) = response {
    ///     assert!(
    ///         BuildStorageView::explanation(&view).contains("Refresh"),
    ///         "wait for the active job"
    ///     );
    ///     assert!(
    ///         BuildStorageView::cleanup_id(&view, &"a".repeat(32)).is_none(),
    ///         "no current storage evidence"
    ///     );
    /// }
    /// assert!(BuildStorageView::decode(b"{}").is_err(), "missing report");
    /// ```
    #[inline]
    pub fn decode(bytes: &[u8]) -> Result<Self, &'static str> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        /// Exact one-field conflict envelope; additional fields are rejected.
        struct Conflict {
            /// Server conflict tag, matched against the explicit supported list.
            error: String,
        }
        if bytes.len() > BuildStorage::MAX_BYTES {
            return Err("Build storage response exceeds its size limit");
        }
        if let Ok(report) = serde_json::from_slice::<BuildStorage>(bytes) {
            report.validate().map_err(|_cause| "Invalid build storage metadata")?;
            for (index, attempt) in report.attempts.iter().enumerate() {
                if report
                    .attempts
                    .iter()
                    .take(index)
                    .any(|other| other.attempt_id == attempt.attempt_id)
                {
                    return Err("Duplicate build storage identity");
                }
            }
            return Ok(Self::Ready(report));
        }
        let error: Conflict = serde_json::from_slice(bytes).map_err(|_cause| "Invalid build storage response")?;
        match error.error.as_str() {
            "BuildStorageBusy" => Ok(Self::Busy),
            "BuildStorageQuarantined" => Ok(Self::Quarantined),
            "BuildStorageUnavailable" => Ok(Self::Unavailable),
            _ => Err("Unrecognized build storage response"),
        }
    }

    /// Return the admitted report for display and cleanup selection.
    ///
    /// # Errors
    /// Busy, quarantined and unavailable observations have only a user-facing explanation.
    ///
    /// A busy response supplies refresh guidance without exposing an attempt to delete.
    /// See [`busy_status_never_offers_cleanup`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/helper_client/storage.rs).
    const fn report(&self) -> Result<&BuildStorage, &'static str> {
        match self {
            Self::Ready(report) => Ok(report),
            Self::Busy => Err("A helper operation is using storage. Refresh after its stages finish."),
            Self::Quarantined => {
                Err(
                    "Unrecognized or interrupted build storage needs manual review. Studio kept it intact; check the \
                     helper terminal and build-storage guide before removing files.",
                )
            }
            Self::Unavailable => Err("Build storage could not be inspected. Check the helper terminal, then refresh."),
        }
    }

    /// Returns the report's reason or a static actionable explanation for this state.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::helper_client::BuildStorageView;
    /// let response = BuildStorageView::decode(br#"{"error":"BuildStorageBusy"}"#);
    /// assert!(response.is_ok(), "recognized conflict");
    /// if let Ok(view) = response {
    ///     assert!(
    ///         BuildStorageView::explanation(&view).contains("Refresh"),
    ///         "wait for the active job"
    ///     );
    ///     assert!(
    ///         BuildStorageView::cleanup_id(&view, &"a".repeat(32)).is_none(),
    ///         "no current storage evidence"
    ///     );
    /// }
    /// assert!(BuildStorageView::decode(b"{}").is_err(), "missing report");
    /// ```
    #[must_use = "display the current storage status"]
    #[inline]
    pub fn explanation(&self) -> &str {
        self.report()
            .map_or_else(|reason| reason, |report| report.reason.as_str())
    }

    /// The server rechecks ownership and live readers immediately before deletion.
    /// Returns the matching `id` only from a Ready report when unprotected and not
    /// Incomplete; otherwise `None`. This is UI eligibility, not deletion authority.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::helper_client::BuildStorageView;
    /// let response = BuildStorageView::decode(br#"{"error":"BuildStorageBusy"}"#);
    /// assert!(response.is_ok(), "recognized conflict");
    /// if let Ok(view) = response {
    ///     assert!(
    ///         BuildStorageView::explanation(&view).contains("Refresh"),
    ///         "wait for the active job"
    ///     );
    ///     assert!(
    ///         BuildStorageView::cleanup_id(&view, &"a".repeat(32)).is_none(),
    ///         "no current storage evidence"
    ///     );
    /// }
    /// assert!(BuildStorageView::decode(b"{}").is_err(), "missing report");
    /// ```
    #[must_use = "check cleanup eligibility before submitting a request"]
    #[inline]
    pub fn cleanup_id(
        &self,
        id: &str,
    ) -> Option<AttemptId> {
        let report = self.report().ok()?;
        report
            .attempts
            .iter()
            .find(|attempt| {
                attempt.attempt_id.as_str() == id
                    && !attempt.protected
                    && attempt.state != BuildAttemptState::Incomplete
            })
            .map(|attempt| attempt.attempt_id.clone())
    }
}

#[cfg(test)]
mod tests {
    //! Local storage evidence without filesystem access.
    use super::BuildStorageView;
    use crate::fixture_checks::{Checked as _, check};
    /// Returns unit if a busy report supplies guidance and no cleanup identity.
    ///
    /// # Errors
    /// Return a decoding error, missing guidance or unintended authorization.
    #[test]
    fn busy_status_never_offers_cleanup() -> Result<(), String> {
        let view = BuildStorageView::decode(br#"{"error":"BuildStorageBusy"}"#).checked()?;
        check!(view.explanation().contains("Refresh"));
        check!(view.cleanup_id(&"a".repeat(32)).is_none());
        Ok(())
    }
}
