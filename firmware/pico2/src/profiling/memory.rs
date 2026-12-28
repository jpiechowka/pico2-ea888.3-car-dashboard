//! Conservative main-SRAM accounting and instantaneous stack-pointer observations.
//!
//! # Examples
//!
//! ```
//! use dashboard_pico2::memory::{CORE1_STACK_BYTES, FRAMEBUFFER_SIZE};
//! assert_eq!(FRAMEBUFFER_SIZE, 153_600_usize, "one RGB565 buffer");
//! assert_eq!(CORE1_STACK_BYTES, 32_u32 * 1024, "separate core one stack");
//! ```
use core::arch::asm;

use dashboard_core::stack_samples::StackSamples;

use crate::display::framebuffer::FRAME_BYTES;

/// Start of the admitted 512 KiB main SRAM bank range.
const RAM_START: u32 = 0x2000_0000;
/// Bytes admitted in main SRAM; the two separate 4 KiB banks are not counted.
const RAM_SIZE: u32 = 512 * 1024;
/// Exclusive end of the main SRAM range and initial core0 stack top.
const RAM_END: u32 = RAM_START + RAM_SIZE;

/// Observe this core's SP without reading the memory to which it points.
/// Returns the raw current stack address; this is not a continuous high-water mark.
///
/// # Examples
///
/// Requires the dashboard linker script and execution on the core 0 main stack.
///
/// ```no_run
/// use dashboard_pico2::memory::{core0_stack_bounds, stack_pointer};
/// let (bottom, top) = core0_stack_bounds();
/// let sample = stack_pointer();
/// assert!(
///     (bottom..=top).contains(&sample),
///     "sample within core zero stack"
/// );
/// ```
#[inline]
#[must_use = "Check the sample against the calling core's stack reservation."]
pub fn stack_pointer() -> u32 {
    let stack_ptr: u32;
    // SAFETY: M33 MOV reads this core's SP into a general register. It does
    // not dereference the address, change flags, push or adjust either stack.
    unsafe {
        asm!("mov {}, sp", out(reg) stack_ptr, options(nomem, nostack, preserves_flags));
    }
    stack_ptr
}

/// Bytes in one RGB565 framebuffer; two fixed buffers are allocated by the application.
pub const FRAMEBUFFER_SIZE: usize = FRAME_BYTES;

/// Single definition used by the core 1 stack allocation and diagnostic bounds.
pub const CORE1_STACK_BYTES: u32 = 32 * 1024;

#[derive(Clone, Copy, Debug, Default)]
/// Main-SRAM static allocation and one stack sample, in bytes.
///
/// # Examples
///
/// Requires the RP2350 linker symbols and execution on core 0.
///
/// ```no_run
/// use dashboard_pico2::memory::MemoryStats;
/// let stats = MemoryStats::collect();
/// assert_eq!(
///     stats.static_ram.checked_add(stats.stack_total),
///     Some(stats.ram_total),
///     "main bank accounting"
/// );
/// ```
pub struct MemoryStats {
    /// Depth below core0 stack top, or `None` when SP is outside the admitted stack.
    pub stack_used: Option<u32>,
    /// Space from static allocation end to SRAM end; includes stack and free headroom.
    pub stack_total: u32,
    /// Linked initialized/uninitialized static bytes below the heap boundary.
    pub static_ram: u32,
    /// Conservative 512 KiB main-SRAM size, excluding the small auxiliary banks.
    pub ram_total: u32,
}

/// Return the linked core0 stack bottom and initial top as byte addresses.
///
/// The image gate independently checks both symbols against main SRAM.
/// Using the actual top prevents a tool with a different linker script
/// from reporting a fabricated stack size.
///
/// # Examples
///
/// Requires an image linked with the dashboard or probe memory layout.
///
/// ```no_run
/// use dashboard_pico2::memory::core0_stack_bounds;
/// let (bottom, top) = core0_stack_bounds();
/// assert_eq!(top, 0x2008_0000_u32, "end of striped SRAM");
/// assert!(bottom < top, "nonempty stack");
/// ```
#[inline]
#[must_use = "Use both bounds when validating a stack sample."]
pub fn core0_stack_bounds() -> (u32, u32) {
    // The linker script memory.x anchors __sheap at the aligned end of static data.
    // link.x defines _stack_start. Neither symbol is read as a byte or
    // dereferenced. In particular the top may point one past main RAM.
    unsafe extern "C" {
        /// First byte above linked, aligned static main-SRAM storage.
        static __sheap: u8;
        /// Linker-selected initial core0 stack top.
        static _stack_start: u8;
    }
    // The M33 ABI uses exactly four address bytes. Converting the full byte
    // arrays makes a different pointer width a compile error, never a truncation.
    (
        u32::from_le_bytes((&raw const __sheap).addr().to_le_bytes()),
        u32::from_le_bytes((&raw const _stack_start).addr().to_le_bytes()),
    )
}

impl MemoryStats {
    /// Returns linker-derived static bounds and the current core0 stack sample.
    ///
    /// Call on core 0 for meaningful stack ownership. Stack depth is unavailable
    /// outside the linked reservation. No scan or continuous high-water measurement occurs.
    ///
    /// # Panics
    /// Panic if the linked stack top is not the end of main SRAM or `__sheap`
    /// lies outside the admitted main bank range.
    ///
    /// # Examples
    ///
    /// Requires a linked image executing on the reserved core 0 main stack.
    ///
    /// ```no_run
    /// use dashboard_pico2::memory::MemoryStats;
    /// let stats = MemoryStats::collect();
    /// assert_eq!(stats.ram_total, 512_u32 * 1024, "auxiliary banks excluded");
    /// assert!(
    ///     matches!(stats.stack_used, Some(depth) if depth <= stats.stack_total),
    ///     "in-range sample"
    /// );
    /// ```
    #[inline]
    #[must_use = "Use the stack sample together with its linked bounds."]
    pub fn collect() -> Self {
        let stack_ptr = stack_pointer();
        // memory.x explicitly anchors this to aligned __euninit. The runtime's
        // default location counter is moved into FLASH by our boot-info section.
        let (static_end, stack_top) = core0_stack_bounds();
        assert_eq!(stack_top, RAM_END, "unexpected linked core0 stack top");
        assert!((RAM_START..=RAM_END).contains(&static_end), "invalid static RAM end");

        let stack_used = StackSamples::new(static_end, RAM_END).and_then(|mut sample| sample.observe(stack_ptr));

        let static_ram = static_end.strict_sub(RAM_START);
        let stack_total = RAM_SIZE.strict_sub(static_ram);

        Self {
            stack_used,
            stack_total,
            static_ram,
            ram_total: RAM_SIZE,
        }
    }
}
