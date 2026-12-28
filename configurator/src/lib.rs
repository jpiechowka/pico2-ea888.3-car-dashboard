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
//! Framework-independent editor state; browser callbacks use this same reducer.
//!
//! `Editor::preview` always exposes a shared-validator-approved document. When
//! `has_invalid_draft` is true, inspectors display the retained `raw_fields` and
//! `draft_error`. The canvas shows `diagnostic()` with an INVALID PREVIEW banner;
//! it cannot serialize or enter firmware. Correct or discard invalid raw fields;
//! move, resize or remove rejected widgets to repair a layout, or discard it.
//! `editing_config` is draft data and must never be used as a validation proof.
//!
//! Bind inspector callbacks to `field_token` and use `set_raw` or
//! `apply_if_current`. Refresh the binding after an accepted dispatch; a callback
//! from an earlier revision must not obtain a fresh token to bypass that check.
//! Pointer capture, hit testing, and grab offsets belong to the browser adapter;
//! the reducer verifies pointer identity, revision, cancellation, and placement.
//!
//! Check a browser file's size before reading it, then finish the corresponding
//! import request with its original token. Persistence adapters write the exact
//! `SaveRequest::json` bytes, check `save_is_current` just before writing, serialize
//! writes, and acknowledge only their actual result. Project restore captures the
//! original stamp and joins only if editing has not started; original backing is
//! pinned under the origin lock before the prepared editor is accepted.
//!
//! Inline JSON is an Editor-owned bounded transaction: `open_json` is clean,
//! the first `set_json_text` is pending, and delayed work finishes its original
//! parse token. Apply reparses and validates current text; Discard adds no undo.
//! Snapshot actions use `action_readiness`; ordinary mutations preserve their
//! pointer/import cancellation behavior but reject pending JSON or startup timing.
//! Startup timing owns bounded raw text until Apply/Discard and never publishes
//! invalid values to the accepted preview. Inspection is
//! pure and index-based, with guarded repair for retained raw entries only.
//! `stamp` tracks action provenance, `accepted_revision` tracks accepted state,
//! and `accepted_config_key` tracks canonical configuration transitions for the
//! persistent acquisition owner. They are distinct identities.
//!
//! # Examples
//!
//! ```rust
//! use dashboard_configurator::editor::Editor;
//! let initial = Editor::try_default();
//! assert!(initial.is_ok(), "admitted project");
//! if let Ok(editor) = initial {
//!     assert_eq!(
//!         editor.selection().view,
//!         editor.preview().config().boot_view,
//!         "boot view"
//!     );
//!     assert!(editor.export_binary().is_ok(), "ready for export");
//! }
//! ```

#[cfg(test)]
/// Construction, redaction and workspace ownership regressions.
mod state_contracts;

extern crate alloc;

#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod fixture_checks;

pub mod appearance_presets;
pub mod artwork_draft;
pub mod ble;
pub mod ble_simulator;
pub mod build_flash;
pub mod cache_reporting;
pub mod rejections;
/// Draft validation reports and their rejected raw fields. Retain the original path for Studio consumers.
#[doc(inline)]
pub use self::rejections as diagnostic;
pub mod ecu_reference;
pub mod transactions;
/// Accepted state, drafts, selection and undo history. Retain the original path for Studio consumers.
#[doc(inline)]
pub use self::transactions as editor;
pub mod event_adapters;
pub mod events;
pub mod field_registry;
pub mod frame_callbacks;
pub mod hit_testing;
/// Panel coordinates and bounded drag placement. Retain the original path for Studio consumers.
#[doc(inline)]
pub use self::hit_testing as geometry;
pub mod helper_client;
pub mod json_diff;
pub mod json_input;
/// Bounded JSON drafts and parse ownership. Retain the original path for Studio consumers.
#[doc(inline)]
pub use self::json_input as json_draft;
pub mod orientation;
pub mod rendering;
/// Frame production for previews and invalid drafts. Retain the original path for Studio consumers.
#[doc(inline)]
pub use self::rendering as preview;
pub mod budgets;
/// Configuration limits and linked image measurements. Retain the original path for Studio consumers.
#[doc(inline)]
pub use self::budgets as resources;
pub mod playback;
/// Synthetic control, timing and signal playback. Retain the original path for Studio consumers.
#[doc(inline)]
pub use self::playback as simulator;
pub mod navigation;
pub mod timing;
pub mod widget_actions;
pub use dashboard_config as config;

/// Commands, workspace preferences and focus requests. Retain the original path for Studio consumers.
#[doc(inline)]
pub use self::navigation as workspace;

pub mod canvas_frame;
pub mod diagnostic_relay;
