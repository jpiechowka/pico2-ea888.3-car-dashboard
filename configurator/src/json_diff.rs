//! Read-only bounded comparison of strictly typed current configurations.
//!
//! # Examples
//!
//! ```
//! use dashboard_configurator::json_diff::diff_configs;
//! use dashboard_config::default_config;
//! let before=default_config();
//! let mut candidate=before.clone();
//! candidate.reduced_motion = !before.reduced_motion;
//! let diff=diff_configs(&before,&candidate);
//! assert!(matches!(diff,Ok(report) if report.changes.len()==1),"one change");
//! ```
use alloc::collections::{BTreeMap, BTreeSet};
use core::fmt::Display;
use std::io::{self, Write};

use dashboard_config::{
    Config,
    ConfigError,
    DensityReference,
    Fuel,
    GraphRange,
    MAX_JSON_BYTES,
    parse_current_json_candidate,
};
use serde_json::Value;

/// Maximum retained differences; traversal still counts omitted changes exactly.
const PATH_LIMIT: usize = 512;
/// Maximum UTF-8 prefix bytes retained for each before/after JSON value summary.
const SUMMARY_BYTES: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Structural change classification; ambiguous IDs force index-based comparison.
///
/// # Examples
///
/// ```
/// use dashboard_config::default_config;
/// use dashboard_configurator::json_diff::{DiffKind, diff_configs};
/// let before = default_config();
/// let mut candidate = before.clone();
/// candidate.reduced_motion = !before.reduced_motion;
/// let kind = diff_configs(&before, &candidate)
///     .map(|report| report.changes.first().map(|entry| entry.kind));
/// assert_eq!(
///     kind,
///     Ok(Some(DiffKind::Changed)),
///     "same key, different value"
/// );
/// ```
pub enum DiffKind {
    /// Candidate contains a value absent from accepted configuration.
    Added,
    /// Accepted configuration contains a value absent from candidate.
    Removed,
    /// Both sides exist but differ in scalar value or structural type.
    Changed,
    /// Shared uniquely identified views/widgets occur in a different order.
    Reordered,
    /// View/widget identities are missing or repeated, so indexed changes cannot be matched by ID.
    Ambiguous,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// JSON document in which a diff entry's indexed pointer must be resolved.
///
/// # Examples
///
/// ```
/// use dashboard_configurator::json_diff::PointerSide;
/// assert_eq!(
///     PointerSide::Accepted.label(),
///     "Pointer in accepted JSON",
///     "removals"
/// );
/// ```
pub enum PointerSide {
    /// Removed value is addressed in accepted configuration.
    Accepted,
    /// Present candidate value, including explicit null, is addressed in candidate JSON.
    Candidate,
}
impl PointerSide {
    /// Returns the UI label naming the document that owns this pointer.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_configurator::json_diff::PointerSide;
    /// assert_eq!(
    ///     PointerSide::Candidate.label(),
    ///     "Pointer in candidate JSON",
    ///     "present values"
    /// );
    /// ```
    #[inline]
    #[must_use = "Display the pointer owner."]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Accepted => "Pointer in accepted JSON",
            Self::Candidate => "Pointer in candidate JSON",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Bounded serialized JSON prefix for presentation, never a parseable-value guarantee.
///
/// # Examples
///
/// ```
/// use dashboard_config::default_config;
/// use dashboard_configurator::json_diff::{ValueSummary, diff_configs};
/// let before = default_config();
/// let mut candidate = before.clone();
/// candidate.reduced_motion = !before.reduced_motion;
/// let summary =
///     diff_configs(&before, &candidate).map(|report| report.changes.into_iter().next()?.after);
/// assert_eq!(
///     summary,
///     Ok(Some(ValueSummary {
///         text: "true".to_owned(),
///         truncated: false
///     })),
///     "complete Boolean"
/// );
/// ```
pub struct ValueSummary {
    /// At most 256 UTF-8 bytes; truncation can omit closing quotes/brackets.
    pub text: String,
    /// Serializer output exceeded byte capacity; `text` is an incomplete prefix.
    pub truncated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// One indexed JSON change plus optional bounded before/after presentation values.
///
/// # Examples
///
/// ```
/// use dashboard_configurator::json_diff::{DiffEntry,diff_configs};
/// use dashboard_config::default_config;
/// let before=default_config();
/// let mut candidate=before.clone();
/// candidate.reduced_motion = !before.reduced_motion;
/// let entry=diff_configs(&before,&candidate).map(|report|report.changes.into_iter().next());
/// assert!(matches!(entry,Ok(Some(DiffEntry{pointer,object_label:None,kind:_,before:Some(_),after:Some(_)})) if pointer=="/reduced_motion"),"existing property");
/// ```
pub struct DiffEntry {
    /// Indexed pointer in `Self::pointer_side`, including ambiguous additions/removals.
    pub pointer: String,
    /// Human-readable view/widget ID and label; never used as a JSON pointer segment.
    pub object_label: Option<String>,
    /// Added/removed/changed/reordered or identity-ambiguous comparison result.
    pub kind: DiffKind,
    /// Accepted value summary; `None` means absent, distinct from JSON null.
    pub before: Option<ValueSummary>,
    /// Candidate value summary; `None` means absent and points at the accepted side.
    pub after: Option<ValueSummary>,
}
impl DiffEntry {
    /// Absent candidate values address accepted JSON. JSON null is a present
    /// value summary, so it still addresses candidate JSON when present there.
    /// Returns the document that owns this entry's indexed pointer.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::default_config;
    /// use dashboard_configurator::json_diff::{DiffEntry, PointerSide, diff_configs};
    /// let before = default_config();
    /// let mut candidate = before.clone();
    /// candidate.widgets.clear();
    /// let removed = diff_configs(&before, &candidate);
    /// assert!(matches!(removed, Ok(report) if report.changes.first().is_some_and(|entry| DiffEntry::pointer_side(entry)==PointerSide::Accepted)), "resolve a removed widget");
    /// ```
    #[inline]
    #[must_use = "Resolve the pointer in the indicated document."]
    pub const fn pointer_side(&self) -> PointerSide {
        if self.after.is_none() {
            PointerSide::Accepted
        } else {
            PointerSide::Candidate
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
/// At most 512 structural changes plus the exact number omitted by that limit.
///
/// # Examples
///
/// ```
/// use dashboard_config::default_config;
/// use dashboard_configurator::json_diff::{DiffReport, diff_configs};
/// let before = default_config();
/// assert_eq!(
///     diff_configs(&before, &before),
///     Ok(DiffReport::default()),
///     "no retained or omitted changes"
/// );
/// ```
pub struct DiffReport {
    /// Retained differences in deterministic traversal order.
    pub changes: Vec<DiffEntry>,
    /// Further differences counted after retained-entry capacity was reached.
    pub omitted: usize,
}

/// Escape one RFC6901 segment. Object identities never become path segments.
/// Returns `key` with `~` then `/` escaped, preserving all other characters.
/// See [JSON Pointer section 3](https://www.rfc-editor.org/rfc/rfc6901#section-3).
///
/// # Examples
///
/// ```
/// use dashboard_configurator::json_diff::pointer_segment;
/// assert_eq!(
///     pointer_segment("a~/b"),
///     "a~0~1b",
///     "escape tilde before slash"
/// );
/// ```
#[inline]
#[must_use = "Use the escaped pointer segment."]
pub fn pointer_segment(key: &str) -> String { key.replace('~', "~0").replace('/', "~1") }

/// Original-byte typed parsing must precede any generic structural expansion.
/// Returns differences between `accepted` and strictly parsed candidate `bytes`.
///
/// Parse the original bytes first, then check numeric representability as in [`diff_configs`].
///
/// # Errors
/// Parse, encoding and length errors propagate. Nonfinite numeric inputs return
/// [`ConfigError::Output`] because JSON cannot represent them. Comparison does
/// not approve semantic validity or mutate the accepted configuration.
///
/// # Examples
///
/// ```
/// use dashboard_config::default_config;
/// use dashboard_configurator::json_diff::diff_json;
/// let before = default_config();
/// assert!(
///     diff_json(&before, b"{}").is_err(),
///     "an incomplete document cannot be compared"
/// );
/// ```
#[inline]
pub fn diff_json(
    accepted: &Config,
    bytes: &[u8],
) -> Result<DiffReport, ConfigError> {
    let candidate = parse_current_json_candidate(bytes)?;
    diff_configs(accepted, &candidate)
}

/// Return a bounded structural comparison of typed `accepted` and `candidate`.
///
/// Both sides must be representable as JSON. Finite out-of-range numbers and
/// missing orientation overrides remain inspectable without semantic validation.
/// Use [`diff_json`] for incoming candidate bytes.
///
/// # Errors
/// Return [`ConfigError::Output`] before serialization when either side contains
/// a nonfinite number that `serde_json` would silently replace with null.
/// Each side must encode within `MAX_JSON_BYTES`. Length and reparse errors propagate.
///
/// # Examples
///
/// ```
/// use dashboard_configurator::json_diff::diff_configs;
/// use dashboard_config::{validate,ConfigError,Fuel,default_config};
/// let before = default_config();
/// let mut candidate = before.clone();
/// candidate.fuel = Fuel::Stoichiometric { ratio: f32::NAN };
/// assert_eq!(diff_configs(&before, &candidate),Err(ConfigError::Output),"NaN would become null");
/// candidate.fuel = Fuel::Stoichiometric { ratio: 0.0 };
/// let compared = diff_configs(&before, &candidate);
/// let admitted = validate(candidate);
/// assert!(matches!((compared,admitted),(Ok(report), Err(_)) if !report.changes.is_empty()),"finite invalid edits remain inspectable");
/// ```
#[inline]
pub fn diff_configs(
    accepted: &Config,
    candidate: &Config,
) -> Result<DiffReport, ConfigError> {
    /// Return generic JSON for bounded typed `config`.
    ///
    /// A decimal edit maps to one leaf in the bounded typed document in
    /// [`equal_and_scalar_changes_compare_typed_values_at_real_pointers`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/tests/json_diff.rs).
    ///
    /// # Errors
    /// Reject serialization or length failure. Preserve reparse line and column diagnostics.
    fn value(config: &Config) -> Result<Value, ConfigError> {
        let bytes = serde_json::to_vec(config).map_err(|_encoding| ConfigError::Length)?;
        if bytes.len() > MAX_JSON_BYTES {
            return Err(ConfigError::Length);
        }
        serde_json::from_slice(&bytes).map_err(|error| {
            ConfigError::Json {
                line: error.line(),
                column: error.column(),
            }
        })
    }
    if !finite_numbers(accepted) || !finite_numbers(candidate) {
        return Err(ConfigError::Output);
    }
    let before = value(accepted)?;
    let after = value(candidate)?;
    let mut report = DiffReport::default();
    report.walk(Some(&before), Some(&after), &Paths::default(), None, false);
    Ok(report)
}

/// Return whether every floating-point value emitted for `config` is finite.
///
/// Follow the configuration serializers, not the current widget capabilities.
/// Inactive warning thresholds still serialize, while only active band slots
/// appear in JSON. Composition provenance never suppresses a density field.
/// This read-only scan covers at most 64 widgets with three bands each.
///
/// An inactive warning and the last active band are checked in
/// [`nonfinite_widget_values_never_become_null`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/json_diff.rs).
fn finite_numbers(config: &Config) -> bool {
    let fuel_ok = match config.fuel {
        Fuel::EquivalentGasoline => true,
        Fuel::Stoichiometric { ratio } => ratio.is_finite(),
        Fuel::MassBlend { origin: _, inputs } | Fuel::VolumeBlend { origin: _, inputs } => {
            inputs.percent.is_finite()
                && inputs.gasoline_stoich.is_finite()
                && inputs.ethanol_stoich.is_finite()
                && inputs.gasoline_density.is_finite()
                && inputs.ethanol_density.is_finite()
                && match inputs.density_reference {
                    DensityReference::UnknownAssumed => true,
                    DensityReference::CommonCelsius(degrees) => degrees.is_finite(),
                }
        }
    };
    fuel_ok
        && config.widgets.iter().all(|widget| {
            let graph_ok = match widget.display.graph_range {
                GraphRange::Auto => true,
                GraphRange::Fixed { min, max } => min.is_finite() && max.is_finite(),
            };
            let warning = &widget.warning;
            graph_ok
                && widget.gauge.min.is_finite()
                && widget.gauge.max.is_finite()
                && warning.trigger.is_finite()
                && warning.clear.is_finite()
                && warning.min_load_percent.is_finite()
                && warning.advanced.trigger_high.is_finite()
                && warning.advanced.clear_high.is_finite()
                && widget.advanced.reference.is_finite()
                && widget
                    .advanced
                    .bands()
                    .iter()
                    .all(|band| band.min.is_finite() && band.max.is_finite())
        })
}

/// Serializer sink that keeps a fixed byte prefix and stops at its first overflow.
struct SummarySink {
    /// Raw prefix, possibly ending inside UTF-8 until [`summary`] trims it.
    bytes: Vec<u8>,
    /// At least one write exceeded remaining capacity.
    truncated: bool,
}
impl Write for SummarySink {
    /// Return the number of bytes accepted from `buf`, setting truncation on a short write.
    ///
    /// A 257-byte request first accepts 256 bytes in
    /// [`summary_write_reports_partial_progress`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/json_diff.rs).
    ///
    /// # Errors
    /// Reject nonempty input when full without accepting any bytes on that call.
    fn write(
        &mut self,
        buf: &[u8],
    ) -> io::Result<usize> {
        let available = SUMMARY_BYTES.saturating_sub(self.bytes.len());
        let count = available.min(buf.len());
        if count < buf.len() {
            self.truncated = true;
            if count == 0 {
                return Err(io::Error::other("summary capacity"));
            }
        }
        let (prefix, _rest) = buf.split_at(count);
        self.bytes.extend_from_slice(prefix);
        Ok(count)
    }

    /// Returns `Ok(())`; the memory-only sink has no deferred output to flush.
    ///
    /// Flushing after overflow leaves the retained prefix intact in
    /// [`summary_write_reports_partial_progress`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/json_diff.rs).
    fn flush(&mut self) -> io::Result<()> { Ok(()) }
}
/// Returns a ≤256-byte serialized prefix of `value`, trimming any final partial
/// UTF-8 scalar and exposing truncation. The prefix need not be complete JSON.
///
/// An incomplete two-byte scalar is dropped from the retained prefix in
/// [`utf8_summary_never_ends_inside_a_character`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/json_diff.rs).
fn summary(value: &Value) -> ValueSummary {
    let mut sink = SummarySink {
        bytes: Vec::with_capacity(SUMMARY_BYTES),
        truncated: false,
    };
    if serde_json::to_writer(&mut sink, value).is_err() {
        sink.truncated = true;
    }
    // A short write may split a multibyte scalar. Keep only the valid prefix.
    let text = String::from_utf8(sink.bytes).unwrap_or_else(|error| {
        let (prefix, _suffix) = error.as_bytes().split_at(error.utf8_error().valid_up_to());
        String::from_utf8_lossy(prefix).into_owned()
    });
    ValueSummary {
        text,
        truncated: sink.truncated,
    }
}

/// Ordered identifiers and exact source locations from the same immutable array.
struct Ids<'array> {
    /// Array order used to distinguish shifted survivors from reordering.
    order: Vec<u64>,
    /// Original index and object for each unique unsigned ID.
    objects: BTreeMap<u64, (usize, &'array Value)>,
}

/// Return the verified identities in `array`, or `None` for a missing, invalid or duplicate ID.
///
/// Duplicate widget IDs force indexed comparison in
/// [`duplicate_ids_fall_back_to_ambiguous_indexed_entries`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/tests/json_diff.rs).
fn ids(array: &[Value]) -> Option<Ids<'_>> {
    let mut order = Vec::with_capacity(array.len());
    let mut objects = BTreeMap::new();
    for (index, object) in array.iter().enumerate() {
        let id = object.get("id")?.as_u64()?;
        if objects.insert(id, (index, object)).is_some() {
            return None;
        }
        order.push(id);
    }
    Some(Ids { order, objects })
}

/// Keep both indexed paths when an identified object changes position.
#[derive(Default)]
struct Paths {
    /// Candidate pointer, also correct in accepted JSON unless an ancestor moved.
    candidate: String,
    /// Original pointer for a moved object and its descendants.
    accepted: Option<String>,
}
impl Paths {
    /// Return the child pointers after appending an escaped key or numeric `segment`.
    ///
    /// A nested removal follows the original widget position in
    /// [`removed_band_tracks_accepted_widget_index`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/json_diff.rs).
    fn child<Segment>(
        &self,
        segment: Segment,
    ) -> Self
    where
        Segment: Display,
    {
        Self {
            candidate: format!("{}/{segment}", self.candidate),
            accepted: self.accepted.as_ref().map(|base| format!("{base}/{segment}")),
        }
    }
}

/// Returns a view/widget display label for `value` under `path`, appending an
/// indexed-identity warning when `ambiguous`.
///
/// Missing ID/name uses zero/empty text;
/// only `/views` selects view wording, all other caller paths denote widgets.
///
/// Tail removals retain the displayed identity of the accepted object in
/// [`ambiguous_tail_pointers_identify_the_present_document_and_displayed_side`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/tests/json_diff.rs).
fn label(
    path: &str,
    value: &Value,
    ambiguous: bool,
) -> String {
    let kind = if path == "/views" { "view" } else { "widget" };
    let id = value.get("id").and_then(Value::as_u64).unwrap_or(0);
    let name = value
        .get(if kind == "view" { "name" } else { "label" })
        .and_then(Value::as_str)
        .unwrap_or("");
    format!(
        "{kind} {id}: {name}{}",
        if ambiguous { " (ambiguous ID; indexed)" } else { "" }
    )
}
impl DiffReport {
    /// Append `kind` at indexed `path` with optional `object_label` and bounded
    /// `before`/`after` summaries. At capacity, increment omitted without allocation.
    ///
    /// The 513th change increments only the omitted count in
    /// [`retained_paths_stop_at_512_but_omitted_count_is_exact`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/tests/json_diff.rs).
    fn add(
        &mut self,
        before: Option<&Value>,
        after: Option<&Value>,
        path: &str,
        object_label: Option<&str>,
        kind: DiffKind,
    ) {
        if self.changes.len() == PATH_LIMIT {
            // Traversal is bounded by two 128 KiB inputs: this count is exact.
            self.omitted = self.omitted.strict_add(1);
            return;
        }
        self.changes.push(DiffEntry {
            pointer: path.to_owned(),
            object_label: object_label.map(str::to_owned),
            kind,
            before: before.map(summary),
            after: after.map(summary),
        });
    }

    /// Compare optional `before` and `after` values at `paths`, retaining `object_label` and `ambiguous` provenance.
    ///
    /// Unique widget and view IDs match across reordering. Ambiguous IDs
    /// compare by index. Only bounded typed configuration trees enter this recursion.
    ///
    /// A reordered widget can have both an old and new nested path in
    /// [`removed_band_tracks_accepted_widget_index`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/json_diff.rs).
    fn walk(
        &mut self,
        before: Option<&Value>,
        after: Option<&Value>,
        paths: &Paths,
        object_label: Option<&str>,
        ambiguous: bool,
    ) {
        if before == after {
            return;
        }
        match (
            before.and_then(Value::as_object),
            after.and_then(Value::as_object),
            before.and_then(Value::as_array),
            after.and_then(Value::as_array),
        ) {
            (Some(left), Some(right), ..) => {
                let keys = left.keys().chain(right.keys()).collect::<BTreeSet<_>>();
                for key in keys {
                    self.walk(
                        left.get(key),
                        right.get(key),
                        &paths.child(pointer_segment(key)),
                        object_label,
                        ambiguous,
                    );
                }
            }
            (_, _, Some(left), Some(right)) => {
                let path = paths.candidate.as_str();
                let stable = matches!(path, "/views" | "/widgets");
                if stable && let (Some(old_ids), Some(new_ids)) = (ids(left), ids(right)) {
                    let old_order = old_ids.order.iter().filter(|id| new_ids.objects.contains_key(*id));
                    let new_order = new_ids.order.iter().filter(|id| old_ids.objects.contains_key(*id));
                    if old_order.ne(new_order) {
                        self.add(before, after, path, None, DiffKind::Reordered);
                    }
                    for (id, (index, value)) in new_ids.order.iter().zip(right.iter().enumerate()) {
                        let mut child = paths.child(index);
                        let old = old_ids.objects.get(id).map(|&(original, object)| {
                            if original != index {
                                child.accepted = Some(format!("{path}/{original}"));
                            }
                            object
                        });
                        self.walk(old, Some(value), &child, Some(&label(path, value, false)), false);
                    }
                    for (id, (index, value)) in old_ids.order.iter().zip(left.iter().enumerate()) {
                        if !new_ids.objects.contains_key(id) {
                            self.walk(
                                Some(value),
                                None,
                                &paths.child(index),
                                Some(&label(path, value, false)),
                                false,
                            );
                        }
                    }
                } else {
                    for index in 0..left.len().max(right.len()) {
                        let old = left.get(index);
                        let new = right.get(index);
                        let display = new.or(old).filter(|_| stable).map(|value| label(path, value, true));
                        self.walk(
                            old,
                            new,
                            &paths.child(index),
                            display.as_deref().or(object_label),
                            ambiguous || stable,
                        );
                    }
                }
            }
            _ => {
                let pointer = if after.is_none() {
                    paths.accepted.as_deref().unwrap_or(&paths.candidate)
                } else {
                    &paths.candidate
                };
                self.add(
                    before,
                    after,
                    pointer,
                    object_label,
                    if ambiguous {
                        DiffKind::Ambiguous
                    } else if before.is_none() {
                        DiffKind::Added
                    } else if after.is_none() {
                        DiffKind::Removed
                    } else {
                        DiffKind::Changed
                    },
                );
            }
        }
    }
}

#[cfg(test)]
/// Pointer escaping, absent/null distinction and UTF-8 summary boundary regressions.
mod tests {
    use std::io::Write as _;

    use serde_json::json;

    use super::{DiffKind, DiffReport, Paths, PointerSide, SummarySink, diff_configs, summary};
    use crate::fixture_checks::{Checked as _, check, check_eq};

    #[test]
    /// Assert escaped keys resolve on the correct side and scalar type/null/absence differ.
    ///
    /// # Errors
    /// Return the failing pointer, summary or fixture operation.
    fn nested_keys_types_null_and_missing_have_real_distinct_entries() -> Result<(), String> {
        let before = json!({"a~/b":{"~1/": "1"}, "null": null});
        let after = json!({"a~/b":{"~1/": 1_u8}, "added": null});
        let mut report = DiffReport::default();
        report.walk(Some(&before), Some(&after), &Paths::default(), None, false);
        check_eq!(report.changes.len(), 3);
        let changed = report
            .changes
            .iter()
            .find(|entry| entry.pointer == "/a~0~1b/~01~1")
            .checked()?;
        check_eq!(changed.before.as_ref().checked()?.text, "\"1\"");
        check_eq!(changed.after.as_ref().checked()?.text, "1");
        let added = report
            .changes
            .iter()
            .find(|entry| entry.pointer == "/added")
            .checked()?;
        check!(added.before.is_none());
        check_eq!(added.after.as_ref().checked()?.text, "null");
        check_eq!(added.pointer_side(), PointerSide::Candidate);
        check_eq!(added.pointer_side().label(), "Pointer in candidate JSON");
        check!(before.pointer(&added.pointer).is_none());
        check!(after.pointer(&added.pointer).checked()?.is_null());
        let removed = report.changes.iter().find(|entry| entry.pointer == "/null").checked()?;
        check_eq!(removed.before.as_ref().checked()?.text, "null");
        check!(removed.after.is_none());
        check_eq!(removed.pointer_side(), PointerSide::Accepted);
        check_eq!(removed.pointer_side().label(), "Pointer in accepted JSON");
        check!(before.pointer(&removed.pointer).checked()?.is_null());
        check!(after.pointer(&removed.pointer).is_none());
        Ok(())
    }

    #[test]
    /// Assert truncating JSON inside a multibyte scalar retains only a valid UTF-8 prefix.
    ///
    /// # Errors
    /// Return the failing pointer, summary or fixture operation.
    fn utf8_summary_never_ends_inside_a_character() -> Result<(), String> {
        let value = summary(&json!("\u{105}".repeat(200)));
        check_eq!(value.text.len(), 255); // opening quote + 127 two-byte chars
        check!(value.truncated);
        Ok(())
    }

    /// A removed nested band must resolve against the widget's old index after a reorder.
    ///
    /// # Errors
    /// Return configuration, serialization, pointer or side mismatches.
    #[test]
    fn removed_band_tracks_accepted_widget_index() -> Result<(), String> {
        use dashboard_config::{Band, default_config};

        let mut accepted = default_config();
        accepted
            .widgets
            .first_mut()
            .checked()?
            .advanced
            .set_bands(&[Band::EMPTY])
            .checked()?;
        let mut candidate = accepted.clone();
        candidate
            .widgets
            .first_mut()
            .checked()?
            .advanced
            .set_bands(&[])
            .checked()?;
        candidate.widgets.reverse();
        let diff = diff_configs(&accepted, &candidate).checked()?;
        let removed = diff
            .changes
            .iter()
            .find(|entry| entry.kind == DiffKind::Removed)
            .checked()?;
        check_eq!(removed.pointer_side(), PointerSide::Accepted);
        check_eq!(removed.pointer, "/widgets/0/advanced/bands/0");
        let value = serde_json::to_value(&accepted).checked()?;
        check!(value.pointer(&removed.pointer).checked()?.is_object());
        let reverse = diff_configs(&candidate, &accepted).checked()?;
        let added = reverse
            .changes
            .iter()
            .find(|entry| entry.kind == DiffKind::Added)
            .checked()?;
        check_eq!(added.pointer_side(), PointerSide::Candidate);
        check_eq!(added.pointer, removed.pointer);
        Ok(())
    }

    /// The sink must report a fitting prefix as a partial write before failing on a full buffer.
    ///
    /// # Errors
    /// Return any mismatch in accepted bytes or overflow evidence.
    #[test]
    fn summary_write_reports_partial_progress() -> Result<(), String> {
        let mut sink = SummarySink {
            bytes: Vec::new(),
            truncated: false,
        };
        let data = [1_u8; 257];
        check_eq!(sink.write(&data).checked()?, 256_usize);
        check!(sink.truncated);
        check!(sink.write(&[2]).err().is_some());
        check_eq!(sink.bytes, [1_u8; 256]);
        check_eq!(sink.write(&[]).checked()?, 0_usize);
        sink.flush().checked()?;
        check_eq!(sink.bytes, [1_u8; 256]);
        Ok(())
    }
}

#[cfg(test)]
mod representability_tests {
    //! Structural comparisons allow repairable drafts but require numeric JSON output.
    use dashboard_config::{
        Band,
        Blend,
        BlendBasis,
        CompositionOrigin,
        ConfigError,
        DensityReference,
        Fuel,
        GraphRange,
        Orientation,
        Widget,
        default_config,
    };

    use super::{diff_configs, diff_json};
    use crate::fixture_checks::{Checked as _, check, check_eq};

    /// Each serialized widget float is checked even when a display mode or warning is inactive.
    ///
    /// # Errors
    /// Return a fixture failure or the first silently converted widget field.
    #[test]
    fn nonfinite_widget_values_never_become_null() -> Result<(), String> {
        /// One mutation per scalar, including both endpoints of the fixed graph range.
        const EDITS: [fn(&mut Widget, f32); 10] = [
            |widget, value| widget.gauge.min = value,
            |widget, value| widget.gauge.max = value,
            |widget, value| widget.display.graph_range = GraphRange::Fixed { min: value, max: 1.0 },
            |widget, value| widget.display.graph_range = GraphRange::Fixed { min: 0.0, max: value },
            |widget, value| widget.warning.trigger = value,
            |widget, value| widget.warning.clear = value,
            |widget, value| widget.warning.min_load_percent = value,
            |widget, value| widget.warning.advanced.trigger_high = value,
            |widget, value| widget.warning.advanced.clear_high = value,
            |widget, value| widget.advanced.reference = value,
        ];
        let before = default_config();
        for value in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            for (index, edit) in EDITS.iter().enumerate() {
                let mut candidate = before.clone();
                let widget = candidate.widgets.last_mut().checked()?;
                widget.warning.enabled = false;
                widget.display.graph = false;
                edit(widget, value);
                check_eq!(
                    diff_configs(&before, &candidate),
                    Err(ConfigError::Output),
                    "widget field {index}"
                );
                check_eq!(
                    diff_configs(&candidate, &before),
                    Err(ConfigError::Output),
                    "accepted field {index}"
                );
            }
            for band in [
                Band {
                    min: value,
                    ..Band::EMPTY
                },
                Band {
                    max: value,
                    ..Band::EMPTY
                },
            ] {
                let mut candidate = before.clone();
                candidate
                    .widgets
                    .last_mut()
                    .checked()?
                    .advanced
                    .set_bands(&[Band::EMPTY, Band::EMPTY, band])
                    .checked()?;
                check_eq!(diff_configs(&before, &candidate), Err(ConfigError::Output));
                check_eq!(diff_configs(&candidate, &before), Err(ConfigError::Output));
            }
        }
        Ok(())
    }

    /// Reject a nonfinite ratio, composition, component input or common temperature for either basis or origin.
    ///
    /// # Errors
    /// Return the first fuel variant and field that could be projected lossily.
    #[test]
    fn nonfinite_blend_inputs_are_rejected_for_all_origins() -> Result<(), String> {
        /// Every floating-point field serialized by the shared ethanol blend.
        const EDITS: [fn(&mut Blend, f32); 6] = [
            |blend, value| blend.percent = value,
            |blend, value| blend.gasoline_stoich = value,
            |blend, value| blend.ethanol_stoich = value,
            |blend, value| blend.gasoline_density = value,
            |blend, value| blend.ethanol_density = value,
            |blend, value| blend.density_reference = DensityReference::CommonCelsius(value),
        ];
        let before = default_config();
        let mut candidate = before.clone();
        for value in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            candidate.fuel = Fuel::Stoichiometric { ratio: value };
            check_eq!(diff_configs(&before, &candidate), Err(ConfigError::Output));
            for basis in [BlendBasis::Mass, BlendBasis::Volume] {
                for composition_origin in [CompositionOrigin::Assumed, CompositionOrigin::Measured] {
                    for (index, edit) in EDITS.iter().enumerate() {
                        let mut blend = Blend {
                            basis,
                            composition_origin,
                            ..Blend::illustrative()
                        };
                        edit(&mut blend, value);
                        candidate.fuel = Fuel::ethanol_blend(blend);
                        check_eq!(
                            diff_configs(&before, &candidate),
                            Err(ConfigError::Output),
                            "blend field {index}"
                        );
                    }
                }
            }
        }
        Ok(())
    }

    /// Distinct nonfinite values cannot collapse into an unchanged diff in either entry point.
    ///
    /// # Errors
    /// Return serialization failure or a missing output error.
    #[test]
    fn distinct_nonfinite_values_are_not_equal_json() -> Result<(), String> {
        let mut before = default_config();
        let bytes = serde_json::to_vec(&before).checked()?;
        let mut candidate = before.clone();
        before.widgets.first_mut().checked()?.gauge.min = f32::NAN;
        candidate.widgets.first_mut().checked()?.gauge.min = f32::INFINITY;
        check_eq!(diff_configs(&before, &candidate), Err(ConfigError::Output));
        check_eq!(diff_json(&before, &bytes), Err(ConfigError::Output));
        check!(matches!(
            diff_json(&before, b"{}"),
            Err(ConfigError::Json { line: _, column: _ })
        ));
        Ok(())
    }

    /// Preserve optional null, finite extremes, signed zero and semantically invalid repairs.
    ///
    /// # Errors
    /// Return an unexpected serialization failure, edit or omission.
    #[test]
    fn finite_repairs_preserve_original_projection() -> Result<(), String> {
        let mut before = default_config();
        before.views.first_mut().checked()?.orientation = None;
        before.widgets.first_mut().checked()?.gauge.min = 0.0;
        let mut candidate = before.clone();
        candidate.widgets.first_mut().checked()?.gauge.min = -0.0;
        check!(diff_configs(&before, &candidate).checked()?.changes.is_empty());
        check_eq!(
            candidate.widgets.first().checked()?.gauge.min.to_bits(),
            (-0.0_f32).to_bits()
        );
        let bytes = serde_json::to_vec(&candidate).checked()?;
        check!(diff_json(&before, &bytes).checked()?.changes.is_empty());
        candidate.views.first_mut().checked()?.orientation = Some(Orientation::Portrait);
        candidate.fuel = Fuel::ethanol_blend(Blend {
            percent: f32::MAX,
            composition_origin: CompositionOrigin::Measured,
            density_reference: DensityReference::UnknownAssumed,
            ..Blend::illustrative()
        });
        let widget = candidate.widgets.first_mut().checked()?;
        widget.display.graph_range = GraphRange::Fixed {
            min: f32::MAX,
            max: f32::MIN,
        };
        widget.warning.trigger = f32::MIN_POSITIVE;
        widget.advanced.set_bands(&[Band::EMPTY]).checked()?;
        let diff = diff_configs(&before, &candidate).checked()?;
        let oriented_bytes = serde_json::to_vec(&candidate).checked()?;
        check_eq!(diff_json(&before, &oriented_bytes).checked()?, diff);
        let orientation = diff
            .changes
            .iter()
            .find(|entry| entry.pointer == "/views/0/orientation")
            .checked()?;
        check_eq!(orientation.before.as_ref().checked()?.text, "null");
        check!(diff.changes.iter().any(|entry| entry.pointer == "/fuel"));
        check!(
            diff.changes
                .iter()
                .any(|entry| entry.pointer == "/widgets/0/advanced/bands/0")
        );
        Ok(())
    }
}
