//! Legacy advertising reports and bounded AD parsing without radio access.
//!
//! AD structures use length, type, then payload as specified by the
//! [Bluetooth Core Supplement, Part A](https://www.bluetooth.com/wp-content/uploads/Files/Specification/HTML/CSS_v14/out/en/core-supplementary-features/data-types-specification.html).
use core::fmt::{self, Debug, Formatter};

use heapless::String;

/// Appends two uppercase digits for `byte` to `text`, preserving leading zeros.
/// Returns unit when the complete pair fits.
///
/// # Errors
/// Occupying the final free byte can leave a single digit. Callers discard a
/// partial pair on capacity failure and never publish an incomplete address.
pub(super) fn push_hex<const N: usize>(
    text: &mut String<N>,
    byte: u8,
) -> Result<(), ()> {
    /// ASCII digits indexed by a single four-bit nibble.
    const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
    for digit in [byte >> 4_u32, byte & 15] {
        text.push(char::from(*DIGITS.get(usize::from(digit)).ok_or(())?))
            .map_err(|_full| ())?;
    }
    Ok(())
}

/// Address plus address type; equal octets with different types are different peers.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::Peer;
///
/// let peer = Peer {
///     address: [0xC0, 0xAB, 2, 3, 4, 5],
///     random: true,
/// };
/// let mut public = peer;
/// public.random = false;
/// assert_ne!(public, peer, "address type is part of identity");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Peer {
    /// Six address octets in display order, most significant octet first.
    pub address: [u8; 6],
    /// `true` for a random address; `false` for a public address.
    pub random: bool,
}
impl Peer {
    /// Returns `self`'s address as 17 uppercase, colon-separated ASCII bytes.
    ///
    /// The label omits address type. Compare the full [`Peer`] to identify a report.
    ///
    /// Six pairs of digits and five separators fit exactly. If the formatter
    /// ever refuses a write, return an empty label so a partial address cannot
    /// be mistaken for another peer.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::Peer;
    ///
    /// let peer = Peer {
    ///     address: [0xC0, 0xAB, 2, 3, 4, 5],
    ///     random: true,
    /// };
    /// assert_eq!(
    ///     peer.to_string().as_str(),
    ///     "C0:AB:02:03:04:05",
    ///     "display order"
    /// );
    /// ```
    #[inline]
    #[must_use = "the formatted label is returned without changing the address"]
    pub fn to_string(self) -> String<17> {
        let mut text = String::new();
        for (index, byte) in self.address.iter().enumerate() {
            if index != 0 && text.push(':').is_err() {
                return String::new();
            }
            if push_hex(&mut text, *byte).is_err() {
                return String::new();
            }
        }
        text
    }

    /// Returns `self`'s address-type label, using the high two address bits for random addresses.
    /// A resolvable label does not mean that this application resolved the address.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::Peer;
    ///
    /// let peer = Peer {
    ///     address: [0xC0, 0xAB, 2, 3, 4, 5],
    ///     random: true,
    /// };
    /// assert_eq!(peer.kind_label(), "Random static", "high bits 11");
    /// let mut public = peer;
    /// public.random = false;
    /// assert_eq!(
    ///     public.kind_label(),
    ///     "Public",
    ///     "ignore high bits on public addresses"
    /// );
    /// ```
    #[inline]
    #[must_use = "address classification is returned without modifying the peer"]
    pub const fn kind_label(self) -> &'static str {
        if !self.random {
            return "Public";
        }
        match self.address[0] >> 6 {
            3 => "Random static",
            1 => "Random resolvable",
            0 => "Random private",
            _ => "Random reserved",
        }
    }
}
/// Legacy controller report category used for catalogue admission.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::{Advertisement, Peer, ReportKind};
///
/// let peer = Peer {
///     address: [0xC0, 0, 0, 0, 0, 1],
///     random: true,
/// };
/// let response = Advertisement::new(peer, ReportKind::ScanResponse, -60, &[2, 1, 6], 7);
/// assert_eq!(
///     response.kind,
///     ReportKind::ScanResponse,
///     "the payload cannot change the event kind"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReportKind {
    /// Undirected connectable advertisement; may create a catalogue entry.
    Connectable,
    /// Directed connectable advertisement; may create a catalogue entry.
    Directed,
    /// Scan response; can supplement an already admitted peer only.
    ScanResponse,
    /// Unsupported or nonconnectable report; ignored by the catalogue.
    Other,
}
/// Owned byte prefix with explicit truncation; stores at most `min(N, 255)` bytes.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::Payload;
///
/// let prefix = Payload::<2>::new(b"abc");
/// assert_eq!(prefix.as_slice(), b"ab", "keep leading bytes");
/// assert!(prefix.truncated, "one byte omitted");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Payload<const N: usize> {
    /// Storage; only the prefix selected by `len` is meaningful.
    pub bytes: [u8; N],
    /// Recorded prefix length in bytes; readers also clamp this to `N`.
    pub len: u8,
    /// Source bytes were omitted; may also propagate upstream truncation.
    pub truncated: bool,
}
impl<const N: usize> Payload<N> {
    /// Returns zeroed storage with length zero and no truncation evidence.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::Payload;
    ///
    /// let empty = Payload::<31>::empty();
    /// assert_eq!(empty.len, 0, "no report bytes");
    /// assert!(!empty.truncated, "no input discarded");
    /// ```
    #[inline]
    #[must_use = "the empty payload is returned by value"]
    pub const fn empty() -> Self {
        Self {
            bytes: [0; N],
            len: 0,
            truncated: false,
        }
    }

    /// Copies `bytes` into a returned owned prefix of at most `min(N, 255)` bytes.
    /// Sets `truncated` exactly when the source exceeds that capacity.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::Payload;
    ///
    /// let payload = Payload::<256>::new(&[1; 256]);
    /// assert_eq!(payload.len, 255, "one byte length");
    /// assert!(payload.truncated, "wire count is smaller than storage");
    /// ```
    #[inline]
    #[must_use = "the owned prefix contains the truncation evidence"]
    pub fn new(bytes: &[u8]) -> Self {
        let mut result = Self::empty();
        // An oversized prefix saturates at the largest representable wire length.
        result.len = u8::try_from(bytes.len().min(N)).unwrap_or(u8::MAX);
        let count = usize::from(result.len);
        let (prefix, omitted) = bytes.split_at(count);
        result.bytes.split_at_mut(count).0.copy_from_slice(prefix);
        result.truncated = !omitted.is_empty();
        result
    }

    /// Returns `self`'s borrowed meaningful prefix; clamps even externally mutated `len` to storage.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::Payload;
    ///
    /// let payload = Payload {
    ///     bytes: *b"xy",
    ///     len: 255,
    ///     truncated: false,
    /// };
    /// assert_eq!(payload.as_slice(), b"xy", "clamp to storage");
    /// ```
    #[inline]
    #[must_use = "the returned slice is limited to the recorded prefix"]
    pub fn as_slice(&self) -> &[u8] { self.bytes.split_at(usize::from(self.len).min(N)).0 }
}
/// One controller report with its original identity, signal strength and receipt time.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::{Advertisement, Peer, ReportKind};
///
/// let peer = Peer {
///     address: [0xC0, 0, 0, 0, 0, 1],
///     random: true,
/// };
/// let report = Advertisement::new(peer, ReportKind::Directed, 127, &[], 25);
/// assert_eq!(
///     (report.rssi, report.at_ms),
///     (127, 25),
///     "preserve raw signal and receipt time"
/// );
/// ```
#[derive(Clone, Copy, Debug)]
pub struct Advertisement {
    /// Address and address type observed on this report.
    pub peer: Peer,
    /// Controller report category, not inferred from its payload.
    pub kind: ReportKind,
    /// Raw RSSI in dBm; catalogue admission maps values outside -127..=20 to unavailable.
    pub rssi: i8,
    /// Legacy advertising data, truncated explicitly above 31 bytes.
    pub data: Payload<31>,
    /// Boot-relative monotonic report time in milliseconds.
    pub at_ms: u64,
}
impl Advertisement {
    /// Returns a report for `peer`, controller `kind`, raw dBm `rssi`, and boot-relative
    /// `at_ms` milliseconds. Copies `bytes`, retaining at most 31 with truncation evidence.
    /// Identity, RSSI and time are preserved without qualification here.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::{Advertisement, Peer, ReportKind};
    ///
    /// let peer = Peer {
    ///     address: [0xC0, 0, 0, 0, 0, 1],
    ///     random: true,
    /// };
    /// let report = Advertisement::new(peer, ReportKind::Connectable, -40, &[9; 32], 12);
    /// assert_eq!(report.data.len, 31, "legacy payload limit");
    /// assert!(report.data.truncated, "record truncation");
    /// ```
    #[inline]
    #[must_use = "the report retains its input metadata and byte prefix"]
    pub fn new(
        peer: Peer,
        kind: ReportKind,
        rssi: i8,
        bytes: &[u8],
        at_ms: u64,
    ) -> Self {
        Self {
            peer,
            kind,
            rssi,
            data: Payload::new(bytes),
            at_ms,
        }
    }
}
/// Borrowed payload of one well-framed AD structure.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::{AdField, AdFields};
///
/// let mut fields = AdFields::new(&[2, 1, 6]);
/// let expected = AdField {
///     kind: 1,
///     data: &[6],
/// };
/// assert_eq!(fields.next(), Some(Ok(expected)), "separate type from data");
/// ```
#[derive(Debug, PartialEq, Eq)]
pub struct AdField<'packet> {
    /// Assigned AD type octet, excluding the length byte.
    pub kind: u8,
    /// AD payload excluding length and type; may be empty.
    pub data: &'packet [u8],
}
/// Forward-only AD iterator; malformed lengths yield one error and terminate.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::AdFields;
///
/// let mut fields = AdFields::new(&[3, 9, b'A']);
/// assert_eq!(fields.next(), Some(Err(())), "short name field");
/// assert_eq!(fields.next(), None, "one error only");
/// ```
pub struct AdFields<'packet> {
    /// Unconsumed packet suffix; cleared on padding or malformed framing.
    remaining: &'packet [u8],
}
impl<'packet> AdFields<'packet> {
    /// Returns an iterator borrowing `remaining` without copying or validating ahead.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::AdFields;
    ///
    /// let mut fields = AdFields::new(&[0, 2, 1, 6]);
    /// assert_eq!(fields.next(), None, "padding stops iteration");
    /// ```
    #[inline]
    #[must_use = "fields are parsed only when the iterator advances"]
    pub const fn new(remaining: &'packet [u8]) -> Self { Self { remaining } }
}
impl<'packet> Iterator for AdFields<'packet> {
    /// A framed borrowed field, or `Err(())` for a length exceeding the remaining packet.
    type Item = Result<AdField<'packet>, ()>;

    /// Consumes the next field from `self`; returns `None` at EOF or zero-length padding.
    /// A malformed length returns `Some(Err(()))` once, then permanently exhausts the iterator.
    ///
    /// A type-only field before an invalid suffix remains accessible in
    /// [`fields_stop_after_padding_or_one_error`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/advertisement.rs).
    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        let (&length, tail) = self.remaining.split_first()?;
        // A zero length is padding. A short packet gets one error. Neither
        // may expose bytes beyond the stopping point on a later call.
        self.remaining = &[];
        let Some((field, remaining)) = tail.split_at_checked(usize::from(length)) else {
            return Some(Err(()));
        };
        let (&kind, data) = field.split_first()?;
        self.remaining = remaining;
        Some(Ok(AdField { kind, data }))
    }
}

/// Returns at most `N` display bytes from `bytes`, replacing bytes outside ASCII 32..=126
/// with `?`. Stops when the fixed-capacity string fills, without a truncation marker.
///
/// Bitmap fonts are ASCII; callers retain raw evidence separately as hex.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::printable;
///
/// let raw = [b'A', 0xFF, 0, b'Z'];
/// assert_eq!(
///     printable::<3>(&raw).as_str(),
///     "A??",
///     "replace invalid bytes and stop at capacity"
/// );
/// ```
#[inline]
#[must_use = "the sanitized text is returned separately from raw evidence"]
pub fn printable<const N: usize>(bytes: &[u8]) -> String<N> {
    let mut out = String::new();
    for &byte in bytes {
        if out
            .push(if (32..=126).contains(&byte) {
                char::from(byte)
            } else {
                '?'
            })
            .is_err()
        {
            break;
        }
    }
    out
}

impl Debug for AdFields<'_> {
    /// Only the remaining byte count is printed, never untrusted advertising data.
    ///
    /// # Errors
    ///
    /// Returns any error writing this summary to `f`.
    ///
    /// Three remaining bytes yield only a count in
    /// [`fields_stop_after_padding_or_one_error`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/advertisement.rs).
    #[inline]
    fn fmt(
        &self,
        f: &mut Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("AdFields")
            .field("remaining_len", &self.remaining.len())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
/// Address presentation regressions exercise the public formatter without radio I/O.
mod address_tests {
    use core::array::from_fn;

    use super::{AdField, AdFields, Payload, Peer};

    /// Every octet in every position retains uppercase digits, separators and exactly 17 bytes.
    ///
    /// # Panics
    /// Fails for a missing separator, reversed byte order, lowercase output or truncation.
    #[test]
    fn every_address_octet_formats_without_truncation() {
        for random in [false, true] {
            for position in 0..6 {
                for value in 0..=u8::MAX {
                    let address = from_fn(|index| if index == position { value } else { 0 });
                    let text = Peer { address, random }.to_string();
                    assert_eq!(text.len(), 17);
                    for (index, group) in text.as_bytes().chunks(3).enumerate() {
                        let octet = if index == position { value } else { 0 };
                        let digits = b"0123456789ABCDEF";
                        assert_eq!(group.first(), digits.get(usize::from(octet >> 4_u32)));
                        assert_eq!(group.get(1), digits.get(usize::from(octet & 15)));
                        assert_eq!(group.get(2), (index < 5).then_some(&b':'));
                    }
                }
            }
        }
    }

    /// Check the byte-count bound independently of destination capacity and external length edits.
    ///
    /// # Panics
    /// Fails if a zero-size payload, excess source or externally inflated length exposes extra bytes.
    #[test]
    fn copied_prefix_obeys_storage_and_length_limits() {
        let empty = Payload::<0>::new(b"x");
        assert!(empty.truncated, "a nonempty source lost its byte");
        assert_eq!(empty.as_slice(), b"");
        let exact = Payload::<256>::new(&[0xA5; 255]);
        assert_eq!(exact.len, 255);
        assert!(!exact.truncated, "the full representable length fits");
        let excess = Payload::<256>::new(&[0xA5; 256]);
        assert!(excess.truncated, "length saturates before storage fills");
        assert_eq!(excess.as_slice(), exact.as_slice());
        assert_eq!(excess.bytes.last(), Some(&0));
        let mut short = Payload::<2>::new(b"ab");
        short.len = u8::MAX;
        assert_eq!(short.as_slice(), b"ab");
    }

    /// Retain the valid prefix, consume a malformed length once and stop at zero padding.
    ///
    /// # Panics
    /// Fails if a malformed suffix is reinterpreted, a type-only field disappears or diagnostics expose data.
    #[test]
    fn fields_stop_after_padding_or_one_error() {
        let mut fields = AdFields::new(&[1, 9, 3, 1, 6]);
        assert_eq!(fields.next(), Some(Ok(AdField { kind: 9, data: &[] })));
        assert!(
            heapless::format!(64; "{fields:?}").is_ok_and(|text| text == "AdFields { remaining_len: 3, .. }"),
            "length-only diagnostic"
        );
        assert_eq!(fields.next(), Some(Err(())));
        assert_eq!(fields.next(), None);
        assert_eq!(fields.next(), None);
        let mut padded = AdFields::new(&[0, 2, 1, 6]);
        assert_eq!(padded.next(), None);
        assert_eq!(padded.next(), None);
    }
}
