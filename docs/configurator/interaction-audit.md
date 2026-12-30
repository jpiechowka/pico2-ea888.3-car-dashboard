# Studio interaction review

30 December 2026 · [Screenshots](gallery.md#action-feedback) · [Browser checks](browser-verification.md#interaction-checks)

This design and engineering dialogue summarizes the review of
[`69149d91`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/commit/69149d91767c2a9562a880b9e30b7a8255a0b340).

## What did the click do?

**Designer** — I click **Export project** twice. I want one file, a clear
confirmation and a way to retry immediately if the browser refuses it.
I also expect two clicks on **Next sample** to advance twice.

**Full-stack engineer** — The [action button](../../configurator/src/ui/feedback.rs)
checks the same ready, busy or blocked state at render and click time. The
[download adapter](../../configurator/src/ui/io.rs) reserves the file kind
before activating the browser link. This covers multiple controls, command
palette actions and successive clicks before a DOM update. A successful start
holds the guard for 400 ms. Setup failure releases it immediately. Once a
link has been activated, a later cleanup failure can leave the outcome
uncertain. Check Downloads before retrying.

**Designer** — Keep the feedback near the edge of the workbench. Use a
short label, text and colour. A persistent error should explain what I can do
next. I need to read it without losing my place in a field.

**Full-stack engineer** — A mounted polite status region announces the
message separately from the dismiss button. A newer message replaces the
previous one and cancels its timer. Hover and focus stop automatic dismissal.
Successful confirmations normally expire after six seconds. Error and notice
messages have no automatic timeout. Detailed validation, job outcomes and
diagnostic records remain in their panels. See the W3C guidance on
[status messages](https://www.w3.org/WAI/WCAG22/Understanding/status-messages.html)
and [alert timing](https://www.w3.org/WAI/ARIA/apg/patterns/alert/).

## Which work owns the controls?

**Designer** — If storage is slow, can I still edit? I shouldn't be able to
build from initial defaults while Studio is trying to recover my saved project.

**Full-stack engineer** — [Project storage](../../configurator/src/ui/project_io.rs)
holds snapshot actions during initial restore. Edits can continue. A late
restore checks the editor stamp and reports a conflict instead of replacing
newer work. Automatic saves coalesce. A manual replacement cannot queue
permission for a later write. An [unwritten save](../../configurator/src/transactions.rs)
retires its own token so cancelling another operation cannot leave a permanent
**Saving…** indicator.

**Designer** — What if two tabs are editing presets and the second one is
waiting for a lock?

**Full-stack engineer** — Save, replace, reload and conflicting edits share
one busy state. **Export presets** remains available. A storage event can
retire the request before the lock arrives. The deadline must still
[abort the pending lock](https://developer.mozilla.org/en-US/docs/Web/API/LockManager/request).
The browser releases the controls after settlement and preserves any newer
conflict. [Save eligibility](../../configurator/src/appearance_presets.rs)
depends on the observed storage record even after local edits.

## How much work remains?

**Designer** — Two green segments out of four look like halfway. Can we tell
the user how long compilation will take?

**Full-stack engineer** — We have stage outcomes and elapsed observations.
The [progress bar](../../configurator/src/ui/helper.rs) reports successful
stages, with names and reasons alongside it. Each segment has equal width.
Last activity can stand still during a quiet build. The next step is reserved
while waiting for a poll. A queued cancellation expires if the job closes
first. A retained closed job opens as history without a fresh completion
toast. [Flash results](flashing-design.md#visible-status-and-stage-logs) keep
transfer, verification and the reboot request separate.

**Designer** — Keep movement brief and useful. Static status must work on its
own, including when someone has requested reduced motion.

**Full-stack engineer** — [Studio styles](../../configurator/public/studio.css)
apply press feedback without moving drag targets or keyboard tabs. Spinners,
toast entry and the [active stage pulse](../../configurator/public/build-flash.css)
respect the system [reduced-motion preference](https://www.w3.org/WAI/WCAG22/Understanding/animation-from-interactions.html).
The simulator has separate playback controls. It preserves intentional
repeat actions and the firmware's own timing semantics.
