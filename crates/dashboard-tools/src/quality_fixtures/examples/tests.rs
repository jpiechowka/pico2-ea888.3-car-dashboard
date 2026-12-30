//! Ownership, visibility, diagnostic and evidence regressions for the documentation verifier.
use core::slice;
mod runtime;

use serde_json::{Value, json};

use super::{BTreeSet, Block, Contract, Doctest, PIN, blocks, discovery, inspect, linked_test, receipts, reconcile};
use crate::checks::{Checked as _, check, check_eq};

/// Return a public function fixture with `name` and real source coordinates.
fn function(name: &str) -> Contract {
    Contract {
        name: name.into(),
        kind: "function".into(),
        location: "src/lib.rs:10".into(),
        docs: "Observe a value.".into(),
        public: true,
        ..Contract::default()
    }
}

/// Return a displayed Rust example from `source`.
fn example(source: &str) -> Block {
    Block {
        source: source.into(),
        info: "rust".into(),
        line: 4,
        example: true,
    }
}

/// Return a discovered test with `name` and compiler input `source`.
fn case(
    name: &str,
    source: &str,
) -> Doctest {
    Doctest {
        name: name.into(),
        code: source.into(),
        info: "rust".into(),
        ..Doctest::default()
    }
}

/// Validate `good` and `bad` examples against the same `item`, returning success only for expected outcomes.
///
/// # Errors
/// Return the source of the first observation mismatch or scanner error.
fn observations(
    item: &Contract,
    good: &[&str],
    bad: &[&str],
) -> Result<(), String> {
    for (snippets, valid) in [(good, true), (bad, false)] {
        for &snippet in snippets {
            let findings = inspect(item, &example(snippet), "demo", false)?;
            check_eq!(findings.is_empty(), valid, "source {snippet}, findings {findings:?}");
        }
    }
    Ok(())
}

/// Require both the attempted impl and restrictive declaration, specific to the provider contract.
///
/// # Errors
/// Return unexpected acceptance or rejection of provider diagnostics.
#[test]
fn unnumbered_provider_requires_both_sites() -> Result<(), String> {
    let message = json!({
        "level":"error","message":"trait cannot be implemented outside `dashboard_core`",
        "spans":[{"is_primary":true,"text":[{"text":"impl ConfigurationHandle for Switching {"}]}],
        "children":[{"level":"note","message":"trait restricted here",
        "spans":[{"is_primary":true,"text":[{"text":"pub impl(self) trait ConfigurationHandle {"}]}]}]
    });
    let error = message.to_string();
    let mut missing = message;
    *missing.pointer_mut("/children/0/spans/0/text").checked()? = json!([]);
    for owner in ["acquisition", "measurements"] {
        let name = format!("src/acquisition.rs - {owner}::AcquisitionOwner (line 12)");
        let body = "use dashboard_core::acquisition::ConfigurationHandle;\nimpl ConfigurationHandle for Switching {\n}";
        let provider = Doctest {
            info: "compile_fail".into(),
            negative: true,
            ..case(&name, body)
        };
        discovery::negative(&provider, &error)?;
        for invalid in [
            missing.to_string(),
            error.replace("Switching", "Other"),
            error.replace("impl(self)", "impl(crate)"),
            error.replace("trait restricted here", "other note"),
            error.replace("dashboard_core", "elsewhere"),
            error.replace("true", "false"),
            format!("{error}\n{error}"),
            String::new(),
        ] {
            check!(
                discovery::negative(&provider, &invalid)
                    .err()
                    .checked()?
                    .contains("expected")
            );
        }
        let prefix = format!("{owner}::");
        for (wrong_name, wrong_code) in [
            (name.replace("Owner", "State"), body.to_owned()),
            (name.replace("acquisition.rs", "measurements.rs"), body.to_owned()),
            (name.replace(&prefix, "other::"), body.to_owned()),
            (name.replace(&prefix, &format!("{owner}::child::")), body.to_owned()),
            (name.clone(), body.replace("acquisition::", "measurements::")),
            (name.clone(), body.replace("Switching", "Other")),
        ] {
            let wrong = Doctest {
                name: wrong_name,
                code: wrong_code,
                ..provider.clone()
            };
            check!(!discovery::provider(&wrong.name, &wrong.code)?);
            check!(
                discovery::negative(&wrong, &error)
                    .err()
                    .checked()?
                    .contains("unexpected")
            );
        }
    }
    Ok(())
}

/// Return success only for observed calls on the documented receiver, including hidden type annotations.
///
/// # Errors
/// Return lexical or receiver-provenance mismatches.
#[test]
fn receiver_ownership() -> Result<(), String> {
    let item = Contract {
        owner: vec!["Sensor".into()],
        ..function("get")
    };
    observations(
        &item,
        &[
            "assert_eq!(demo::Sensor::get(), 4);",
            "assert_eq!(demo::Sensor(4).get(), 4);",
            "assert_eq!(demo::Sensor::Active.get(), 4);",
            "let sensor = demo::Sensor::new(); assert_eq!(sensor.get(), 4);",
            "# let sensor: demo::Sensor = demo::new();\nassert_eq!(sensor.get(), 4);",
        ],
        &[
            "use demo::Other; assert_eq!(Other::default().get(),42);",
            "use demo::Sensor; assert_eq!(demo::Other::get(), 4);",
            "let sensor = demo::Sensor::new(); assert_eq!(demo::Other::new().get(),4);",
            "let mut source = demo::Sensor::new(); source = demo::Other::new(); assert_eq!(source.get(),4);",
        ],
    )
}

/// Reject overwritten observations and tautologies while accepting a fresh assignment from the API.
///
/// # Errors
/// Return lexical or observation failures.
#[test]
fn reassignments_and_constants() -> Result<(), String> {
    observations(
        &function("count"),
        &[
            "let mut total = 0; total = demo::count(); assert_eq!(total,4);",
            "# let mut configured = false;\n# configured = true;\nassert_eq!(demo::count(), 4);",
        ],
        &[
            "let mut total = demo::count(); total = 4; assert_eq!(total,4);",
            "let mut total = demo::count();\n# total = 4;\nassert_eq!(total,4);",
            "let total = demo::count();\n# let total = 4;\nassert_eq!(total,4);",
            "let mut total = demo::count(); total += 4; assert_eq!(total,4);",
            "assert!(demo::count() == 4 || true);",
            "assert!(true || demo::count() == 4);",
            "assert_eq!(demo::count() == 4 || true, true);",
            "let total = demo::count(); assert_eq!(total+0,total);",
            "let total = demo::count(); assert!((total) == total);",
            "let total = demo::count(); assert!(total <= total);",
        ],
    )
}

/// Require the defining module for repeated methods and reject earlier or foreign definitions.
///
/// # Errors
/// Return failed source or namespace checks.
#[test]
fn definition_coordinates() -> Result<(), String> {
    let item = Contract {
        owner: vec!["Sensor".into()],
        module: Some(vec!["data".into()]),
        location: "src/lib.rs:25".into(),
        ..function("new")
    };
    for (path, valid) in [
        ("data::Sensor::new", true),
        ("other::Sensor::new", false),
        ("Sensor::new", false),
    ] {
        let test = case(&format!("src/lib.rs - {path} (line 20)"), "code");
        check_eq!(discovery::owns(&item, &test, "demo")?, valid);
    }
    let size = Contract {
        location: "src/frame.rs:24".into(),
        ..function("size")
    };
    for (source, valid) in [
        ("src/other.rs - size (line 9)", false),
        ("src/frame.rs - size (line 25)", false),
        ("src/frame.rs - other::size (line 9)", false),
        ("src/frame.rs - size (line 0)", false),
        (r"src\frame.rs - size (line 15)", true),
    ] {
        check_eq!(discovery::owns(&size, &case(source, "code"), "demo")?, valid);
    }
    Ok(())
}

/// Verify generic method ownership and the observed public alias independent of expansion paths.
///
/// # Errors
/// Return incorrect ownership or alias resolution.
#[test]
fn generic_owner_and_export() -> Result<(), String> {
    let item = Contract {
        owner: vec!["Input".into(), "Frame".into()],
        ..function("new")
    };
    let body = "assert_eq!(demo::Frame::new(1).0, 1);";
    check!(discovery::owns(
        &item,
        &case("src/lib.rs - parts::Input<T>::new (line 4)", body),
        "demo"
    )?);
    check!(!discovery::owns(
        &item,
        &case("src/lib.rs - parts::Counter::new (line 4)", body),
        "demo"
    )?);
    observations(&item, &[body], &[&body.replace("Frame", "Counter")])
}

/// Keep hidden setup private and accept an explicit type annotation as API evidence.
///
/// # Errors
/// Return de-hiding, escaping or observation mismatches.
#[test]
fn hidden_setup_and_typed_binding() -> Result<(), String> {
    let block = example("# use demo::Widget;\n#\n    # let x = 1;\n##[derive(Debug)]\nstruct Visible;");
    check_eq!(
        block.compiled(),
        "use demo::Widget;\n\nlet x = 1;\n#[derive(Debug)]\nstruct Visible;"
    );
    check_eq!(block.displayed(), "#[derive(Debug)]\nstruct Visible;");
    let item = Contract {
        kind: "struct".into(),
        ..function("Sample")
    };
    observations(
        &item,
        &["let sample: demo::Sample = demo::next();\nassert_eq!(sample.size(), 3);"],
        &[],
    )
}

/// Reject hidden, shadowed, quoted, disabled, unrelated and self-equal assertions.
///
/// # Errors
/// Return lexical or assertion validity failures.
#[test]
fn visible_calls_and_assertions() -> Result<(), String> {
    observations(
        &function("count"),
        &[
            "assert_eq!(demo::count(), 3);",
            "# use demo::count;\nlet total = count();\nassert_eq!(total, 3);",
        ],
        &[
            "// demo::count()\nassert_eq!(1 + 1, 2);",
            r##"let _ = r#"assert_eq!(demo::count(), 3);"#;"##,
            "/* /* nested */ assert!(demo::count() == 3); */",
            "let total = demo::count();\n# assert_eq!(total, 3);",
            "let total = demo::count();\nassert_eq!(total, total);",
            "let total = demo::count();\nassert!(true);",
            "let total = demo::count();\nassert_eq!(other(), 3);",
            "let total = demo::count();\nassert!(total == total);",
            "assert_eq!(demo::count(), demo::count());",
            "let total = demo::count();\nlet total = 3;\nassert_eq!(total, 3);",
            "use demo::other;\nfn count() -> i32 { 3 }\nassert_eq!(count(), 3);",
            "# #[cfg(any())]\nassert_eq!(demo::count(), 3);",
            "if false { assert_eq!(demo::count(), 3); }",
            "macro_rules! assert_eq { ($a:expr, $b:expr) => {} }\nassert_eq!(demo::count(), 3);",
            "# if false {\nassert_eq!(demo::count(), 3);\n# }",
        ],
    )
}

/// Require tested Rust under the right heading, rejecting deceptive non-Rust fences.
///
/// # Errors
/// Return parsing, source visibility or heading mismatches.
#[test]
fn tested_fences() -> Result<(), String> {
    let docs = "Description.\n\n# Examples\n\n~~~rust\n# let x = 1;\nassert_eq!(demo::f(x), 2);\n~~~";
    let examples = blocks(docs, false)?;
    check_eq!(examples.len(), 1);
    let sample = examples.first().checked()?;
    check!(sample.example);
    check_eq!(sample.displayed(), "assert_eq!(demo::f(x), 2);");
    for heading in ["# Details", "# Examples\n# Errors"] {
        check!(
            !blocks(&docs.replace("# Examples", heading), false)?
                .first()
                .checked()?
                .example
        );
    }
    check!(blocks(&docs.replace("~~~rust", "~~~text"), false).is_err_and(|error| error.contains("non-Rust")));
    Ok(())
}

/// Match only the exact owner and hidden code extracted from the rendered example.
///
/// # Errors
/// Return parsing or discovery mismatches.
#[test]
fn exact_owner_and_hidden_code() -> Result<(), String> {
    let item = Contract {
        docs: "Read the count.\n\n# Examples\n\n~~~rust\n# use demo::count;\nassert_eq!(count(), 3);\n~~~".into(),
        ..function("count")
    };
    let body = "use demo::count;\nassert_eq!(count(), 3);";
    for (owner, source, valid) in [
        ("count", body.into(), true),
        ("other", body.into(), false),
        ("count", body.replace("demo", "other"), false),
        ("count", body.replace('3', "2"), false),
    ] {
        let test = case(&format!("src/lib.rs - {owner} (line 4)"), &source);
        let inventory = reconcile(slice::from_ref(&item), &[test], "demo", &[])?;
        check_eq!(inventory.errors.is_empty(), valid, "{:?}", inventory.errors);
        check_eq!(!inventory.matched.is_empty(), valid);
    }
    Ok(())
}

/// Require a working case in addition to negative examples and an observed boundary for fallible calls.
///
/// # Errors
/// Return missing coverage or false credit.
#[test]
fn failure_and_positive_observations() -> Result<(), String> {
    let item = Contract {
        docs: "Read a count.\n\n# Examples\n\n~~~compile_fail,E0308\ndemo::count(1);\n~~~".into(),
        ..function("count")
    };
    let test = Doctest {
        info: "compile_fail,E0308".into(),
        negative: true,
        compile_only: true,
        ..case("src/lib.rs - count (line 3)", "demo::count(1);")
    };
    let receipt = reconcile(&[item], &[test], "demo", &[])?;
    check!(receipt.errors.join("\n").contains("missing working # Examples"));
    for (boundary, valid) in [("", false), ("\nassert_eq!(demo::read(0), None);", true)] {
        let source = format!("assert_eq!(demo::read(1), Some(1));{boundary}");
        let fallible = Contract {
            docs: format!("Read a length.\n\n# Examples\n\n~~~rust\n{source}\n~~~"),
            fallible: "Option".into(),
            ..function("read")
        };
        let sample = case("src/lib.rs - read (line 3)", &source);
        check_eq!(reconcile(&[fallible], &[sample], "demo", &[])?.errors.is_empty(), valid);
    }
    Ok(())
}

/// Return a copy of `record` with one evidence `key` replaced with `value`.
///
/// # Errors
/// Reject non-object fixture input.
fn altered(
    record: &Value,
    key: &str,
    value: Value,
) -> Result<Value, String> {
    let mut next = record.clone();
    next.as_object_mut().checked()?.extend([(key.to_owned(), value)]);
    Ok(next)
}

/// Require matching selector, APIs, owner and module names, assertions and execution modes.
///
/// # Errors
/// Return any false coverage loss or unreported regression.
#[test]
fn baseline_binds_runtime_and_identity() -> Result<(), String> {
    let item = json!({"kind":"function","name":"length","location":"src/lib.rs:22","public":true,"aliases":["frame_len"],"linked_test":null});
    let test = json!({"name":"src/lib.rs - length (line 9)","result":"executed","clippy":true,"assertions":2_i32});
    let baseline = json!({"configuration":["--package","docprobe","--lib"],"pin":PIN,"features":[],"edition":"2024","errors":[],"items":[item],"tests":[test]});
    let moved = altered(
        &baseline,
        "items",
        json!([altered(&item, "location", json!("src/lib.rs:24"))?]),
    )?;
    let changed = altered(
        &moved,
        "tests",
        json!([altered(&test, "name", json!("src/lib.rs - length (line 11)"))?]),
    )?;
    check!(receipts::compare(&baseline, &changed)?.is_empty());
    for (target, entry) in [
        ("tests", altered(&test, "result", json!("compiled"))?),
        ("tests", altered(&test, "assertions", json!(1_i32))?),
        ("tests", altered(&test, "name", json!("src/lib.rs - count (line 9)"))?),
        ("items", altered(&item, "aliases", json!([]))?),
        ("items", altered(&item, "module", json!(["other"]))?),
        ("items", altered(&item, "owner", json!(["DifferentType"]))?),
    ] {
        let mutation = altered(&baseline, target, json!([entry]))?;
        check!(!receipts::compare(&baseline, &mutation)?.is_empty());
    }
    check!(
        receipts::compare(&baseline, &altered(&changed, "features", json!(["extra"]))?)
            .err()
            .checked()?
            .contains("features mismatch")
    );
    check!(
        receipts::compare(&altered(&baseline, "errors", json!(["failed"]))?, &changed)
            .err()
            .checked()?
            .contains("successful pinned report")
    );
    Ok(())
}

/// Refuse duplicate, missing, ignored, unstarted, filtered or wrong-name test results.
///
/// # Errors
/// Return any unexpected suite outcome.
#[test]
fn exact_execution_receipts() -> Result<(), String> {
    let start = json!({"type":"suite","event":"started","test_count":1_i32});
    let running = json!({"type":"test","event":"started","name":"a"});
    let done = json!({"type":"test","event":"ok","name":"a"});
    let end = json!({"type":"suite","event":"ok","passed":1_i32,"failed":0_i32,"ignored":0_i32,"filtered_out":0_i32,"measured":0_i32});
    let expected = ["a".to_owned()];
    let good = [start, running, done, end];
    check_eq!(
        receipts::results(&expected, &good, false)?,
        BTreeSet::from(expected.clone())
    );
    let [open, active, success, closed] = good.each_ref();
    for invalid in [
        vec![],
        vec![open.clone(), active.clone(), success.clone()],
        vec![
            open.clone(),
            active.clone(),
            success.clone(),
            success.clone(),
            closed.clone(),
        ],
        vec![
            open.clone(),
            active.clone(),
            altered(success, "name", json!("b"))?,
            closed.clone(),
        ],
        vec![
            open.clone(),
            active.clone(),
            altered(success, "event", json!("ignored"))?,
            closed.clone(),
        ],
        vec![
            open.clone(),
            active.clone(),
            success.clone(),
            altered(closed, "filtered_out", json!(1_i32))?,
        ],
        vec![
            open.clone(),
            active.clone(),
            success.clone(),
            altered(closed, "passed", json!(0_i32))?,
        ],
    ] {
        check!(receipts::results(&expected, &invalid, false).is_err());
    }
    Ok(())
}

/// Link private scenarios only to uniquely executed tests and require exact libtest discovery.
///
/// # Errors
/// Return any accepted skip, wrong identity or ambiguous link.
#[test]
fn discovery_and_private_scenarios() -> Result<(), String> {
    let start = json!({"type":"suite","event":"discovery"});
    let row = json!({"type":"test","event":"discovered","name":"a","ignore":false});
    let end =
        json!({"type":"suite","event":"completed","tests":1_i32,"benchmarks":0_i32,"total":1_i32,"ignored":0_i32});
    let good = [start, row, end];
    let expected = ["a".to_owned()];
    check_eq!(
        receipts::results(&expected, &good, true)?,
        BTreeSet::from(expected.clone())
    );
    let [begin, found, closed] = good.each_ref();
    for invalid in [
        altered(found, "ignore", json!(true))?,
        altered(found, "name", json!("b"))?,
    ] {
        check!(receipts::results(&expected, &[begin.clone(), invalid, closed.clone()], true).is_err());
    }
    let body = "An empty frame returns 0 without advancing. See [`tests::empty`].";
    check_eq!(linked_test(body, &["tests::empty".into()])?, Some("tests::empty"));
    check!(linked_test(body, &["tests::not_empty".into()])?.is_none());
    check!(linked_test(body, &["a::tests::empty".into(), "b::tests::empty".into()])?.is_none());
    check!(linked_test("See [`tests::empty`].", &["tests::empty".into()])?.is_none());
    Ok(())
}
