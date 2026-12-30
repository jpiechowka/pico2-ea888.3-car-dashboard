# Transactional editor state

`configurator/src/transactions.rs` is a native-testable Rust reducer shared by every
browser interaction. Every structural edit first builds and validates a
candidate. Failed collision, capacity, text, route, numeric or selection checks
leave the accepted document and its history unchanged.

Rust callers use `Editor::try_default()` and propagate initialization errors.
Each editor needs a unique identity for asynchronous completion checks.
Both restore paths validate the saved selection before claiming an identity.
If initial setup exhausts the counter, Studio stops before installing callbacks
and asks for a reload. Invalid built-in defaults also stop startup. Neither
case writes a replacement draft. A malformed stored draft still opens the
validated default with its recovery notice when initialization is possible.
If a later IndexedDB restore exhausts the counter, Studio retains current edits
and saved bytes, blocks queued replacement and recommends exporting edits
before reloading.

`JsonDraft::state()` borrows the current candidate and validation report.
Release that borrow before editing. Unparsed text, syntax errors and a parsed
but invalid configuration remain distinct for preview and export.

The document, selected view/widget, raw invalid inputs, rejected typed candidate,
validated rendering state,
32-entry undo/redo history and saved revision are distinct. Invalid partial
numeric text remains editable; it blocks export, saving and selection changes
until corrected or explicitly discarded. Related raw fields commit together
when the complete candidate becomes valid. JSON, device binary and saved-draft
round trips use the same bounded configuration codec as firmware.

JSON differences track accepted and candidate array positions independently.
If a widget moves and loses a band, the removal pointer uses its old widget
index. Added and changed values use the candidate index. A summary retains
at most 256 bytes and ends on a UTF-8 boundary. The comparison retains 512
entries and counts the rest. The typed comparison checks both sides for
nonfinite numbers before serialization because JSON null would lose their
distinction. Finite, semantically invalid values remain available for repair.
When adding a serialized floating-point field, update the projection check
and the malformed-value tests in [json_diff.rs](../../configurator/src/json_diff.rs).

Rejected typed changes now retire callbacks and block exports/saves too, while
leaving the accepted document/history intact. The browser automatically renders
an explicitly marked diagnostic draft. Raw fields can be corrected together.
Rejected typed candidates retain their own selection and expose unvalidated
`editing_config()` to the browser hit targets, pointer anchors, menu and inspector.
Move, resize, delete, control mapping and widget/global field commands are allowed while repairing that candidate;
each command runs the full shared validator. Partial repairs preserve accepted
bytes/history, and the first valid result becomes one undo transaction. Discard
restores the accepted selection. Control mappings are read from the rejected
candidate, and hold-duration text remains editable while mappings are rejected.
Retained unrelated raw inputs remain editable against the current candidate too;
they must still identify an existing, applicable field in that candidate.
Field and mapping repairs replay retained raw inputs and identify any parse blocker;
they never clear an unrelated invalid setting. New fields must identify existing
applicable targets. Reference mode/value, bands, warning endpoints, shared
history and LED settings stay repairable. Removing a band deliberately removes
its raw fields and reindexes later band drafts, preserving unrelated text.
Parsed raw fields awaiting only placement repair permit layout repair; incomplete
or otherwise invalid raw fields keep layout locked. Each partial repair retires
stale callbacks without changing accepted bytes/history. See [preview hardening](preview-hardening.md)
for the inspection-only rendering and safe fallback contract.

A setting switch that would remove the input for a retained raw edit is refused
before changing its current option. For example, Fixed graph limits remain
visible until repaired before Automatic can be selected; fuel inputs retain
their ratio/blend/reference variant while their raw edits await repair. The
message names the field to resolve. That refused switch preserves revision,
tokens and history; correcting the complete draft retires earlier callbacks and
creates the one accepted repair transaction.

Style changes retain repair controls for graph/gauge preferences while raw
edits or a precise shared field error still require them. Disabling history or
warnings cannot hide their retained failing numeric inputs. The pure
`widget_fields_need_repair` query supplies the inspector reveal seam for
validation errors that have no raw text, including inactive stored fields.
The JSON candidate inspector resolves field and widget locations without changing
accepted state. JSON remains read-only through visual controls until Apply or
Discard; its text and linked diagnostics stay available in Diagnostics.
Find can inspect a widget without selecting its view. Duplication searches that
widget's view for space. Its row and column controls use that widget's candidate
view orientation, including during placement repair.
Missing or ambiguous view ownership remains read-only inspection rather than
borrowing another view's editable grid.

Pointer, field, import and save operations carry private owner/revision/request
tokens. Old callbacks cannot change a newer selection, undo result, imported
document or replacement editor. A pointer also retains its original pointer ID.
The browser checks a prepared save immediately before writing, then acknowledges
the actual result. A late successful old write records the older stored revision
and cannot leave a newer document falsely marked Saved. Quota/access failures
do not prevent a valid file export.

If a pending import prevents an issued save from reaching the write, the
[adapter](../../configurator/src/ui/project_io.rs) retires only that unwritten
token. The previous saved revision is unchanged. Cancelling the import cannot
resurrect the old **Saving…** state. Manual replacement authority applies only
to the current gesture. A busy manual request cannot queue an overwrite.

Deleting the selected view selects the next surviving ordered view; deleting
another view preserves the current selection. Removing the boot view chooses
the first survivor. The final view cannot be deleted. Duplicates receive fresh
IDs; capacity failures are atomic. Signed-zero payloads are preserved during
otherwise-equal imports rather than lost through floating-point equality.

Native contracts cover these transitions, all spans/display/fuel
options, every catalogue definition and route, strict malformed/oversized
imports, storage failures and binary equality after round trips. The
[Windows review](../validation/strict-nightly-2026-12-27.md#windows-root-and-image-recheck)
records native, Wasm and browser checks separately. The current
[lint policy](../../LINT_POLICY.md#decisions-before-remediation) excludes the
duplicate-version check. Track dependency versions in the separate
[dependency review](../dependencies/upgrade-2026-12-30.md).

JSON parsing enables Serde's direct f32 rounding. Raw decimal input, imported
JSON and restored drafts therefore produce the same device bytes even around
floating-point midpoints. Four precision regressions also check that rounding
cannot incorrectly turn an equal graph range into an accepted interval.

The configurator is an independent Cargo workspace with a committed lockfile,
like `host` and `firmware`. It consumes the same shared path crates and inherits
the repository's pinned nightly. This isolates browser framework features and
release settings from firmware target/linker settings.

## BLE settings

Device → Bluetooth connection uses the same accepted state, rejected typed draft,
raw fields, error navigator and undo/redo path as other configuration. Enabling
BLE with a zero peer retains the rejected enabled selection for repair while
exports remain blocked. Fixing its peer accepts the complete repair as one undo
transaction. Malformed addresses and inactive timing errors cannot be erased by
switching profiles or disabling BLE. Search and error navigation route to the
actual BLE fields; JSON candidates remain read-only until Apply/Discard.

Diagnostics → Timing simulation includes a separately labelled synthetic BLE
protocol fixture. It drives the shared session's initialization, identity,
fragment assembly, deadlines and epoch checks. MC+/CX fixtures use adapter-only
mode; the TestPeer fixture alone exercises a synthetic diagnostic reply. No
fixture completion enters vehicle acquisition. Accepted configuration changes
reset this fixture; invalid/pending JSON blocks actions without changing accepted
configuration. This is not a browser radio, pairing test or live Pico status.
