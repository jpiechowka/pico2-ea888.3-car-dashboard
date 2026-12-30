//! Explicit source and option snapshots paired with one ELF.
//!
//! Typed immutable
//! members prevent aliasing a new build to a saved semantic verdict. These two
//! files cannot establish the complete compiler-consumed input closure.
use alloc::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::image::Elf;
use crate::{evidence, sha};
mod boot;
mod matrix;
#[cfg(test)]
mod tests;

/// Separate input cap including escaped strings, in bytes.
pub(crate) const INPUT_CAP: usize = 256 * 1024;
/// Unescaped UTF-8 bytes per Rust source.
const SOURCE_CAP: usize = 64 * 1024;
/// Repository-relative filenames in the recorded order.
pub(crate) const PATHS: [&str; 2] = ["firmware/pico2/src/main.rs", "firmware/pico2/src/view_config.rs"];
/// Reviewed context family.
const KIND: &str = "captured_first_boot_sources";

/// Exact UTF-8 record. Alphabetical field order preserves historical compact JSON hashes.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Member {
    /// UTF-8 byte length, including all original line endings.
    length: usize,
    /// Repository-relative source name, absent only on options.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "path_if_present"
    )]
    path: Option<String>,
    /// Lowercase digest of the original bytes.
    sha256: String,
    /// Original text without normalization.
    utf8: String,
}

/// Return a non-null `deserializer` string. Omission and explicit null have distinct meanings.
///
/// Changed member identities and mistyped fields fail before analysis. See
/// [`source_context::tests::rejects_forgery`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/source_context/tests.rs).
///
/// # Errors
/// Return the format error if a non-string value was supplied.
fn path_if_present<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    String::deserialize(deserializer).map(Some)
}

impl Member {
    /// Return the unmodified UTF-8 snapshot of bounded `data`, qualified by its optional `path`.
    ///
    /// Replay binds the original bytes and shape to a single executable. See
    /// [`source_context::tests::paired`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/source_context/tests.rs).
    ///
    /// # Errors
    /// Reject undecodable bytes without replacing malformed characters.
    fn snapshot(
        data: &[u8],
        path: Option<&str>,
    ) -> Result<Self, String> {
        Ok(Self {
            length: data.len(),
            path: path.map(str::to_owned),
            sha256: sha(data),
            utf8: str::from_utf8(data).map_err(|error| error.to_string())?.to_owned(),
        })
    }

    /// Verify the expected `path` and return success only for a nonempty member within `limit` bytes.
    ///
    /// Changed member identities and mistyped fields fail before analysis. See
    /// [`source_context::tests::rejects_forgery`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/source_context/tests.rs).
    ///
    /// # Errors
    /// Return a failure on reordered, empty, changed or oversized members.
    fn verify(
        &self,
        path: Option<&str>,
        limit: usize,
    ) -> Result<(), String> {
        if self.path.as_deref() != path
            || !(1..=limit).contains(&self.length)
            || self.utf8.len() != self.length
            || self.sha256 != sha(self.utf8.as_bytes())
        {
            return Err("invalid source path, byte extent or digest".into());
        }
        Ok(())
    }
}

/// Captured schema 1. Serialize members in sorted key order for historical replay.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SourceContext {
    /// Nonempty directory identity without separators.
    attempt: String,
    /// Exact JSON document used for the build.
    build_options: Member,
    /// Digest of the complete executable including metadata.
    elf_sha256: String,
    /// Fixed source evidence discriminator.
    kind: String,
    /// Explicit non-boolean format version.
    schema: u8,
    /// Entry point followed by its private configuration module.
    sources: [Member; 2],
}

impl SourceContext {
    /// Bind `elf`, the exact `attempt` identity, raw `options` and immutable pre-build `sources`.
    /// Return a complete source pair for independent validation.
    ///
    /// Replay binds the original bytes and shape to a single executable. See
    /// [`source_context::tests::paired`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/source_context/tests.rs).
    ///
    /// # Errors
    /// Return missing, non-UTF8, malformed or oversized input failures.
    pub(crate) fn capture(
        elf: &Elf,
        attempt: &str,
        options: &[u8],
        sources: &BTreeMap<String, Vec<u8>>,
    ) -> Result<Self, String> {
        let [entry, config] = PATHS.map(|path| {
            let raw = sources
                .get(path)
                .filter(|bytes| bytes.len() <= SOURCE_CAP)
                .ok_or("missing or oversized boot source")?;
            Member::snapshot(raw, Some(path))
        });
        if options.len() > INPUT_CAP || attempt.len() > INPUT_CAP || elf.data.is_empty() {
            return Err("invalid build context extents".into());
        }
        let context = Self {
            schema: 1,
            kind: KIND.to_owned(),
            elf_sha256: sha(&elf.data),
            attempt: attempt.to_owned(),
            build_options: Member::snapshot(options, None)?,
            sources: [entry?, config?],
        };
        context.validate(elf)?;
        Ok(context)
    }

    /// Return the source identity summary, omitting raw contents from the manifest.
    ///
    /// Replay binds the original bytes and shape to a single executable. See
    /// [`source_context::tests::paired`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/source_context/tests.rs).
    pub(crate) fn binding(&self) -> Value {
        let sources: BTreeMap<_, _> = PATHS
            .into_iter()
            .zip(&self.sources)
            .map(|(path, item)| (path, serde_json::json!({"length":item.length,"sha256":item.sha256})))
            .collect();
        serde_json::json!({"kind":self.kind,"attempt":self.attempt,"elf_sha256":self.elf_sha256,"build_options_sha256":self.build_options.sha256,"sources":sources})
    }

    /// Decode bounded `raw` against `elf`. Return a context paired to `identity`
    /// (attempt name and exact option bytes) when supplied by a capture consumer.
    ///
    /// Changed member identities and mistyped fields fail before analysis. See
    /// [`source_context::tests::rejects_forgery`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/source_context/tests.rs).
    ///
    /// # Errors
    /// Reject ambiguous JSON, non-object containers, altered members and stale identities.
    pub(crate) fn parse(
        raw: &[u8],
        elf: &Elf,
        identity: Option<(&str, &[u8])>,
    ) -> Result<Self, String> {
        if raw.len() > INPUT_CAP {
            return Err("source context input extent".into());
        }
        let tree = evidence::parse(raw, "source context")?;
        if !tree.is_object()
            || !tree.get("build_options").is_some_and(Value::is_object)
            || !tree
                .get("sources")
                .and_then(Value::as_array)
                .is_some_and(|items| items.iter().all(Value::is_object))
        {
            return Err("source context requires named fields".into());
        }
        let context: Self = serde_json::from_value(tree).map_err(|_shape| "invalid source context fields")?;
        if identity.is_some_and(|(attempt, bytes)| {
            attempt != context.attempt || bytes != context.build_options.utf8.as_bytes()
        }) {
            return Err("source context attempt or options changed".into());
        }
        context.check(&sha(&elf.data))?;
        Ok(context)
    }

    /// Return success when the entire record is bound to the expected `digest`.
    ///
    /// Changed member identities and mistyped fields fail before analysis. See
    /// [`source_context::tests::rejects_forgery`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/source_context/tests.rs).
    ///
    /// # Errors
    /// Reject malformed attempts, members, option documents and changed identities.
    fn check(
        &self,
        digest: &str,
    ) -> Result<(), String> {
        if self.schema != 1
            || self.kind != KIND
            || self.elf_sha256 != digest
            || !self.attempt.starts_with(|ch: char| ch.is_ascii_alphanumeric())
            || !self
                .attempt
                .bytes()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, b'-' | b'_'))
        {
            return Err("source context schema, attempt or ELF identity mismatch".into());
        }
        self.build_options.verify(None, INPUT_CAP)?;
        if !evidence::parse(self.build_options.utf8.as_bytes(), "build options")?.is_object() {
            return Err("expected object build options".into());
        }
        for (member, path) in self.sources.iter().zip(PATHS) {
            member.verify(Some(path), SOURCE_CAP)?;
        }
        self.bytes().map(|_canonical| ())
    }

    /// Return the canonical bounded compact record with a single trailing LF.
    ///
    /// Replay binds the original bytes and shape to a single executable. See
    /// [`source_context::tests::paired`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/source_context/tests.rs).
    ///
    /// # Errors
    /// Reject oversize records after escaping as well as encoding failures.
    pub(crate) fn bytes(&self) -> Result<Vec<u8>, String> {
        let mut bytes = serde_json::to_vec(self).map_err(|error| format!("serialize source context: {error}"))?;
        bytes.push(b'\n');
        if bytes.len() > INPUT_CAP {
            return Err("canonical source context exceeds limit".into());
        }
        Ok(bytes)
    }

    /// Return success after rechecking the captured boot source against `elf`.
    ///
    /// Replay binds the original bytes and shape to a single executable. See
    /// [`source_context::tests::paired`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/source_context/tests.rs).
    ///
    /// # Errors
    /// Reject changed executable bytes or unreviewed boot declarations.
    pub(crate) fn validate(
        &self,
        elf: &Elf,
    ) -> Result<(), String> {
        self.check(&sha(&elf.data))?;
        let [main, private] = self.sources.each_ref();
        boot::recognize(&main.utf8, &private.utf8)
    }

    /// Return original entrypoint bytes for the split ownership marker.
    ///
    /// Replay binds the original bytes and shape to a single executable. See
    /// [`source_context::tests::paired`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/source_context/tests.rs).
    pub(crate) const fn main_rs(&self) -> &[u8] {
        let [main, _] = self.sources.each_ref();
        main.utf8.as_bytes()
    }

    /// Return backend, benchmark and frame telemetry from effective options.
    /// `require_benchmark_flag` excludes ambiguous legacy recipes for shared layouts.
    ///
    /// Replay binds the original bytes and shape to a single executable. See
    /// [`source_context::tests::paired`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/source_context/tests.rs).
    ///
    /// # Errors
    /// Reject unknown job layouts, conflicting backends, unsorted or duplicate names,
    /// and disagreement between requested and selected benchmark or frame modes.
    pub(crate) fn dashboard_recipe(
        &self,
        require_benchmark_flag: bool,
    ) -> Result<(&'static str, bool, bool), String> {
        let options = evidence::parse(self.build_options.utf8.as_bytes(), "dashboard recipe")?;
        recipe(&options, &self.attempt, require_benchmark_flag)
    }
}

/// Match `options` to `attempt` and return effective transport and profiling selections.
/// `require_flag` requires an explicit benchmark choice for non-matrix records.
///
/// Tracing selections must agree with the effective backend. See
/// [`source_context::tests::capture_recipe`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/source_context/tests.rs).
///
/// # Errors
/// Return a contract error when any linked recipe assertion is inconsistent.
fn recipe(
    options: &Value,
    attempt: &str,
    require_flag: bool,
) -> Result<(&'static str, bool, bool), String> {
    let names = if matrix::job(options) {
        matrix::features(options, attempt)?
    } else {
        if require_flag && options.get("benchmark").is_none() {
            return Err("missing captured benchmark flag".into());
        }
        options
            .get("features")
            .and_then(Value::as_array)
            .ok_or("missing dashboard features")?
            .iter()
            .take(17)
            .map(|feature| feature.as_str().ok_or("feature must be text"))
            .collect::<Result<Vec<_>, _>>()?
    };
    if names.len() > 16
        || !names.is_sorted_by(|left, right| left < right)
        || names.iter().any(|name| {
            name.is_empty()
                || !name
                    .bytes()
                    .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == b'-')
        })
    {
        return Err("invalid or duplicate captured features".into());
    }
    let mut transport = None;
    for name in ["ble-obd", "longan-rx12", "demo"] {
        if names.contains(&name) && transport.replace(name).is_some() {
            return Err("conflicting dashboard backend".into());
        }
    }
    let benchmark = names.contains(&"target-bench");
    let traced = names.contains(&"frame-trace");
    let current = options.get("schema_version") == Some(&Value::from(2_u8));
    if (current || options.get("benchmark").is_some())
        && options.get("benchmark").and_then(Value::as_bool) != Some(benchmark)
    {
        return Err("captured benchmark selection differs".into());
    }
    if current || options.get("normalized").is_some() {
        let selected = options
            .pointer("/normalized/features")
            .and_then(Value::as_array)
            .ok_or("missing normalized features")?;
        if selected.iter().filter(|name| *name == "frame-trace").count() != usize::from(traced)
            || options
                .pointer("/normalized/requested/frame_trace")
                .and_then(Value::as_bool)
                != Some(traced)
        {
            return Err("captured frame trace selection differs".into());
        }
    }
    Ok((
        transport.filter(|name| *name != "demo").unwrap_or("local"),
        benchmark,
        traced,
    ))
}
