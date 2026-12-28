//! Host-testable admission for the RP2040 unique-ID assembly transaction.
//! Counter width: [manufacturer SSI register definitions](https://github.com/raspberrypi/pico-sdk/blob/master/src/rp2040/hardware_regs/include/hardware/regs/ssi.h).

/// Calls `read` with `out` only when its length fits SSI's 16-bit NDF counter after four dummy bytes.
///
/// Returns success without calling `read` for an empty output, `too_long` for excessive length,
/// otherwise the callback result. The callback remains responsible for chip support and XIP safety.
///
/// # Errors
/// Returns the supplied length error before hardware access, or propagates a callback error after any prefix.
pub(crate) fn read_unique_id<E>(
    out: &mut [u8],
    too_long: E,
    read: impl FnOnce(&mut [u8]) -> Result<(), E>,
) -> Result<(), E> {
    if out.is_empty() {
        return Ok(());
    }
    // NDF encodes total received bytes minus one: four dummy bytes plus output.
    if out.len() > (1_usize << 16_u32) - 4 {
        return Err(too_long);
    }
    read(out)
}

#[cfg(test)]
/// Regressions for the do-while assembly receive loop and its hardware count width.
mod tests {
    extern crate alloc;
    use self::alloc::vec;
    use super::read_unique_id;

    /// Empty reads must never invoke the assembly callback that unconditionally stores a byte.
    ///
    /// # Panics
    /// An empty output invoked the transfer or returned an error.
    #[test]
    fn empty_read_has_no_hardware_effect() {
        let mut called = false;
        let result = read_unique_id(&mut [], (), |_| {
            called = true;
            Err(())
        });
        assert_eq!(result, Ok(()), "empty read succeeds");
        assert!(!called, "empty transaction must not access the controller");
    }

    /// Maximum valid count reaches the callback; one byte more is rejected before side effects.
    ///
    /// # Panics
    /// The maximum transfer must fit exactly and the next length must have no effects.
    #[test]
    fn ssi_count_boundary_is_checked_before_read() {
        let mut output = vec![0_u8; 0xFFFC];
        let result = read_unique_id(&mut output, 7_u8, |out| {
            assert_eq!(out.len(), 0xFFFC, "all available receive slots reach the callback");
            *out.last_mut().ok_or(8_u8)? = 0xA5;
            Ok(())
        });
        assert_eq!(result, Ok(()), "largest valid read");
        assert_eq!(output.last(), Some(&0xA5), "last accepted byte");
        output.push(0);
        let mut called = false;
        let oversized = read_unique_id(&mut output, 7_u8, |_| {
            called = true;
            Ok(())
        });
        assert_eq!(oversized, Err(7), "one byte beyond the SSI count");
        assert!(!called, "reject oversized reads before controller access");
    }

    /// An ordinary identifier read preserves output writes and propagates callback failures.
    ///
    /// # Panics
    /// The callback error or its partial output was lost.
    #[test]
    fn valid_read_propagates_callback_result() {
        let mut output = [0_u8; 8];
        assert_eq!(
            read_unique_id(&mut output, 7_u8, |out| {
                *out.first_mut().ok_or(8_u8)? = 0x42;
                Err(9)
            }),
            Err(9)
        );
        assert_eq!(output[0], 0x42);
    }
}
