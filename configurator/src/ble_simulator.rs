//! Deterministic browser fixture driver for the same bounded protocol as firmware.
//! No radio I/O, security negotiation or vehicle sample publication occurs here.
//!
//! # Examples
//!
//! ```
//! use dashboard_config::{BleAddressKind, BlePeer, BleProfile, BleSettings};
//! use dashboard_configurator::ble_simulator::BleSimulator;
//! use dashboard_core::ble::link::LinkState;
//!
//! let mut sim = BleSimulator::new(BleSettings {
//!     enabled: true,
//!     profile: BleProfile::TestPeer,
//!     peer: BlePeer {
//!         address: [0xC1, 2, 3, 4, 5, 6],
//!         kind: BleAddressKind::RandomStatic,
//!     },
//!     ..BleSettings::DEFAULT
//! });
//! assert_eq!(sim.connect(), Ok(()), "synthetic connection");
//! assert_eq!(
//!     sim.snapshot().state,
//!     LinkState::SyntheticReady,
//!     "fixture only"
//! );
//! ```
use core::fmt;

use dashboard_config::{BleProfile, BleSettings};
use dashboard_core::ble::link::{LinkFault, LinkSnapshot, LinkState};
use dashboard_core::ble::session::{Command, Error, INITIALIZATION, Mode, QualifiedRead, Response, Session};

/// Explicit synthetic session driver with checked logical time and no vehicle sample output.
///
/// # Examples
///
/// ```
/// use dashboard_config::BleSettings;
/// use dashboard_configurator::ble_simulator::BleSimulator;
///
/// let sim = BleSimulator::new(BleSettings::DEFAULT);
/// assert_eq!(
///     sim.snapshot().completed_transactions,
///     0_u64,
///     "no initial traffic"
/// );
/// ```
pub struct BleSimulator {
    /// Captured accepted BLE settings; timing/profile changes require a new simulator.
    settings: BleSettings,
    /// Shared single-command parser/deadline/epoch state, restricted to adapter or synthetic authority.
    session: Session,
    /// Fixture-relative milliseconds advanced by commands and injected notifications, not wall/radio time.
    now_ms: u64,
    /// Checked fixture notification count, reset on each new connection epoch.
    sequence: u64,
    /// Display evidence and cumulative completion/loss counters, independent of physical BLE status.
    snapshot: LinkSnapshot,
}

impl fmt::Debug for BleSimulator {
    /// Write bounded state metadata for `BleSimulator` to `f`.
    ///
    /// The initial debug view omits peer and session data in
    /// [`fixture_clock_never_wraps`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/ble_simulator.rs).
    ///
    /// # Errors
    ///
    /// Return the first formatting error from `f`.
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("BleSimulator")
            .field("now_ms", &self.now_ms)
            .field("sequence", &self.sequence)
            .finish_non_exhaustive()
    }
}
impl BleSimulator {
    /// Return a disconnected fixture using `settings`.
    ///
    /// `TestPeer` permits synthetic reads. Adapter profiles permit initialization and identity only.
    /// Does not validate settings or simulate radio pairing/encryption/reconnect; callers supply accepted
    /// configuration.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::BleSettings;
    /// use dashboard_configurator::ble_simulator::BleSimulator;
    ///
    /// let sim = BleSimulator::new(BleSettings::DEFAULT);
    /// assert!(!sim.connected(), "no implicit connection");
    /// ```
    #[inline]
    #[must_use = "Keep the fixture to drive its session."]
    pub fn new(settings: BleSettings) -> Self {
        let mode = if settings.profile == BleProfile::TestPeer {
            Mode::SyntheticPeer
        } else {
            Mode::AdapterOnly
        };
        Self {
            settings,
            session: Session::new(mode),
            now_ms: 0,
            sequence: 0,
            snapshot: LinkSnapshot::default(),
        }
    }

    /// Returns the latest synthetic link evidence; never a hardware observation.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{BleAddressKind, BlePeer, BleProfile, BleSettings};
    /// use dashboard_configurator::ble_simulator::BleSimulator;
    ///
    /// let mut sim = BleSimulator::new(BleSettings {
    ///     enabled: true,
    ///     profile: BleProfile::TestPeer,
    ///     peer: BlePeer {
    ///         address: [0xC1, 2, 3, 4, 5, 6],
    ///         kind: BleAddressKind::RandomStatic,
    ///     },
    ///     ..BleSettings::DEFAULT
    /// });
    /// assert_eq!(sim.connect(), Ok(()), "synthetic connection");
    /// assert_eq!(
    ///     sim.snapshot().completed_transactions,
    ///     13_u64,
    ///     "initialization plus identity"
    /// );
    /// ```
    #[inline]
    #[must_use = "Use the synthetic link evidence."]
    pub const fn snapshot(&self) -> LinkSnapshot { self.snapshot }

    /// Returns fixture-relative elapsed milliseconds, unrelated to actual radio latency.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{BleAddressKind, BlePeer, BleProfile, BleSettings};
    /// use dashboard_configurator::ble_simulator::BleSimulator;
    ///
    /// let mut sim = BleSimulator::new(BleSettings {
    ///     enabled: true,
    ///     profile: BleProfile::TestPeer,
    ///     peer: BlePeer {
    ///         address: [0xC1, 2, 3, 4, 5, 6],
    ///         kind: BleAddressKind::RandomStatic,
    ///     },
    ///     ..BleSettings::DEFAULT
    /// });
    /// assert_eq!(sim.connect(), Ok(()), "synthetic connection");
    /// assert_eq!(
    ///     sim.now_ms(),
    ///     273_u64,
    ///     "thirteen default gaps and notifications"
    /// );
    /// ```
    #[inline]
    #[must_use = "Inspect the fixture clock."]
    pub const fn now_ms(&self) -> u64 { self.now_ms }

    /// Returns whether the shared parser currently has a valid logical fixture connection.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{BleAddressKind, BlePeer, BleProfile, BleSettings};
    /// use dashboard_configurator::ble_simulator::BleSimulator;
    ///
    /// let mut sim = BleSimulator::new(BleSettings {
    ///     enabled: true,
    ///     profile: BleProfile::TestPeer,
    ///     peer: BlePeer {
    ///         address: [0xC1, 2, 3, 4, 5, 6],
    ///         kind: BleAddressKind::RandomStatic,
    ///     },
    ///     ..BleSettings::DEFAULT
    /// });
    /// assert_eq!(sim.connect(), Ok(()), "synthetic connection");
    /// assert!(sim.connected(), "active epoch");
    /// sim.disconnect();
    /// assert!(!sim.connected(), "epoch retired");
    /// ```
    #[inline]
    #[must_use = "Inspect parser connectivity."]
    pub const fn connected(&self) -> bool { self.session.connected() }

    /// Returns whether a fixture command is awaiting prompt completion.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{BleAddressKind, BlePeer, BleProfile, BleSettings};
    /// use dashboard_configurator::ble_simulator::BleSimulator;
    ///
    /// let mut sim = BleSimulator::new(BleSettings {
    ///     enabled: true,
    ///     profile: BleProfile::TestPeer,
    ///     peer: BlePeer {
    ///         address: [0xC1, 2, 3, 4, 5, 6],
    ///         kind: BleAddressKind::RandomStatic,
    ///     },
    ///     ..BleSettings::DEFAULT
    /// });
    /// assert_eq!(sim.connect(), Ok(()), "synthetic connection");
    /// assert_eq!(sim.begin_reply(), Ok(()), "single outstanding reply");
    /// assert!(sim.busy(), "no prompt yet");
    /// ```
    #[inline]
    #[must_use = "Check for an outstanding transaction."]
    pub const fn busy(&self) -> bool { self.session.busy() }

    /// Advance by `delta` milliseconds and return success after updating fixture time.
    ///
    /// At the clock limit a response budget cannot advance the fixture in
    /// [`fixture_clock_never_wraps`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/ble_simulator.rs).
    ///
    /// # Errors
    /// Return `Error::Exhausted` without changing time on overflow.
    fn advance(
        &mut self,
        delta: u64,
    ) -> Result<(), Error> {
        self.now_ms = self.now_ms.checked_add(delta).ok_or(Error::Exhausted)?;
        Ok(())
    }

    /// Advances by configured command gap, admits `command` with configured whole-response deadline and acknowledges
    /// TX. Return success only after the send acknowledgment.
    ///
    /// The synthetic fixture begins a read while adapter profiles request identity in
    /// [`simulator_uses_profile_gate_and_fragmented_shared_parser`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/tests/ble.rs).
    ///
    /// # Errors
    /// Report clock or session errors. Elapsed gap time remains advanced even after admission failure.
    fn start(
        &mut self,
        command: Command,
    ) -> Result<(), Error> {
        self.advance(u64::from(self.settings.poll_gap_ms))?;
        let tx = self
            .session
            .begin(command, self.now_ms, u64::from(self.settings.response_timeout_ms))?;
        self.session.sent(tx.token, self.now_ms)
    }

    /// Delivers fixture `bytes` after advancing notification count and time by one millisecond.
    ///
    /// Return false during assembly and true on accepted prompt completion.
    /// Update cumulative transactions and latency only on success. Never publish vehicle samples.
    ///
    /// Three notifications give a three-millisecond latency in
    /// [`simulator_uses_profile_gate_and_fragmented_shared_parser`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/tests/ble.rs).
    ///
    /// # Errors
    /// Report exhaustion, invalid timing, parser or reply failures. Earlier counter and time changes persist.
    fn fragment(
        &mut self,
        bytes: &[u8],
    ) -> Result<bool, Error> {
        self.sequence = self.sequence.checked_add(1).ok_or(Error::Exhausted)?;
        self.advance(1)?;
        let Some(done) = self
            .session
            .notify(self.snapshot.epoch, self.sequence, bytes, self.now_ms)?
        else {
            return Ok(false);
        };
        if !matches!(
            done.response,
            Response::Ok | Response::Identity(_) | Response::Diagnostic(_)
        ) {
            return Err(Error::Reply);
        }
        let elapsed = done.completed_ms.checked_sub(done.started_ms).ok_or(Error::Clock)?;
        let latency = u32::try_from(elapsed).map_err(|_too_long| Error::Exhausted)?;
        self.snapshot.completed_transactions = self
            .snapshot
            .completed_transactions
            .checked_add(1)
            .ok_or(Error::Exhausted)?;
        self.snapshot.last_latency_ms = Some(latency);
        Ok(true)
    }

    /// Invalidates current work, marks Fault and clears latency, returning the original `error` for propagation.
    /// Retains elapsed time, epoch and cumulative counters for inspection.
    ///
    /// Notification loss clears latency and retires the stream in
    /// [`simulator_faults_retire_stream_and_old_epochs_cannot_complete_new_work`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/tests/ble.rs).
    fn fail(
        &mut self,
        error: Error,
    ) -> Error {
        self.session.invalidate();
        self.snapshot.state = LinkState::Fault;
        self.snapshot.fault = Some(LinkFault::Protocol(error));
        self.snapshot.last_latency_ms = None;
        error
    }

    /// Returns success after a fresh checked epoch, twelve ordered synthetic OK replies and synthetic adapter identity.
    ///
    /// Reset notification sequence, retain cumulative counters and time. No pairing or real adapter I/O occurs.
    ///
    /// # Errors
    /// Disabled settings return `Error::Disconnected` unchanged. Epoch, clock or session failures invalidate work and
    /// latch a protocol fault.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::BleSettings;
    /// use dashboard_configurator::ble_simulator::BleSimulator;
    /// use dashboard_core::ble::session::Error;
    ///
    /// let mut sim = BleSimulator::new(BleSettings::DEFAULT);
    /// assert_eq!(sim.connect(), Err(Error::Disconnected), "disabled settings");
    /// assert_eq!(sim.snapshot().epoch, 0_u64, "no epoch issued");
    /// ```
    #[inline]
    pub fn connect(&mut self) -> Result<(), Error> {
        if !self.settings.enabled {
            return Err(Error::Disconnected);
        }
        let result = (|| {
            self.snapshot.epoch = self.snapshot.epoch.checked_add(1).ok_or(Error::Exhausted)?;
            self.sequence = 0;
            self.session.connect(self.snapshot.epoch, self.now_ms)?;
            self.snapshot.state = LinkState::Identifying;
            for init in INITIALIZATION {
                self.start(Command::Initialize(init))?;
                if !self.fragment(b"OK\r>")? {
                    return Err(Error::Reply);
                }
            }
            self.start(Command::Identity)?;
            if !self.fragment(b"ELM327 synthetic\r>")? {
                return Err(Error::Reply);
            }
            self.snapshot.state = if self.settings.profile == BleProfile::TestPeer {
                LinkState::SyntheticReady
            } else {
                LinkState::AdapterReady
            };
            self.snapshot.fault = None;
            Ok(())
        })();
        result.map_err(|error| self.fail(error))
    }

    /// Return success after starting synthetic coolant PID 05 for `TestPeer` or identity for adapter profiles.
    ///
    /// # Errors
    /// Clock, disconnection, busy or session errors propagate. Elapsed gap time persists. The display fault is
    /// unchanged.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{BleAddressKind, BlePeer, BleProfile, BleSettings};
    /// use dashboard_configurator::ble_simulator::BleSimulator;
    /// use dashboard_core::ble::session::Error;
    ///
    /// let mut sim = BleSimulator::new(BleSettings {
    ///     enabled: true,
    ///     profile: BleProfile::TestPeer,
    ///     peer: BlePeer {
    ///         address: [0xC1, 2, 3, 4, 5, 6],
    ///         kind: BleAddressKind::RandomStatic,
    ///     },
    ///     ..BleSettings::DEFAULT
    /// });
    /// assert_eq!(sim.connect(), Ok(()), "synthetic connection");
    /// assert_eq!(sim.begin_reply(), Ok(()), "single outstanding reply");
    /// assert_eq!(
    ///     sim.begin_reply(),
    ///     Err(Error::Busy),
    ///     "do not overlap commands"
    /// );
    /// ```
    #[inline]
    pub fn begin_reply(&mut self) -> Result<(), Error> {
        let command = if self.settings.profile == BleProfile::TestPeer {
            Command::Read(QualifiedRead::synthetic_obd(5)?)
        } else {
            Command::Identity
        };
        self.start(command)
    }

    /// Deliver the three fixed fragments for an outstanding fixture reply. Return success after shared parsing.
    ///
    /// # Errors
    /// Unexpected, lost or malformed replies and timing errors latch a fault. Earlier fragments and time are retained.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{BleAddressKind, BlePeer, BleProfile, BleSettings};
    /// use dashboard_configurator::ble_simulator::BleSimulator;
    /// use dashboard_core::ble::session::Error;
    ///
    /// let mut sim = BleSimulator::new(BleSettings {
    ///     enabled: true,
    ///     profile: BleProfile::TestPeer,
    ///     peer: BlePeer {
    ///         address: [0xC1, 2, 3, 4, 5, 6],
    ///         kind: BleAddressKind::RandomStatic,
    ///     },
    ///     ..BleSettings::DEFAULT
    /// });
    /// assert_eq!(sim.connect(), Ok(()), "synthetic connection");
    /// assert_eq!(sim.begin_reply(), Ok(()), "single outstanding reply");
    /// assert_eq!(sim.complete_fragmented(), Ok(()), "three notifications");
    /// assert_eq!(
    ///     sim.snapshot().last_latency_ms,
    ///     Some(3_u32),
    ///     "fixture milliseconds"
    /// );
    /// assert_eq!(
    ///     sim.complete_fragmented(),
    ///     Err(Error::Unexpected),
    ///     "no outstanding command"
    /// );
    /// ```
    #[inline]
    pub fn complete_fragmented(&mut self) -> Result<(), Error> {
        let fragments: &[&[u8]] = if self.settings.profile == BleProfile::TestPeer {
            &[b"7E8 8 03 41", b" 05 82 00 00 00 00\r", b">"]
        } else {
            &[b"ELM327 ", b"synthetic\r", b">"]
        };
        let result = (|| {
            for bytes in fragments {
                if self.fragment(bytes)? != (*bytes == b">") {
                    return Err(Error::Reply);
                }
            }
            Ok(())
        })();
        result.map_err(|error| self.fail(error))
    }

    /// Increments saturating observed-loss count and injects a skipped notification sequence at current time.
    /// Return the shared parser result without repairing sequence continuity.
    ///
    /// # Errors
    /// A skipped sequence gives `Error::NotificationLoss` on a live session. Disconnection and other session failures
    /// also latch a fault.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{BleAddressKind, BlePeer, BleProfile, BleSettings};
    /// use dashboard_configurator::ble_simulator::BleSimulator;
    /// use dashboard_core::ble::session::Error;
    ///
    /// let mut sim = BleSimulator::new(BleSettings {
    ///     enabled: true,
    ///     profile: BleProfile::TestPeer,
    ///     peer: BlePeer {
    ///         address: [0xC1, 2, 3, 4, 5, 6],
    ///         kind: BleAddressKind::RandomStatic,
    ///     },
    ///     ..BleSettings::DEFAULT
    /// });
    /// assert_eq!(sim.connect(), Ok(()), "synthetic connection");
    /// assert_eq!(sim.begin_reply(), Ok(()), "single outstanding reply");
    /// assert_eq!(
    ///     sim.lose_notification(),
    ///     Err(Error::NotificationLoss),
    ///     "sequence gap"
    /// );
    /// assert!(!sim.connected(), "discard partial reply");
    /// ```
    #[inline]
    pub fn lose_notification(&mut self) -> Result<(), Error> {
        self.snapshot.lost_notifications = self.snapshot.lost_notifications.saturating_add(1);
        let result = self
            .session
            .notify(self.snapshot.epoch, self.sequence.saturating_add(2), b">", self.now_ms);
        result.map(|_| ()).map_err(|error| self.fail(error))
    }

    /// Advance by one response budget and tick the session. Return success when connected and idle.
    ///
    /// # Errors
    /// Outstanding replies return `Error::Timeout`. Session failures latch a fault. Clock exhaustion leaves the display
    /// unchanged.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{BleAddressKind, BlePeer, BleProfile, BleSettings};
    /// use dashboard_configurator::ble_simulator::BleSimulator;
    /// use dashboard_core::ble::session::Error;
    ///
    /// let mut sim = BleSimulator::new(BleSettings {
    ///     enabled: true,
    ///     profile: BleProfile::TestPeer,
    ///     peer: BlePeer {
    ///         address: [0xC1, 2, 3, 4, 5, 6],
    ///         kind: BleAddressKind::RandomStatic,
    ///     },
    ///     ..BleSettings::DEFAULT
    /// });
    /// assert_eq!(sim.connect(), Ok(()), "synthetic connection");
    /// assert_eq!(sim.begin_reply(), Ok(()), "single outstanding reply");
    /// assert_eq!(
    ///     sim.expire_reply(),
    ///     Err(Error::Timeout),
    ///     "inclusive deadline"
    /// );
    /// assert!(!sim.busy(), "expired work retired");
    /// ```
    #[inline]
    pub fn expire_reply(&mut self) -> Result<(), Error> {
        self.advance(u64::from(self.settings.response_timeout_ms))?;
        self.session.tick(self.now_ms).map_err(|error| self.fail(error))
    }

    /// Inject a previous-epoch prompt and return the shared result.
    /// The injection does not advance fixture time or cancel current work.
    ///
    /// # Errors
    /// Return `Error::Epoch` after connection. At epoch zero the disconnected session returns `Error::Disconnected`.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{BleAddressKind, BlePeer, BleProfile, BleSettings};
    /// use dashboard_configurator::ble_simulator::BleSimulator;
    /// use dashboard_core::ble::session::Error;
    ///
    /// let mut sim = BleSimulator::new(BleSettings {
    ///     enabled: true,
    ///     profile: BleProfile::TestPeer,
    ///     peer: BlePeer {
    ///         address: [0xC1, 2, 3, 4, 5, 6],
    ///         kind: BleAddressKind::RandomStatic,
    ///     },
    ///     ..BleSettings::DEFAULT
    /// });
    /// assert_eq!(sim.connect(), Ok(()), "synthetic connection");
    /// assert_eq!(sim.begin_reply(), Ok(()), "single outstanding reply");
    /// assert_eq!(sim.stale_reply(), Err(Error::Epoch), "earlier epoch");
    /// assert!(sim.busy(), "current transaction retained");
    /// ```
    #[inline]
    pub fn stale_reply(&mut self) -> Result<(), Error> {
        self.session
            .notify(
                self.snapshot.epoch.saturating_sub(1),
                self.sequence.saturating_add(1),
                b">",
                self.now_ms,
            )
            .map(|_| ())
    }

    /// Invalidates fixture work and clears displayed fault/latency, retaining elapsed time, epochs and cumulative
    /// counters.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{BleAddressKind, BlePeer, BleProfile, BleSettings};
    /// use dashboard_configurator::ble_simulator::BleSimulator;
    ///
    /// let mut sim = BleSimulator::new(BleSettings {
    ///     enabled: true,
    ///     profile: BleProfile::TestPeer,
    ///     peer: BlePeer {
    ///         address: [0xC1, 2, 3, 4, 5, 6],
    ///         kind: BleAddressKind::RandomStatic,
    ///     },
    ///     ..BleSettings::DEFAULT
    /// });
    /// assert_eq!(sim.connect(), Ok(()), "synthetic connection");
    /// assert_eq!(sim.begin_reply(), Ok(()), "single outstanding reply");
    /// sim.disconnect();
    /// assert!(!sim.connected(), "disconnected fixture");
    /// assert_eq!(sim.snapshot().last_latency_ms, None, "latency cleared");
    /// ```
    #[inline]
    pub fn disconnect(&mut self) {
        self.session.invalidate();
        self.snapshot.state = LinkState::Disabled;
        self.snapshot.last_latency_ms = None;
        self.snapshot.fault = None;
    }
}

#[cfg(test)]
mod tests {
    //! Probe the logical clock and counters without a device or system clock.
    use dashboard_config::{BleAddressKind, BlePeer};

    use super::{BleSettings, BleSimulator, Error, LinkFault, LinkState};
    use crate::fixture_checks::{Checked as _, check, check_eq};

    /// Clock overflow preserves the current observation until a new connection publishes the fault.
    ///
    /// # Errors
    /// Return an unexpected clock, transaction or link state.
    #[test]
    fn fixture_clock_never_wraps() -> Result<(), String> {
        let mut sim = BleSimulator::new(BleSettings {
            enabled: true,
            peer: BlePeer {
                address: [0xC1, 2, 3, 4, 5, 6],
                kind: BleAddressKind::RandomStatic,
            },
            ..BleSettings::DEFAULT
        });
        check_eq!(format!("{sim:?}"), "BleSimulator { now_ms: 0, sequence: 0, .. }");
        sim.connect().checked()?;
        sim.begin_reply().checked()?;
        let before = sim.snapshot();
        sim.now_ms = u64::MAX;
        check_eq!(sim.expire_reply(), Err(Error::Exhausted));
        check_eq!(sim.now_ms(), u64::MAX);
        check_eq!(sim.snapshot(), before);
        check!(sim.busy());
        check_eq!(sim.connect(), Err(Error::Exhausted));
        check_eq!(sim.snapshot().state, LinkState::Fault);
        check_eq!(sim.snapshot().fault, Some(LinkFault::Protocol(Error::Exhausted)));
        check_eq!(sim.snapshot().completed_transactions, before.completed_transactions);
        check_eq!(sim.snapshot().last_latency_ms, None);
        check!(!sim.connected());
        Ok(())
    }
}
