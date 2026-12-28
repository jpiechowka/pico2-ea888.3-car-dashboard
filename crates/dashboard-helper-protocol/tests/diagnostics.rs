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
//! Strict metadata-only relay schema and rolling monotonic rate-limit regressions.
#[cfg(test)]
#[path = "../../dashboard-config/tests/support/mod.rs"]
pub mod support;

#[cfg(test)]
mod tests {
    //! Check relay messages and monotonic rate limits without network I/O.
    use dashboard_helper_protocol::diagnostics::*;
    use dashboard_helper_protocol::{BoundedVec, Text, decode, encode};

    use super::support::{Checked as _, check, check_eq};
    /// Return bounded metadata with counters exceeding JavaScript's exact integer range.
    ///
    /// # Errors
    ///
    /// Return a rejected counter string if a fixture exceeds the wire limit.
    fn event() -> Result<Event, String> {
        Ok(Event {
            severity: Severity::Warn,
            category: Category::Storage,
            code: Code::StorageFailed,
            workspace: Workspace::Diagnostics,
            sequence: Text::new(u64::MAX.to_string()).checked()?,
            client_elapsed_ms: Text::new("9007199254740993").checked()?,
            accepted_revision: Text::new("7").checked()?,
        })
    }
    #[test]
    /// Preserve large decimal IDs while rejecting payload injection, unknown codes, noncanonical numbers and bounds.
    ///
    /// # Errors
    ///
    /// Return malformed event admission, altered counters, or rejection of the bounded valid request.
    fn strict_context_preserves_large_ids_and_rejects_extra_text() -> Result<(), String> {
        let request = Request {
            version: 1,
            events: BoundedVec::new(vec![event()?; 4]).checked()?,
        };
        let bytes = encode(&request).checked()?;
        check!(bytes.len() < REQUEST_BYTES);
        let parsed = decode::<Request>(&bytes).checked()?;
        check_eq!(parsed.events.first().checked()?, &event()?);
        let mut value = serde_json::to_value(&request).checked()?;
        let old = value
            .pointer_mut("/events/0")
            .checked()?
            .as_object_mut()
            .checked()?
            .insert("message".into(), "private data".into());
        check!(old.is_none(), "must add an unknown field");
        check!(decode::<Request>(&serde_json::to_vec(&value).checked()?).is_err());
        let mut forged = serde_json::to_value(&request).checked()?;
        *forged.pointer_mut("/events/0/code").checked()? = "https://secret".into();
        check!(decode::<Request>(&serde_json::to_vec(&forged).checked()?).is_err());
        let mut bad = event()?;
        bad.sequence = Text::new("+1").checked()?;
        check!(bad.validate().is_err());
        check!(decode::<Request>(&vec![b' '; REQUEST_BYTES + 1]).is_err());
        check!(BoundedVec::<Event, 4>::new(vec![event()?; 5]).is_err());
        Ok(())
    }
    #[test]
    /// Ten admitted timestamps fill a rolling second; backward time cannot refill and exact expiry can.
    ///
    /// # Errors
    ///
    /// Return early refill, a rejected initial burst or a missed exact expiry.
    fn rate_limit_is_rolling_and_backward_time_cannot_refill() -> Result<(), String> {
        let mut gate = RateGate::default();
        for _ in 0_u8..10 {
            check!(gate.admit(500));
        }
        check!(!gate.admit(499));
        check!(!gate.admit(1499));
        check!(gate.admit(1500));
        Ok(())
    }

    /// Exhausted u64 time cannot create capacity through wraparound or repeated backward observations.
    #[test]
    /// # Errors
    ///
    /// Return incorrect capacity at the timestamp ceiling or a refill after a backward observation.
    fn rate_gate_retains_capacity_at_clock_exhaustion() -> Result<(), String> {
        let mut gate = RateGate::default();
        for _ in 0_u8..10 {
            check!(gate.admit(u64::MAX - 1000));
        }
        check!(!gate.admit(u64::MAX - 1));
        for _ in 0_u8..10 {
            check!(gate.admit(u64::MAX));
        }
        for now in [u64::MAX, 0, u64::MAX - 1000] {
            check!(!gate.admit(now));
        }
        Ok(())
    }
}
