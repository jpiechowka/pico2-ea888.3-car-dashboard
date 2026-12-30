# Using ECU Reference in Studio

Open **ECU Reference** in the workspace tab bar or command palette. The reference is embedded and works offline; public source links open only when clicked. It provides documentary context, not a live vehicle connection or capture tool.

Search by a signal name, DID, unit or topic: `39C0`, `boost`, `DQ381`, `GPF`, `E5`, `gear`, `65535`. Search is case-insensitive and matches all whitespace-separated terms. Section and status filters combine with the query. A no-results state offers a clear-filter action and retains the selected detail. Queries are capped at 256 UTF-8 bytes, with an explicit truncation notice.

The list shows section and textual status. Select a card to read applicability, semantics, units, documentary scaling, qualification limits and public sources. Generic decoder implementation is not exact-car support. Conflicts show competing definitions rather than silently selecting one. Nothing on a card enables polling, changes a widget or supplies a warning threshold.

In **Data & warnings → Channel sources**, choose **Why this source? Open ECU Reference** to inspect that definition. The link clears search filters so the selected entry is visible. **Open channel source settings** returns to the retained selected channel; it does not assign the card's source. **Return to Views** restores the existing editor workspace.

Workspace panels remain mounted. Navigation uses the existing Studio helper to release transient drag/menu/focus ownership while retaining accepted configuration, selection, raw/JSON drafts and the shared preview owner. Reference query, filters and selection survive workspace changes within the session; they are not persisted to local storage. The ordinary workspace preference can reopen the reference tab next time.

Use Left/Right/Home/End in the tab bar, then Enter or Space to activate. All filters and result buttons have visible labels and keyboard focus. Status is conveyed in text as well as colour. At narrow widths, the list stacks above the detail; the shared preview remains Studio-owned.

See the [technical ECU library](../vehicle/ecu-reference/README.md) and [generated catalogue](../vehicle/ecu-reference/signals.md). Browser keyboard, narrow/wide layout and final screenshot validation are separate integration checks; native catalogue tests do not prove browser rendering or physical support.

## Inspecting the shipped decoder

Cards with a dashboard binding also show the authoritative runtime catalogue's request bytes, decoder identifier, reply byte width/order and implementation availability. Requests exclude CAN and ISO-TP framing. These fields describe the shipped definition, not a live reply and not your configured route or polling interval. A named candidate decoder can remain unavailable. Read the research conflict immediately above it before interpreting a source.

## Diagnostic context while researching

Use **Diagnostics → Event log** to inspect severity, category, stable code,
subject, sequence, elapsed time and repeated-event count. The browser console
shows Warn/Error by default. Debug/Trace output is opt-in and shares a limit
of ten events per rolling second. The console uses fixed severity colours
alongside severity text and treats generated messages as data. The store
holds up to 512 events. **Copy filtered JSONL** and **Download filtered JSONL**
export up to 2 MiB.

Use [combined serving](setup-tools.md#studio-console) to see approved browser
diagnostics beside Trunk output, or run the helper in a second terminal.
Plain Trunk receives no browser events. Enable **Forward Warn/Error context
to local helper terminal** in Diagnostics after connecting the helper.
This session-only opt-in sends approved code/category/severity plus workspace,
sequence, client elapsed time and accepted revision at capture. Browser
console lines include workspace and revision too. The relay never sends
messages, subjects, configuration, artwork or capability URLs. After a
disconnect, search for `helper.request_failed` in the local event log.
[Job output and reconnect steps](building.md#reading-progress-and-recovering-from-failure)
are in **Build & Flash**. A browser JSONL export does not include that job log.

The relay owns one request slot, a 16-record queue and a two-second target
for aborting a stalled request. Both ends allow up to 10 records per rolling
second in batches of up to four. Disconnecting or opting out clears pending
context and aborts the request. An unsettled request keeps its slot. Unknown
event codes, full queues, rate limits and uncertain delivery count as drops.
The relay never replays batches or forwards its own failures.

The terminal uses an independent 32-record mailbox so job pipe readers can
continue. Colours respect `NO_COLOR` and terminal detection. An acknowledgment
confirms mailbox admission only. The relay controls report availability,
queued, admitted, dropped and pending state. Reference browsing opens no
vehicle connection and generates no per-frame logs. Keep VINs, capability
URLs, full configurations and private correspondence out of diagnostic reports.
