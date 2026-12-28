//! Bounded JSON primitives. Bounds are UTF-8 bytes or element counts, not authentication.
//!
//! [`Wire`] admission checks semantic invariants after deserialization; callers must
//! still bind messages to the current origin/session and authorize operations.
//!
//! # Examples
//!
//! ```rust
//! use dashboard_helper_protocol::{Error,Text};
//! assert_eq!(Text::<1>::new("\u{e9}"),Err(Error::Bounds),"a single scalar needs two UTF-8 bytes");
//! assert!(matches!(Text::<2>::new("\u{e9}"),Ok(name) if name.as_str()=="\u{e9}"),"exact byte limit");
//! ```

use core::error::Error as StdError;
use core::fmt;
use core::marker::PhantomData;
use core::ops::Deref;

use serde::de::{self, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};

/// Stable local admission/state failures; wire endpoints choose their own status mapping.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::{Error,Text};
/// assert_eq!(Text::<1>::new("\u{e9}"),Err(Error::Bounds),"a single scalar needs two UTF-8 bytes");
/// assert!(matches!(Text::<2>::new("\u{e9}"),Ok(name) if name.as_str()=="\u{e9}"),"exact byte limit");
/// ```
pub enum ProtocolError {
    /// Malformed JSON, unsupported schema, or inconsistent derived fields.
    Schema,
    /// An encoded byte, string byte, or collection element limit was exceeded.
    Bounds,
    /// The operation is not allowed in the current lifecycle state.
    InvalidState,
    /// Another operation owns the required resource or slot.
    Busy,
    /// A lease, ticket, or retained event window has expired.
    Expired,
    /// Identity is absent, inaccessible, or deliberately not disclosed.
    NotFoundOrUnavailable,
    /// Requested clock policy requires explicit Expert admission.
    ExpertRequired,
    /// Clock inputs cannot be represented by the supported PLL/SPI rules.
    Clock,
    /// The session or stream has already closed.
    Closed,
    /// Monotonic sequence space is exhausted; wrapping is forbidden.
    SequenceExhausted,
}
impl fmt::Display for ProtocolError {
    /// Write the variant name to `f`; return its formatting result without extra context.
    #[inline]
    /// An invalid transition displays the stable string `InvalidState` in
    /// [`identifier_and_list_admission`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-helper-protocol/src/lib.rs).
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.write_str(match *self {
            Self::Schema => "Schema",
            Self::Bounds => "Bounds",
            Self::InvalidState => "InvalidState",
            Self::Busy => "Busy",
            Self::Expired => "Expired",
            Self::NotFoundOrUnavailable => "NotFoundOrUnavailable",
            Self::ExpertRequired => "ExpertRequired",
            Self::Clock => "Clock",
            Self::Closed => "Closed",
            Self::SequenceExhausted => "SequenceExhausted",
        })
    }
}
impl StdError for ProtocolError {}
/// Original short name for local protocol errors.
pub use self::ProtocolError as Error;

/// Owned UTF-8 text of at most `N` bytes; empty strings and control characters are allowed.
/// This type bounds storage only. Context validators must reject unsafe path/URL content.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(transparent)]
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::{Error,Text};
/// assert_eq!(Text::<1>::new("\u{e9}"),Err(Error::Bounds),"a single scalar needs two UTF-8 bytes");
/// assert!(matches!(Text::<2>::new("\u{e9}"),Ok(name) if name.as_str()=="\u{e9}"),"exact byte limit");
/// ```
pub struct Text<const N: usize>(
    /// Validated bytes, exposed only through immutable string access.
    String,
);
impl<const N: usize> Text<N> {
    /// Consume `input` and return bounded text, or [`Error::Bounds`] after conversion if too long.
    /// Conversion may allocate before the byte limit is checked.
    ///
    /// # Errors
    ///
    /// Returns `Bounds` if the converted string exceeds `N` UTF-8 bytes.
    #[inline]
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_helper_protocol::{Error,Text};
    /// assert_eq!(Text::<1>::new("\u{e9}"),Err(Error::Bounds),"a single scalar needs two UTF-8 bytes");
    /// assert!(matches!(Text::<2>::new("\u{e9}"),Ok(name) if name.as_str()=="\u{e9}"),"exact byte limit");
    /// ```
    pub fn new<Input>(input: Input) -> Result<Self, Error>
    where
        Input: Into<String>,
    {
        let value = input.into();
        if value.len() > N {
            Err(Error::Bounds)
        } else {
            Ok(Self(value))
        }
    }

    /// Return a UTF-8 diagnostic prefix of `value` within `N` bytes.
    ///
    /// If truncated, reserve up to three bytes for ASCII dots. A zero-byte
    /// budget returns empty text. This does not filter control characters.
    /// Use [`Self::new`] for identifiers and other lossless fields.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_helper_protocol::Text;
    ///
    /// let summary = Text::<5>::summary("\u{e9}\u{e9}\u{e9}");
    /// assert_eq!(summary.as_str(), "\u{e9}...", "preserve a complete scalar");
    /// assert_eq!(Text::<2>::summary("abc").as_str(), "..", "short marker");
    /// assert!(Text::<0>::summary("abc").is_empty(), "zero capacity");
    /// ```
    #[must_use = "the original text is unchanged"]
    #[inline]
    pub fn summary(value: &str) -> Self {
        if value.len() <= N {
            return Self(value.to_owned());
        }
        let marker = match N {
            0 => "",
            1 => ".",
            2 => "..",
            _ => "...",
        };
        let mut bounded = String::with_capacity(N);
        let budget = N.saturating_sub(marker.len());
        for scalar in value.chars() {
            if bounded.len().saturating_add(scalar.len_utf8()) > budget {
                break;
            }
            bounded.push(scalar);
        }
        bounded.push_str(marker);
        Self(bounded)
    }

    /// Return the fixed setup reason selected by `interrupted` for a failed or unnecessary step.
    /// Both literals must fit at compile time. No command output is copied.
    ///
    /// Cancellation reports the fixed interruption marker in
    /// [`setup_reason_projection`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-helper-protocol/src/lib.rs).
    pub(crate) fn setup_reason(interrupted: bool) -> Self {
        /// Fixed failure marker without private command text.
        const INTERRUPTED: &str = "setup interrupted";
        /// Fixed successful omission marker.
        const SKIPPED: &str = "not required";
        const {
            assert!(INTERRUPTED.len() <= N && SKIPPED.len() <= N, "setup reasons must fit");
        }
        Self(if interrupted { INTERRUPTED } else { SKIPPED }.to_owned())
    }

    /// Return the complete borrowed UTF-8 contents without normalization or truncation.
    #[inline]
    #[must_use = "Borrowing the validated text does not copy or publish it"]
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_helper_protocol::Text;
    /// let name = Text::<8>::new("ready");
    /// assert!(matches!(name, Ok(text) if Text::as_str(&text)=="ready"), "exact borrowed spelling");
    /// ```
    pub fn as_str(&self) -> &str { &self.0 }
}
impl<const N: usize> Deref for Text<N> {
    /// Immutable string view; mutation cannot bypass construction bounds.
    type Target = str;

    /// Return the immutable validated string slice.
    #[inline]
    /// The bounded string `ab` borrows as two bytes in
    /// [`identifier_and_list_admission`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-helper-protocol/src/lib.rs).
    fn deref(&self) -> &str { &self.0 }
}
impl<'de, const N: usize> Deserialize<'de> for Text<N> {
    /// Read a string from `deserializer`; return bounded owned text or a deserializer error.
    /// The visitor checks length before copying; `deserializer` may have buffered input already.
    #[inline]
    /// Two bytes fit a two-byte text field in
    /// [`identifier_and_list_admission`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-helper-protocol/src/lib.rs).
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        /// Visitor carrying the compile-time UTF-8 byte limit.
        struct TextVisitor<const N: usize>;
        impl<const N: usize> Visitor<'_> for TextVisitor<N> {
            /// Validated owned text produced on success.
            type Value = Text<N>;

            /// Describe the byte limit to `formatter`; return the formatter's result.
            fn expecting(
                &self,
                formatter: &mut fmt::Formatter<'_>,
            ) -> fmt::Result {
                write!(formatter, "at most {N} UTF-8 bytes")
            }

            /// Copy `v` only within the byte limit; return bounded text or a length error.
            fn visit_str<E>(
                self,
                v: &str,
            ) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                if v.len() > N {
                    return Err(E::custom("text bound"));
                }
                Ok(Text(v.to_owned()))
            }
        }
        deserializer.deserialize_str(TextVisitor::<N>)
    }
}

/// Owned collection containing at most `N` elements; element byte sizes are not bounded here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(transparent)]
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::{BoundedVec, Error};
/// let entries = BoundedVec::<_, 2>::new(vec![3_u8, 1]);
/// assert_eq!(
///     entries.map(BoundedVec::into_vec),
///     Ok(vec![3, 1]),
///     "order retained"
/// );
/// assert_eq!(
///     BoundedVec::new(vec![3_u8, 1]),
///     Err::<BoundedVec<u8, 1>, _>(Error::Bounds),
///     "second entry rejected"
/// );
/// ```
pub struct BoundedVec<T, const N: usize>(
    /// Validated elements; only immutable access preserves the count invariant.
    Vec<T>,
);
impl<T, const N: usize> BoundedVec<T, N> {
    /// Consume `values`; return it wrapped without copying, or [`Error::Bounds`] if its length exceeds `N`.
    ///
    /// # Errors
    ///
    /// Returns `Bounds` when the vector contains more than `N` entries.
    #[inline]
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_helper_protocol::{BoundedVec, Error};
    /// let entries = BoundedVec::<_, 2>::new(vec![3_u8, 1]);
    /// assert_eq!(
    ///     match entries {
    ///         Ok(items) => Ok(BoundedVec::into_vec(items)),
    ///         Err(error) => Err(error),
    ///     },
    ///     Ok(vec![3, 1]),
    ///     "order retained"
    /// );
    /// assert_eq!(
    ///     BoundedVec::new(vec![3_u8, 1]),
    ///     Err::<BoundedVec<u8, 1>, _>(Error::Bounds),
    ///     "second entry rejected"
    /// );
    /// ```
    pub fn new(values: Vec<T>) -> Result<Self, Error> {
        if values.len() > N {
            Err(Error::Bounds)
        } else {
            Ok(Self(values))
        }
    }

    /// Return ownership of the underlying vector, relinquishing this wrapper's count invariant.
    #[inline]
    #[must_use = "This consumes the bounded collection"]
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_helper_protocol::{BoundedVec, Error};
    /// let entries = BoundedVec::<_, 2>::new(vec![3_u8, 1]);
    /// assert_eq!(
    ///     match entries {
    ///         Ok(items) => Ok(BoundedVec::into_vec(items)),
    ///         Err(error) => Err(error),
    ///     },
    ///     Ok(vec![3, 1]),
    ///     "order retained"
    /// );
    /// assert_eq!(
    ///     BoundedVec::new(vec![3_u8, 1]),
    ///     Err::<BoundedVec<u8, 1>, _>(Error::Bounds),
    ///     "second entry rejected"
    /// );
    /// ```
    pub fn into_vec(self) -> Vec<T> { self.0 }
}
impl<T, const N: usize> Default for BoundedVec<T, N> {
    /// Return an empty collection, including when `N` is zero.
    #[inline]
    /// A zero-capacity collection starts empty in
    /// [`identifier_and_list_admission`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-helper-protocol/src/lib.rs).
    fn default() -> Self { Self(Vec::new()) }
}
impl<T, const N: usize> Deref for BoundedVec<T, N> {
    /// Immutable slice view that cannot grow the collection.
    type Target = [T];

    /// Return the validated elements in their original order.
    #[inline]
    /// The decoded one-element array exposes its first string in
    /// [`identifier_and_list_admission`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-helper-protocol/src/lib.rs).
    fn deref(&self) -> &[T] { &self.0 }
}
impl<'de, T: Deserialize<'de>, const N: usize> Deserialize<'de> for BoundedVec<T, N> {
    /// Read a sequence from `deserializer`; return at most `N` decoded elements or an element/count error.
    /// One additional element is consumed as `IgnoredAny` to detect overflow; use an outer byte cap.
    #[inline]
    /// A second element exceeds a one-item list in
    /// [`identifier_and_list_admission`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-helper-protocol/src/lib.rs).
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        /// Visitor retaining element type and compile-time count without allocating seq bound-sized array.
        struct CollectionVisitor<T, const N: usize>(
            /// Type-only marker for decoded elements.
            PhantomData<T>,
        );
        impl<'de, T: Deserialize<'de>, const N: usize> Visitor<'de> for CollectionVisitor<T, N> {
            /// Collection returned only after the terminating sequence has been checked.
            type Value = BoundedVec<T, N>;

            /// Describe the element count to `formatter`; return the formatter's result.
            fn expecting(
                &self,
                formatter: &mut fmt::Formatter<'_>,
            ) -> fmt::Result {
                write!(formatter, "at most {N} entries")
            }

            /// Consume `seq` in order; return bounded elements or reject the first excess entry.
            /// A failed element or excess entry discards the partially collected vector.
            fn visit_seq<A>(
                self,
                mut seq: A,
            ) -> Result<Self::Value, A::Error>
            where
                A: SeqAccess<'de>,
            {
                let mut values = Vec::new();
                while values.len() < N {
                    match seq.next_element()? {
                        Some(x) => values.push(x),
                        None => return Ok(BoundedVec(values)),
                    }
                }
                if seq.next_element::<de::IgnoredAny>()?.is_some() {
                    return Err(de::Error::custom("list bound"));
                }
                Ok(BoundedVec(values))
            }
        }
        deserializer.deserialize_seq(CollectionVisitor::<T, N>(PhantomData))
    }
}

/// Return whether `text` contains exactly `N` lowercase hexadecimal bytes.
///
/// Private setup nonces share the syntax of a 64-digit hash without becoming
/// ordinary, printable digest values.
///
/// An uppercase spelling fails at the exact required width in
/// [`identifier_and_list_admission`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-helper-protocol/src/lib.rs).
pub(crate) fn exact_hex<const N: usize>(text: &str) -> bool {
    text.len() == N
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Define a role-specific exact-width lowercase hexadecimal identifier and its strict decoder.
/// `$name` is the Rust type, `$n` the ASCII byte count, and `$doc` its identity/authority contract.
///
/// All eight identifier types reject uppercase input in
/// [`identifier_and_list_admission`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-helper-protocol/src/lib.rs).
macro_rules! hex_id {
    ($name:ident, $n:expr, $doc:literal) => {
        #[doc = $doc]
        #[doc=concat!("\n# Examples\n\n```rust\nuse dashboard_helper_protocol::{",stringify!($name),", Error};\nlet digits = \x22a\x22.repeat(",stringify!($n),");\nlet id = ",stringify!($name),"::new(digits.clone());\nassert!(matches!(id, Ok(value) if ",stringify!($name),"::as_str(&value) == digits), \x22exact lowercase spelling\x22);\nassert_eq!(",stringify!($name),"::new(digits.to_ascii_uppercase()), Err(Error::Schema), \x22uppercase is rejected\x22);\n```")]
        #[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
        #[serde(transparent)]
        pub struct $name(
            /// Exact-width ASCII hexadecimal bytes; never normalized from uppercase input.
            String,
        );
        impl $name {
            /// Consume `input`; return a validated identifier or [`Error::Schema`] for width/alphabet errors.
            /// Validation establishes syntax only, not existence, randomness, or authorization.
            ///
            /// # Errors
            ///
            /// Returns `Schema` on wrong length, uppercase or nonhex input.
            #[inline]
            #[doc=concat!("\n# Examples\n\n```rust\nuse dashboard_helper_protocol::{",stringify!($name),", Error};\nlet digits = \x22a\x22.repeat(",stringify!($n),");\nlet id = ",stringify!($name),"::new(digits.clone());\nassert!(matches!(id, Ok(value) if ",stringify!($name),"::as_str(&value) == digits), \x22exact lowercase spelling\x22);\nassert_eq!(",stringify!($name),"::new(digits.to_ascii_uppercase()), Err(Error::Schema), \x22uppercase is rejected\x22);\n```")]
            pub fn new<Input>(input: Input) -> Result<Self, Error>
            where
                Input: Into<String>,
            {
                let value = input.into();
                if !exact_hex::<$n>(&value) {
                    return Err(Error::Schema);
                }
                Ok(Self(value))
            }

            /// Return the exact lowercase hexadecimal representation.
            #[inline]
            #[doc=concat!("\n# Examples\n\n```rust\nuse dashboard_helper_protocol::{",stringify!($name),", Error};\nlet digits = \x22a\x22.repeat(",stringify!($n),");\nlet id = ",stringify!($name),"::new(digits.clone());\nassert!(matches!(id, Ok(value) if ",stringify!($name),"::as_str(&value) == digits), \x22exact lowercase spelling\x22);\nassert_eq!(",stringify!($name),"::new(digits.to_ascii_uppercase()), Err(Error::Schema), \x22uppercase is rejected\x22);\n```")]
            pub fn as_str(&self) -> &str { &self.0 }
        }
        impl<'de> Deserialize<'de> for $name {
            /// Decode bounded text from `deserializer`; return the identifier or a width/alphabet error.
            #[inline]
            ///
            /// Canonical identifiers round-trip through the string visitor in
            /// [`identifier_and_list_admission`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-helper-protocol/src/lib.rs).
            fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
            where
                D: Deserializer<'de>,
            {
                let value = Text::<$n>::deserialize(deserializer)?;
                Self::new(value.as_str()).map_err(de::Error::custom)
            }
        }
    };
}
hex_id!(
    JobId,
    32,
    "128-bit job correlation identifier; possession alone grants no job access."
);
hex_id!(
    ProjectId,
    32,
    "128-bit project identity used to correlate admitted project bytes and requests."
);
hex_id!(
    AttemptId,
    32,
    "128-bit build/flash attempt identity, distinct from its job or artifact."
);
hex_id!(
    SessionId,
    32,
    "128-bit session correlation identity; session authority is checked separately."
);
hex_id!(
    DeviceId,
    32,
    "128-bit helper device identity; not a hardware capacity or authenticity certificate."
);
hex_id!(
    ArtifactId,
    64,
    "256-bit artifact identity in lowercase hexadecimal; admission still verifies its binding."
);
hex_id!(
    Sha256,
    64,
    "SHA-256 digest representation; syntax validation does not compute or authenticate the digest."
);
hex_id!(
    FileId128,
    32,
    "128-bit filesystem file identity representation, independent of a path string."
);

/// JSON message contract with an encoded byte cap and explicit semantic admission.
/// Direct Serde use bypasses [`Wire::validate`]; untrusted ingress must call [`decode`].
///
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::diagnostics::Response;
/// use dashboard_helper_protocol::{Error, Wire};
/// let mut reply = Response {
///     version: 1,
///     admitted: 3,
///     dropped: 1,
/// };
/// assert_eq!(Wire::validate(&reply), Ok(()), "four events fit");
/// reply.dropped = 2;
/// assert_eq!(
///     Wire::validate(&reply),
///     Err(Error::Schema),
///     "five events exceed the batch"
/// );
/// ```
pub trait Wire: Serialize + for<'de> Deserialize<'de> {
    /// Maximum compact or received JSON bytes; incoming whitespace also counts.
    const MAX_BYTES: usize;
    /// Return success only for supported schema and state-independent field invariants.
    /// This check does not establish current-session authority or perform an operation.
    ///
    /// # Errors
    ///
    /// Rejects malformed fields or inconsistent combinations according to the message type.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_helper_protocol::diagnostics::Response;
    /// use dashboard_helper_protocol::{Error, Wire};
    /// let mut reply = Response {
    ///     version: 1,
    ///     admitted: 3,
    ///     dropped: 1,
    /// };
    /// assert_eq!(Wire::validate(&reply), Ok(()), "four events fit");
    /// reply.dropped = 2;
    /// assert_eq!(
    ///     Wire::validate(&reply),
    ///     Err(Error::Schema),
    ///     "five events exceed the batch"
    /// );
    /// ```
    fn validate(&self) -> Result<(), Error>;
}
/// Decode `bytes` only within `T`'s cap; return a semantically validated message.
/// Reject oversized input before parsing; JSON errors map to `Schema`, then validation errors propagate.
///
/// # Errors
///
/// Returns `Bounds` before parsing oversized input, `Schema` for invalid JSON and message-specific validation errors
/// otherwise.
#[inline]
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::diagnostics::Response;
/// use dashboard_helper_protocol::{Error, decode, encode};
/// let reply = Response {
///     version: 1,
///     admitted: 3,
///     dropped: 1,
/// };
/// let bytes = encode(&reply);
/// assert_eq!(
///     bytes.and_then(|data| decode::<Response>(&data)),
///     Ok(reply),
///     "valid reply"
/// );
/// assert_eq!(
///     decode::<Response>(b"{}"),
///     Err(Error::Schema),
///     "missing counts"
/// );
/// let invalid = Response {
///     version: 1,
///     admitted: 4,
///     dropped: 1,
/// };
/// assert_eq!(encode(&invalid), Err(Error::Schema), "overfull batch");
/// ```
pub fn decode<T>(bytes: &[u8]) -> Result<T, Error>
where
    T: Wire,
{
    if bytes.len() > T::MAX_BYTES {
        return Err(Error::Bounds);
    }
    let value: T = serde_json::from_slice(bytes).map_err(|_invalid| Error::Schema)?;
    value.validate()?;
    Ok(value)
}
/// Validate `value`, serialize compact JSON, then return bytes within `T`'s cap.
/// Serialization allocates before the final byte check; failures publish no partial message.
///
/// # Errors
///
/// Propagates validation errors, returning `Schema` if serialization fails or `Bounds` if the result exceeds the cap.
#[inline]
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::diagnostics::Response;
/// use dashboard_helper_protocol::{Error, decode, encode};
/// let reply = Response {
///     version: 1,
///     admitted: 3,
///     dropped: 1,
/// };
/// let bytes = encode(&reply);
/// assert_eq!(
///     bytes.and_then(|data| decode::<Response>(&data)),
///     Ok(reply),
///     "valid reply"
/// );
/// assert_eq!(
///     decode::<Response>(b"{}"),
///     Err(Error::Schema),
///     "missing counts"
/// );
/// let invalid = Response {
///     version: 1,
///     admitted: 4,
///     dropped: 1,
/// };
/// assert_eq!(encode(&invalid), Err(Error::Schema), "overfull batch");
/// ```
pub fn encode<T>(value: &T) -> Result<Vec<u8>, Error>
where
    T: Wire,
{
    value.validate()?;
    let bytes = serde_json::to_vec(value).map_err(|_invalid| Error::Schema)?;
    if bytes.len() > T::MAX_BYTES {
        Err(Error::Bounds)
    } else {
        Ok(bytes)
    }
}
/// Serialize `value` temporarily and return success if its compact JSON fits `max` bytes.
/// Serialization errors map to `Schema`; excess maps to `Bounds`. This is not an allocation cap.
///
/// # Errors
///
/// Returns `Schema` for serialization failure or `Bounds` when the encoded value exceeds `max` bytes.
#[inline]
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::{Error, serialized_bound};
/// assert_eq!(serialized_bound(&"x", 3), Ok(()), "both quotes fit");
/// assert_eq!(
///     serialized_bound(&"x", 2),
///     Err(Error::Bounds),
///     "quotes count toward the cap"
/// );
/// ```
pub fn serialized_bound<T>(
    value: &T,
    max: usize,
) -> Result<(), Error>
where
    T: Serialize,
{
    if serde_json::to_vec(value).map_err(|_invalid| Error::Schema)?.len() > max {
        Err(Error::Bounds)
    } else {
        Ok(())
    }
}
