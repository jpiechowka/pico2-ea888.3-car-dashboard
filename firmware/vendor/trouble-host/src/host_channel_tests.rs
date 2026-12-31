//! Actual channel/host parameter negotiation and cancellation regressions with an in-memory HCI recorder.

extern crate std;
use super::*;
use crate::connection::ConnectionEvent;
use crate::l2cap::{L2capChannel, L2capChannelConfig};
use crate::mock_controller::MockController;
use crate::prelude::DefaultPacketPool;
use crate::{HostResources, Stack};
use bt_hci::param::BdAddr;
use core::future::Future;
use core::pin::pin;
use core::task::{Context, Waker};
use embassy_futures::block_on;

#[derive(Default)]
/// Records ACL payloads and asynchronous command opcodes; one-shot failure switches exercise host cleanup without hardware.
struct ParamController {
    /// Submitted ACL data bytes, excluding the HCI ACL header.
    acl: RefCell<std::vec::Vec<std::vec::Vec<u8>>>,
    /// Asynchronous HCI opcodes in submission order.
    commands: RefCell<std::vec::Vec<u16>>,
    /// Optional HCI status consumed by the next asynchronous command.
    fail_command: RefCell<Option<bt_hci::param::Error>>,
    /// One-shot transport failure before recording the next ACL packet.
    fail_acl: RefCell<bool>,
    /// Maximum recorded ACL writes before transport waits; None leaves it unbounded.
    acl_limit: core::cell::Cell<Option<usize>>,
    /// Last transport-capacity waiter, deliberately independent of connection state.
    acl_waker: RefCell<Option<Waker>>,
}
impl embedded_io::ErrorType for ParamController {
    /// Synthetic transport failure type; ACL writes use Other.
    type Error = embedded_io::ErrorKind;
}
impl Controller for ParamController {
    /// 259-byte owned receive scratch; reads intentionally never finish.
    type Buffer<'a> = [u8; 259];
    /// Returns zeroed 259-byte scratch without resource limits.
    fn alloc_buf(&self) -> Result<Self::Buffer<'_>, Self::Error> {
        Ok([0; 259])
    }
    /// Returns a permanently pending receive future; the unused output buffer is never written.
    async fn read<'a>(&self, _: &'a mut Self::Buffer<'_>) -> Result<ControllerToHostPacket<'a>, Self::Error> {
        core::future::pending().await
    }
    /// Records `packet` payload and returns Ok, or consumes the one-shot failure before recording bytes.
    async fn write_acl_data(&self, packet: &AclPacket<'_>) -> Result<(), Self::Error> {
        if self.fail_acl.replace(false) {
            return Err(embedded_io::ErrorKind::Other);
        }
        poll_fn(|cx| {
            if self
                .acl_limit
                .get()
                .is_some_and(|limit| self.acl.borrow().len() >= limit)
            {
                *self.acl_waker.borrow_mut() = Some(cx.waker().clone());
                Poll::Pending
            } else {
                Poll::Ready(())
            }
        })
        .await;
        self.acl.borrow_mut().push(packet.data().to_vec());
        Ok(())
    }
    /// Panics: synchronous-data transport is outside these fixtures; returns no result.
    async fn write_sync_data(&self, _: &bt_hci::data::SyncPacket<'_>) -> Result<(), Self::Error> {
        unreachable!()
    }
    /// Panics: ISO transport is outside these fixtures; returns no result.
    async fn write_iso_data(&self, _: &bt_hci::data::IsoPacket<'_>) -> Result<(), Self::Error> {
        unreachable!()
    }
}

/// Immediate transport adapter for exercising the public nonblocking CoC send path with the same recorder.
impl blocking::Controller for ParamController {
    /// Owned receive scratch; reads are outside these transmit fixtures.
    type Buffer<'a> = [u8; 259];
    /// Returns a zeroed owned buffer without device I/O.
    fn alloc_buf(&self) -> Result<Self::Buffer<'_>, Self::Error> {
        Ok([0; 259])
    }
    /// Returns unit after recording borrowed `packet`, or Other on capacity/transport failure without partial writes.
    fn write_acl_data(&self, packet: &AclPacket<'_>) -> Result<(), Self::Error> {
        self.try_write_acl_data(packet).map_err(|error| match error {
            blocking::TryError::Busy => embedded_io::ErrorKind::Other,
            blocking::TryError::Error(error) => error,
        })
    }
    /// Panics for unsupported synchronous transport; returns no result and sends no data.
    fn write_sync_data(&self, _: &bt_hci::data::SyncPacket<'_>) -> Result<(), Self::Error> {
        unreachable!()
    }
    /// Panics for unsupported ISO transport; returns no result and sends no data.
    fn write_iso_data(&self, _: &bt_hci::data::IsoPacket<'_>) -> Result<(), Self::Error> {
        unreachable!()
    }
    /// Returns unit after recording borrowed `packet`, Busy at the injected capacity,
    /// or Other at the injected error boundary; errors record no bytes.
    fn try_write_acl_data(&self, packet: &AclPacket<'_>) -> Result<(), blocking::TryError<Self::Error>> {
        if self.fail_acl.replace(false) {
            return Err(blocking::TryError::Error(embedded_io::ErrorKind::Other));
        }
        if self
            .acl_limit
            .get()
            .is_some_and(|limit| self.acl.borrow().len() >= limit)
        {
            return Err(blocking::TryError::Busy);
        }
        self.acl.borrow_mut().push(packet.data().to_vec());
        Ok(())
    }
    /// Panics for unsupported synchronous transport; returns no result and sends no data.
    fn try_write_sync_data(&self, _: &bt_hci::data::SyncPacket<'_>) -> Result<(), blocking::TryError<Self::Error>> {
        unreachable!()
    }
    /// Panics for unsupported ISO transport; returns no result and sends no data.
    fn try_write_iso_data(&self, _: &bt_hci::data::IsoPacket<'_>) -> Result<(), blocking::TryError<Self::Error>> {
        unreachable!()
    }
    /// Panics for unsupported blocking reads; returns no result and leaves the buffer untouched.
    fn read<'a>(&self, _: &'a mut Self::Buffer<'_>) -> Result<ControllerToHostPacket<'a>, Self::Error> {
        unreachable!()
    }
    /// Returns Busy without input or modification of the supplied buffer.
    fn try_read<'a>(
        &self,
        _: &'a mut Self::Buffer<'_>,
    ) -> Result<ControllerToHostPacket<'a>, blocking::TryError<Self::Error>> {
        Err(blocking::TryError::Busy)
    }
}
/// Synchronous command execution is deliberately unsupported by this recorder.
impl<C: SyncCmd> ControllerCmdSync<C> for ParamController {
    /// Panics for every synchronous command; returns no result.
    async fn exec(&self, _: &C) -> Result<C::Return, cmd::Error<Self::Error>> {
        unreachable!()
    }
}
/// Asynchronous commands retain their opcode and consume an optional injected HCI failure.
impl<C: AsyncCmd> ControllerCmdAsync<C> for ParamController {
    /// Records the command opcode; returns Ok or the injected HCI failure, consuming that failure.
    async fn exec(&self, _: &C) -> Result<(), cmd::Error<Self::Error>> {
        self.commands.borrow_mut().push(C::OPCODE.to_raw());
        match self.fail_command.borrow_mut().take() {
            Some(error) => Err(cmd::Error::Hci(error)),
            None => Ok(()),
        }
    }
}

#[test]
/// A full application queue sends a rejected parameter response; zero signaling identifiers never produce output.
fn parameter_requests_reject_queue_pressure_and_ignore_invalid_zero_identifiers() {
    let mut resources = HostResources::<DefaultPacketPool, 1, 1>::new();
    let stack = crate::new(ParamController::default(), &mut resources).build();
    let host = stack.host();
    let mgr = host.connections();
    let peer = Address::random([1, 2, 3, 4, 5, 6]);
    mgr.connect(ConnHandle::new(1), peer, LeConnRole::Central, ConnParams::new())
        .unwrap();
    let conn = block_on(mgr.accept(LeConnRole::Central, &[peer]));
    for _ in 0..crate::config::CONNECTION_EVENT_QUEUE_SIZE {
        mgr.post_handle_event(
            conn.handle(),
            ConnectionEvent::ConnectionParamsUpdated {
                conn_interval: Duration::from_millis(30),
                peripheral_latency: 0,
                supervision_timeout: Duration::from_secs(2),
            },
        )
        .unwrap();
    }
    host.channels()
        .signal(conn.handle(), &[0x12, 9, 8, 0, 24, 0, 40, 0, 0, 0, 200, 0], mgr)
        .unwrap();
    let (_, reply) = block_on(mgr.outbound());
    assert_eq!(reply.as_ref(), &[6, 0, 5, 0, 0x13, 9, 2, 0, 1, 0]);
    drop(reply);
    for data in [&[0x12, 0, 8, 0, 24, 0, 40, 0, 0, 0, 200, 0][..], &[0x12, 0, 8, 0][..]] {
        let _ = host.channels().signal(conn.handle(), data, mgr);
        assert!(pin!(mgr.outbound())
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending());
    }
    assert!(conn.is_connected());
    mgr.disconnected(conn.handle(), Status::SUCCESS).unwrap();
}

#[cfg(feature = "central")]
#[test]
/// Unknown connection rejects without ACL reply; other controller errors preserve status and send rejection under the original identifier.
fn connection_parameter_controller_errors_preserve_failure_and_reply_identity() {
    for error in [
        bt_hci::param::Error::CMD_DISALLOWED,
        bt_hci::param::Error::UNKNOWN_CONN_IDENTIFIER,
    ] {
        let mut resources = HostResources::<DefaultPacketPool, 1, 1>::new();
        let stack = crate::new(ParamController::default(), &mut resources).build();
        let host = stack.host();
        host.state
            .initialized
            .init(InitialState {
                acl_max: 251,
                acl_total: 4,
            })
            .ok()
            .unwrap();
        let mgr = host.connections();
        mgr.set_link_credits(4);
        let peer = Address::random([1, 2, 3, 4, 5, 6]);
        mgr.connect(ConnHandle::new(1), peer, LeConnRole::Central, ConnParams::new())
            .unwrap();
        let conn = block_on(mgr.accept(LeConnRole::Central, &[peer]));
        host.channels()
            .signal(conn.handle(), &[0x12, 9, 8, 0, 24, 0, 40, 0, 0, 0, 200, 0], mgr)
            .unwrap();
        let ConnectionEvent::RequestConnectionParams(request) = block_on(conn.next()) else {
            panic!()
        };
        *stack.controller.fail_command.borrow_mut() = Some(error);
        let result = block_on(request.accept(None, &stack));
        if error == bt_hci::param::Error::UNKNOWN_CONN_IDENTIFIER {
            assert!(matches!(result, Err(BleHostError::BleHost(Error::Disconnected))));
            assert!(stack.controller.acl.borrow().is_empty());
        } else {
            assert!(matches!(result, Err(BleHostError::BleHost(Error::Hci(actual))) if actual == error));
            assert_eq!(
                &*stack.controller.acl.borrow(),
                &[std::vec![6, 0, 5, 0, 0x13, 9, 2, 0, 1, 0]]
            );
        }
        mgr.disconnected(conn.handle(), Status::SUCCESS).unwrap();
    }
}

#[cfg(feature = "central")]
#[test]
/// Accept, explicit reject and invalid override preserve the peer identifier; only valid acceptance issues a controller update.
fn connection_parameter_reply_matches_original_identifier_for_accept_reject_and_invalid_override() {
    for action in 0..3 {
        let mut resources = HostResources::<DefaultPacketPool, 1, 1>::new();
        let stack = crate::new(ParamController::default(), &mut resources).build();
        let host = stack.host();
        host.state
            .initialized
            .init(InitialState {
                acl_max: 251,
                acl_total: 4,
            })
            .ok()
            .unwrap();
        let mgr = host.connections();
        mgr.set_link_credits(4);
        let peer = Address::random([1, 2, 3, 4, 5, 6]);
        mgr.connect(ConnHandle::new(1), peer, LeConnRole::Central, ConnParams::new())
            .unwrap();
        let conn = block_on(mgr.accept(LeConnRole::Central, &[peer]));
        host.channels()
            .signal(conn.handle(), &[0x12, 0xa7, 8, 0, 24, 0, 40, 0, 0, 0, 200, 0], mgr)
            .unwrap();
        let ConnectionEvent::RequestConnectionParams(request) = block_on(conn.next()) else {
            panic!()
        };
        if action == 0 {
            block_on(request.accept(None, &stack)).unwrap();
        } else if action == 1 {
            block_on(request.reject(&stack)).unwrap();
        } else {
            let invalid = crate::connection::RequestedConnParams {
                min_connection_interval: Duration::from_micros(0),
                ..Default::default()
            };
            block_on(request.accept(Some(&invalid), &stack)).unwrap();
        }
        assert_eq!(
            &*stack.controller.acl.borrow(),
            &[std::vec![6, 0, 5, 0, 0x13, 0xa7, 2, 0, u8::from(action != 0), 0]]
        );
        assert_eq!(stack.controller.commands.borrow().len(), usize::from(action == 0));
        mgr.disconnected(conn.handle(), Status::SUCCESS).unwrap();
    }
}

#[cfg(feature = "connection-params-update")]
#[test]
/// Link-layer acceptance emits only LE Remote Connection Parameter Request Reply, with no unrelated update or L2CAP signal.
fn link_layer_parameter_reply_does_not_start_an_unrelated_connection_update() {
    let mut resources = HostResources::<DefaultPacketPool, 1, 1>::new();
    let stack = crate::new(ParamController::default(), &mut resources).build();
    let host = stack.host();
    host.state
        .initialized
        .init(InitialState {
            acl_max: 251,
            acl_total: 1,
        })
        .ok()
        .unwrap();
    let peer = Address::random([1, 2, 3, 4, 5, 6]);
    host.connections()
        .connect(ConnHandle::new(1), peer, LeConnRole::Peripheral, ConnParams::new())
        .unwrap();
    let conn = block_on(host.connections().accept(LeConnRole::Peripheral, &[peer]));
    let pending = crate::connection::PendingConnectionParams::new_link_layer(RequestedConnParams::default());
    host.connections()
        .post_handle_event(conn.handle(), ConnectionEvent::RequestConnectionParams(pending))
        .unwrap();
    let ConnectionEvent::RequestConnectionParams(request) = block_on(conn.next()) else {
        panic!("request missing")
    };
    block_on(request.accept(None, &stack)).unwrap();
    // LE Remote Connection Parameter Request Reply, OCF0x20/OGF0x08.
    assert_eq!(&*stack.controller.commands.borrow(), &[0x2020]);
    assert!(stack.controller.acl.borrow().is_empty());
    host.connections().disconnected(conn.handle(), Status::SUCCESS).unwrap();
}

#[test]
/// Zero/one-byte first K-frames reject and close except ordinary HCI reassembly legitimately awaiting missing bytes.
fn short_dynamic_frames_fail_at_ingress_in_both_reassembly_modes() {
    for length in [0u8, 1] {
        for fragmented in [false, true] {
            let mut resources = HostResources::<DefaultPacketPool, 1, 1>::new();
            let stack = crate::new(MockController::new(), &mut resources)
                .register_l2cap_spsm(0x80)
                .build();
            let host = stack.host();
            let handle = ConnHandle::new(1);
            host.connections()
                .connect(
                    handle,
                    Address::new(AddrKind::PUBLIC, BdAddr::new([0; 6])),
                    LeConnRole::Central,
                    ConnParams::new(),
                )
                .unwrap();
            let Poll::Ready(conn) = host.connections().poll_accept(LeConnRole::Central, &[], None) else {
                panic!()
            };
            let listener = L2capChannel::listen(&stack, &conn);
            host.channels()
                .signal(
                    handle,
                    &[0x14, 1, 10, 0, 0x80, 0, 0x41, 0, 64, 0, 23, 0, 2, 0],
                    host.connections(),
                )
                .unwrap();
            let pending = block_on(listener.next()).unwrap();
            let config = L2capChannelConfig::default();
            let mut accept = pin!(pending.accept(&stack, &config));
            assert!(accept
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
                .is_pending());
            let bytes = [if fragmented { 3 } else { length }, 0, 0x40, 0, 0];
            let packet = AclPacket::new(
                handle,
                AclPacketBoundary::FirstFlushable,
                AclBroadcastFlag::PointToPoint,
                &bytes[..4 + length as usize],
            );
            let result = host.handle_acl(packet, &DummyHandler);
            // Normal HCI reassembly may legally await the remainder of a
            // fragmented first frame. Optimized SDU reassembly needs two bytes.
            if fragmented && !cfg!(feature = "l2cap-sdu-reassembly-optimization") {
                assert!(result.is_ok());
            } else {
                assert!(result.is_err());
                assert!(!conn.is_connected());
            }
        }
    }
}

/// Initializes `host` with eight 251-byte ACL credits for deterministic signaling tests; duplicate initialization panics.
fn ready_channel_host(host: BleHost<'_, ParamController, DefaultPacketPool>) {
    host.state
        .initialized
        .init(InitialState {
            acl_max: 251,
            acl_total: 8,
        })
        .ok()
        .unwrap();
    host.connections().set_link_credits(8);
}

/// Runs `f` with a real opened channel whose peer grants `credits` and advertises `mps` bytes; all HCI traffic is recorded in memory.
fn with_credit_channel(
    mps: u16,
    credits: u16,
    f: impl FnOnce(&Stack<'_, ParamController, DefaultPacketPool>, L2capChannel<'_, DefaultPacketPool>),
) {
    with_credit_channel_config(mps, credits, 8, f);
}

/// Runs `f` with a real channel advertising peer `mps` bytes and `credits`, requesting
/// local `initial` credits; verifies the exact bounded handshake field. Fixture errors panic.
fn with_credit_channel_config(
    mps: u16,
    credits: u16,
    initial: u16,
    f: impl FnOnce(&Stack<'_, ParamController, DefaultPacketPool>, L2capChannel<'_, DefaultPacketPool>),
) {
    let mut resources = HostResources::<DefaultPacketPool, 1, 2>::new();
    let stack = crate::new(ParamController::default(), &mut resources).build();
    let host = stack.host();
    ready_channel_host(host);
    host.connections()
        .connect(
            ConnHandle::new(1),
            Address::random([1; 6]),
            LeConnRole::Central,
            ConnParams::new(),
        )
        .unwrap();
    let conn = block_on(host.connections().accept(LeConnRole::Central, &[]));
    let config = L2capChannelConfig {
        mtu: Some(245),
        mps: Some(247),
        initial_credits: Some(initial),
        ..Default::default()
    };
    let channel = {
        let mut create = pin!(L2capChannel::create(&stack, &conn, 0x80, &config));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(create.as_mut().poll(&mut cx).is_pending());
        assert_eq!(&stack.controller.acl.borrow()[0][16..18], &initial.min(1).to_le_bytes());
        let mut response = [0x15, 1, 10, 0, 0x41, 0, 0xff, 0xff, 0, 0, 0, 0, 0, 0];
        response[8..10].copy_from_slice(&mps.to_le_bytes());
        response[10..12].copy_from_slice(&credits.to_le_bytes());
        host.channels()
            .signal(conn.handle(), &response, host.connections())
            .unwrap();
        let Poll::Ready(Ok(channel)) = create.as_mut().poll(&mut cx) else {
            panic!("channel opening failed")
        };
        channel
    };
    stack.controller.acl.borrow_mut().clear();
    f(&stack, channel);
    host.connections().disconnected(conn.handle(), Status::SUCCESS).unwrap();
    host.channels().disconnected(conn.handle()).unwrap();
}

#[test]
/// A canceled local close keeps one wire identifier; runner confirmation completes locally without waiting for a response.
fn disconnect_send_retry_keeps_wire_identifier_and_local_completion() {
    with_credit_channel(247, 1, |stack, channel| {
        let host = stack.host();
        drop(channel);
        let Poll::Ready(pending) = host.channels().poll_disconnecting(None) else {
            panic!()
        };
        stack.controller.acl_limit.set(Some(0));
        {
            let mut send = pin!(pending.send(&host));
            assert!(send.as_mut().poll(&mut Context::from_waker(Waker::noop())).is_pending());
        }
        stack.controller.acl_limit.set(None);
        block_on(pending.send(&host)).unwrap();
        block_on(pending.send(&host)).unwrap();
        assert_eq!(
            stack.controller.acl.borrow().as_slice(),
            &[
                std::vec![8, 0, 5, 0, 6, 2, 4, 0, 0x41, 0, 0x40, 0],
                std::vec![8, 0, 5, 0, 6, 2, 4, 0, 0x41, 0, 0x40, 0],
            ]
        );
        pending.confirm();
        assert!(host.channels().poll_disconnecting(None).is_pending());
    });
}

#[test]
/// Matched refusals release backed storage immediately; an earlier unrelated identifier preserves the pending reservation and cannot complete create.
fn coc_failed_create_releases_reserved_packet_before_poll_or_cancel() {
    for wrong_identifier in [false, true] {
        for cancel in [false, true] {
            with_credit_channel(247, 1, |stack, _channel| {
                let host = stack.host();
                let conn = ConnHandle::new(1);
                let mut held = std::vec::Vec::new();
                while let Some(packet) = DefaultPacketPool::allocate() {
                    held.push(packet);
                }
                drop(held.pop().expect("fixture needs one available packet"));
                let config = L2capChannelConfig::default();
                let mut cx = Context::from_waker(Waker::noop());
                {
                    let mut create = pin!(host.channels().create(conn, 0x80, &config, host));
                    assert!(create.as_mut().poll(&mut cx).is_pending());
                    assert!(DefaultPacketPool::allocate().is_none());
                    let mut response = [
                        0x15,
                        if wrong_identifier { 0x7f } else { 2 },
                        10,
                        0,
                        0,
                        0,
                        0,
                        0,
                        0,
                        0,
                        0,
                        0,
                        4,
                        0,
                    ];
                    host.channels().signal(conn, &response, host.connections()).unwrap();
                    if wrong_identifier {
                        assert!(
                            DefaultPacketPool::allocate().is_none(),
                            "unrelated reply cannot release backing storage"
                        );
                        assert!(create.as_mut().poll(&mut cx).is_pending());
                        response[1] = 2;
                        host.channels().signal(conn, &response, host.connections()).unwrap();
                    }
                    let freed = DefaultPacketPool::allocate()
                        .expect("failed response must immediately release its reservation");
                    assert!(DefaultPacketPool::allocate().is_none());
                    drop(freed);
                    {
                        let mut competing = pin!(host.channels().create(conn, 0x80, &config, host));
                        assert!(matches!(
                            competing.as_mut().poll(&mut cx),
                            Poll::Ready(Err(BleHostError::BleHost(Error::NoChannelAvailable)))
                        ));
                    }
                    if !cancel {
                        let result = create.as_mut().poll(&mut cx);
                        assert!(matches!(
                            result,
                            Poll::Ready(Err(BleHostError::BleHost(Error::L2capConnectError(
                                crate::types::l2cap::LeCreditConnResultCode::NoResources
                            ))))
                        ));
                    }
                }
                {
                    let mut retry = pin!(host.channels().create(conn, 0x80, &config, host));
                    assert!(
                        retry.as_mut().poll(&mut cx).is_pending(),
                        "retry must acquire the released packet and slot"
                    );
                }
                let freed = DefaultPacketPool::allocate().expect("canceled retry must release its reservation");
                assert!(DefaultPacketPool::allocate().is_none());
                drop(freed);
            });
        }
    }
}

/// Empty SDUs still consume one credit and carry the two-byte zero length at every supported peer MPS.
#[test]
fn coc_empty_sdu_and_zero_peer_credits() {
    for mps in [23, 247, 512, 65533] {
        with_credit_channel(mps, 0, |stack, mut channel| {
            let mut send = pin!(channel.send(stack, &[]));
            let mut cx = Context::from_waker(Waker::noop());
            assert!(send.as_mut().poll(&mut cx).is_pending());
            assert!(stack.controller.acl.borrow().is_empty());
            stack
                .host()
                .channels()
                .signal(
                    ConnHandle::new(1),
                    &[0x16, 2, 4, 0, 0x41, 0, 1, 0],
                    stack.host().connections(),
                )
                .unwrap();
            assert!(matches!(send.as_mut().poll(&mut cx), Poll::Ready(Ok(()))));
            assert_eq!(stack.controller.acl.borrow()[0], [2, 0, 0x41, 0, 0, 0]);
        });
    }
}

/// Nonblocking send uses bounded segmentation, preserves pre-admission Busy, and closes after a partial transport failure.
#[test]
fn coc_try_send_bounds_capacity_and_quarantines_partial_failure() {
    for mps in [23, 247, 512, 65533] {
        with_credit_channel(mps, 8, |stack, mut channel| {
            let length = if mps == 23 { 64 } else { 500 };
            let data = std::vec![0x44; length];
            assert!(channel.try_send(stack, &data).is_ok());
            assert_eq!(stack.controller.acl.borrow().len(), 3);
            assert!(stack.controller.acl.borrow().iter().all(|frame| frame.len() <= 251));
        });
    }
    with_credit_channel(23, 1, |stack, mut channel| {
        assert!(matches!(
            channel.try_send(stack, &[1; 64]),
            Err(BleHostError::BleHost(Error::Busy))
        ));
        assert!(
            channel.try_send(stack, &[]).is_ok(),
            "pre-admission Busy must preserve the channel"
        );
    });
    with_credit_channel(23, 8, |stack, mut channel| {
        stack.controller.acl_limit.set(Some(1));
        assert!(channel.try_send(stack, &[1; 64]).is_err());
        stack.controller.acl_limit.set(None);
        assert!(channel.try_send(stack, &[]).is_err());
        assert_eq!(stack.controller.acl.borrow().len(), 1);
    });
}

/// Reserved ingress storage remains usable with all other pool packets held; completed dequeue never waits for a credit signal.
#[test]
fn coc_full_pool_receives_backed_frame_without_post_dequeue_wait() {
    with_credit_channel(247, 1, |stack, mut channel| {
        let mut held = std::vec::Vec::new();
        while let Some(packet) = DefaultPacketPool::allocate() {
            held.push(packet);
        }
        stack
            .host()
            .handle_acl(
                AclPacket::new(
                    ConnHandle::new(1),
                    AclPacketBoundary::FirstFlushable,
                    AclBroadcastFlag::PointToPoint,
                    &[3, 0, 0x40, 0, 1, 0, 0x55],
                ),
                &DummyHandler,
            )
            .unwrap();
        stack.controller.acl_limit.set(Some(0));
        let mut receive = pin!(channel.receive_sdu(stack));
        let Poll::Ready(Ok(sdu)) = receive.as_mut().poll(&mut Context::from_waker(Waker::noop())) else {
            panic!("dequeue must be immediate")
        };
        assert_eq!(sdu.as_ref(), &[0x55]);
        assert!(stack.controller.acl.borrow().is_empty());
    });
}

/// Pool exhaustion after admitting a partial SDU fails explicitly and grants nothing unbacked.
#[test]
fn coc_partial_receive_pool_exhaustion_closes_without_overgrant() {
    with_credit_channel(247, 1, |stack, mut channel| {
        let mut held = std::vec::Vec::new();
        while let Some(packet) = DefaultPacketPool::allocate() {
            held.push(packet);
        }
        stack
            .host()
            .handle_acl(
                AclPacket::new(
                    ConnHandle::new(1),
                    AclPacketBoundary::FirstFlushable,
                    AclBroadcastFlag::PointToPoint,
                    &[3, 0, 0x40, 0, 2, 0, 0x55],
                ),
                &DummyHandler,
            )
            .unwrap();
        assert!(matches!(
            block_on(channel.receive_sdu(stack)),
            Err(BleHostError::BleHost(Error::OutOfMemory))
        ));
        assert!(stack.controller.acl.borrow().is_empty());
        assert!(stack.host().channels().poll_disconnecting(None).is_ready());
    });
}

/// Feeds one synthetic inbound ACL fragment `bytes` with `boundary` to link 1 of `stack`.
/// Panics on unexpected host rejection. No hardware transport is used.
fn response_fragment(stack: &Stack<'_, ParamController, DefaultPacketPool>, boundary: AclPacketBoundary, bytes: &[u8]) {
    stack
        .host()
        .handle_acl(
            AclPacket::new(ConnHandle::new(1), boundary, AclBroadcastFlag::PointToPoint, bytes),
            &DummyHandler,
        )
        .unwrap();
}

/// A request following each consumed response must follow exactly one backed grant for the local CID.
/// The initial credit needs no grant. A second preparation never adds a second credit.
#[test]
fn coc_prepared_replies_keep_one_credit_ahead_of_requests() {
    with_credit_channel(248, 3, |stack, mut channel| {
        let open = [0x1f, 0x30, 0, 6, 0, 0, 7, 0xa1, 0x20, 0];
        for request in [&[0x1f, 0x11, 0, 0][..], &[0x1f, 0x12, 0, 0], &open] {
            block_on(channel.prepare_response(stack)).unwrap();
            block_on(channel.prepare_response(stack)).unwrap();
            assert!(channel.response_ready(stack).unwrap());
            block_on(channel.send_prepared(stack, request)).unwrap();
            response_fragment(stack, AclPacketBoundary::FirstFlushable, &[3, 0, 0x40, 0, 1, 0, 0x55]);
            assert!(!channel.response_ready(stack).unwrap());
            assert_eq!(block_on(channel.receive_sdu(stack)).unwrap().as_ref(), &[0x55]);
            assert!(!channel.response_ready(stack).unwrap());
        }
        let frames = stack.controller.acl.borrow();
        assert_eq!(frames.len(), 5);
        assert_eq!(frames[0], [6, 0, 0x41, 0, 4, 0, 0x1f, 0x11, 0, 0]);
        assert_eq!(frames[1], [8, 0, 5, 0, 0x16, 2, 4, 0, 0x40, 0, 1, 0]);
        assert_eq!(frames[2], [6, 0, 0x41, 0, 4, 0, 0x1f, 0x12, 0, 0]);
        assert_eq!(frames[3], [8, 0, 5, 0, 0x16, 3, 4, 0, 0x40, 0, 1, 0]);
        assert_eq!(frames[4][..6], [12, 0, 0x41, 0, 10, 0]);
        assert_eq!(frames[4][6..], open);
    });
}

/// Exhaustion before a grant is unambiguous. Releasing one packet permits one grant without losing a peer credit.
#[test]
fn coc_response_pool_exhaustion_precedes_mutation() {
    with_credit_channel_config(23, 1, 0, |stack, mut channel| {
        let mut held = std::vec::Vec::new();
        while let Some(packet) = DefaultPacketPool::allocate() {
            held.push(packet);
        }
        assert!(matches!(
            block_on(channel.prepare_response(stack)),
            Err(BleHostError::BleHost(Error::Busy))
        ));
        assert!(!channel.response_ready(stack).unwrap());
        assert!(stack.controller.acl.borrow().is_empty());
        drop(held.pop().unwrap());
        block_on(channel.prepare_response(stack)).unwrap();
        assert!(channel.response_ready(stack).unwrap());
        assert_eq!(
            stack.controller.acl.borrow()[0],
            [8, 0, 5, 0, 0x16, 2, 4, 0, 0x40, 0, 1, 0]
        );
        drop(held);
        assert!(matches!(
            block_on(channel.send_prepared(stack, &[0; 22])),
            Err(BleHostError::BleHost(Error::InsufficientSpace))
        ));
        block_on(channel.send_prepared(stack, &[0; 21])).unwrap();
        assert_eq!(stack.controller.acl.borrow().len(), 2);
    });
}

/// A foreign stack must not let an identically numbered local channel submit a signal or a request.
#[test]
fn coc_response_checks_stack_and_link_before_submission() {
    with_credit_channel_config(247, 1, 0, |stack, mut channel| {
        let mut resources = HostResources::<DefaultPacketPool, 1, 1>::new();
        let foreign = crate::new(ParamController::default(), &mut resources).build();
        assert!(matches!(
            channel.response_ready(&foreign),
            Err(BleHostError::BleHost(Error::InvalidValue))
        ));
        for result in [
            block_on(channel.prepare_response(&foreign)),
            block_on(channel.send_prepared(&foreign, &[1])),
        ] {
            assert!(matches!(result, Err(BleHostError::BleHost(Error::InvalidValue))));
        }
        stack
            .host()
            .connections()
            .request_handle_disconnect(ConnHandle::new(1), DisconnectReason::RemoteUserTerminatedConn);
        assert!(matches!(
            channel.response_ready(stack),
            Err(BleHostError::BleHost(Error::Disconnected))
        ));
        assert!(matches!(
            block_on(channel.prepare_response(stack)),
            Err(BleHostError::BleHost(Error::Disconnected))
        ));
        assert!(foreign.controller.acl.borrow().is_empty());
        assert!(stack.controller.acl.borrow().is_empty());
    });
}

/// A queued complete SDU, partial HCI packet or partial SDU prevents preparation and submission.
/// Completion and dequeue remain possible without data loss or speculative grants.
#[test]
fn coc_response_preserves_unexpected_input_at_both_reassembly_layers() {
    for (first, continuation) in [
        (&[4, 0, 0x40, 0, 2, 0, 0x55, 0x66][..], &[][..]),
        (&[4, 0, 0x40, 0, 2, 0, 0x55], &[0x66]),
        (&[3, 0, 0x40, 0, 2, 0, 0x55], &[1, 0, 0x40, 0, 0x66]),
    ] {
        with_credit_channel(247, 1, |stack, mut channel| {
            response_fragment(stack, AclPacketBoundary::FirstFlushable, first);
            assert!(!channel.response_ready(stack).unwrap());
            for result in [
                block_on(channel.prepare_response(stack)),
                block_on(channel.send_prepared(stack, &[1])),
            ] {
                assert!(matches!(result, Err(BleHostError::BleHost(Error::InvalidState))));
            }
            assert!(stack.controller.acl.borrow().is_empty());
            if continuation.len() == 1 {
                response_fragment(stack, AclPacketBoundary::Continuing, continuation);
            } else if !continuation.is_empty() {
                let mut receive = pin!(channel.receive_sdu(stack));
                assert!(receive
                    .as_mut()
                    .poll(&mut Context::from_waker(Waker::noop()))
                    .is_pending());
                assert_eq!(stack.controller.acl.borrow().len(), 1);
                response_fragment(stack, AclPacketBoundary::FirstFlushable, continuation);
            }
            assert_eq!(channel.try_receive_sdu(stack).unwrap().unwrap().as_ref(), &[0x55, 0x66]);
        });
    }
}

/// Canceling an ambiguous grant is terminal. A controller failure cannot look like pre-grant pool exhaustion.
#[test]
fn coc_response_grant_wait_cancellation_and_failure_close() {
    for cancel in [true, false] {
        with_credit_channel_config(247, 1, 0, |stack, mut channel| {
            if cancel {
                stack.controller.acl_limit.set(Some(0));
                let mut prepare = pin!(channel.prepare_response(stack));
                assert!(prepare
                    .as_mut()
                    .poll(&mut Context::from_waker(Waker::noop()))
                    .is_pending());
            } else {
                stack.controller.fail_acl.replace(true);
                assert!(matches!(
                    block_on(channel.prepare_response(stack)),
                    Err(BleHostError::Controller(embedded_io::ErrorKind::Other))
                ));
            }
            assert!(matches!(
                channel.response_ready(stack),
                Err(BleHostError::BleHost(Error::ChannelClosed))
            ));
            assert!(stack.controller.acl.borrow().is_empty());
        });
    }
}

/// A pending submission can already have reached the peer. Revalidate ingress after local acceptance.
#[test]
fn coc_response_rechecks_after_grant_submission() {
    with_credit_channel_config(247, 1, 0, |stack, mut channel| {
        stack.controller.acl_limit.set(Some(0));
        {
            let mut prepare = pin!(channel.prepare_response(stack));
            let mut cx = Context::from_waker(Waker::noop());
            assert!(prepare.as_mut().poll(&mut cx).is_pending());
            response_fragment(stack, AclPacketBoundary::FirstFlushable, &[3, 0, 0x40, 0, 1, 0, 0x55]);
            stack.controller.acl_limit.set(None);
            assert!(matches!(
                prepare.as_mut().poll(&mut cx),
                Poll::Ready(Err(BleHostError::BleHost(Error::InvalidState)))
            ));
        }
        assert_eq!(channel.try_receive_sdu(stack).unwrap().unwrap().as_ref(), &[0x55]);
        assert_eq!(stack.controller.acl.borrow().len(), 1);
    });
}

/// Canceling a peer-credit wait retains the local grant. Peer credit wakes preparation without spending it.
#[test]
fn coc_response_waits_for_peer_credit_without_reserving_it() {
    with_credit_channel_config(247, 0, 0, |stack, mut channel| {
        let wakes = std::sync::Arc::new(AclWakeCount::default());
        let waker = Waker::from(wakes.clone());
        let mut cx = Context::from_waker(&waker);
        {
            let mut prepare = pin!(channel.prepare_response(stack));
            assert!(prepare.as_mut().poll(&mut cx).is_pending());
        }
        assert!(channel.response_ready(stack).unwrap());
        {
            let mut prepare = pin!(channel.prepare_response(stack));
            assert!(prepare.as_mut().poll(&mut cx).is_pending());
            let before = wakes.0.load(std::sync::atomic::Ordering::SeqCst);
            response_fragment(
                stack,
                AclPacketBoundary::FirstFlushable,
                &[8, 0, 5, 0, 0x16, 2, 4, 0, 0x41, 0, 1, 0],
            );
            assert!(wakes.0.load(std::sync::atomic::Ordering::SeqCst) > before);
            assert!(matches!(prepare.as_mut().poll(&mut cx), Poll::Ready(Ok(()))));
        }
        assert_eq!(stack.controller.acl.borrow().len(), 1);
        block_on(channel.send_prepared(stack, &[1])).unwrap();
        assert_eq!(stack.controller.acl.borrow().len(), 2);
    });
}

/// Incoming HCI fragments wake a peer-credit waiter and a blocked sender. An attempted
/// controller write is quarantined on cancellation. A pure credit wait leaves assembly intact.
#[test]
fn coc_response_first_fragment_stops_backpressured_request() {
    for transmitting in [false, true] {
        with_credit_channel(247, u16::from(transmitting), |stack, mut channel| {
            let wakes = std::sync::Arc::new(AclWakeCount::default());
            let waker = Waker::from(wakes.clone());
            let mut cx = Context::from_waker(&waker);
            stack.controller.acl_limit.set(Some(0));
            {
                let mut work = pin!(async {
                    if transmitting {
                        channel.send_prepared(stack, &[1]).await
                    } else {
                        channel.prepare_response(stack).await
                    }
                });
                assert!(work.as_mut().poll(&mut cx).is_pending());
                let before = wakes.0.load(std::sync::atomic::Ordering::SeqCst);
                response_fragment(stack, AclPacketBoundary::FirstFlushable, &[4, 0, 0x40, 0, 2, 0, 0x55]);
                assert!(wakes.0.load(std::sync::atomic::Ordering::SeqCst) > before);
                stack.controller.acl_limit.set(None);
                assert!(matches!(
                    work.as_mut().poll(&mut cx),
                    Poll::Ready(Err(BleHostError::BleHost(Error::InvalidState)))
                ));
            }
            assert!(stack.controller.acl.borrow().is_empty());
            if transmitting {
                assert!(matches!(
                    channel.response_ready(stack),
                    Err(BleHostError::BleHost(Error::ChannelClosed))
                ));
            } else {
                response_fragment(stack, AclPacketBoundary::Continuing, &[0x66]);
                assert_eq!(channel.try_receive_sdu(stack).unwrap().unwrap().as_ref(), &[0x55, 0x66]);
            }
        });
    }
}

/// Initial zero is advertised unchanged; canceling its first blocked credit grant closes and releases reserved storage.
#[test]
fn coc_receive_credit_submission_cancellation_is_terminal() {
    with_credit_channel_config(247, 1, 0, |stack, mut channel| {
        stack.controller.acl_limit.set(Some(0));
        {
            let mut receive = pin!(channel.receive_sdu(stack));
            assert!(receive
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
                .is_pending());
        }
        stack.controller.acl_limit.set(None);
        assert!(matches!(
            block_on(channel.receive_sdu(stack)),
            Err(BleHostError::BleHost(Error::ChannelClosed))
        ));
        assert!(stack.controller.acl.borrow().is_empty());
    });
}

/// Peer-credit, ACL-lock and transport waits before/after a first packet wake on each close source; no later bytes escape.
#[test]
fn coc_send_close_wakes_all_await_boundaries() {
    for phase in 0..4 {
        for close in 0..3 {
            with_credit_channel(23, if phase == 0 { 0 } else { 8 }, |stack, channel| {
                let (mut writer, mut reader) = channel.split();
                let host = stack.host();
                let _acl_lock = (phase == 1).then(|| block_on(host.l2cap_pdu(ConnHandle::new(1))).unwrap());
                if phase >= 2 {
                    stack.controller.acl_limit.set(Some(phase - 2));
                }
                let wakes = std::sync::Arc::new(AclWakeCount::default());
                let waker = Waker::from(wakes.clone());
                let mut cx = Context::from_waker(&waker);
                let mut send = pin!(writer.send(stack, &[0x31; 64]));
                assert!(send.as_mut().poll(&mut cx).is_pending());
                let before = wakes.0.load(std::sync::atomic::Ordering::SeqCst);
                match close {
                    0 => reader.disconnect(),
                    1 => host
                        .channels()
                        .signal(ConnHandle::new(1), &[6, 9, 4, 0, 0x40, 0, 0x41, 0], host.connections())
                        .unwrap(),
                    _ => host.channels().disconnected(ConnHandle::new(1)).unwrap(),
                }
                assert!(
                    wakes.0.load(std::sync::atomic::Ordering::SeqCst) > before,
                    "phase {phase}, close {close}"
                );
                assert!(matches!(send.as_mut().poll(&mut cx), Poll::Ready(Err(_))));
                assert_eq!(stack.controller.acl.borrow().len(), usize::from(phase == 3));
            });
        }
    }
}

/// Two connected channels retain distinct ingress leases even when every unreserved shared packet is occupied.
#[test]
fn coc_two_channels_keep_distinct_reserved_capacity() {
    with_credit_channel(247, 1, |stack, mut first| {
        let host = stack.host();
        let conn = host.connections().get_connected_handle(ConnHandle::new(1)).unwrap();
        let config = L2capChannelConfig::default();
        let mut second = {
            let mut create = pin!(L2capChannel::create(stack, &conn, 0x81, &config));
            let mut cx = Context::from_waker(Waker::noop());
            assert!(create.as_mut().poll(&mut cx).is_pending());
            let identifier = stack.controller.acl.borrow().last().unwrap()[5];
            host.channels()
                .signal(
                    conn.handle(),
                    &[0x15, identifier, 10, 0, 0x42, 0, 64, 0, 23, 0, 1, 0, 0, 0],
                    host.connections(),
                )
                .unwrap();
            let Poll::Ready(Ok(channel)) = create.as_mut().poll(&mut cx) else {
                panic!()
            };
            channel
        };
        let mut held = std::vec::Vec::new();
        while let Some(packet) = DefaultPacketPool::allocate() {
            held.push(packet);
        }
        for (cid, value) in [(0x40, 0x11), (0x41, 0x22)] {
            host.handle_acl(
                AclPacket::new(
                    conn.handle(),
                    AclPacketBoundary::FirstFlushable,
                    AclBroadcastFlag::PointToPoint,
                    &[3, 0, cid, 0, 1, 0, value],
                ),
                &DummyHandler,
            )
            .unwrap();
        }
        assert_eq!(block_on(first.receive_sdu(stack)).unwrap().as_ref(), &[0x11]);
        assert_eq!(block_on(second.receive_sdu(stack)).unwrap().as_ref(), &[0x22]);
    });
}

/// A peer cannot spend a second credit before the application asks for another SDU; no replenishment is emitted by dispatch/dequeue alone.
#[test]
fn coc_slow_consumer_never_overgrants_completed_queue() {
    with_credit_channel(247, 1, |stack, _channel| {
        let host = stack.host();
        let bytes = [2, 0, 0x40, 0, 0, 0];
        let frame = || {
            AclPacket::new(
                ConnHandle::new(1),
                AclPacketBoundary::FirstFlushable,
                AclBroadcastFlag::PointToPoint,
                &bytes,
            )
        };
        host.handle_acl(frame(), &DummyHandler).unwrap();
        assert!(host.handle_acl(frame(), &DummyHandler).is_err());
        assert!(stack.controller.acl.borrow().is_empty());
    });
}

/// All HCI splits of a small first K-frame preserve length-prefix and payload reconstruction in normal reassembly mode.
#[test]
#[cfg(not(feature = "l2cap-sdu-reassembly-optimization"))]
fn coc_first_frame_supports_every_hci_fragment_boundary() {
    for split in 0..=6 {
        with_credit_channel(247, 1, |stack, mut channel| {
            let host = stack.host();
            let frame = [6, 0, 0x40, 0, 4, 0, 1, 2, 3, 4];
            host.handle_acl(
                AclPacket::new(
                    ConnHandle::new(1),
                    AclPacketBoundary::FirstFlushable,
                    AclBroadcastFlag::PointToPoint,
                    &frame[..4 + split],
                ),
                &DummyHandler,
            )
            .unwrap();
            if split != 6 {
                host.handle_acl(
                    AclPacket::new(
                        ConnHandle::new(1),
                        AclPacketBoundary::Continuing,
                        AclBroadcastFlag::PointToPoint,
                        &frame[4 + split..],
                    ),
                    &DummyHandler,
                )
                .unwrap();
            }
            assert_eq!(block_on(channel.receive_sdu(stack)).unwrap().as_ref(), &[1, 2, 3, 4]);
        });
    }
}

/// Receive waiters wake on each close source both before bytes arrive and while a credit signal is blocked by transport capacity.
#[test]
fn coc_receive_close_wakes_wait_and_credit_submission() {
    for pending_credit in [false, true] {
        for close in 0..3 {
            with_credit_channel_config(247, 1, u16::from(!pending_credit), |stack, channel| {
                let (mut writer, mut reader) = channel.split();
                if pending_credit {
                    stack.controller.acl_limit.set(Some(0));
                }
                let wakes = std::sync::Arc::new(AclWakeCount::default());
                let waker = Waker::from(wakes.clone());
                let mut cx = Context::from_waker(&waker);
                let mut receive = pin!(reader.receive_sdu(stack));
                assert!(receive.as_mut().poll(&mut cx).is_pending());
                let before = wakes.0.load(std::sync::atomic::Ordering::SeqCst);
                match close {
                    0 => writer.disconnect(),
                    1 => stack
                        .host()
                        .channels()
                        .signal(
                            ConnHandle::new(1),
                            &[6, 9, 4, 0, 0x40, 0, 0x41, 0],
                            stack.host().connections(),
                        )
                        .unwrap(),
                    _ => stack.host().channels().disconnected(ConnHandle::new(1)).unwrap(),
                }
                assert!(wakes.0.load(std::sync::atomic::Ordering::SeqCst) > before);
                assert!(matches!(receive.as_mut().poll(&mut cx), Poll::Ready(Err(_))));
            });
        }
    }
}

/// One peer credit permits the first K-frame immediately; subsequent peer grants advance the same SDU without interleaving.
#[test]
fn coc_send_progresses_with_one_credit_at_a_time() {
    with_credit_channel(23, 1, |stack, mut channel| {
        let data = [0x5a; 64];
        let mut send = pin!(channel.send(stack, &data));
        let mut cx = Context::from_waker(Waker::noop());
        for count in 1..=3 {
            let result = send.as_mut().poll(&mut cx);
            assert_eq!(
                stack.controller.acl.borrow().len(),
                count,
                "one credit must submit one K-frame"
            );
            if count < 3 {
                assert!(result.is_pending());
                stack
                    .host()
                    .channels()
                    .signal(
                        ConnHandle::new(1),
                        &[0x16, 2, 4, 0, 0x41, 0, 1, 0],
                        stack.host().connections(),
                    )
                    .unwrap();
            } else {
                assert!(matches!(result, Poll::Ready(Ok(()))));
            }
        }
        let frames = stack.controller.acl.borrow();
        assert_eq!(&frames[0][4..6], &[64, 0]);
        assert_eq!(frames.iter().map(|p| p.len() - 4).sum::<usize>(), 66);
    });
}

/// Credits reserved behind the ACL lock still count toward the protocol maximum, even if sending later resumes.
#[test]
fn coc_reserved_credit_overflow_closes_before_resume_or_cancel() {
    for cancel in [false, true] {
        with_credit_channel(247, 1, |stack, mut channel| {
            let host = stack.host();
            let lock = block_on(host.l2cap_pdu(ConnHandle::new(1))).unwrap();
            let mut cx = Context::from_waker(Waker::noop());
            {
                let mut send = pin!(channel.send(stack, &[0x55]));
                assert!(send.as_mut().poll(&mut cx).is_pending());
                assert!(stack.controller.acl.borrow().is_empty());
                host.channels()
                    .signal(
                        ConnHandle::new(1),
                        &[0x16, 2, 4, 0, 0x41, 0, 0xff, 0xff],
                        host.connections(),
                    )
                    .unwrap();
                assert!(
                    host.channels().poll_disconnecting(None).is_ready(),
                    "one unsent reserved credit plus 65535 must disconnect immediately"
                );
                drop(lock);
                if !cancel {
                    assert!(matches!(send.as_mut().poll(&mut cx), Poll::Ready(Err(_))));
                }
            }
            assert!(channel.try_send(stack, &[]).is_err());
            assert!(stack.controller.acl.borrow().is_empty());
        });
    }
}

/// Exact-capacity replenishment remains usable across send completion/cancel; terminal close cannot refund into reuse.
#[test]
fn coc_reserved_credit_boundary_preserves_resume_cancel_and_close() {
    for completion in 0..3 {
        with_credit_channel(247, 1, |stack, mut channel| {
            let host = stack.host();
            let lock = block_on(host.l2cap_pdu(ConnHandle::new(1))).unwrap();
            let mut cx = Context::from_waker(Waker::noop());
            {
                let mut send = pin!(channel.send(stack, &[0x55]));
                assert!(send.as_mut().poll(&mut cx).is_pending());
                host.channels()
                    .signal(
                        ConnHandle::new(1),
                        &[0x16, 2, 4, 0, 0x41, 0, 0xfe, 0xff],
                        host.connections(),
                    )
                    .unwrap();
                assert!(host.channels().poll_disconnecting(None).is_pending());
                if completion == 2 {
                    host.channels().disconnected(ConnHandle::new(1)).unwrap();
                }
                drop(lock);
                if completion == 0 {
                    assert!(matches!(send.as_mut().poll(&mut cx), Poll::Ready(Ok(()))));
                } else if completion == 2 {
                    assert!(matches!(send.as_mut().poll(&mut cx), Poll::Ready(Err(_))));
                }
            }
            assert_eq!(stack.controller.acl.borrow().len(), usize::from(completion == 0));
            if completion == 2 {
                assert!(channel.try_send(stack, &[]).is_err());
                return;
            }
            let grant_one = || {
                host.channels()
                    .signal(ConnHandle::new(1), &[0x16, 3, 4, 0, 0x41, 0, 1, 0], host.connections())
                    .unwrap();
            };
            grant_one();
            if completion == 0 {
                assert!(host.channels().poll_disconnecting(None).is_pending());
                grant_one();
            }
            assert!(host.channels().poll_disconnecting(None).is_ready());
        });
    }
}

/// Peer MPS is only a ceiling: large values must segment using actual local packet scratch capacity.
#[test]
fn coc_send_clamps_peer_mps_to_packet_capacity() {
    for mps in [247, 512, 65533] {
        with_credit_channel(mps, 8, |stack, mut channel| {
            let data = [0x72; 500];
            assert!(block_on(channel.send(stack, &data)).is_ok(), "MPS {mps}");
            let frames = stack.controller.acl.borrow();
            assert_eq!(frames.len(), 3);
            assert!(frames.iter().all(|frame| frame.len() <= 251));
            assert_eq!(frames.iter().map(|p| p.len() - 4).sum::<usize>(), 502);
        });
    }
}

/// Canceling after any possibly submitted first frame terminates the channel so another SDU cannot follow its prefix.
#[test]
fn coc_cancelled_partial_send_closes_channel() {
    for prefix in 0..3 {
        with_credit_channel(23, 8, |stack, mut channel| {
            stack.controller.acl_limit.set(Some(prefix));
            {
                let mut send = pin!(channel.send(stack, &[0x33; 64]));
                assert!(send.as_mut().poll(&mut Context::from_waker(Waker::noop())).is_pending());
                assert_eq!(stack.controller.acl.borrow().len(), prefix);
            }
            stack.controller.acl_limit.set(None);
            assert!(block_on(channel.send(stack, &[9])).is_err());
            assert_eq!(stack.controller.acl.borrow().len(), prefix);
        });
    }
}

/// Canceling an idle wait after a completed credit submission preserves the owned partial SDU for a later receive.
#[test]
fn coc_receive_cancellation_preserves_unconsumed_partial_sdu() {
    with_credit_channel(247, 1, |stack, mut channel| {
        let host = stack.host();
        let first = [3, 0, 0x40, 0, 2, 0, 0x31];
        host.handle_acl(
            AclPacket::new(
                ConnHandle::new(1),
                AclPacketBoundary::FirstFlushable,
                AclBroadcastFlag::PointToPoint,
                &first,
            ),
            &DummyHandler,
        )
        .unwrap();
        {
            let mut receive = pin!(channel.receive_sdu(stack));
            assert!(receive
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
                .is_pending());
        }
        let last = [1, 0, 0x40, 0, 0x32];
        host.handle_acl(
            AclPacket::new(
                ConnHandle::new(1),
                AclPacketBoundary::FirstFlushable,
                AclBroadcastFlag::PointToPoint,
                &last,
            ),
            &DummyHandler,
        )
        .unwrap();
        assert_eq!(block_on(channel.receive_sdu(stack)).unwrap().as_ref(), &[0x31, 0x32]);
    });
}

/// An exhausted pool rejects a second opening before its request is submitted or a channel slot is retained.
#[test]
fn coc_open_exhausted_pool_fails_without_unbacked_credit() {
    with_credit_channel(247, 1, |stack, _first| {
        let host = stack.host();
        let conn = host.connections().get_connected_handle(ConnHandle::new(1)).unwrap();
        let mut held = std::vec::Vec::new();
        while let Some(packet) = DefaultPacketPool::allocate() {
            held.push(packet);
        }
        assert!(matches!(
            block_on(L2capChannel::create(stack, &conn, 0x81, &L2capChannelConfig::default())),
            Err(BleHostError::BleHost(Error::OutOfMemory))
        ));
        assert!(stack.controller.acl.borrow().is_empty());
    });
}

/// Requested eight initial credits must be reduced to the one packet actually leased before handshake transmission.
#[test]
fn coc_initial_credits_are_backed_by_owned_storage() {
    let available = || {
        let mut packets = std::vec::Vec::new();
        while let Some(packet) = DefaultPacketPool::allocate() {
            packets.push(packet);
        }
        packets.len()
    };
    let before = available();
    with_credit_channel(247, 1, |stack, _channel| {
        // Some older manager tests deliberately leak global owners; measure this fixture's exact lease delta.
        let mut held = std::vec::Vec::new();
        while let Some(packet) = DefaultPacketPool::allocate() {
            held.push(packet);
        }
        assert_eq!(
            held.len(),
            before - 1,
            "one packet must already back the advertised incoming credit"
        );
        assert!(stack.controller.acl.borrow().is_empty());
    });
    assert_eq!(available(), before, "terminal teardown releases the reservation");
}

/// A245-byte SDU in eleven legal23-byte K-frames progresses without waiting for completed-SDU dequeue.
#[test]
fn coc_receive_replenishes_while_sdu_is_incomplete() {
    with_credit_channel(247, 1, |stack, mut channel| {
        let host = stack.host();
        let mut receive = pin!(channel.receive_sdu(stack));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(receive.as_mut().poll(&mut cx).is_pending());
        let mut wire = std::vec![245, 0];
        wire.extend(0..245u8);
        for (i, bytes) in wire.chunks(23).enumerate() {
            let mut frame = std::vec![bytes.len() as u8, 0, 0x40, 0];
            frame.extend_from_slice(bytes);
            host.handle_acl(
                AclPacket::new(
                    ConnHandle::new(1),
                    AclPacketBoundary::FirstFlushable,
                    AclBroadcastFlag::PointToPoint,
                    &frame,
                ),
                &DummyHandler,
            )
            .unwrap();
            let polled = receive.as_mut().poll(&mut cx);
            if i == 10 {
                let Poll::Ready(Ok(sdu)) = polled else {
                    panic!("complete SDU unavailable")
                };
                assert_eq!(sdu.as_ref(), &(0..245u8).collect::<std::vec::Vec<_>>());
            } else {
                assert!(polled.is_pending());
                assert_eq!(
                    stack.controller.acl.borrow().len(),
                    i + 1,
                    "each incomplete frame needs one backed continuation credit"
                );
                host.connections().confirm_sent(ConnHandle::new(1), 1).unwrap();
            }
        }
    });
}

/// Injects a response into `host` for `handle` and `identifier`; `invalid` selects zero MPS, `rejected` selects refusal. Deliberately ignores admission errors so callers inspect create completion.
fn channel_response(
    host: BleHost<'_, ParamController, DefaultPacketPool>,
    handle: ConnHandle,
    identifier: u8,
    invalid: bool,
    rejected: bool,
) {
    let mps = if invalid { 0 } else { 23 };
    let result = if rejected { 2 } else { 0 };
    let _ = host.channels().signal(
        handle,
        &[0x15, identifier, 10, 0, 0x41, 0, 64, 0, mps, 0, 2, 0, result, 0],
        host.connections(),
    );
}

#[test]
/// A nominally successful response with zero MPS makes the actual pending create return an error.
fn invalid_channel_success_returns_error_when_actual_create_is_polled() {
    let mut resources = HostResources::<DefaultPacketPool, 1, 1>::new();
    let stack = crate::new(ParamController::default(), &mut resources).build();
    let host = stack.host();
    ready_channel_host(host);
    let handle = ConnHandle::new(1);
    let peer = Address::random([1, 2, 3, 4, 5, 6]);
    host.connections()
        .connect(handle, peer, LeConnRole::Central, ConnParams::new())
        .unwrap();
    let conn = block_on(host.connections().accept(LeConnRole::Central, &[peer]));
    let config = L2capChannelConfig::default();
    let mut create = pin!(L2capChannel::create(&stack, &conn, 0x80, &config));
    let mut cx = Context::from_waker(Waker::noop());
    assert!(create.as_mut().poll(&mut cx).is_pending());
    channel_response(host, handle, 1, true, false);
    assert!(matches!(create.as_mut().poll(&mut cx), Poll::Ready(Err(_))));
}

#[test]
/// Terminal handshakes retain their slot until the owner completes or drops; unrelated replies retain a pending owner until cancellation or a matching refusal.
fn failed_channel_create_reserves_slot_until_poll_or_cancel_then_allows_reuse() {
    // Malformed success, explicit rejection, wrong identifier and link loss.
    for failure in 0..4 {
        for cancel in [false, true] {
            let mut resources = HostResources::<DefaultPacketPool, 2, 1>::new();
            let stack = crate::new(ParamController::default(), &mut resources).build();
            let host = stack.host();
            ready_channel_host(host);
            let handle = ConnHandle::new(1);
            let peer = Address::random([1, 2, 3, 4, 5, 6]);
            host.connections()
                .connect(handle, peer, LeConnRole::Central, ConnParams::new())
                .unwrap();
            let conn = block_on(host.connections().accept(LeConnRole::Central, &[peer]));
            let next_handle = ConnHandle::new(2);
            let next_peer = Address::random([2, 2, 3, 4, 5, 6]);
            host.connections()
                .connect(next_handle, next_peer, LeConnRole::Central, ConnParams::new())
                .unwrap();
            let next_conn = block_on(host.connections().accept(LeConnRole::Central, &[next_peer]));
            let config = L2capChannelConfig::default();
            let mut cx = Context::from_waker(Waker::noop());
            {
                let mut create = pin!(L2capChannel::create(&stack, &conn, 0x80, &config));
                assert!(create.as_mut().poll(&mut cx).is_pending());
                if failure == 3 {
                    host.connections().disconnected(handle, Status::SUCCESS).unwrap();
                    host.channels().disconnected(handle).unwrap();
                } else {
                    channel_response(
                        host,
                        handle,
                        if failure == 2 { 9 } else { 1 },
                        failure == 0,
                        failure == 1,
                    );
                }
                {
                    let mut overlapping = pin!(L2capChannel::create(&stack, &next_conn, 0x80, &config));
                    assert!(
                        matches!(
                            overlapping.as_mut().poll(&mut cx),
                            Poll::Ready(Err(BleHostError::BleHost(Error::NoChannelAvailable)))
                        ),
                        "failure {failure}, cancel {cancel}"
                    );
                }
                if !cancel {
                    if failure == 2 {
                        assert!(create.as_mut().poll(&mut cx).is_pending());
                        channel_response(host, handle, 1, false, true);
                    }
                    assert!(matches!(create.as_mut().poll(&mut cx), Poll::Ready(Err(_))));
                }
            }
            let mut next = pin!(L2capChannel::create(&stack, &next_conn, 0x80, &config));
            assert!(next.as_mut().poll(&mut cx).is_pending());
            let identifier = stack.controller.acl.borrow().last().unwrap()[5];
            channel_response(host, next_handle, identifier, false, false);
            let Poll::Ready(Ok(channel)) = next.as_mut().poll(&mut cx) else {
                panic!("released slot must support a new successful create")
            };
            assert_eq!(channel.peer_mtu(), 64);
        }
    }
}

#[test]
/// A transport error releases the create reservation; a subsequent real handshake succeeds in the same slot.
fn channel_create_send_error_releases_slot_for_successful_retry() {
    let mut resources = HostResources::<DefaultPacketPool, 1, 1>::new();
    let stack = crate::new(ParamController::default(), &mut resources).build();
    let host = stack.host();
    ready_channel_host(host);
    let handle = ConnHandle::new(1);
    let peer = Address::random([1, 2, 3, 4, 5, 6]);
    host.connections()
        .connect(handle, peer, LeConnRole::Central, ConnParams::new())
        .unwrap();
    let conn = block_on(host.connections().accept(LeConnRole::Central, &[peer]));
    let config = L2capChannelConfig::default();
    let mut cx = Context::from_waker(Waker::noop());
    *stack.controller.fail_acl.borrow_mut() = true;
    {
        let mut create = pin!(L2capChannel::create(&stack, &conn, 0x80, &config));
        assert!(matches!(
            create.as_mut().poll(&mut cx),
            Poll::Ready(Err(BleHostError::Controller(embedded_io::ErrorKind::Other)))
        ));
    }
    let mut retry = pin!(L2capChannel::create(&stack, &conn, 0x80, &config));
    assert!(retry.as_mut().poll(&mut cx).is_pending());
    let identifier = stack.controller.acl.borrow().last().unwrap()[5];
    channel_response(host, handle, identifier, false, false);
    assert!(matches!(retry.as_mut().poll(&mut cx), Poll::Ready(Ok(_))));
}

#[test]
/// Canceling after peer success retains the slot until the control path sends/confirms disconnect, after which a new create succeeds.
fn cancelled_create_after_success_keeps_channel_until_disconnect_is_processed() {
    let mut resources = HostResources::<DefaultPacketPool, 1, 1>::new();
    let stack = crate::new(ParamController::default(), &mut resources).build();
    let host = stack.host();
    ready_channel_host(host);
    let handle = ConnHandle::new(1);
    let peer = Address::random([1, 2, 3, 4, 5, 6]);
    host.connections()
        .connect(handle, peer, LeConnRole::Central, ConnParams::new())
        .unwrap();
    let conn = block_on(host.connections().accept(LeConnRole::Central, &[peer]));
    let config = L2capChannelConfig::default();
    let mut cx = Context::from_waker(Waker::noop());
    {
        let mut create = pin!(L2capChannel::create(&stack, &conn, 0x80, &config));
        assert!(create.as_mut().poll(&mut cx).is_pending());
        channel_response(host, handle, 1, false, false);
        // Cancellation wins before the successful result is polled.
    }
    {
        let mut overlapping = pin!(L2capChannel::create(&stack, &conn, 0x80, &config));
        assert!(matches!(
            overlapping.as_mut().poll(&mut cx),
            Poll::Ready(Err(BleHostError::BleHost(Error::NoChannelAvailable)))
        ));
    }
    let Poll::Ready(disconnect) = host.channels().poll_disconnecting(None) else {
        panic!("successful handshake must be disconnected after cancellation")
    };
    block_on(disconnect.send(&host)).unwrap();
    assert_eq!(&stack.controller.acl.borrow().last().unwrap()[4..5], &[6]);
    // The control task confirms completion of its disconnect signal.
    disconnect.confirm();
    let mut retry = pin!(L2capChannel::create(&stack, &conn, 0x80, &config));
    assert!(retry.as_mut().poll(&mut cx).is_pending());
    let identifier = stack.controller.acl.borrow().last().unwrap()[5];
    channel_response(host, handle, identifier, false, false);
    assert!(matches!(retry.as_mut().poll(&mut cx), Poll::Ready(Ok(_))));
}

/// A transport blocked after reserving credits cannot publish bytes after its exact link closes and the numeric handle is reused.
#[test]
fn pending_acl_transport_does_not_retarget_reused_handle() {
    let mut resources = HostResources::<DefaultPacketPool, 2, 1>::new();
    let stack = crate::new(ParamController::default(), &mut resources).build();
    let host = stack.host();
    host.state
        .initialized
        .init(InitialState {
            acl_max: 251,
            acl_total: 4,
        })
        .ok()
        .unwrap();
    let mgr = host.connections();
    mgr.set_link_credits(4);
    let handle = ConnHandle::new(1);
    mgr.connect(handle, Address::random([1; 6]), LeConnRole::Central, ConnParams::new())
        .unwrap();
    let old = block_on(mgr.accept(LeConnRole::Central, &[]));
    let mut sender = block_on(host.l2cap_pdu(handle)).unwrap();
    stack.controller.acl_limit.set(Some(0));
    let mut send = pin!(sender.send(&[42]));
    let mut cx = Context::from_waker(Waker::noop());
    assert!(send.as_mut().poll(&mut cx).is_pending());
    mgr.disconnected(handle, Status::SUCCESS).unwrap();
    mgr.connect(handle, Address::random([2; 6]), LeConnRole::Central, ConnParams::new())
        .unwrap();
    let new = block_on(mgr.accept(LeConnRole::Central, &[]));
    assert_ne!(old.index(), new.index());
    stack.controller.acl_limit.set(None);
    assert!(matches!(
        send.as_mut().poll(&mut cx),
        Poll::Ready(Err(BleHostError::BleHost(Error::Disconnected)))
    ));
    assert!(stack.controller.acl.borrow().is_empty());
    let Poll::Ready(Ok(new_lock)) = mgr.poll_acquire_acl_send_lock(handle, None) else {
        panic!("new link lock unchanged");
    };
    let Poll::Ready(Ok(_grant)) = new_lock.poll_request_to_send(4, None) else {
        panic!("new credits unchanged");
    };
}

/// Counts executor wakeups independently of the deliberately blocked transport.
#[derive(Default)]
struct AclWakeCount(
    /// Monotonic count observed by the polling test.
    std::sync::atomic::AtomicUsize,
);
impl std::task::Wake for AclWakeCount {
    /// Records one wake through the owned `self` handle without polling any future reentrantly.
    fn wake(self: std::sync::Arc<Self>) {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Terminal close, local close and last-owner drop wake a transport-blocked sender; already submitted prefixes remain untouched.
#[test]
fn pending_acl_transport_close_wakes_and_preserves_only_committed_prefix() {
    for prefix in [0, 1] {
        for close in 0..3 {
            let mut resources = HostResources::<DefaultPacketPool, 1, 1>::new();
            let stack = crate::new(ParamController::default(), &mut resources).build();
            let host = stack.host();
            host.state
                .initialized
                .init(InitialState {
                    acl_max: 2,
                    acl_total: 4,
                })
                .ok()
                .unwrap();
            let mgr = host.connections();
            mgr.set_link_credits(4);
            let handle = ConnHandle::new(1);
            mgr.connect(handle, Address::random([1; 6]), LeConnRole::Central, ConnParams::new())
                .unwrap();
            let mut owner = Some(block_on(mgr.accept(LeConnRole::Central, &[])));
            let mut sender = block_on(host.l2cap_pdu(handle)).unwrap();
            stack.controller.acl_limit.set(Some(prefix));
            let mut send = pin!(sender.send(&[1, 2, 3, 4]));
            let wakes = std::sync::Arc::new(AclWakeCount::default());
            let waker = Waker::from(wakes.clone());
            let mut cx = Context::from_waker(&waker);
            assert!(send.as_mut().poll(&mut cx).is_pending());
            assert_eq!(stack.controller.acl.borrow().len(), prefix);
            let before = wakes.0.load(std::sync::atomic::Ordering::SeqCst);
            match close {
                0 => mgr.disconnected(handle, Status::SUCCESS).unwrap(),
                1 => owner.as_ref().unwrap().disconnect(),
                _ => drop(owner.take()),
            }
            assert!(wakes.0.load(std::sync::atomic::Ordering::SeqCst) > before);
            assert!(matches!(
                send.as_mut().poll(&mut cx),
                Poll::Ready(Err(BleHostError::BleHost(Error::Disconnected)))
            ));
            assert_eq!(stack.controller.acl.borrow().len(), prefix);
            if prefix != 0 {
                assert_eq!(stack.controller.acl.borrow()[0], [1, 2]);
            }
        }
    }
}

/// Live transport resumption sends all fragments; canceling its capacity wait refunds only the unsubmitted fragment's credit.
#[test]
fn pending_acl_transport_live_resume_and_cancellation_balance_credits() {
    for cancel in [false, true] {
        let mut resources = HostResources::<DefaultPacketPool, 1, 1>::new();
        let stack = crate::new(ParamController::default(), &mut resources).build();
        let host = stack.host();
        host.state
            .initialized
            .init(InitialState {
                acl_max: 2,
                acl_total: 4,
            })
            .ok()
            .unwrap();
        let mgr = host.connections();
        mgr.set_link_credits(4);
        let handle = ConnHandle::new(1);
        mgr.connect(handle, Address::random([1; 6]), LeConnRole::Central, ConnParams::new())
            .unwrap();
        let _owner = block_on(mgr.accept(LeConnRole::Central, &[]));
        let mut sender = block_on(host.l2cap_pdu(handle)).unwrap();
        stack.controller.acl_limit.set(Some(1));
        {
            let mut send = pin!(sender.send(&[1, 2, 3, 4]));
            let mut cx = Context::from_waker(Waker::noop());
            assert!(send.as_mut().poll(&mut cx).is_pending());
            if !cancel {
                stack.controller.acl_limit.set(None);
                assert!(matches!(send.as_mut().poll(&mut cx), Poll::Ready(Ok(()))));
            }
        }
        let remaining = if cancel { 3 } else { 2 };
        assert_eq!(stack.controller.acl.borrow().len(), if cancel { 1 } else { 2 });
        drop(sender);
        let Poll::Ready(Ok(lock)) = mgr.poll_acquire_acl_send_lock(handle, None) else {
            panic!("lock released");
        };
        let Poll::Ready(Ok(_grant)) = lock.poll_request_to_send(remaining, None) else {
            panic!("only unsubmitted credits refunded");
        };
        assert!(!lock.has_link_credits(1));
    }
}
