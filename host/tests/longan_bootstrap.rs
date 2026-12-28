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
//! Exact Longan mode-handshake boundary, UART completion fencing and bounded restart behavior.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;
#[cfg(test)]
mod tests {
    //! Drive the production state transitions with synthetic input and compare each observation.
    use dashboard_host_validation::diagnostics::bootstrap::{Bootstrap, Command, Error, Event, Status};

    use super::checks::{Checked as _, check, check_eq};

    /// Exact expected setting-mode banner, including CRLF terminator.
    const SETTING: &[u8] = b"ENTER INTO SETTING MODE\r\n";
    /// Exact AT acknowledgment, with no optional whitespace or echo.
    const OK: &[u8] = b"OK\r\n";
    /// Exact quit acknowledgment plus data-mode banner that establishes the RX12 boundary.
    const DATA: &[u8] = b"OK\r\nENTER DATA MODE\r\n";

    /// Polls `boot` at milliseconds `now`, checks exact `expected` command bytes
    /// and one-shot issuance, then returns the command/token.
    ///
    /// # Errors
    /// Reports a missing, repeated or unexpected command.
    fn command(
        boot: &mut Bootstrap,
        now: u64,
        expected: &[u8],
    ) -> Result<Command, String> {
        let command = boot.poll(now).checked()?.checked()?;
        check_eq!(command.bytes, expected);
        check!(boot.poll(now).checked()?.is_none());
        Ok(command)
    }
    /// Feeds `bytes` into `boot` at milliseconds `now` and returns the final event.
    /// Reports a parser error or a nonfinal event before the final supplied byte.
    ///
    /// # Errors
    /// Reports a parser error or premature event.
    fn reply(
        boot: &mut Bootstrap,
        bytes: &[u8],
        now: u64,
    ) -> Result<Event, String> {
        let mut last = Event::None;
        for &byte in bytes {
            check_eq!(last, Event::None);
            last = boot.receive(byte, now).checked()?;
        }
        Ok(last)
    }
    /// Returns success after advancing fresh `boot` through the quiet escape and AT check at 50 through 54
    /// ms.
    ///
    /// # Errors
    /// Reports the first failed escape or attention exchange.
    fn enter(boot: &mut Bootstrap) -> Result<(), String> {
        let tx = command(boot, 50, b"+++")?;
        check_eq!(boot.tx_completed(tx.token, 51), Ok(Event::None));
        check_eq!(reply(boot, SETTING, 52)?, Event::None);
        let attention = command(boot, 52, b"AT\r\n")?;
        check_eq!(boot.tx_completed(attention.token, 53), Ok(Event::None));
        check_eq!(reply(boot, OK, 54)?, Event::None);
        Ok(())
    }

    /// Returns success if each banner split produces exactly one boundary and leaves the binary tail
    /// byte-for-byte intact.
    ///
    /// # Errors
    /// A split banner lost bytes or established the binary boundary more than once.
    #[test]
    fn every_banner_split_and_binary_tail_preserves_the_exact_boundary() -> Result<(), String> {
        for split in 0..=DATA.len() {
            let mut boot = Bootstrap::new(0);
            enter(&mut boot)?;
            let tx = command(&mut boot, 54, b"AT+Q\r\n")?;
            check_eq!(boot.tx_completed(tx.token, 55).checked()?, Event::None);
            let binary = [0, 0, 7, 0xE8, 3, 0x41, 5, 135, 0, 0, 0, 0];
            let mut got = Vec::new();
            let mut boundaries = 0_i32;
            for chunk in [DATA.get(..split).checked()?, DATA.get(split..).checked()?, &binary] {
                for &byte in chunk {
                    if boot.status() == Status::Online {
                        got.push(byte);
                    } else {
                        boundaries =
                            boundaries.strict_add(i32::from(boot.receive(byte, 56).checked()? == Event::Boundary));
                    }
                }
            }
            check_eq!(boundaries, 1_i32);
            check_eq!(got, binary);
            check!(boot.poll(10_000).checked()?.is_none());
        }
        Ok(())
    }

    /// Returns success if traffic can extend the quiet guard only up to its limit and silence alone cannot
    /// establish alignment.
    ///
    /// # Errors
    /// The quiet guard started early, ran indefinitely or accepted a false boundary.
    #[test]
    fn quiet_input_guard_is_bounded_and_never_establishes_a_record_boundary() -> Result<(), String> {
        let mut boot = Bootstrap::new(0);
        for now in 0..50 {
            check!(boot.poll(now).checked()?.is_none());
        }
        check_eq!(boot.receive(b'x', 49), Ok(Event::None));
        check!(boot.poll(98).checked()?.is_none());
        let first = command(&mut boot, 99, b"+++")?;
        check_eq!(boot.tx_completed(first.token, 100), Ok(Event::None));
        check!(boot.status() != Status::Online);

        let mut busy = Bootstrap::new(0);
        for now in 0..=1000 {
            check_eq!(busy.receive(b'x', now).checked()?, Event::None);
            check!(busy.poll(now).checked()?.is_none());
        }
        check_eq!(busy.poll(1001), Err(Error::QuietTimeout));
        check_eq!(busy.status(), Status::Fault(Error::QuietTimeout));
        Ok(())
    }

    /// Returns success if UART and reply deadlines are inclusive and slow response bytes cannot extend
    /// either deadline.
    ///
    /// # Errors
    /// A command or response completed outside its fixed inclusive deadline.
    #[test]
    fn transmit_and_reply_timeouts_have_fixed_inclusive_deadlines() -> Result<(), String> {
        let mut boot = Bootstrap::new(0);
        let tx = command(&mut boot, 50, b"+++")?;
        check_eq!(boot.tx_completed(tx.token, 150), Ok(Event::None));
        check!(boot.poll(550).checked()?.is_none());
        check_eq!(boot.receive(b'E', 551), Err(Error::ReplyTimeout));

        let mut expired = Bootstrap::new(0);
        let expired_tx = command(&mut expired, 50, b"+++")?;
        check_eq!(expired.tx_completed(expired_tx.token, 151), Err(Error::TxTimeout));

        let mut fragmented = Bootstrap::new(0);
        let escape = command(&mut fragmented, 50, b"+++")?;
        check_eq!(fragmented.tx_completed(escape.token, 51).checked()?, Event::None);
        for (i, &byte) in SETTING.iter().enumerate() {
            if i + 1 == SETTING.len() {
                check_eq!(fragmented.receive(byte, 551), Err(Error::ReplyTimeout));
            } else {
                check_eq!(
                    fragmented
                        .receive(byte, 60_u64.strict_add(u64::try_from(i).checked()?.strict_mul(20)))
                        .checked()?,
                    Event::None
                );
            }
        }
        Ok(())
    }

    /// Returns success if every changed banner byte and unsolicited extra response latches a bootstrap
    /// fault.
    ///
    /// # Errors
    /// A changed banner or unexpected response did not latch the expected failure.
    #[test]
    fn every_changed_reply_byte_and_extra_response_fail_closed() -> Result<(), String> {
        for position in 0..SETTING.len() {
            let mut boot = Bootstrap::new(0);
            let tx = command(&mut boot, 50, b"+++")?;
            check_eq!(boot.tx_completed(tx.token, 51).checked()?, Event::None);
            check_eq!(reply(&mut boot, SETTING.get(..position).checked()?, 52)?, Event::None);
            check_eq!(
                boot.receive(*SETTING.get(position).checked()? ^ 1, 52),
                Err(Error::UnexpectedReply)
            );
            check!(boot.poll(1000).is_err());
        }
        let mut boot = Bootstrap::new(0);
        enter(&mut boot)?;
        check_eq!(boot.receive(b'O', 54), Err(Error::UnexpectedReply));
        Ok(())
    }

    /// Returns success if a complete response still needs the matching UART acknowledgment and stale
    /// completions cannot substitute.
    ///
    /// # Errors
    /// A complete response bypassed the matching transmission acknowledgment.
    #[test]
    fn delayed_uart_ack_cannot_be_replaced_by_a_complete_response() -> Result<(), String> {
        let mut boot = Bootstrap::new(0);
        let tx = command(&mut boot, 50, b"+++")?;
        check_eq!(reply(&mut boot, SETTING, 51)?, Event::None);
        check!(boot.poll(51).checked()?.is_none());
        check_eq!(boot.tx_completed(tx.token, 52), Ok(Event::None));
        let second = command(&mut boot, 52, b"AT\r\n")?;
        check!(second.token != tx.token);
        check_eq!(boot.tx_completed(tx.token, 10_000), Err(Error::StaleTx));
        check!(boot.poll(52).checked()?.is_none());
        Ok(())
    }

    /// Returns success if restarting after discarded RX advances command identity and a clock reversal
    /// permanently blocks restart.
    ///
    /// # Errors
    /// A discarded generation remained usable or backward time permitted restart.
    #[test]
    fn discarded_restart_keeps_tokens_unique_and_clock_failure_is_terminal() -> Result<(), String> {
        let mut boot = Bootstrap::new(0);
        let old = command(&mut boot, 50, b"+++")?;
        boot.fault(Error::ReceiveLoss);
        boot.restart_after_discard(100).checked()?;
        let current = command(&mut boot, 150, b"+++")?;
        check!(old.token != current.token);
        check_eq!(boot.tx_completed(old.token, 10_000), Err(Error::StaleTx));
        check_eq!(boot.tx_completed(current.token, 151), Ok(Event::None));
        check_eq!(boot.poll(150), Err(Error::Clock));
        check_eq!(boot.restart_after_discard(152), Err(Error::Clock));
        Ok(())
    }

    /// Returns success if an early final banner publishes the binary boundary exactly once after matching
    /// TX completion.
    ///
    /// # Errors
    /// The final reply established a boundary before acknowledgment or published it twice.
    #[test]
    fn final_banner_before_uart_ack_cannot_publish_a_boundary_early_or_twice() -> Result<(), String> {
        let mut boot = Bootstrap::new(0);
        enter(&mut boot)?;
        let tx = command(&mut boot, 54, b"AT+Q\r\n")?;
        check_eq!(reply(&mut boot, DATA, 55)?, Event::None);
        check!(boot.status() != Status::Online);
        check_eq!(boot.tx_completed(tx.token, 56), Ok(Event::Boundary));
        check_eq!(boot.tx_completed(tx.token, u64::MAX), Err(Error::StaleTx));
        check_eq!(boot.status(), Status::Online);
        check!(boot.poll(56).checked()?.is_none());
        Ok(())
    }

    /// Returns success if recovery discards every interrupted banner prefix and the old suffix alone cannot
    /// complete a new handshake.
    ///
    /// # Errors
    /// A partial reply from an old epoch completed the restarted handshake.
    #[test]
    fn old_partial_banner_is_not_reused_after_loss() -> Result<(), String> {
        for at in 1..SETTING.len() {
            let mut boot = Bootstrap::new(0);
            let tx = command(&mut boot, 50, b"+++")?;
            check_eq!(boot.tx_completed(tx.token, 51).checked()?, Event::None);
            check_eq!(reply(&mut boot, SETTING.get(..at).checked()?, 52)?, Event::None);
            boot.fault(Error::ReceiveLoss);
            boot.restart_after_discard(100).checked()?;
            let restarted = command(&mut boot, 150, b"+++")?;
            check_eq!(boot.tx_completed(restarted.token, 151).checked()?, Event::None);
            // Even a suffix starting in 'E' eventually disagrees with the full banner.
            let mut result = Ok(Event::None);
            for &byte in SETTING.get(at..).checked()?.iter().chain(b"\0") {
                result = boot.receive(byte, 152);
                if result.is_err() {
                    break;
                }
            }
            check_eq!(result, Err(Error::UnexpectedReply));
        }
        Ok(())
    }
}
