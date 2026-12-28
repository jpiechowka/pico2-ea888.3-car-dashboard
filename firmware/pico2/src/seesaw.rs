//! Shared Adafruit 5880 seesaw transport; callers own retry and stall recovery.
//!
//! Calls retain exclusive I2C0 ownership across register selection and its delay.
//! Never timeout-drop live I2C: this locked HAL has no transfer-drop cleanup.
//! [Encoder wiring](https://learn.adafruit.com/adafruit-i2c-qt-rotary-encoder/pinouts).
//!
//! # Examples
//!
//! A rejected HAL write retains its cause. A caller can distinguish this
//! from a local length check that returned before the bus operation.
//!
//! ```
//! use dashboard_pico2::seesaw::EncoderError;
//! use embassy_rp::i2c::Error;
//! let failure = EncoderError::from(Error::InvalidWriteBufferLength);
//! assert!(
//!     matches!(failure, EncoderError::Bus(Error::InvalidWriteBufferLength)),
//!     "preserve write error"
//! );
//! ```
use dashboard_core::input_model::{decode_encoder_delta, valid_encoder_identity};
use embassy_rp::i2c::{Async, Error, I2c};
use embassy_rp::peripherals::I2C0;
use embassy_time::Timer;
use embedded_hal_async::i2c::I2c as _;

/// Default I2C address for the Adafruit 5880 encoder breakout.
const SEESAW_ADDR: u8 = 0x36;

// Module base addresses
/// Seesaw status/identity module selector.
const SEESAW_STATUS_BASE: u8 = 0x00;
/// Seesaw bulk GPIO module selector.
const SEESAW_GPIO_BASE: u8 = 0x01;
/// Seesaw quadrature encoder module selector.
const SEESAW_ENCODER_BASE: u8 = 0x11;

// Status functions
/// One-byte hardware identity register.
const SEESAW_STATUS_HW_ID: u8 = 0x01;
/// Four-byte big-endian product/version identity register.
const SEESAW_STATUS_VERSION: u8 = 0x02;

// GPIO functions
/// Clear GPIO direction bits to select inputs.
const SEESAW_GPIO_DIRCLR_BULK: u8 = 0x03;
/// Read all 32 GPIO input bits, big-endian.
const SEESAW_GPIO_BULK: u8 = 0x04;
/// Set GPIO output/pull-selection bits.
const SEESAW_GPIO_BULK_SET: u8 = 0x05;
/// Enable pull resistors for bits selected by the big-endian mask.
const SEESAW_GPIO_PULLENSET: u8 = 0x0B;

// Encoder functions
/// Absolute signed encoder position; initialization writes zero.
const SEESAW_ENCODER_POSITION: u8 = 0x30;
/// Read-and-clear signed movement since the preceding delta read.
const SEESAW_ENCODER_DELTA: u8 = 0x40;

/// GPIO pin number for the encoder's built-in push button (on the seesaw).
const SS_SWITCH_PIN: u8 = 24;

#[derive(Clone, Copy, Debug)]
/// Transport, device-identity, or bounded local-command rejection.
///
/// # Examples
///
/// ```rust
/// use dashboard_pico2::seesaw::EncoderError;
/// use embassy_rp::i2c::Error;
/// let failure = EncoderError::from(Error::InvalidReadBufferLength);
/// assert!(
///     matches!(failure, EncoderError::Bus(Error::InvalidReadBufferLength)),
///     "preserve the HAL cause"
/// );
/// ```
pub enum EncoderError {
    /// I2C failure; an error return alone does not establish bus idle.
    Bus(
        /// Original locked-HAL I2C error.
        Error,
    ),
    /// Hardware ID or product-version prefix is not the admitted seesaw device.
    Identity,
    /// Local register payload/read length is outside the fixed four-byte bound.
    Length,
}
impl From<Error> for EncoderError {
    /// Returns the transport wrapper for `error`, preserving the original cause.
    #[inline]
    fn from(error: Error) -> Self { Self::Bus(error) }
}

// ---------------------------------------------------------------------------
// Low-level seesaw I2C helpers
// ---------------------------------------------------------------------------

/// Send `base`, `func` and zero to four `data` bytes over exclusive `i2c`.
/// Return unit after STOP. Await completion because dropping the write does not clear queued bytes.
///
/// # Errors
///
/// Reject longer payloads before I/O. Propagate a bus abort without retry.
/// A prefix may already have reached the device.
///
/// A rejected product identity prevents all configuration writes. The host verifies the identity predicate only.
/// See [`encoder_identity_endianness_direction_and_corruption_are_checked`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/host/tests/input_bounds.rs).
async fn seesaw_write(
    i2c: &mut I2c<'_, I2C0, Async>,
    base: u8,
    func: u8,
    data: &[u8],
) -> Result<(), EncoderError> {
    if data.len() > 4 {
        return Err(EncoderError::Length);
    }
    let mut buf = [0_u8; 6];
    buf[0] = base;
    buf[1] = func;
    // At most four data bytes follow the two selector bytes.
    let len = data.len().strict_add(2);
    buf.get_mut(2..len).ok_or(EncoderError::Length)?.copy_from_slice(data);
    let command = buf.get(..len).ok_or(EncoderError::Length)?;
    i2c.write(SEESAW_ADDR, command).await?;
    Ok(())
}

/// Fill one to four bytes of `buf` from register `base`/`func` on exclusive `i2c`.
///
/// Complete the selector write with STOP, wait 500 microseconds, then read
/// the requested byte count. Return unit on success. Never cancel during I/O.
///
/// # Errors
///
/// Reject an empty or oversized destination before selecting the register.
/// Propagate transport failures. The selector or a partial read can already
/// have changed device state, so the caller must not trust a failed read.
///
/// Four bytes from the delta register must decode in big-endian order. The host checks the decoder only.
/// See [`encoder_identity_endianness_direction_and_corruption_are_checked`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/host/tests/input_bounds.rs).
async fn seesaw_read(
    i2c: &mut I2c<'_, I2C0, Async>,
    base: u8,
    func: u8,
    buf: &mut [u8],
) -> Result<(), EncoderError> {
    if buf.is_empty() || buf.len() > 4 {
        return Err(EncoderError::Length);
    }
    i2c.write(SEESAW_ADDR, &[base, func]).await?;
    Timer::after_micros(500).await;
    i2c.read(SEESAW_ADDR, buf).await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Encoder initialization
// ---------------------------------------------------------------------------

/// Validate the seesaw identity and initialize the encoder on exclusive `i2c`.
///
/// Require hardware ID 0x55 and big-endian product prefix 4991. Set GPIO 24
/// to input with pull-up and return unit after writing a zero position.
/// Await the entire sequence without cancelling a live transaction.
///
/// # Errors
///
/// Reject an unknown identity before GPIO or position changes. A transport
/// error stops the sequence without rolling back earlier writes.
///
/// # Examples
///
/// Requires an idle Adafruit 5880 on GP4 and GP5 with the button released.
///
/// ```no_run
/// use dashboard_pico2::seesaw::{EncoderError, init_encoder, read_button, read_delta};
/// use embassy_executor::Executor;
/// use embassy_rp::config::Config;
/// use embassy_rp::i2c::{Async, Config as I2cConfig, I2c, InterruptHandler};
/// use embassy_rp::peripherals::I2C0;
/// use static_cell::StaticCell;
/// embassy_rp::bind_interrupts!(struct Irqs{I2C0_IRQ=>InterruptHandler<I2C0>;});
/// /// Check a stationary encoder after power-up.
/// ///
/// /// # Panics
/// /// Stops if the fixed register lengths are rejected or the idle sample is wrong.
/// #[embassy_executor::task]
/// async fn sample(mut bus: I2c<'static, I2C0, Async>) {
///     embassy_time::Timer::after_millis(50).await;
///     let initialized = init_encoder(&mut bus).await;
///     if initialized.is_err() {
///         assert!(
///             matches!(initialized, Err(EncoderError::Bus(_) | EncoderError::Identity)),
///             "fixed register lengths"
///         );
///         return;
///     }
///     assert!(
///         matches!(read_delta(&mut bus).await, Ok(Some(0_i32))),
///         "stationary encoder"
///     );
///     assert!(matches!(read_button(&mut bus).await, Ok(false)), "button released");
/// }
/// /// Thread-mode executor for this standalone smoke test.
/// static EXECUTOR: StaticCell<Executor> = StaticCell::new();
/// let board = embassy_rp::init(Config::default());
/// let bus = I2c::new_async(board.I2C0, board.PIN_5, board.PIN_4, Irqs, I2cConfig::default());
/// let token = sample(bus);
/// assert!(token.is_ok(), "one encoder task");
/// if let Ok(task) = token {
///     EXECUTOR.init(Executor::new()).run(|spawner| spawner.spawn(task));
/// }
/// ```
#[inline]
pub async fn init_encoder(i2c: &mut I2c<'_, I2C0, Async>) -> Result<(), EncoderError> {
    // Read hardware ID to verify the seesaw is present
    let mut hw_id = [0_u8; 1];
    seesaw_read(i2c, SEESAW_STATUS_BASE, SEESAW_STATUS_HW_ID, &mut hw_id).await?;
    let mut version = [0_u8; 4];
    seesaw_read(i2c, SEESAW_STATUS_BASE, SEESAW_STATUS_VERSION, &mut version).await?;
    if !valid_encoder_identity(hw_id[0], version) {
        return Err(EncoderError::Identity);
    }

    // Configure button pin (SS_SWITCH=24) as input with pull-up
    let pin_mask = (1_u32 << SS_SWITCH_PIN).to_be_bytes();

    // Set as input (clear direction bit)
    seesaw_write(i2c, SEESAW_GPIO_BASE, SEESAW_GPIO_DIRCLR_BULK, &pin_mask).await?;

    // Enable pull-up
    seesaw_write(i2c, SEESAW_GPIO_BASE, SEESAW_GPIO_PULLENSET, &pin_mask).await?;

    // Drive high to select pull-up (not pull-down)
    seesaw_write(i2c, SEESAW_GPIO_BASE, SEESAW_GPIO_BULK_SET, &pin_mask).await?;

    // Reset encoder position to zero
    let zero = 0_i32.to_be_bytes();
    seesaw_write(i2c, SEESAW_ENCODER_BASE, SEESAW_ENCODER_POSITION, &zero).await?;

    Ok(())
}

/// Read and clear the signed big-endian detent delta on exclusive `i2c`.
///
/// Return sign-normalized movement within -128..=128 or `None` for an
/// implausible reading. Even a rejected delta has been consumed.
///
/// # Errors
///
/// Propagate bus failures. An interrupted read may have cleared movement.
/// Do not cancel or automatically replay a live transaction.
///
/// # Examples
///
/// Requires an idle Adafruit 5880 on GP4 and GP5 with the button released.
///
/// ```no_run
/// use dashboard_pico2::seesaw::{EncoderError, init_encoder, read_button, read_delta};
/// use embassy_executor::Executor;
/// use embassy_rp::config::Config;
/// use embassy_rp::i2c::{Async, Config as I2cConfig, I2c, InterruptHandler};
/// use embassy_rp::peripherals::I2C0;
/// use static_cell::StaticCell;
/// embassy_rp::bind_interrupts!(struct Irqs{I2C0_IRQ=>InterruptHandler<I2C0>;});
/// /// Check a stationary encoder after power-up.
/// ///
/// /// # Panics
/// /// Stops if the fixed register lengths are rejected or the idle sample is wrong.
/// #[embassy_executor::task]
/// async fn sample(mut bus: I2c<'static, I2C0, Async>) {
///     embassy_time::Timer::after_millis(50).await;
///     let initialized = init_encoder(&mut bus).await;
///     if initialized.is_err() {
///         assert!(
///             matches!(initialized, Err(EncoderError::Bus(_) | EncoderError::Identity)),
///             "fixed register lengths"
///         );
///         return;
///     }
///     let delta = read_delta(&mut bus).await;
///     if delta.is_err() {
///         assert!(matches!(delta, Err(EncoderError::Bus(_))), "fixed width read");
///         return;
///     }
///     assert!(matches!(delta, Ok(Some(0_i32))), "stationary encoder");
///     assert!(matches!(read_button(&mut bus).await, Ok(false)), "button released");
/// }
/// /// Thread-mode executor for this standalone smoke test.
/// static EXECUTOR: StaticCell<Executor> = StaticCell::new();
/// let board = embassy_rp::init(Config::default());
/// let bus = I2c::new_async(board.I2C0, board.PIN_5, board.PIN_4, Irqs, I2cConfig::default());
/// let token = sample(bus);
/// assert!(token.is_ok(), "one encoder task");
/// if let Ok(task) = token {
///     EXECUTOR.init(Executor::new()).run(|spawner| spawner.spawn(task));
/// }
/// ```
#[inline]
pub async fn read_delta(i2c: &mut I2c<'_, I2C0, Async>) -> Result<Option<i32>, EncoderError> {
    let mut buf = [0_u8; 4];
    seesaw_read(i2c, SEESAW_ENCODER_BASE, SEESAW_ENCODER_DELTA, &mut buf).await?;
    Ok(decode_encoder_delta(buf))
}

/// Sample the active-low encoder button on exclusive `i2c`.
///
/// Return `true` when GPIO 24 is low in the big-endian GPIO word. The caller
/// handles debounce and edge detection. Await completion without cancellation.
///
/// # Errors
///
/// A transport failure leaves the button state unavailable.
///
/// # Examples
///
/// Requires an idle Adafruit 5880 on GP4 and GP5 with the button released.
///
/// ```no_run
/// use dashboard_pico2::seesaw::{EncoderError, init_encoder, read_button, read_delta};
/// use embassy_executor::Executor;
/// use embassy_rp::config::Config;
/// use embassy_rp::i2c::{Async, Config as I2cConfig, I2c, InterruptHandler};
/// use embassy_rp::peripherals::I2C0;
/// use static_cell::StaticCell;
/// embassy_rp::bind_interrupts!(struct Irqs{I2C0_IRQ=>InterruptHandler<I2C0>;});
/// /// Check a stationary encoder after power-up.
/// ///
/// /// # Panics
/// /// Stops if the fixed register lengths are rejected or the idle sample is wrong.
/// #[embassy_executor::task]
/// async fn sample(mut bus: I2c<'static, I2C0, Async>) {
///     embassy_time::Timer::after_millis(50).await;
///     let initialized = init_encoder(&mut bus).await;
///     if initialized.is_err() {
///         assert!(
///             matches!(initialized, Err(EncoderError::Bus(_) | EncoderError::Identity)),
///             "fixed register lengths"
///         );
///         return;
///     }
///     assert!(
///         matches!(read_delta(&mut bus).await, Ok(Some(0_i32))),
///         "stationary encoder"
///     );
///     let button = read_button(&mut bus).await;
///     if button.is_err() {
///         assert!(matches!(button, Err(EncoderError::Bus(_))), "fixed width read");
///     } else {
///         assert!(matches!(button, Ok(false)), "button released");
///     }
/// }
/// /// Thread-mode executor for this standalone smoke test.
/// static EXECUTOR: StaticCell<Executor> = StaticCell::new();
/// let board = embassy_rp::init(Config::default());
/// let bus = I2c::new_async(board.I2C0, board.PIN_5, board.PIN_4, Irqs, I2cConfig::default());
/// let token = sample(bus);
/// assert!(token.is_ok(), "one encoder task");
/// if let Ok(task) = token {
///     EXECUTOR.init(Executor::new()).run(|spawner| spawner.spawn(task));
/// }
/// ```
#[inline]
pub async fn read_button(i2c: &mut I2c<'_, I2C0, Async>) -> Result<bool, EncoderError> {
    let mut buf = [0_u8; 4];
    seesaw_read(i2c, SEESAW_GPIO_BASE, SEESAW_GPIO_BULK, &mut buf).await?;
    let gpio_state = u32::from_be_bytes(buf);
    // Active-low: bit is 0 when pressed
    Ok(gpio_state & (1 << SS_SWITCH_PIN) == 0)
}
