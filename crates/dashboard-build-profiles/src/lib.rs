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
#![deny(
    clippy::big_endian_bytes,
    clippy::float_arithmetic,
    clippy::little_endian_bytes,
    clippy::print_stderr,
    clippy::print_stdout,
    unsafe_code,
    unused_crate_dependencies
)]
//! Shared RP2350 clock catalogue and allocation-free divider admission.
//!
//! [`resolve()`] separates requested frequencies from programmed rates. Its success
//! proves integer-divider representability, not board stability or electrical
//! qualification. Host builds and firmware generators share these definitions.
//! See the [PLL constraints](https://github.com/raspberrypi/pico-sdk/blob/master/src/rp2350/hardware_regs/include/hardware/regs/pll.h)
//! and [SPI registers](https://github.com/raspberrypi/pico-sdk/blob/master/src/rp2350/hardware_regs/include/hardware/regs/spi.h).
//! SPI selection follows the vendored Embassy implementation.
//!
//! # Examples
//!
//! Compare a stock request with the rate the display divider can supply.
//!
//! ```rust
//! use dashboard_build_profiles::{ClockSelection, ProfileId, resolve};
//!
//! let stock = resolve(ClockSelection::named(ProfileId::Stock));
//! let rates = stock.map(|clock| (clock.requested_spi_hz, clock.actual_spi_hz));
//! assert_eq!(rates, Ok((62_500_000, 37_500_000)), "stock SPI divider");
//! ```

#![no_std]

mod catalogue;
mod resolve;
mod selection;

pub use self::catalogue::{Profile, ProfileId, ProfileKind, UserObservation, catalogue};
pub use self::resolve::{ClockError, CustomClock, Pll, ResolvedClock, SpiNeighbors, SpiRate, Voltage, resolve};
pub use self::selection::ClockSelection;
