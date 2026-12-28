//! Single-line, byte-bounded summaries of native failures.
use dashboard_helper_protocol::Text;

/// Return a UTF-8 prefix of `value` with control characters replaced by spaces.
///
/// Reserve at most three bytes of the `N` byte budget for dots when truncated.
/// Reading at most one extra scalar distinguishes exact fit from overflow.
/// This is for display text only. Keep the unmodified bytes for admission.
///
/// [`report_controls_cannot_corrupt_a_wire_reason`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/diagnostics.rs)
/// retains both lines of a process failure without embedded terminal controls.
pub(super) fn summary<const N: usize>(value: &str) -> Text<N> {
    let line: String = value
        .chars()
        .take(N.saturating_add(1))
        .map(|symbol| if symbol.is_control() { ' ' } else { symbol })
        .collect();
    Text::summary(&line)
}

#[cfg(test)]
mod tests {
    //! Zero/small capacities, multibyte truncation and wire compatibility.
    use super::summary;
    use crate::fixture_checks::{check, check_eq};

    #[test]
    /// Native multi-line errors must remain admissible as a single inspection reason.
    ///
    /// # Errors
    /// Return an error for a retained control or a changed message.
    fn report_controls_cannot_corrupt_a_wire_reason() -> Result<(), String> {
        let line = summary::<32>("failed\r\nretry\u{1b}later\u{85}");
        check!(!line.as_str().chars().any(char::is_control), "control-free text");
        check!(line.as_str().contains("retry"), "keep the diagnostic");
        check_eq!(line.as_str(), "failed  retry later ", "one space per control");
        Ok(())
    }

    #[test]
    /// Assert exact-fit strings survive and truncation stays valid UTF-8 within every bound.
    ///
    /// # Errors
    /// Return an error for a damaged scalar or incorrect marker width.
    fn exact_bounds_preserve_text_and_truncation_preserves_utf8() -> Result<(), String> {
        check_eq!(summary::<4>("\u{1f600}").as_str(), "\u{1f600}", "exact fit");
        check_eq!(summary::<5>("\u{e9}\u{e9}\u{e9}").as_str(), "\u{e9}...", "whole scalar");
        check_eq!(summary::<2>("\u{e9}\u{e9}").as_str(), "..", "partial marker");
        check_eq!(summary::<0>("x").as_str(), "", "no room");
        check_eq!(summary::<8>("ok").as_str(), "ok", "short input");
        Ok(())
    }
}
