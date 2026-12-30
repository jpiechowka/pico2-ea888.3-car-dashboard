"""Compile actual target API ownership guards, with an accepted control case."""

import json
import os
from pathlib import Path
import sys

from cargo_diagnostics import compiler_errors

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT.parent / "host/scripts"))
from owned_process import run_checked  # noqa: E402

# Each compile-only example is a real crate root and inherits firmware lint
# settings. It is never linked, flashed or started. Keep the positive and
# negative controls identical except for the ownership constraint under test.
COMMON = """#![feature(
    marked_unchecked_type_aliases, multiple_supertrait_upcastable, must_not_suspend,
    non_exhaustive_omitted_patterns_lint, strict_provenance_lints,
    supertrait_item_shadowing, unqualified_local_imports
)]
#![no_std]
#![no_main]
//! Compile-only checks for UART0 and IRQ ring ownership. Never run this fixture.
use panic_probe as _;
use embassy_rp::{peripherals as p, bind_interrupts};
use embassy_rp::uart::{BufferedUart, BufferedInterruptHandler, Config};
use static_cell::ConstStaticCell;
bind_interrupts!(
    /// Exclusive UART0 interrupt binding for this fixture.
    struct Irqs { UART0_IRQ => BufferedInterruptHandler<p::UART0>; }
);
"""

TX = "static TX: ConstStaticCell<[u8; 16]> = ConstStaticCell::new([0; 16]); let tx = TX.take();"
RX = "static RX: ConstStaticCell<[u8; 16]> = ConstStaticCell::new([0; 16]); let rx = RX.take();"
ENTRY = """
/// Type-check construction, use and destruction of the port on a single core.
#[cortex_m_rt::entry]
fn main() -> ! {
    let peripherals = embassy_rp::init(Default::default());
"""
END = """
    drop(port);
    loop { cortex_m::asm::wfi(); }
}
"""


def constructor(*, local: str = "", reborrow: bool = False) -> str:
    """Replace only the selected static resource with a borrow tied to the entry frame."""
    uart = (
        "let mut owner = peripherals.UART0; let uart = owner.reborrow();"
        if reborrow
        else "let uart = peripherals.UART0;"
    )
    tx = "let mut ring = [0;16]; let tx = &mut ring;" if local == "tx" else TX
    rx = "let mut ring = [0;16]; let rx = &mut ring;" if local == "rx" else RX
    return (
        ENTRY
        + uart
        + tx
        + rx
        + """
    let port = BufferedUart::new(uart, peripherals.PIN_0, peripherals.PIN_1, Irqs, tx, rx, Config::default());
"""
    )


def conversion(lifetime: str) -> str:
    """Check that only an owned static blocking peripheral can become buffered."""
    return (
        """
use embassy_rp::uart::{Uart, Blocking};
/// Convert the blocking UART0 `uart` using exclusive static `tx` and `rx` rings.
fn convert(uart: Uart<"""
        + lifetime
        + """, Blocking>, tx: &'static mut [u8], rx: &'static mut [u8]) -> BufferedUart {
    uart.into_buffered::<p::UART0>(Irqs, tx, rx)
}
"""
        + ENTRY
        + TX
        + RX
        + """
    let blocking = Uart::new_blocking(peripherals.UART0, peripherals.PIN_0, peripherals.PIN_1, Config::default());
    let port = convert(blocking, tx, rx);
"""
    )


CASES = [
    ("static_control", constructor(), None),
    ("local_rx_storage", constructor(local="rx"), "E0597"),
    ("local_tx_storage", constructor(local="tx"), "E0597"),
    ("reborrowed_uart", constructor(reborrow=True), "E0597"),
    ("static_conversion", conversion("'static"), None),
    ("borrowed_conversion", conversion("'_"), "E0521"),
    (
        "send_to_other_core",
        constructor() + "fn require_send<T: Send>() {} require_send::<BufferedUart>();",
        "E0277",
    ),
    (
        "share_between_cores",
        constructor() + "fn require_sync<T: Sync>() {} require_sync::<BufferedUart>();",
        "E0277",
    ),
]


def main() -> None:
    examples = ROOT / "pico2/examples"
    examples.mkdir(exist_ok=True)
    name = f"__uart_guard_{os.getpid()}"
    path = examples / f"{name}.rs"
    # Never overwrite or delete a pre-existing user file.
    with path.open("x", encoding="utf-8"):
        pass
    results = []
    try:
        for label, source, expected in CASES:
            path.write_text(COMMON + source + END, encoding="utf-8")
            proc = run_checked(
                [
                    "cargo",
                    "check",
                    "--locked",
                    "-p",
                    "dashboard-pico2",
                    "--example",
                    name,
                    "--message-format=json",
                ],
                cwd=ROOT,
                timeout=600,
                capture_output=True,
            )
            errors = compiler_errors(proc.stdout)
            codes = {error.code for error in errors}
            passed = (
                proc.returncode == 0 and not errors
                if expected is None
                else proc.returncode != 0 and codes == {expected}
            )
            print(
                f"{label}: {'PASS' if passed else 'FAIL'} (exit {proc.returncode}, errors {codes})"
            )
            if not passed:
                print(proc.stderr)
                for error in errors:
                    print(error.rendered)
            results.append({"case": label, "expected_error": expected, "passed": passed})
    finally:
        path.unlink()
    output = ROOT / "target/uart-api-guards.json"
    output.parent.mkdir(parents=True, exist_ok=True)
    output.write_text(json.dumps(results, indent=2) + "\n", encoding="utf-8")
    raise SystemExit(0 if all(r["passed"] for r in results) else 1)


if __name__ == "__main__":
    main()
