//! Sole SPI0/DC/CS owner for the PIM715 ST7789 panel.
//!
//! Normal completion means the locked HAL observed SPI idle, not panel scanout.
//! Do not drop a live command/payload future: there is no cancellation guard to
//! release CS, and HAL DMA drop waits synchronously for abort. The application
//! times out its completion channel while this owner retains the buffer.
//! [Manufacturer driver](https://github.com/pimoroni/pimoroni-pico/blob/main/drivers/st7789/st7789.cpp).
//!
//! The locked HAL's SPI error enum is empty. A stalled transfer may never
//! return. This check covers the mapping used in panel setup, not scanout.
//!
//! # Examples
//!
//! ```
//! use dashboard_pico2::display::transfer::madctl;
//! use dashboard_pico2::view_config::Orientation;
//! assert_ne!(
//!     madctl(Orientation::Landscape),
//!     madctl(Orientation::Portrait),
//!     "MADCTL must change when swapping axes"
//! );
//! ```
use core::fmt;

use dashboard_core::display::pipeline::after_first_poll;
use dashboard_core::display::transfer::{PanelBus, madctl};
use dashboard_core::view_config::Orientation;
use embassy_rp::gpio::Output;
use embassy_rp::peripherals::SPI0;
use embassy_rp::spi::{Async, Error, Spi};
use embassy_time::Timer;

/// Software reset command; initialization waits 150 ms afterward.
const SWRESET: u8 = 0x01;
/// Exit-sleep command.
const SLPOUT: u8 = 0x11;
/// Select normal display mode.
const NORON: u8 = 0x13;
/// Enable the panel's required inversion mode.
const INVON: u8 = 0x21;
/// Enable display output after format/orientation setup.
const DISPON: u8 = 0x29;
/// Begin pixel writes to the previously configured address window.
const RAMWR: u8 = 0x2C;
/// Set row/column order and mounting rotation.
const MADCTL: u8 = 0x36;
/// Select the RGB565 interface pixel format.
const COLMOD: u8 = 0x3A;
/// Configure RAM interface and RGB565 expansion behavior.
const RAMCTRL: u8 = 0xB0;

/// Exclusive panel bus owner; a pixel transaction keeps CS low until `end_pixels`.
///
/// # Examples
///
/// Requires the Pico 2 W and PIM715 with exclusive SPI0 and DMA channel 0.
///
/// ```no_run
/// use dashboard_pico2::display::transfer::PanelBus;
/// use dashboard_pico2::panel::St7789Flusher;
/// use embassy_rp::config::Config;
/// use embassy_rp::dma::InterruptHandler;
/// use embassy_rp::gpio::{Level, Output};
/// use embassy_rp::pac;
/// use embassy_rp::peripherals::DMA_CH0;
/// use embassy_rp::spi::{Config as SpiConfig, Spi};
///
/// embassy_rp::bind_interrupts!(struct Irqs{DMA_IRQ_0=>InterruptHandler<DMA_CH0>;});
/// let board = embassy_rp::init(Config::default());
/// let spi = Spi::new_txonly(
///     board.SPI0,
///     board.PIN_18,
///     board.PIN_19,
///     board.DMA_CH0,
///     Irqs,
///     SpiConfig::default(),
/// );
/// let dc = Output::new(board.PIN_16, Level::Low);
/// let cs = Output::new(board.PIN_17, Level::High);
/// let outputs = {
///     let mut panel = St7789Flusher::new(spi, dc, cs);
///     // Releasing an already idle bus must keep CS inactive.
///     PanelBus::end_pixels(&mut panel);
///     pac::SIO.gpio_out(0).value().read()
/// };
/// assert!(outputs & (1_u32 << 17_u32) != 0, "inactive chip select");
/// assert!(outputs & (1_u32 << 16_u32) == 0, "DC unchanged");
/// ```
pub struct St7789Flusher<'bus> {
    /// DMA-capable SPI0 transmitter retained across each awaited transfer.
    spi: Spi<'bus, SPI0, Async>,
    /// Low for command bytes, high for parameters and pixel payload.
    dc: Output<'bus>,
    /// Active-low chip select, explicitly restored on ordinary command errors.
    cs: Output<'bus>,
}

impl fmt::Debug for St7789Flusher<'_> {
    /// Return an owner summary without polling hardware or changing pin levels.
    ///
    /// # Errors
    /// Forward any error writing to `f`.
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("St7789Flusher").finish_non_exhaustive()
    }
}

impl<'bus> St7789Flusher<'bus> {
    /// Consumes `spi`, command/data `dc`, and active-low `cs` pins. Returns an
    /// uninitialized bus owner; caller supplies the peripheral clock and pin setup.
    ///
    /// # Examples
    ///
    /// Requires the Pico 2 W and PIM715 with exclusive SPI0 and DMA channel 0.
    ///
    /// ```no_run
    /// use core::fmt::Write;
    /// use dashboard_pico2::panel::St7789Flusher;
    /// use embassy_rp::config::Config;
    /// use embassy_rp::dma::InterruptHandler;
    /// use embassy_rp::gpio::{Level, Output};
    /// use embassy_rp::pac;
    /// use embassy_rp::peripherals::DMA_CH0;
    /// use embassy_rp::spi::{Config as SpiConfig, Spi};
    ///
    /// embassy_rp::bind_interrupts!(struct Irqs{DMA_IRQ_0=>InterruptHandler<DMA_CH0>;});
    /// let board = embassy_rp::init(Config::default());
    /// let spi = Spi::new_txonly(
    ///     board.SPI0,
    ///     board.PIN_18,
    ///     board.PIN_19,
    ///     board.DMA_CH0,
    ///     Irqs,
    ///     SpiConfig::default(),
    /// );
    /// let dc = Output::new(board.PIN_16, Level::Low);
    /// let cs = Output::new(board.PIN_17, Level::High);
    /// let mut description = heapless::String::<48>::new();
    /// let (outputs, written) = {
    ///     let panel = St7789Flusher::new(spi, dc, cs);
    ///     let pins = pac::SIO.gpio_out(0).value().read();
    ///     let result = Write::write_fmt(&mut description, format_args!("{panel:?}"));
    ///     (pins, result)
    /// };
    /// assert!(written.is_ok(), "bounded owner summary");
    /// assert!(description.starts_with("St7789Flusher"), "owner type");
    /// assert!(outputs & (1_u32 << 17_u32) != 0, "constructor leaves chip select idle");
    /// ```
    #[must_use = "retain exclusive ownership of SPI0 and the control pins"]
    #[inline]
    pub const fn new(
        spi: Spi<'bus, SPI0, Async>,
        dc: Output<'bus>,
        cs: Output<'bus>,
    ) -> Self {
        Self { spi, dc, cs }
    }

    /// Initialize RGB565 landscape mode and switch on the panel.
    ///
    /// Wait 150 ms after reset and 10 ms after each of sleep exit, inversion,
    /// normal mode and display on. Only `te-trace` enables vertical TE.
    /// Await completion before giving the owner to the flush task.
    ///
    /// # Errors
    ///
    /// Return the first transport error. Earlier commands may have taken effect.
    /// Cancelling a transfer can leave CS asserted and the SPI FIFOs uncleared.
    ///
    /// # Examples
    ///
    /// Requires the Pico 2 W and PIM715 with exclusive SPI0 and DMA channel 0.
    ///
    /// ```no_run
    /// use dashboard_pico2::panel::St7789Flusher;
    /// use embassy_executor::Executor;
    /// use embassy_rp::config::Config;
    /// use embassy_rp::dma::InterruptHandler;
    /// use embassy_rp::gpio::{Level, Output};
    /// use embassy_rp::pac;
    /// use embassy_rp::peripherals::DMA_CH0;
    /// use embassy_rp::spi::{Config as SpiConfig, Spi};
    /// use static_cell::StaticCell;
    ///
    /// embassy_rp::bind_interrupts!(struct Irqs{DMA_IRQ_0=>InterruptHandler<DMA_CH0>;});
    /// /// Run initialization once on this core.
    /// ///
    /// /// # Panics
    /// /// Stops on a failed panel setup transfer.
    /// #[embassy_executor::task]
    /// async fn initialize(mut panel: St7789Flusher<'static>) {
    ///     let result = St7789Flusher::init(&mut panel).await;
    ///     // Inspect the SIO latches, not the physical display.
    ///     let outputs = pac::SIO.gpio_out(0).value().read();
    ///     assert!(outputs & (1_u32 << 17_u32) != 0, "CS released even on a returned error");
    ///     assert!(
    ///         result.is_err() || outputs & (1_u32 << 16_u32) != 0,
    ///         "successful setup leaves DC high"
    ///     );
    ///     assert!(result.is_ok(), "panel setup write failed");
    /// }
    /// /// Thread-mode executor for this standalone smoke test.
    /// static EXECUTOR: StaticCell<Executor> = StaticCell::new();
    /// let board = embassy_rp::init(Config::default());
    /// let spi = Spi::new_txonly(
    ///     board.SPI0,
    ///     board.PIN_18,
    ///     board.PIN_19,
    ///     board.DMA_CH0,
    ///     Irqs,
    ///     SpiConfig::default(),
    /// );
    /// let dc = Output::new(board.PIN_16, Level::Low);
    /// let cs = Output::new(board.PIN_17, Level::High);
    /// let token = initialize(St7789Flusher::new(spi, dc, cs));
    /// assert!(token.is_ok(), "startup task capacity");
    /// if let Ok(task) = token {
    ///     EXECUTOR.init(Executor::new()).run(|spawner| spawner.spawn(task));
    /// }
    /// ```
    #[inline]
    pub async fn init(&mut self) -> Result<(), Error> {
        self.command(SWRESET, &[]).await?;
        Timer::after_millis(150).await;

        self.command(SLPOUT, &[]).await?;
        Timer::after_millis(10).await;

        self.command(COLMOD, &[0x55]).await?;
        // EPF=00: do not inject green's low bit into red/blue when expanding
        // RGB565. MCU mode and MSB-first byte order are preserved (Pimoroni #1040).
        self.command(RAMCTRL, &[0x00, 0xC0]).await?;

        self.command(MADCTL, &[madctl(Orientation::Landscape)]).await?;

        self.command(INVON, &[]).await?;
        Timer::after_millis(10).await;

        self.command(NORON, &[]).await?;
        Timer::after_millis(10).await;

        self.command(DISPON, &[]).await?;
        Timer::after_millis(10).await;

        // TEM=0 (datasheet Mode 1): vertical blank only. SWRESET above ensures
        // TE was disabled. Normal builds leave TE off; FRCTRL2 is unchanged.
        #[cfg(feature = "te-trace")]
        self.command(0x35, &[0x00]).await?;

        Ok(())
    }
}

impl PanelBus for St7789Flusher<'_> {
    /// SPI transport failure propagated by commands and payload transfers.
    type Error = Error;

    /// Sends `command` with DC low, then `parameters` with DC high. Returns the
    /// first SPI error or success, restoring CS high on either normal return.
    /// Dropping this future mid-transfer does not run that restoration.
    ///
    /// # Errors
    ///
    /// Return the first failed command or parameter write. A completed prefix is not rolled back.
    #[inline]
    async fn command(
        &mut self,
        command: u8,
        parameters: &[u8],
    ) -> Result<(), Error> {
        self.cs.set_low();
        self.dc.set_low();
        let result = async {
            self.spi.write(&[command]).await?;
            self.dc.set_high();
            if !parameters.is_empty() {
                self.spi.write(parameters).await?;
            }
            Ok(())
        }
        .await;
        self.cs.set_high();
        result
    }

    /// Sends RAMWR and leaves CS low/DC high on success for following pixel bytes.
    /// Returns a SPI error with CS restored high when the command fails.
    ///
    /// # Errors
    ///
    /// A failed RAMWR write deasserts CS. Cancellation cannot guarantee this cleanup.
    #[inline]
    async fn begin_pixels(&mut self) -> Result<(), Error> {
        self.cs.set_low();
        self.dc.set_low();
        if let Err(error) = self.spi.write(&[RAMWR]).await {
            self.cs.set_high();
            return Err(error);
        }
        self.dc.set_high();
        Ok(())
    }

    /// Writes wire-order RGB565 `bytes`, retaining their borrow until HAL return.
    /// Invokes `on_started`, when present, after the payload future's first poll;
    /// this observes software arming, not a measured first SCK edge. Returns the
    /// HAL result and leaves CS asserted for `end_pixels`.
    ///
    /// # Errors
    ///
    /// A failed payload may have changed pixels. The caller must end the transaction
    /// on a normal error return and cannot assume dropping DMA makes the bus reusable.
    #[inline]
    async fn pixels<F>(
        &mut self,
        bytes: &[u8],
        on_started: Option<F>,
    ) -> Result<(), Error>
    where
        F: FnOnce(),
    {
        after_first_poll(self.spi.write(bytes), || {
            if let Some(callback) = on_started {
                callback();
            }
        })
        .await
    }

    /// Releases CS after the caller has awaited all pixel writes; does not wait
    /// for DMA or repair a canceled transfer on its own.
    #[inline]
    fn end_pixels(&mut self) { self.cs.set_high(); }
}
