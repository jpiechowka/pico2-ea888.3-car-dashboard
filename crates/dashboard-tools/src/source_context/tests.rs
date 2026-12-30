//! Negative controls exercise the raw record boundary without relying on a host compiler.
use alloc::collections::BTreeMap;

use serde_json::{Value, json};

use super::{INPUT_CAP, KIND, PATHS, SourceContext, boot, recipe};
use crate::checks::{Checked as _, check, check_eq};
use crate::image::Elf;
use crate::sha;

/// Build a minimal independent byte fixture for `text`. Return a member without a path.
fn member(text: &str) -> Value { json!({"length":text.len(),"utf8":text,"sha256":sha(text.as_bytes())}) }

/// Return a captured source pair for `elf` using the current checked-in Rust sources.
fn sample(elf: &Elf) -> Value {
    let mut sources = Vec::new();
    for (name, body) in PATHS.into_iter().zip([
        include_str!("../../../../firmware/pico2/src/main.rs"),
        include_str!("../../../../firmware/pico2/src/view_config.rs"),
    ]) {
        let mut entry = member(body);
        if let Some(fields) = entry.as_object_mut() {
            let _previous = fields.insert("path".into(), Value::from(name));
        }
        sources.push(entry);
    }
    json!({"schema":1_u8,"kind":KIND,"attempt":"build-23","sources":sources,"build_options":member(r#"{"features":[]}"#),"elf_sha256":sha(&elf.data)})
}

/// Return the synthetic ELF used solely as a content identity.
fn fixture() -> Elf {
    Elf {
        data: vec![0, 12, 255],
        sections: Vec::new(),
        segments: Vec::new(),
        symbols: Vec::new(),
    }
}

/// Check actual boot source compatibility, canonical LF representation and exact binding.
///
/// # Errors
/// Return serialization, validation or unexpected matching errors.
#[test]
fn paired() -> Result<(), String> {
    let mut elf = fixture();
    let mut raw = serde_json::to_vec(&sample(&elf)).checked()?;
    raw.push(b'\n');
    let context = SourceContext::parse(&raw, &elf, Some(("build-23", br#"{"features":[]}"#)))?;
    context.validate(&elf)?;
    let sources = PATHS
        .into_iter()
        .zip(context.sources.each_ref())
        .map(|(name, item)| (name.to_owned(), item.utf8.as_bytes().to_vec()))
        .collect();
    let captured = SourceContext::capture(&elf, "build-23", context.build_options.utf8.as_bytes(), &sources)?;
    check_eq!(captured.main_rs(), context.main_rs());
    check_eq!(captured.bytes()?, raw);
    check_eq!(captured.binding().get("attempt"), Some(&Value::from("build-23")));
    check!(SourceContext::capture(&elf, "build-23", b"{}", &BTreeMap::new()).is_err());
    check_eq!(context.bytes()?, raw);
    check_eq!(context.dashboard_recipe(false)?, ("local", false, false));
    check!(context.dashboard_recipe(true).is_err());
    check!(SourceContext::parse(&raw, &elf, Some(("other", br#"{"features":[]}"#))).is_err());
    check!(SourceContext::parse(&raw, &elf, Some(("build-23", br#"{"features": []}"#))).is_err());
    elf.data.push(4);
    check!(context.validate(&elf).is_err());
    check!(SourceContext::parse(&raw, &elf, None).is_err());
    Ok(())
}

/// Mutate each layer including option JSON inside a correctly hashed member.
///
/// # Errors
/// Return any shape, field access or negative-control failure.
#[test]
fn rejects_forgery() -> Result<(), String> {
    let elf = fixture();
    let record = sample(&elf);
    for (pointer, change) in [
        ("/schema", json!(true)),
        ("/schema", json!(1.0_f64)),
        ("/kind", json!("proof")),
        ("/attempt", json!("../x")),
        ("/attempt", json!("_x")),
        ("/attempt", json!("")),
        ("/sources/0/path", json!("main.rs")),
        ("/sources/1/length", json!(false)),
        ("/build_options/sha256", json!("")),
        ("/sources/1/utf8", json!("mutated")),
        ("/build_options", member(r#"{"x":1,"x":1}"#)),
        ("/build_options", member("null")),
        (
            "/build_options",
            json!({"path":null,"utf8":"{}","length":2_u8,"sha256":sha(b"{}")}),
        ),
        ("/sources", json!([])),
        ("/sources/0", json!([])),
        ("/elf_sha256", json!(sha(&[]))),
    ] {
        let mut edited = record.clone();
        *edited.pointer_mut(pointer).checked()? = change;
        check!(SourceContext::parse(&serde_json::to_vec(&edited).checked()?, &elf, None).is_err());
    }
    let mut raw = serde_json::to_vec(&record).checked()?;
    raw.resize(INPUT_CAP.saturating_add(1), b' ');
    check!(SourceContext::parse(&raw, &elf, None).is_err());
    Ok(())
}

/// Accept only paired current or legacy modules. Attack declarations through delimiter and literal boundaries.
///
/// # Errors
/// Return any false acceptance or rejection.
#[test]
fn boot_declarations() -> Result<(), String> {
    let current = include_str!("../../../../firmware/pico2/src/main.rs");
    let config = include_str!("../../../../firmware/pico2/src/view_config.rs");
    let private = serde_json::from_str::<Vec<String>>(include_str!("legacy-private.json"))
        .checked()?
        .join(" ");
    let old = private.as_str();
    let historical = format!(
        "mod view_config; use embassy_executor::{{Executor, Spawner}}; {}",
        serde_json::from_str::<Vec<String>>(include_str!("legacy-main.json"))
            .checked()?
            .join(" ")
    );
    boot::recognize(&historical, old)?;
    boot::recognize(
        &format!("// fn main() {{\nconst X:&str=\"fn main() {{\";{current}"),
        config,
    )?;
    check!(boot::recognize(&historical, config).is_err());
    check!(boot::recognize(current, old).is_err());
    check!(
        boot::recognize(
            &current.replace("The Embassy entrypoint retains", "Altered reason"),
            config
        )
        .is_err()
    );
    check!(boot::recognize(current, &config.replace("parent visibility", "other visibility")).is_err());
    for bad in [
        "fn main() {}",
        "fn spawn_owner(){}",
        "/* */",
        "mod view_config;",
        "{",
        "{];",
        "#[cfg(test)]",
        "r#type;",
        "r\"x\";",
        "'a';",
        "\"\\x41\";",
        "bad\"str\";",
        "\0;",
        "\"unclosed",
    ] {
        check!(boot::recognize(&format!("{bad}{historical}"), old).is_err());
    }
    check!(boot::recognize(&format!("{historical} @"), old).is_err());
    check!(boot::recognize(current, &config.replace("load_at_boot", "skip_boot")).is_err());
    Ok(())
}

/// Return the immutable stock job for a feature-enabled dashboard build.
fn matrix() -> Value {
    json!({
        "action":"build","package":"dashboard-pico2","pool":"build","cwd":"firmware","target":"thumbv8m.main-none-eabihf",
        "variant":"no-default+target-bench+ble-obd",
        "label":"firmware/dashboard-pico2/thumbv8m.main-none-eabihf/no-default+target-bench+ble-obd/release/build",
        "argv":["cargo","+nightly-2026-12-27","build","--locked","--keep-going","--message-format=json","-p","dashboard-pico2","--target","thumbv8m.main-none-eabihf","--no-default-features","--features","target-bench,ble-obd","--release"],
        "expected":["firmware/pico2/src/lib.rs","firmware/pico2/src/main.rs"],"images":["pico2"],
        "profile":"release","extern_manifest":"","env":{"CARGO_PROFILE_RELEASE_STRIP":"none","RUSTDOCFLAGS":"-D warnings -C target-cpu=cortex-m33"}
    })
}

/// Check matrix identity from every independent surface and prohibit fallback on partial records.
///
/// # Errors
/// Return unexpected job decisions or malformed test data.
#[test]
fn matrix_contract() -> Result<(), String> {
    let valid = matrix();
    check_eq!(recipe(&valid, "matrix-123", true)?, ("ble-obd", true, false));
    for name in ["matrix-0", "build", "matrix-01", "matrix-1x", "matrix-"] {
        check!(recipe(&valid, name, false).is_err());
    }
    for path in [
        "/argv/0",
        "/argv/1",
        "/argv/12",
        "/argv/13",
        "/env/RUSTDOCFLAGS",
        "/package",
        "/images",
        "/expected/1",
        "/profile",
        "/label",
        "/variant",
    ] {
        let mut bad = valid.clone();
        *bad.pointer_mut(path).checked()? = json!("wrong");
        check!(recipe(&bad, "matrix-12", false).is_err());
    }
    check!(recipe(&json!({"features":[],"env":{}}), "matrix-1", false).is_err());
    Ok(())
}

/// Accept distinct dashboard backends and require all normalized profiling selections to agree.
///
/// # Errors
/// Return any changed selection or accepted inconsistent request.
#[test]
fn capture_recipe() -> Result<(), String> {
    let full = json!({"schema_version":2_u8,"features":["frame-trace","longan-rx12"],"benchmark":false,"normalized":{"features":["frame-trace"],"requested":{"frame_trace":true}}});
    check_eq!(recipe(&full, "demo", true)?, ("longan-rx12", false, true));
    for path in [
        "/benchmark",
        "/normalized/features",
        "/normalized/requested/frame_trace",
    ] {
        let mut bad = full.clone();
        *bad.pointer_mut(path).checked()? = json!(0_u8);
        check!(recipe(&bad, "demo", true).is_err());
    }
    for bad in [
        json!(["demo", "demo"]),
        json!(["ble-obd", "demo"]),
        json!(["te-trace", "demo"]),
        json!(["!"]),
        json!([true]),
        json!([""]),
        json!(["demo", "longan-rx12"]),
    ] {
        check!(recipe(&json!({"features":bad}), "demo", false).is_err());
    }
    check_eq!(
        recipe(&json!({"features":["demo","te-trace"]}), "demo", false)?,
        ("local", false, false)
    );
    Ok(())
}
