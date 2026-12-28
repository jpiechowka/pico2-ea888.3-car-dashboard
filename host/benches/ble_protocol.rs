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
#![deny(unsafe_code)]
//! Host CPU costs only; no BLE scheduling, CAN, ECU or display timing.
#[path = "registration/batch.rs"]
pub mod batch;
#[path = "registration/cases.rs"]
pub mod registration;
use core::hint::black_box;
use core::time::Duration;

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use dashboard_core::ble::link::LinkSnapshot;
use dashboard_core::ble::poll::{Cadence, Scheduler};
use dashboard_core::ble::session::{Command, Completion, INITIALIZATION, Mode, QualifiedRead, Session};

use self::registration::{Series, measured};
use crate::batch::batched;
use crate::registration::{Fixture as _, compare};

/// Returns a fully initialized synthetic-peer session at epoch one and its last notification sequence.
/// Feeds fixed OK prompts for every initialization command at 0 ms; reports any rejected transition.
///
/// # Errors
/// Reports rejected commands or a missing completion after an initialization prompt.
fn initialized() -> Result<(Session, u64), String> {
    let mut session = Session::new(Mode::SyntheticPeer);
    session.connect(1, 0).checked()?;
    let mut sequence = 0_u64;
    for init in INITIALIZATION {
        let tx = session.begin(Command::Initialize(init), 0, 500).checked()?;
        session.sent(tx.token, 0).checked()?;
        sequence = sequence.strict_add(1);
        let done = session.notify(1, sequence, b"OK\r>", 0).checked()?.checked()?;
        compare(&(done.token), &(tx.token), "matched initialization ticket")?;
        compare(
            &(done.command),
            &(Command::Initialize(init)),
            "matched initialization command",
        )?;
    }
    Ok((session, sequence))
}

/// Registers chunked coolant decoding and four-channel scheduling CPU workloads with Criterion `suite`.
/// Prints host type sizes; synthetic replies have no wire delay and fixture reports failures at setup.
fn transactions(suite: &mut Criterion) {
    println!(
        "Host layouts: Session={} Completion={} Scheduler<8>={} LinkSnapshot={}",
        size_of::<Session>(),
        size_of::<Completion>(),
        size_of::<Scheduler<8>>(),
        size_of::<LinkSnapshot>()
    );
    let mut owner = suite.benchmark_group("ble_protocol");
    let mut group = Series::new(Some(&mut owner));
    group.configure(|settings| settings.sample_size(30));
    group.configure(|settings| settings.warm_up_time(Duration::from_secs(1)));
    group.configure(|settings| settings.measurement_time(Duration::from_secs(2)));
    let reply = b"7E8 8 03 41 05 82 00 00 00 00\r>";
    for chunk_size in [reply.len(), 1] {
        group.bench_function(format!("coolant_chunks_{chunk_size}"), |bencher| {
            bencher.iter_batched(
                || batched(initialized),
                |prepared| {
                    batched(|| {
                        let (mut session, mut sequence) = prepared.checked()?;
                        let read = QualifiedRead::synthetic_obd(black_box(5)).checked()?;
                        let tx = session.begin(Command::Read(read), 1, 500).checked()?;
                        session.sent(tx.token, 2).checked()?;
                        let mut completed = 0_usize;
                        for chunk in black_box(reply).chunks(chunk_size) {
                            sequence = sequence.strict_add(1);
                            completed = completed.strict_add(usize::from(
                                black_box(session.notify(1, sequence, chunk, 10).checked()?).is_some(),
                            ));
                        }
                        Ok((completed, black_box(session)))
                    })
                },
                BatchSize::SmallInput,
            );
        });
    }
    group.bench_function("four_channel_completion", |bencher| {
        bencher.iter(|| {
            measured(|| {
                let mut scheduler = Scheduler::new(
                    1,
                    [Cadence {
                        period_ms: 1000,
                        deadline_ms: 500,
                    }; 4],
                    5,
                    0,
                )
                .checked()?;
                for now in [0, 50, 100, 150] {
                    let ticket = scheduler.next(black_box(now)).checked()?.checked()?;
                    scheduler.complete(ticket, now.strict_add(40), true).checked()?;
                }
                Ok((black_box(scheduler.latency()), black_box(scheduler)))
            });
        });
    });
    drop(group);
    owner.finish();
}

criterion_group!(benches, transactions);
criterion_main!(benches);
