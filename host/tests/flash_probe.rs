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
//! Scripted real JEDEC-read state machine; no QMI registers or physical flash are accessed.
#[path = "../../firmware/vendor/embassy-rp/src/flash_probe.rs"]
pub mod probe;

#[cfg(test)]
extern crate alloc;

#[cfg(test)]
mod tests {
    //! Check the scripted QMI transaction or its poll budget against the recorded scenarios.

    use core::iter::repeat_n;

    use super::alloc::collections::VecDeque;
    use super::probe::*;

    /// One exact expected register-boundary operation in the synthetic bus transcript.
    #[derive(Debug, Clone, Copy)]
    enum Step {
        /// `DIRECT_CSR` control write, including clock/enable/CS bits.
        Control(
            /// Expected raw register value.
            u32,
        ),
        /// `DIRECT_CSR` polling read.
        Status(
            /// Raw status returned for this poll.
            u32,
        ),
        /// Next transmitted command/dummy byte.
        Write(
            /// Exact byte required by the scripted exchange.
            u8,
        ),
        /// Next received byte, including the discarded command-phase byte.
        Read(
            /// Byte supplied by the synthetic RX FIFO.
            u8,
        ),
    }
    /// Ordered destructive transcript; unexpected accesses panic at their first mismatch.
    struct Wire(
        /// Remaining expected accesses, consumed from the front.
        VecDeque<Step>,
    );
    impl Io for Wire {
        /// Consumes the next expected control write and checks exact `value`; panics on order/value mismatch.
        fn control(
            &mut self,
            value: u32,
        ) {
            assert!(
                matches!(self.0.pop_front(), Some(Step::Control(want)) if value == want),
                "unexpected control write {value:#010x}"
            );
        }

        /// Returns/consumes the next scripted status word; panics if the next operation is not a status read.
        fn status(&mut self) -> u32 {
            let operation = self.0.pop_front();
            assert!(
                matches!(operation, Some(Step::Status(_))),
                "unexpected status: {operation:?}"
            );
            operation
                .and_then(|step| {
                    if let Step::Status(value) = step {
                        Some(value)
                    } else {
                        None
                    }
                })
                .unwrap_or_default()
        }

        /// Consumes the next scripted TX operation and checks `byte`; panics on order/value mismatch.
        fn write(
            &mut self,
            byte: u8,
        ) {
            assert!(
                matches!(self.0.pop_front(), Some(Step::Write(want)) if byte == want),
                "unexpected data write {byte:#04x}"
            );
        }

        /// Returns/consumes the next scripted RX byte; panics for a different operation or exhausted transcript.
        fn read(&mut self) -> u8 {
            let operation = self.0.pop_front();
            assert!(
                matches!(operation, Some(Step::Read(_))),
                "unexpected read: {operation:?}"
            );
            operation
                .and_then(|step| if let Step::Read(byte) = step { Some(byte) } else { None })
                .unwrap_or_default()
        }
    }

    /// Returns the complete JEDEC transcript with four received `bytes` (first is
    /// discarded) and `delays` busy polls before each ready status, including final idle.
    fn script(
        bytes: [u8; 4],
        delays: usize,
    ) -> Wire {
        /// Appends `delays` repeated `busy` statuses followed by one `ready` status
        /// to the mutable ordered `steps` transcript.
        fn wait(
            steps: &mut VecDeque<Step>,
            busy: u32,
            ready: u32,
            delays: usize,
        ) {
            steps.extend(repeat_n(Step::Status(busy), delays));
            steps.push_back(Step::Status(ready));
        }
        let mut steps = VecDeque::from([Step::Control(TIMING | EN)]);
        wait(&mut steps, BUSY | TXEMPTY | RXEMPTY, TXEMPTY | RXEMPTY, delays);
        steps.push_back(Step::Control(TIMING | EN | CS0));
        for (i, byte) in bytes.into_iter().enumerate() {
            wait(&mut steps, TXFULL | RXEMPTY, TXEMPTY | RXEMPTY, delays);
            steps.push_back(Step::Write(if i == 0 { 0x9F } else { 0 }));
            wait(&mut steps, BUSY | RXEMPTY, BUSY | TXEMPTY, delays);
            steps.push_back(Step::Read(byte));
        }
        wait(&mut steps, BUSY | TXEMPTY | RXEMPTY, TXEMPTY | RXEMPTY, delays);
        steps.push_back(Step::Control(TIMING));
        Wire(steps)
    }

    /// A missing status observation must never be treated as an idle controller.
    ///
    /// # Panics
    /// The empty transcript must fail on the first status access.
    #[test]
    #[should_panic(expected = "unexpected status: None")]
    fn missing_status_is_not_an_idle_bus() {
        let mut wire = Wire(VecDeque::new());
        let status = wire.status();
        assert_ne!(status, 0, "missing status returned a fabricated idle word");
    }

    /// Reading data before control setup must fail before supplying a dummy byte.
    ///
    /// # Panics
    /// The first expected control write cannot service a read.
    #[test]
    #[should_panic(expected = "unexpected read: Some(Control")]
    fn an_out_of_order_read_cannot_supply_a_dummy_byte() {
        let mut wire = script([0, 0xEF, 0x40, 0x16], 0);
        let byte = wire.read();
        assert_ne!(byte, 0, "unexpected access supplied a dummy byte");
    }

    /// Exhausts byte values and delayed polling while checking command 0x9F, dummy writes and exactly three retained
    /// reply bytes.
    ///
    /// # Panics
    /// Fails if the scripted QMI transaction or its poll budget differs from the fixture.
    #[test]
    fn exact_read_only_wire_order_discards_only_command_byte() {
        for byte in 0..=255 {
            for bytes in [[byte, 0xEF, 0x40, 0x16], [0, byte, byte, byte], [0, 0, 0, byte]] {
                for delays in [0, 1, 7] {
                    let mut wire = script(bytes, delays);
                    assert_eq!(
                        read_id(&mut wire, 100_000),
                        Some(u32::from_be_bytes([0, bytes[1], bytes[2], bytes[3]]))
                    );
                    assert!(wire.0.is_empty());
                }
            }
        }
    }

    /// A single poll budget covers the entire transaction; every insufficient budget leaves final CS/direct-mode
    /// release unexecuted.
    ///
    /// # Panics
    /// Fails if the scripted QMI transaction or its poll budget differs from the fixture.
    #[test]
    fn one_budget_bounds_every_poll_and_never_deasserts_a_busy_chip_select() {
        for delays in [0_u8, 1, 7] {
            let total = u32::from(delays).strict_add(1).strict_mul(10);
            for budget in 0..=total {
                let mut wire = script([0, 0xEF, 0x40, 0x16], usize::from(delays));
                let result = read_id(&mut wire, budget);
                assert_eq!(result, (budget == total).then_some(0x00EF_4016), "budget {budget}");
                if result.is_none() {
                    assert!(
                        wire.0
                            .iter()
                            .any(|step| matches!(step, Step::Control(word) if *word == TIMING))
                    );
                } else {
                    assert!(wire.0.is_empty());
                }
            }
        }
    }

    /// Nonempty initial/final FIFOs fail without the success cleanup write, requiring the caller's RAM fail-stop
    /// policy.
    ///
    /// # Panics
    /// Fails if the scripted QMI transaction or its poll budget differs from the fixture.
    #[test]
    fn unexpected_initial_or_final_fifo_contents_require_ram_fail_stop() {
        for final_status in [false, true] {
            for bad in [0, TXEMPTY, RXEMPTY] {
                let mut wire = script([0, 0xEF, 0x40, 0x16], 0);
                // Initial status is step 1; final status follows 4 complete byte exchanges.
                let index = if final_status { wire.0.len().strict_sub(2) } else { 1 };
                let status = wire.0.get_mut(index);
                assert!(
                    matches!(status, Some(Step::Status(_))),
                    "expected FIFO status at step {index}"
                );
                if let Some(step) = status {
                    *step = Step::Status(bad);
                }
                assert_eq!(read_id(&mut wire, 100_000), None);
                assert!(
                    wire.0
                        .iter()
                        .any(|step| matches!(step, Step::Control(word) if *word == TIMING))
                );
            }
        }
    }
}
