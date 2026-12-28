//! Pure launch-stack arithmetic, also compiled directly by the host regression harness.

/// Returns the number of 32-bit words below the eight-byte-aligned top of `size` bytes.
///
/// Launch bookkeeping excludes the closure, compiler-generated startup frame, interrupts
/// and application stack budget.
/// Clearing the low three bits rounds down before converting to four-byte words.
///
/// # Panics
/// An allocation smaller than eight bytes cannot hold both launch arguments.
pub(crate) const fn stack_words(size: usize) -> usize {
    core::assert!(size >= 8, "CORE1 stack cannot hold launch arguments");
    (size & !7) >> 2
}

#[cfg(test)]
/// Host regressions for rejected launch sizes, alignment and arithmetic overflow.
mod tests {
    // The parent HAL is no_std. Only this test module links the host panic runtime.
    extern crate std as test_std;
    use self::test_std::panic::catch_unwind;
    use super::stack_words;

    /// Every allocation shorter than the two launch words must fail before pointer formation.
    ///
    /// # Panics
    /// A short allocation returned a usable word count.
    #[test]
    fn rejects_short_launch_stacks() {
        for size in 0..8 {
            assert!(catch_unwind(|| stack_words(size)).is_err(), "size={size}");
        }
    }

    /// Checks boundary tails and the application's 32 KiB allocation without changing capacity.
    ///
    /// # Panics
    /// A rounded stack top is misaligned, exceeds the allocation or omits argument space.
    #[test]
    fn retains_aligned_capacity_and_argument_space() {
        for (bytes, words) in [(8, 2), (15, 2), (16, 4), (31, 6), (32, 8), (0x8000, 8192)] {
            let actual = stack_words(bytes);
            assert_eq!(actual, words);
            assert!(actual.strict_mul(4).is_multiple_of(8), "aligned top at {bytes} bytes");
            assert!(actual.strict_mul(4) <= bytes);
            assert!(actual >= 2);
        }
    }

    /// Mathematical extremes cannot overflow before allocation/pointer limits are considered.
    ///
    /// # Panics
    /// The aligned byte count overflows or discards at least eight bytes.
    #[test]
    fn maximum_counts_do_not_overflow() {
        for size in [
            usize::try_from(u32::MAX).unwrap_or(usize::MAX),
            isize::MAX.cast_unsigned(),
            usize::MAX,
        ] {
            let bytes = stack_words(size).strict_mul(4);
            assert!(bytes <= size);
            assert!(size.strict_sub(bytes) < 8);
        }
    }
}
