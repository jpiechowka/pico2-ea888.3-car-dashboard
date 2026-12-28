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
//! Actual USB/storage queues preserve affine directory ownership across bus changes.

#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;
#[path = "../../firmware/ble-probe/src/usb_session.rs"]
pub mod usb_session;
#[path = "../../firmware/ble-probe/src/usb_storage.rs"]
pub mod usb_storage;
#[cfg(test)]
mod tests {
    //! Check snapshot and payload ownership with actual queues across endpoint stalls and USB resets.
    use core::cell::Cell;
    use core::future::poll_fn;
    use core::pin::pin;
    use core::sync::atomic::{AtomicUsize, Ordering};
    use core::task::{Context, Poll, Waker};

    use super::checks::{Checked as _, check, check_eq};
    extern crate alloc;
    use std::sync::Mutex;

    use dashboard_core::discovery::capture_store as journal;
    use dashboard_core::discovery::capture_ui::UiError;

    use self::alloc::sync::Arc;
    use self::alloc::task::Wake;
    use super::usb_storage::{Directory, USB_REPLY, USB_REQUEST, UsbReply, UsbRequest};
    use super::{usb_session, usb_storage};

    /// Tests serialize the same capacity-one queues; no task may consume another test's lease.
    static OWNER: Mutex<()> = Mutex::new(());

    /// A reset during storage work cannot cancel the exchange or leak stale bytes to a new host.
    ///
    /// # Errors
    /// Returns an error for a missing lease, stale endpoint writes or retained queue entries after reconfiguration.
    #[test]
    fn directory_returns_before_changed_session_rejects_output() -> Result<(), String> {
        let _owner = OWNER.lock().checked()?;
        let directory = Box::leak(Box::new(Directory([Ok(None); 4])));
        let address = directory.0.as_ptr();
        let mut owned = Some(directory);
        let session = usb_session::Session::new();
        session.change(true);
        let epoch = session.current().checked()?;
        let writes = Cell::new(0_usize);
        let mut cx = Context::from_waker(Waker::noop());
        {
            let mut response = pin!(async {
                usb_storage::list(&mut owned).await;
                let slots = owned.as_deref().ok_or("missing directory before endpoint wait")?;
                check_eq!(slots.0.as_ptr(), address);
                check_eq!(*slots.0.first().checked()?, Err(UiError::Unsupported));
                Ok(session
                    .guard(
                        epoch,
                        poll_fn(|_| {
                            writes.set(writes.get().strict_add(1));
                            Poll::Ready(())
                        }),
                    )
                    .await)
            });
            check!(response.as_mut().poll(&mut cx).is_pending());
            let UsbRequest::List(slots) = USB_REQUEST.try_receive().checked()? else {
                return Err("expected a directory request".into());
            };
            check_eq!(slots.0.as_ptr(), address);
            *slots.0.first_mut().checked()? = Err(UiError::Unsupported);
            session.change(false);
            session.change(true);
            check!(pin!(session.changed(epoch)).as_mut().poll(&mut cx).is_ready());
            check!(
                response.as_mut().poll(&mut cx).is_pending(),
                "storage must finish despite reset"
            );
            check!(
                USB_REPLY.try_send(UsbReply::Listed(slots)).is_ok(),
                "storage queue must be empty"
            );
            check_eq!(
                response.as_mut().poll(&mut cx),
                Poll::Ready(Ok(Err(usb_session::Changed)))
            );
        }
        check_eq!(writes.get(), 0);
        check_eq!(owned.checked()?.0.as_ptr(), address);
        check!(USB_REQUEST.try_receive().is_err());
        check!(USB_REPLY.try_receive().is_err());
        Ok(())
    }

    /// A pending endpoint holds the returned snapshot without retaining the storage owner or queues.
    ///
    /// # Errors
    /// Reports a lost snapshot, occupied queue or blocked independent payload exchange.
    #[test]
    fn stalled_host_keeps_snapshot_and_storage_can_process_another_request() -> Result<(), String> {
        let _owner = OWNER.lock().checked()?;
        let mut owned = Some(Box::leak(Box::new(Directory([Ok(None); 4]))));
        let snapshot = [
            Ok(Some(journal::StoredCapture {
                slot: 0,
                copy: 1,
                generation: u64::MAX,
                length: 8192,
                payload_crc: u32::MAX,
            })),
            Ok(None),
            Err(UiError::Corrupt),
            Err(UiError::Unsupported),
        ];
        let endpoint_ready = Cell::new(false);
        let mut cx = Context::from_waker(Waker::noop());
        {
            let mut response = pin!(async {
                usb_storage::list(&mut owned).await;
                let slots = owned.as_deref().checked()?;
                check_eq!(slots.0, snapshot);
                Ok(poll_fn(|_| {
                    if endpoint_ready.get() {
                        Poll::Ready(Err::<(), ()>(()))
                    } else {
                        Poll::Pending
                    }
                })
                .await)
            });
            check!(response.as_mut().poll(&mut cx).is_pending());
            let UsbRequest::List(slots) = USB_REQUEST.try_receive().checked()? else {
                return Err("missing list".into());
            };
            slots.0 = snapshot;
            check!(
                USB_REPLY.try_send(UsbReply::Listed(slots)).is_ok(),
                "storage queue must be empty"
            );
            check!(response.as_mut().poll(&mut cx).is_pending());
            check!(USB_REQUEST.try_receive().is_err());
            check!(
                USB_REPLY.try_receive().is_err(),
                "storage reply consumed before endpoint wait"
            );
            // The storage side can accept and return another independently owned byte lease.
            let buffer = Box::leak(Box::new(usb_storage::Payload::new()));
            let address = buffer.bytes.as_ptr();
            check!(
                USB_REQUEST.try_send(UsbRequest::Get { slot: 3, buffer }).is_ok(),
                "storage queue must be empty"
            );
            let UsbRequest::Get {
                slot,
                buffer: requested,
            } = USB_REQUEST.try_receive().checked()?
            else {
                return Err("missing get".into());
            };
            check_eq!(slot, 3);
            requested.result = Err(UiError::Corrupt);
            check!(
                USB_REPLY.try_send(UsbReply::Loaded(requested)).is_ok(),
                "storage queue must be empty"
            );
            let UsbReply::Loaded(loaded) = USB_REPLY.try_receive().checked()? else {
                return Err("missing loaded".into());
            };
            check_eq!(loaded.prefix(3), Err(UiError::Corrupt));
            check_eq!(loaded.bytes.as_ptr(), address);
            endpoint_ready.set(true);
            check_eq!(response.as_mut().poll(&mut cx), Poll::Ready(Ok(Err(()))));
        }
        check_eq!(
            owned.checked()?.0,
            snapshot,
            "endpoint failure preserves the directory lease and contents"
        );
        Ok(())
    }

    /// Counts real reply-queue wakeups without executing or cancelling the exchange.
    #[derive(Default)]
    struct WakeCount(
        /// Number of wake requests observed by this test, incremented atomically.
        AtomicUsize,
    );
    impl Wake for WakeCount {
        /// Records a wake request; the test explicitly polls the retained owner afterward.
        ///
        /// # Panics
        /// Detects a wrapped notification count.
        fn wake(self: Arc<Self>) {
            assert_ne!(self.0.fetch_add(1, Ordering::SeqCst), usize::MAX, "wake count wrapped");
        }
    }

    /// Construction is lazy, a returned reply wakes the waiter, and the same lease can be reused.
    ///
    /// # Errors
    /// Reports premature ownership transfer, missed wakeup or a changed directory address.
    #[test]
    fn directory_exchange_is_lazy_woken_and_reusable() -> Result<(), String> {
        let _owner = OWNER.lock().checked()?;
        let mut owned = Some(Box::leak(Box::new(Directory([Err(UiError::Storage); 4]))));
        let address = owned.as_deref().checked()?.0.as_ptr();
        let wake = Arc::new(WakeCount::default());
        let waker = Waker::from(Arc::clone(&wake));
        let mut cx = Context::from_waker(&waker);
        for value in [Err(UiError::Unsupported), Ok(None)] {
            {
                let mut request = pin!(usb_storage::list(&mut owned));
                check!(
                    USB_REQUEST.try_receive().is_err(),
                    "unpolled future must not transfer ownership"
                );
                check!(request.as_mut().poll(&mut cx).is_pending());
                let UsbRequest::List(slots) = USB_REQUEST.try_receive().checked()? else {
                    return Err("missing list".into());
                };
                check_eq!(slots.0.as_ptr(), address);
                slots.0.fill(value);
                let before = wake.0.load(Ordering::SeqCst);
                check!(
                    USB_REPLY.try_send(UsbReply::Listed(slots)).is_ok(),
                    "storage queue must be empty"
                );
                check!(wake.0.load(Ordering::SeqCst) > before);
                check!(request.as_mut().poll(&mut cx).is_ready());
            }
            check_eq!(owned.as_deref().checked()?.0, [value; 4]);
        }
        Ok(())
    }

    /// A later failure, wrong slot or overlong envelope must not expose stale bytes.
    ///
    /// # Errors
    /// Returns an error for invalid length or slot admission, stale payload reuse or changed reply size.
    #[test]
    fn usb_read_result_is_bound_to_the_returned_lease_and_slot() -> Result<(), String> {
        let mut lease = usb_storage::Payload::new();
        check_eq!(lease.prefix(0), Err(UiError::Storage));
        check_eq!(size_of::<UsbReply>(), size_of::<usize>() * 2);
        lease.bytes.fill(0x5A);
        let meta = journal::StoredCapture {
            slot: 2,
            copy: 0,
            generation: 1,
            length: 3,
            payload_crc: journal::crc32(&[0x5A; 3]),
        };
        lease.result = Ok(meta);
        check_eq!(lease.prefix(2), Ok((meta, &[0x5A; 3][..])));
        check_eq!(lease.prefix(1), Err(UiError::Corrupt));
        for rejected in [
            journal::StoredCapture { length: 0, ..meta },
            journal::StoredCapture { length: 8193, ..meta },
            journal::StoredCapture {
                length: u32::MAX,
                ..meta
            },
            journal::StoredCapture { generation: 0, ..meta },
            journal::StoredCapture { slot: 4, ..meta },
        ] {
            lease.result = Ok(rejected);
            check_eq!(lease.prefix(rejected.slot), Err(UiError::Corrupt));
        }
        lease.result = Err(UiError::Busy);
        check_eq!(lease.prefix(2), Err(UiError::Busy));
        Ok(())
    }
}
