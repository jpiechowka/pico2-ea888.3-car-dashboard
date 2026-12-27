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
    missing_docs,
    unsafe_op_in_unsafe_fn,
    warnings,
    absolute_paths_not_starting_with_crate,
    ambiguous_negative_literals,
    closure_returning_async_block,
    dead_code_pub_in_binary,
    deprecated_safe_2024,
    deref_into_dyn_supertrait,
    edition_2024_expr_fragment_specifier,
    elided_lifetimes_in_paths,
    explicit_outlives_requirements,
    ffi_unwind_calls,
    if_let_rescope,
    impl_trait_overcaptures,
    impl_trait_redundant_captures,
    implicit_provenance_casts,
    keyword_idents_2018,
    keyword_idents_2024,
    let_underscore_drop,
    linker_info,
    macro_use_extern_crate,
    meta_variable_misuse,
    missing_copy_implementations,
    missing_debug_implementations,
    missing_unsafe_on_extern,
    multiple_supertrait_upcastable,
    must_not_suspend,
    non_ascii_idents,
    non_exhaustive_omitted_patterns,
    raw_borrows_via_references,
    redundant_imports,
    redundant_lifetimes,
    resolving_to_items_shadowing_supertrait_items,
    rust_2021_incompatible_closure_captures,
    rust_2021_incompatible_or_patterns,
    rust_2021_prefixes_incompatible_syntax,
    rust_2021_prelude_collisions,
    rust_2024_guarded_string_incompatible_syntax,
    rust_2024_incompatible_pat,
    rust_2024_prelude_collisions,
    shadowing_supertrait_items,
    single_use_lifetimes,
    tail_expr_drop_order,
    trivial_casts,
    trivial_numeric_casts,
    unit_bindings,
    unmarked_unchecked_type_aliases,
    unnameable_types,
    unqualified_local_imports,
    unreachable_pub,
    unsafe_attr_outside_unsafe,
    unused_crate_dependencies,
    unused_extern_crates,
    unused_import_braces,
    unused_lifetimes,
    unused_macro_rules,
    unused_qualifications,
    unused_results,
    variant_size_differences
)]
//! Link-only ARMv6-M fixture for retained HAL integer intrinsic symbol widths.
//!
//! Link this object before the RP2040 HAL, core and compiler-builtins archives,
//! in that order. The SI call selects the HAL implementation. All three DI calls
//! must resolve from compiler-builtins. This image has no vector table and
//! must never be flashed or executed.
//!
//! The [ABI link check](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/.github/workflows/ci.yml)
//! inspects the final link map. In the disassembly, the [Arm procedure call standard][abi]
//! places the low word in `r0` and the high word in `r1` for each DI call.
//!
//! [abi]: https://github.com/ARM-software/abi-aa/blob/main/aapcs32/aapcs32.rst

#![no_std]
#![no_main]

use core::panic::PanicInfo;

// The HAL defines the SI signature. The pinned compiler-rt C routine
// accepts a signed double word, while Rust's CLZ/CTZ builtins return usize.
unsafe extern "C" {
    /// Returns the number of set bits in the 32-bit `value`.
    fn __popcountsi2(value: u32) -> u32;
    /// Returns the set bits in the two's-complement representation of `value`.
    fn __popcountdi2(value: i64) -> i32;
    /// Returns leading zero bits in nonzero 64-bit `value`.
    fn __clzdi2(value: u64) -> usize;
    /// Returns trailing zero bits in nonzero 64-bit `value`.
    fn __ctzdi2(value: u64) -> usize;
}

/// Returns the low-word population plus the full-width population and end zero counts of `value`.
///
/// Valid sums are at most 96. A zero input or unrepresentable result returns -1.
/// The link check retains each distinct call without executing a ROM function.
///
/// # Safety
///
/// Link only with the matching RP2040 ROM-backed HAL and ARMv6-M compiler
/// runtime. The SI implementation requires a valid ROM table and calling
/// environment. The fixture's standalone ELF must never be executed.
/// The link command explicitly chooses this unique `_start` entry symbol.
/// It provides no reset vector and no other startup object is linked.
///
/// # Examples
///
/// Compile only. The ABI check requires ARMv6-M and never provides a running
/// RP2040 ROM environment. Setting only bit 32 places a zero in the low word.
/// The four contributions are 0, 1, 31 and 32.
///
/// ```no_run
/// use crate::count_bits;
///
/// // SAFETY: A caller must supply the ROM environment. The link check only compiles this call.
/// let count = unsafe { count_bits(0x0000_0001_0000_0000) };
/// assert_eq!(
///     count, 64_i32,
///     "bit 32 is visible only to the full-width calls"
/// );
/// ```
#[unsafe(export_name = "_start")]
#[must_use = "compare the returned bit count with the full-width reference"]
pub unsafe extern "C" fn count_bits(value: u64) -> i32 {
    if value == 0 {
        return -1;
    }
    let Ok(low_word) = u32::try_from(value & u64::from(u32::MAX)) else {
        return -1;
    };
    // SAFETY: The caller guarantees the ROM environment. SI accepts every low word.
    let low = unsafe { __popcountsi2(low_word) };
    // SAFETY: The signed view preserves both argument words. Every bit pattern is valid.
    let full = unsafe { __popcountdi2(value.cast_signed()) };
    // SAFETY: The early return excludes zero and the whole 64-bit operand is passed.
    let leading = unsafe { __clzdi2(value) };
    // SAFETY: The same nonzero operand meets the trailing-zero builtin's precondition.
    let trailing = unsafe { __ctzdi2(value) };
    let (Ok(low_count), Ok(prefix), Ok(suffix)) = (i32::try_from(low), i32::try_from(leading), i32::try_from(trailing))
    else {
        return -1;
    };
    low_count
        .checked_add(full)
        .and_then(|population| population.checked_add(prefix))
        .and_then(|subtotal| subtotal.checked_add(suffix))
        .unwrap_or(-1)
}

/// Discards panic metadata `_info` and never returns; only satisfies no-std linking.
#[panic_handler]
const fn panic(_info: &PanicInfo<'_>) -> ! { loop {} }
