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
//! Recover only previously saved BLE-probe evidence over normal USB CDC.
use core::time::Duration;
use std::env;
use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;
use std::process::ExitCode;

use dashboard_core::discovery::capture_store::PAYLOAD_MAX;
use dashboard_core::discovery::capture_wire::{FrameStatus, Request, parse_list_payload};
use dashboard_host_validation::probe_captures::{
    PublishedCapture,
    Reply,
    exchange,
    is_candidate,
    publish,
    select_port,
};
use serialport::{FlowControl, SerialPortInfo, SerialPortType};

/// CLI syntax and evidence-only restrictions displayed for help or invalid commands.
const HELP: &str = "BLE probe saved captures (normal firmware USB, not BOOTSEL)\n\n  ble_probe_captures ports\n  \
                    ble_probe_captures list [--port COMx]\n  ble_probe_captures export SLOT NEW_DIRECTORY [--port \
                    COMx]\n  ble_probe_captures decode CAPTURE.blecap NEW_DIRECTORY\n\nSLOT is 1..4. NEW_DIRECTORY \
                    must not exist; its parent must exist.\nExport writes device-labelled .blecap, .json, .txt files \
                    and COMPLETE. Labels include the observed address and a capture hash suffix; full content IDs are \
                    in JSON/text. JSON includes derived evidence hints for a future Studio importer; it is not a \
                    connection profile.\nNo save, erase, pairing, adapter connection or ECU commands are \
                    supported.\nIf Windows shows a generic USB Serial Device name, select its COM port explicitly.\n";
/// Selects a unique capture product or the requested `explicit` port in `ports`.
/// Returns validated replies to `request` within a five-second exchange budget.
///
/// `open` must return a configured stream with DTR asserted. A failed
/// selection never opens a port. Drop the stream after one LIST or GET.
///
/// An absent candidate prevents any connection in
/// [`transaction_stops_at_selection_and_commits_one_list`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/src/bin/ble_probe_captures.rs).
///
/// # Errors
/// Propagates enumeration, selection, open, DTR or protocol errors without retry.
fn transaction<Stream>(
    request: Request,
    explicit: Option<&str>,
    ports: serialport::Result<Vec<SerialPortInfo>>,
    open: impl FnOnce(&str) -> Result<Stream, String>,
) -> Result<Vec<Reply>, String>
where
    Stream: Read + Write,
{
    let candidates = ports.map_err(|error| format!("enumerate USB serial ports: {error}"))?;
    let name = select_port(&candidates, explicit)?;
    let mut port = open(&name)?;
    exchange(&mut port, request, Duration::from_secs(5))
}
/// Returns the stable CLI label for wire `status`, independent of compiler debug formatting.
/// Error and empty slots remain distinct in
/// [`slot_status_labels_cover_the_wire_vocabulary`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/src/bin/ble_probe_captures.rs).
const fn status_label(status: FrameStatus) -> &'static str {
    match status {
        FrameStatus::Ok => "Ok",
        FrameStatus::Empty => "Empty",
        FrameStatus::Corrupt => "Corrupt",
        FrameStatus::Unsupported => "Unsupported",
        FrameStatus::Busy => "Busy",
        FrameStatus::InvalidRequest => "InvalidRequest",
        FrameStatus::StorageError => "StorageError",
    }
}

/// Dispatches CLI `args` without the executable name and returns success after printing results.
///
/// # Errors
///
/// Invalid arguments, transport failure or capture admission errors stop the command.
/// Failed publication may leave partial output for inspection.
///
/// # Panics
///
/// Printing can fail when standard output is closed.
///
/// Offline decode reports the derived artifact names in
/// [`real_offline_cli_decodes_legacy_filename_and_reports_the_actual_named_outputs`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/probe_capture_identity.rs).
fn run(args: &[&str]) -> Result<(), String> {
    // Defer enumeration and DTR until the command and its destination pass admission.
    let transfer = |request, explicit: Option<&str>| {
        transaction(request, explicit, serialport::available_ports(), |name| {
            let mut port = serialport::new(name, 115_200)
                .timeout(Duration::from_millis(250))
                .flow_control(FlowControl::None)
                .open()
                .map_err(|error| format!("open {name}: {error}"))?;
            // Assert DTR for CDC hosts; firmware must never interpret DTR/baud as reboot.
            port.write_data_terminal_ready(true)
                .map_err(|error| format!("set CDC DTR: {error}"))?;
            Ok(port)
        })
    };
    let (command, remaining) = args
        .split_first()
        .map_or(("help", &[][..]), |(command, tail)| (*command, tail));
    match (command, remaining) {
        ("--help" | "-h" | "help", _) => {
            println!("{HELP}");
            Ok(())
        }
        ("ports", &[]) => {
            for candidate in serialport::available_ports().map_err(|error| error.to_string())? {
                if is_candidate(&candidate)
                    && let SerialPortType::UsbPort(usb) = candidate.port_type
                {
                    println!(
                        "{} {:04X}:{:04X} product={} serial={}",
                        candidate.port_name,
                        usb.vid,
                        usb.pid,
                        usb.product.as_deref().unwrap_or("unavailable"),
                        usb.serial_number.as_deref().unwrap_or("unavailable")
                    );
                }
            }
            Ok(())
        }
        ("list", options) => {
            let explicit = port_argument(options)?;
            for entry in transfer(Request::List, explicit)? {
                let slot = u16::from(entry.header.slot.ok_or("missing slot")?) + 1;
                if entry.header.status == FrameStatus::Ok {
                    let (length, crc) =
                        parse_list_payload(&entry.payload).map_err(|error| format!("list payload: {error:?}"))?;
                    println!(
                        "Slot {slot}: saved generation={} bytes={length} CRC32={crc:08X}",
                        entry.header.generation
                    );
                } else {
                    println!("Slot {slot}: {}", status_label(entry.header.status));
                }
            }
            Ok(())
        }
        ("export", &[selection, output, ..]) => {
            let slot = match selection {
                "1" => 0,
                "2" => 1,
                "3" => 2,
                "4" => 3,
                _ => return Err("SLOT must be exactly 1, 2, 3 or 4".into()),
            };
            let explicit = port_argument(remaining.split_at(2).1)?;
            let directory = Path::new(output);
            if directory.exists() {
                return Err("output directory already exists".into());
            }
            let replies = transfer(Request::Get(slot), explicit)?;
            let reply = replies.first().ok_or("missing capture")?;
            let published = publish(directory, &reply.payload, Some(slot), Some(reply.header.generation))?;
            println!(
                "Validated slot {} exported to {}",
                u16::from(slot) + 1,
                directory.display()
            );
            print_artifacts(&published);
            Ok(())
        }
        ("decode", &[input, output]) => {
            let file = File::open(input).map_err(|error| error.to_string())?;
            let bytes = read_capture(file)?;
            let published = publish(Path::new(output), &bytes, None, None)?;
            println!("Validated offline capture decoded to {output}");
            print_artifacts(&published);
            Ok(())
        }
        _ => Err(format!("invalid arguments\n{HELP}")),
    }
}
/// Returns a complete bounded capture from `input`, retaining one overflow sentinel byte.
///
/// # Errors
///
/// Read failures and files exceeding the capture storage bound fail before publication.
/// The oversized-file message is the same one as the shared schema decoder.
///
/// Only the first excess byte is read in
/// [`offline_input_rejects_only_after_the_last_allowed_byte`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/src/bin/ble_probe_captures.rs).
fn read_capture<Input>(input: Input) -> Result<Vec<u8>, String>
where
    Input: Read,
{
    let mut bytes = Vec::new();
    let limit = u64::try_from(PAYLOAD_MAX + 1).map_err(|error| error.to_string())?;
    let count = input
        .take(limit)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if count > PAYLOAD_MAX {
        return Err("capture schema rejected: TooLarge".into());
    }
    Ok(bytes)
}

/// Prints derived ASCII artifact labels and full content identity from `published`, never raw BLE names.
///
/// # Panics
///
/// Printing can fail when standard output is closed.
///
/// The three named files and capture ID appear in
/// [`real_offline_cli_decodes_legacy_filename_and_reports_the_actual_named_outputs`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/probe_capture_identity.rs).
fn print_artifacts(published: &PublishedCapture) {
    // Only derived ASCII labels reach the terminal, never the raw BLE name.
    println!("Capture ID: {}", published.capture_id);
    for extension in ["blecap", "json", "txt"] {
        println!("  {}.{extension}", published.file_stem);
    }
    println!("  COMPLETE");
}
/// Returns None for empty `args`, or the borrowed nonempty port for exactly `--port NAME`.
///
/// # Errors
///
/// Rejects empty names, missing values and extra options.
///
/// Empty names and surplus flags are rejected in
/// [`explicit_port_requires_one_nonempty_name`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/src/bin/ble_probe_captures.rs).
fn port_argument<'port>(args: &[&'port str]) -> Result<Option<&'port str>, String> {
    match *args {
        [] => Ok(None),
        [flag, port] if flag == "--port" && !port.is_empty() => Ok(Some(port)),
        _ => Err("expected optional --port COMx".into()),
    }
}
/// Dispatches process arguments; reports operational errors to stderr and exits with status 1.
/// Returns the process exit code.
///
/// # Panics
///
/// Non-Unicode arguments or a closed output stream can interrupt reporting.
///
/// Reusing the same output directory fails in
/// [`real_offline_cli_decodes_legacy_filename_and_reports_the_actual_named_outputs`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/probe_capture_identity.rs).
fn main() -> ExitCode {
    let arguments: Vec<_> = env::args().skip(1).collect();
    let words: Vec<_> = arguments.iter().map(String::as_str).collect();
    if let Err(error) = run(&words) {
        eprintln!("Capture export failed: {error}");
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

/// Checked setup and failure diagnostics for the offline wire fixture.
#[cfg(test)]
#[path = "../../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;

#[cfg(test)]
/// In-memory CLI admission checks. No serial port is opened.
mod tests {
    use std::io::Cursor;

    use dashboard_core::discovery::capture_wire::{FrameHeader, FrameKind, FrameStatus, Request};
    use dashboard_host_validation::probe_captures::{USB_PID, USB_PRODUCT, USB_VID, decode_json};
    use serialport::{Error as SerialError, ErrorKind, SerialPortInfo, SerialPortType, UsbPortInfo};

    use super::{PAYLOAD_MAX, port_argument, read_capture, status_label, transaction};

    /// The empty command line requests automatic selection. Only a flag-name pair overrides it.
    ///
    /// # Panics
    /// Fails if a malformed port option can trigger the next enumeration step.
    #[test]
    fn explicit_port_requires_one_nonempty_name() {
        assert_eq!(port_argument(&[]), Ok(None), "automatic selection");
        assert_eq!(port_argument(&["--port", "COM17"]), Ok(Some("COM17")), "exact name");
        for bad in [
            &["--port"][..],
            &["--port", ""],
            &["port", "COM17"],
            &["--port", "COM17", "extra"],
        ] {
            assert!(port_argument(bad).is_err(), "unexpected override {bad:?}");
        }
    }

    /// The wire status maps to a stable spelling in the human-readable list.
    ///
    /// # Panics
    /// Fails if a status is mislabeled or silently merged with another.
    #[test]
    fn slot_status_labels_cover_the_wire_vocabulary() {
        for (status, label) in [
            (FrameStatus::Ok, "Ok"),
            (FrameStatus::Empty, "Empty"),
            (FrameStatus::Corrupt, "Corrupt"),
            (FrameStatus::Unsupported, "Unsupported"),
            (FrameStatus::Busy, "Busy"),
            (FrameStatus::InvalidRequest, "InvalidRequest"),
            (FrameStatus::StorageError, "StorageError"),
        ] {
            assert_eq!(status_label(status), label, "wire status");
        }
    }

    /// Selection errors never open the stream. A matched port accepts exactly one LIST
    /// before four empty slots and the terminal frame. No USB device is accessed.
    ///
    /// # Errors
    /// Returns the failed setup, selection, wire encoding or reply invariant.
    #[test]
    fn transaction_stops_at_selection_and_commits_one_list() -> Result<(), String> {
        use super::checks::{Checked as _, check, check_eq};
        let candidate = SerialPortInfo {
            port_name: "COM17".into(),
            port_type: SerialPortType::UsbPort(UsbPortInfo {
                vid: USB_VID,
                pid: USB_PID,
                product: Some(USB_PRODUCT.into()),
                serial_number: None,
                manufacturer: None,
                location: None,
                interface: None,
            }),
        };
        for ports in [
            Err(SerialError::new(ErrorKind::NoDevice, "no inventory")),
            Ok(Vec::new()),
            Ok(vec![candidate.clone(), candidate.clone()]),
        ] {
            let mut opened = false;
            let response = transaction(Request::List, None, ports, |_| {
                opened = true;
                Ok(Cursor::new(Vec::new()))
            });
            check!(!opened && response.is_err(), "selection failure opened a stream");
        }
        let failed_open = transaction(Request::List, Some("COM17"), Ok(vec![candidate.clone()]), |name| {
            Err::<Cursor<Vec<u8>>, _>(format!("DTR {name}"))
        });
        check_eq!(failed_open.err().as_deref(), Some("DTR COM17"));
        let command = b"BLECAP LIST\n";
        let mut bytes = vec![0_u8; command.len()];
        for slot in 0..4 {
            let frame = FrameHeader::new(FrameKind::ListEntry, FrameStatus::Empty, Some(slot), 0, &[]).checked()?;
            bytes.extend_from_slice(&frame.encode().checked()?);
        }
        let end = FrameHeader::new(FrameKind::End, FrameStatus::Ok, None, 0, &[]).checked()?;
        bytes.extend_from_slice(&end.encode().checked()?);
        let mut stream = Cursor::new(bytes);
        let replies = transaction(Request::List, None, Ok(vec![candidate]), |name| {
            check_eq!(name, "COM17");
            Ok(&mut stream)
        })?;
        check_eq!(replies.len(), 4);
        check!(replies.iter().all(|reply| reply.header.status == FrameStatus::Empty));
        check_eq!(stream.position(), u64::try_from(stream.get_ref().len()).checked()?);
        check_eq!(stream.get_ref().get(..command.len()), Some(command.as_slice()));
        Ok(())
    }

    /// A full payload reaches the decoder, while an extra byte preserves its original rejection.
    ///
    /// # Panics
    ///
    /// A changed file boundary, error message or excess read fails this check.
    #[test]
    fn offline_input_rejects_only_after_the_last_allowed_byte() {
        let exact = vec![0_u8; PAYLOAD_MAX];
        assert_eq!(read_capture(exact.as_slice()), Ok(exact), "full capacity");
        let oversized = vec![0_u8; PAYLOAD_MAX + 2];
        let mut input = oversized.as_slice();
        let rejected = read_capture(&mut input);
        assert_eq!(input.len(), 1, "read one sentinel byte");
        assert_eq!(
            rejected.as_ref().err(),
            decode_json(&oversized).as_ref().err(),
            "decoder rejection"
        );
        assert_eq!(
            rejected.err().as_deref(),
            Some("capture schema rejected: TooLarge"),
            "stable message"
        );
    }
}
