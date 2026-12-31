//! Independent compiler diagnostics and source-policy controls. No target execution.
use alloc::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::Path;

use dashboard_provenance::verify_tree;
use serde_json::{Value, json};
use tempfile::tempdir;

use super::{cargo, clocks, logging, uart};
use crate::checks::{Checked as _, check, check_eq};
use crate::sha;

/// Build a Cargo message with the supplied `text`, separate Rust `code` and optional `rendered` text.
/// Return its JSON representation.
fn diagnostic(
    text: &str,
    code: Option<&str>,
    rendered: Option<&str>,
) -> String {
    json!({"reason":"compiler-message","message":{"level":"error","message":text,"code":code.map(|key|json!({"code":key})),"rendered":rendered}}).to_string()
}

/// Check non-JSON tool lines, structured compiler errors and rendered fallback.
///
/// # Errors
/// Return an unexpected code, missing message or accepted malformed input.
#[test]
fn compiler_diagnostics() -> Result<(), String> {
    let message = diagnostic("borrow failed", Some("E0597"), None);
    let errors = cargo::errors(format!("tool text\n{message}").as_bytes())?;
    check_eq!(errors.len(), 1_usize);
    let error = errors.first().checked()?;
    check_eq!(error.code.as_deref(), Some("E0597"));
    check_eq!(error.message, "borrow failed");
    check_eq!(error.rendered, "borrow failed");
    check!(cargo::errors(br#"{"reason":"build-finished","success":true}"#)?.is_empty());
    for corrupt in [
        "{",
        r#"{"reason":"compiler-message","message":null}"#,
        r#"{"reason":null}"#,
        r#"{"reason":"bad","reason":"build-finished"}"#,
        r#"{"reason":"compiler-message","message":{"level":"error","message":"bad","code":7}}"#,
        r#"{"reason":"compiler-message","message":{"level":"error","message":"bad","rendered":false}}"#,
    ] {
        check!(cargo::errors(corrupt.as_bytes()).is_err());
    }
    Ok(())
}

/// Require exactly the reviewed security guard and a failing compiler status.
///
/// # Errors
/// Return an accepted unrelated failure or rejected intended failure.
#[test]
fn security_diagnostic() -> Result<(), String> {
    let intended = diagnostic(
        "discovery-no-security forbids the security feature; build the BLE probe separately from pairing-enabled \
         firmware",
        None,
        None,
    );
    let unrelated = diagnostic("unresolved import", None, None);
    cargo::rejection(101, intended.as_bytes())?;
    check!(cargo::rejection(0, intended.as_bytes()).is_err());
    check!(cargo::rejection(101, b"").is_err());
    check!(cargo::rejection(101, unrelated.as_bytes()).is_err());
    check!(cargo::rejection(101, format!("{intended}\n{unrelated}").as_bytes()).is_err());
    Ok(())
}

/// Confirm all eight UART templates and the exact code-set controls.
///
/// Return any unexpected compiler decision.
///
/// # Errors
/// Reject leaked substitutions and missed changes to ownership or exit status.
#[test]
fn uart_controls() -> Result<(), String> {
    check_eq!(uart::CASES.len(), 8_usize);
    let direct = uart::source("static_control")?;
    check!(direct.contains("BufferedUart::new"));
    for (case, expected) in uart::CASES {
        let text = uart::source(case)?;
        check!(!text.contains('@'));
        check!(text.contains("drop(port)"));
        if let Some(code) = expected {
            let error = diagnostic("rejected", Some(code), Some("compiler output"));
            let observed = cargo::errors(error.as_bytes())?;
            check!(uart::matches(false, &observed, expected));
            check!(!uart::matches(true, &observed, expected));
            check!(!uart::matches(false, &[], expected));
            let mixed = format!("{error}\n{}", diagnostic("unknown", None, None));
            check!(!uart::matches(false, &cargo::errors(mixed.as_bytes())?, expected));
        } else {
            check!(uart::matches(true, &[], None));
            check!(!uart::matches(false, &[], None));
        }
    }
    check!(uart::source("local_rx_storage")?.contains("let rx = &mut ring"));
    check!(uart::source("local_tx_storage")?.contains("let tx = &mut ring"));
    check!(uart::source("reborrowed_uart")?.contains("owner.reborrow()"));
    check!(uart::source("static_conversion")?.contains("Uart<'static, Blocking>"));
    check!(uart::source("borrowed_conversion")?.contains("Uart<'_, Blocking>"));
    check!(uart::source("unknown").is_err());
    Ok(())
}

/// The profile inventory must include exactly eight unique feature strings and string aliases.
///
/// # Errors
/// Return a missing positive feature or accepted malformed catalogue.
#[test]
fn profile_inventory() -> Result<(), String> {
    let rows: Vec<_> = (0..8_u32)
        .map(|index| json!({"profile":{"feature":format!("cpu{index}"),"aliases":[format!("pico2-{index}")]}}))
        .collect();
    let correct = json!({"profiles":rows});
    let result = clocks::profiles(&serde_json::to_vec(&correct).checked()?)?;
    for (index, entry) in result.iter().enumerate() {
        check_eq!(entry.feature, format!("cpu{index}"));
    }
    for broken in [
        Value::Null,
        json!([]),
        json!({}),
        json!({"profiles":[]}),
        json!({"profiles":rows.get(..7).checked()?}),
    ] {
        check!(clocks::profiles(&serde_json::to_vec(&broken).checked()?).is_err());
    }
    for bad in [
        rows.first().checked()?.clone(),
        json!({"profile":{"feature":true,"aliases":[]}}),
        json!({"profile":{"feature":"cpu7","aliases":null}}),
        json!({"profile":{"feature":"a,b","aliases":[]}}),
    ] {
        let mut malformed = correct.clone();
        *malformed.pointer_mut("/profiles/7").checked()? = bad;
        check!(clocks::profiles(&serde_json::to_vec(&malformed).checked()?).is_err());
    }
    check!(clocks::profiles(&vec![b' '; 64 * 1024 + 1]).is_err());
    Ok(())
}

/// Inspect child environment overrides without changing the parent environment.
/// An invalid selection unexpectedly compiling must never count as a rejection.
///
/// # Errors
/// Return any stale variable, unexpected command or invalid acceptance.
#[test]
fn profile_compiler_inputs() -> Result<(), String> {
    check_eq!(clocks::SECONDS, 600_u64);
    for values in [None, Some(clocks::CUSTOM)] {
        let command = clocks::command(Path::new("firmware"), "demo", values);
        check!(
            command
                .get_args()
                .eq(["check", "--locked", "-p", "dashboard-pico2", "--features", "demo"])
        );
        let env = command.get_envs().collect::<BTreeMap<_, _>>();
        for (index, key) in clocks::KEYS.into_iter().enumerate() {
            let expected = values.as_ref().and_then(|list| list.get(index)).map(OsStr::new);
            check_eq!(env.get(OsStr::new(key)).copied(), Some(expected));
        }
    }
    clocks::accepted(true, b"", None)?;
    clocks::accepted(false, b"compile failed as expected", Some("failed as expected"))?;
    check!(clocks::accepted(true, b"failed as expected", Some("failed as expected")).is_err());
    check!(clocks::accepted(false, b"unrelated failure", Some("failed as expected")).is_err());
    check!(clocks::accepted(false, b"", None).is_err());
    Ok(())
}

/// Validate a minimal reviewed Cargo `graph` through the same metadata parser.
///
/// Return the graph validation result.
///
/// # Errors
/// Propagate serialization, graph or policy errors.
fn graph_check(graph: &Value) -> Result<(), String> { logging::metadata(&serde_json::to_vec(graph).checked()?) }

/// Confirm the exact implementation and effective features, rejecting malformed resolution.
///
/// Return any metadata contract mismatch.
///
/// # Errors
/// Report unexpected acceptance of any graph mutation.
#[test]
fn logging_graph() -> Result<(), String> {
    let graph = json!({"packages":[{"id":"rtt","name":"defmt-rtt","version":"1.3.1"}],"resolve":{"nodes":[{"id":"rtt","features":["disable-blocking-mode"]}]}});
    graph_check(&graph)?;
    for (path, value) in [
        ("/packages/0/version", json!("1.3.0")),
        ("/packages/0/version", json!("1.3.2")),
        ("/packages/0/version", json!(1_u32)),
        ("/resolve/nodes/0/features", json!([])),
        (
            "/resolve/nodes/0/features",
            json!(["disable-blocking-mode", "drop-on-contention"]),
        ),
        ("/resolve/nodes/0/id", json!("unknown")),
        ("/resolve/nodes", json!([])),
        ("/resolve", Value::Null),
    ] {
        let mut changed = graph.clone();
        *changed.pointer_mut(path).checked()? = value;
        check!(graph_check(&changed).is_err());
    }
    for path in ["/packages", "/resolve/nodes"] {
        let mut duplicate = graph.clone();
        let list = duplicate.pointer_mut(path).checked()?.as_array_mut().checked()?;
        list.push(list.first().checked()?.clone());
        check!(graph_check(&duplicate).is_err());
    }
    for invalid in [Value::Null, json!([]), json!({})] {
        check!(graph_check(&invalid).is_err());
    }
    Ok(())
}

/// Exercise disallowed imports and direct calls in every source root, including the portable crates.
///
/// # Errors
/// Return missed policy violations and any fixture I/O failure.
#[test]
fn logging_scan() -> Result<(), String> {
    let invalid = include_str!("blocked-logs.txt");
    for line in invalid.lines() {
        check!(logging::inspect(line).is_err());
    }
    let legal = r#"defmt::warn!("fault"); display.flush(); uart.flush();"#;
    logging::inspect(legal)?;
    for valid in [
        "/// Only a verified owner may use the records.\n/// [defmt macro](https://example.org)\nfn layout() { f(); }",
        r#"let s = "use defmt as logger; defmt::flush()";"#,
        "/* outer /* use defmt::*; */ defmt::flush(); */ defmt::info!(\"ready\");",
        "use core::fmt; defmt::warn!(\"use\");",
        "fn r#use() { defmt::info!(\"ready\"); }",
        "fn work() -> impl Trait + use<T> { defmt::info!(\"ready\"); f() }",
    ] {
        logging::inspect(valid)?;
    }
    for (invalid_source, expected) in [
        ("r#defmt /* x */ :: r#flush();", "blocking RTT flush"),
        ("defmt::// cross-line\nflush();", "blocking RTT flush"),
        ("macro_rules! x { () => { defmt::flush() } }", "blocking RTT flush"),
        (
            "#[cfg(any())] use /* ; */ {foo, ::defmt as hidden};",
            "expected explicit defmt macro paths",
        ),
        ("extern /* x */ crate r#defmt as logger;", "defmt crate alias"),
        ("use r#defmt as r#use;", "expected explicit defmt macro paths"),
    ] {
        check_eq!(logging::inspect(invalid_source).err().checked()?, expected);
    }
    check!(logging::inspect("/* unterminated").is_err());
    let dir = tempdir().checked()?;
    let root = dir.path();
    let subtrees = [
        "firmware/pico2/src/main.rs",
        "firmware/ble-probe/src/tasks.rs",
        "crates/dashboard-core/src/logging.rs",
    ];
    for path in subtrees {
        let file = root.join(path);
        fs::create_dir_all(file.parent().checked()?).checked()?;
        fs::write(file, legal).checked()?;
    }
    fs::write(root.join("crates/dashboard-core/Cargo.toml"), b"[package]").checked()?;
    check_eq!(logging::sources(root)?, 3_usize);
    for path in subtrees {
        let file = root.join(path);
        fs::write(&file, invalid).checked()?;
        check!(logging::sources(root).is_err());
        fs::write(file, legal).checked()?;
    }
    dir.close().checked()
}

/// Preserve the old radio wrapper's exact tree contract, including nested target directories.
///
/// # Errors
/// Return an accepted unreviewed tree, missed byte change or fixture I/O error.
#[test]
fn provenance_tree() -> Result<(), String> {
    let dir = tempdir().checked()?;
    let root = dir.path();
    let source = root.join("src/lib.rs");
    fs::create_dir_all(root.join("src")).checked()?;
    fs::create_dir_all(root.join("target")).checked()?;
    fs::write(root.join("target/build-output"), b"generated").checked()?;
    fs::write(&source, b"patched\n").checked()?;
    let receipt = json!({"original":{"src/lib.rs":sha(b"original\n")},"modified":{"src/lib.rs":sha(b"patched\n")}});
    let bytes = serde_json::to_vec(&receipt).checked()?;
    verify_tree(root, &bytes, true)?;
    for change in [b"patched\r\n".as_slice(), b"changed"] {
        fs::write(&source, change).checked()?;
        check!(verify_tree(root, &bytes, true).is_err());
    }
    fs::write(&source, b"patched\n").checked()?;
    fs::create_dir_all(root.join("src/target")).checked()?;
    fs::write(root.join("src/target/extra.rs"), b"unexpected").checked()?;
    check!(verify_tree(root, &bytes, true).is_err());
    let empty = tempdir().checked()?;
    check!(verify_tree(empty.path(), &bytes, true).is_err());
    for name in ["../outside", "/absolute", "a\\b", "a/../b", "a//b", "C:/outside", "."] {
        let invalid = json!({"original":{(name):"0".repeat(64)},"modified":{}});
        check!(verify_tree(empty.path(), &serde_json::to_vec(&invalid).checked()?, true).is_err());
    }
    for manifest in [
        json!({}),
        json!({"a":"0".repeat(63)}),
        json!({"a":"g".repeat(64)}),
        json!({"a":null}),
    ] {
        let invalid = json!({"original":manifest,"modified":{}});
        check!(verify_tree(empty.path(), &serde_json::to_vec(&invalid).checked()?, true).is_err());
    }
    empty.close().checked()?;
    dir.close().checked()
}

/// A tool that cannot start must not count as a successful negative control.
/// Invalid security feature targets and trailing arguments must stop before launch.
///
/// # Errors
/// Return acceptance of a broken CLI, missing checkout or child setup failure.
#[test]
fn unavailable_contract_inputs() -> Result<(), String> {
    let dir = tempdir().checked()?;
    let absent = dir.path().join("unavailable");
    check!(cargo::probe(&absent, super::ARM).is_err());
    check!(clocks::check(&absent, true).is_err());
    check!(logging::check(&absent).is_err());
    check!(!absent.exists());
    for parts in [
        &["probe-security", "--target", "../other"][..],
        &["clock-aliases", "extra"],
        &["probe-security", "--target"],
        &["unrecognized"],
    ] {
        let args = parts.iter().map(OsString::from).collect::<Vec<_>>();
        check_eq!(super::run(&args).err().checked()?, super::USAGE);
    }
    dir.close().checked()
}
