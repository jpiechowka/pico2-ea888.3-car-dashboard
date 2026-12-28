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
#![deny(clippy::print_stderr, clippy::print_stdout, unsafe_code, unused_crate_dependencies)]
//! One portable implementation for firmware, host verification and the web preview.
#![no_std]
// One-shot device permits and lifecycle owners must never acquire implicit copies.
#![feature(negative_impls)]
// Preserve the const freshness API while widening shared schema caps without casts.
#![feature(const_convert, const_trait_impl)]
// Restrict configuration providers to the measurements module. The public
// trait remains usable as a bound without exposing a private supertrait.
#![feature(impl_restriction)]

#[cfg(feature = "alloc")]
extern crate alloc;

#[path = "acquisition.rs"]
pub mod measurements;
/// Sensor acquisition owners and published snapshots. Preserve the original import and documentation path.
#[doc(inline)]
pub use self::measurements as acquisition;
pub mod alarms;
pub mod backlight;
pub mod ble;
pub mod cache_diagnostics;
pub mod config;
pub mod peak_hold;
pub mod readouts;
/// Unit conversion, smoothing and display values. Retain the original import and documentation path.
#[doc(inline)]
pub use self::readouts as presentation;
pub mod warning_state;
pub use self::sensor_state::GraphCacheIdentity;
pub mod configured_scene;
pub mod control_session;
pub mod controls;
pub mod instrument_panel;
/// Dashboard scenes, overlays and repaint cache. Retain the original import and documentation path.
#[doc(inline)]
pub use self::instrument_panel as dashboard;
pub mod cylinders;
pub mod debug_view;
pub mod demo;
pub mod diagnostics;
pub mod discovery;
pub mod display;
pub mod health;
/// Per-cylinder samples, validity and age. Retain the original import and documentation path.
#[doc(inline)]
pub use self::cylinders as ignition;
pub mod input_model;
pub mod input_trace;
pub mod logging;
pub mod logging_view;
pub mod maintenance;
pub mod metrics;
pub mod microbench;
pub mod redraw;
/// Cell invalidation, labels and frame-rate formatting. Retain the original import and documentation path.
#[doc(inline)]
pub use self::redraw as render;
pub mod boot_sequence;
pub mod samples;
pub mod settings;
/// Boot status, splash timing and startup artwork. Retain the original import and documentation path.
#[doc(inline)]
pub use self::boot_sequence as startup;
pub mod status_led;
pub mod telemetry_protocol;
pub mod vehicle_status;
pub mod view_state;
pub mod widgets;

pub use dashboard_config as view_config;

pub use self::config::sensors as thresholds;
pub use self::widgets::primitives;

/// Instrumented CPU work/cycles and observed stack diagnostic models.
mod profiling {
    pub mod cpu_math;
    pub mod cycle_segments;
    pub mod diagnostic_values;
    pub mod stack_samples;
    pub mod task_work;
}

/// Fixed state containers shared by acquisition and presentation.
mod state {
    pub mod extrema;
    mod finite_optional;
    pub mod pages;
    pub mod popup;
    pub mod sensor_state;
    pub mod series;
}

/// Shared font/color tokens and elapsed-time decorative animation.
pub mod ui {
    pub mod animations;
    pub mod colors;
    pub mod styles;
    pub use self::colors::*;
    pub use self::styles::*;
}

pub use profiling::{cpu_math, cycle_segments, diagnostic_values, stack_samples, task_work};
pub use state::{extrema, pages, popup, sensor_state, series as history};
pub use ui::{animations, colors, styles};
