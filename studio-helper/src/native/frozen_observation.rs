/// Returns no observation before `snapshot` exists, otherwise the result of rechecking its files.
///
/// # Panics
/// The reserved source location, digest shape, redaction or error text broke its contract.
fn inspect_snapshot(snapshot: Option<&FrozenInput>) -> Option<Result<(), String>> {
    let held: &FrozenInput = snapshot?;
    let source = FrozenInput::source_root(held);
    let attempt = FrozenInput::attempt_root(held);
    assert_eq!(source, attempt.join("source"), "isolated build tree");
    let manifest = FrozenInput::source_digest(held);
    assert_eq!(manifest.len(), 64, "hexadecimal SHA-256");
    assert!(!format!("{held:?}").contains(manifest), "redacted debug output");
    let outcome = FrozenInput::verify(held);
    assert!(
        !matches!(outcome.as_ref(), Err(reason) if reason.is_empty()),
        "verification failures explain the rejection"
    );
    Some(outcome)
}
