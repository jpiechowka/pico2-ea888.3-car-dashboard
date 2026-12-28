//! Fixed read-only RP2350 JEDEC transaction, shared with host protocol tests.
//!
//! The caller must already own QMI in RAM with XIP exited and watchdog armed.
//! `None` leaves unknown hardware state: fail-stop in RAM, never return to XIP.

/// Direct-QMI clock divider 12 in `DIRECT_CSR`'s CLKDIV field.
pub(super) const TIMING: u32 = 12 << 22;
/// `DIRECT_CSR` enable bit; switches away from normal memory-mapped transactions.
pub(super) const EN: u32 = 1;
/// `DIRECT_CSR` forced CS0 assertion bit, held across the JEDEC command/reply.
pub(super) const CS0: u32 = 4;
/// `DIRECT_CSR` status bit indicating active direct transaction work.
pub(super) const BUSY: u32 = 2;
/// `DIRECT_CSR` status bit indicating no room in the transmit FIFO.
pub(super) const TXFULL: u32 = 1 << 10;
/// `DIRECT_CSR` status bit indicating an empty transmit FIFO.
pub(super) const TXEMPTY: u32 = 1 << 11;
/// `DIRECT_CSR` status bit indicating no received byte is available.
pub(super) const RXEMPTY: u32 = 1 << 16;

/// SRAM-only QMI direct-register boundary; implementors must not fetch from XIP
/// while direct mode owns the bus, including helper code and referenced constants.
pub(super) trait Io {
    /// Writes raw `DIRECT_CSR` `value`, including timing/enable/chip-select controls.
    fn control(
        &mut self,
        value: u32,
    );
    /// Returns the current `DIRECT_CSR` status/control word without clearing FIFO data.
    fn status(&mut self) -> u32;
    /// Enqueues one direct-transfer `byte`; caller has checked that TX is not full.
    fn write(
        &mut self,
        byte: u8,
    );
    /// Returns and consumes one received byte; caller has checked RX is nonempty.
    fn read(&mut self) -> u8;
}

#[inline]
/// Polls `io` until every bit in `clear` is zero, decrementing shared `polls`
/// before each read.
///
/// Require all `set` bits in that same observation. Missing
/// bits fail immediately, without a second status read or a FIFO drain. Return
/// None on failure or exhaustion. Zero budget performs no register read.
fn wait(
    io: &mut impl Io,
    polls: &mut u32,
    clear: u32,
    set: u32,
) -> Option<()> {
    loop {
        *polls = polls.checked_sub(1)?;
        let status = io.status();
        if status & clear == 0 {
            return (status & set == set).then_some(());
        }
    }
}

#[inline]
/// Reads JEDEC 0x9f through SRAM-safe `io` using at most `polls` total status polls.
///
/// Returns the three response bytes packed manufacturer-first into 24 bits after
/// idle/empty checks and explicit CS release/direct-mode disable. None leaves
/// unknown bus state: caller must fail-stop in RAM, never resume XIP or retry as
/// if cleanup succeeded. The poll budget bounds software polls, not a stalled bus.
/// The final image must pass the reviewed SRAM-body gate before this path is used.
pub(super) fn read_id(
    io: &mut impl Io,
    mut polls: u32,
) -> Option<u32> {
    io.control(TIMING | EN);
    wait(io, &mut polls, BUSY, TXEMPTY | RXEMPTY)?;
    io.control(TIMING | EN | CS0);
    let mut id = 0;
    for index in 0_u8..4 {
        wait(io, &mut polls, TXFULL, 0)?;
        io.write(if index == 0 { 0x9F } else { 0 });
        wait(io, &mut polls, RXEMPTY, 0)?;
        let byte = io.read();
        if index != 0 {
            id = (id << 8_u32) | u32::from(byte);
        }
    }
    wait(io, &mut polls, BUSY, TXEMPTY | RXEMPTY)?;
    // Explicitly release CS0 as well as disabling direct mode, only after idle.
    io.control(TIMING);
    Some(id)
}
