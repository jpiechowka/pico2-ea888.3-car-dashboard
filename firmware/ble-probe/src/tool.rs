//! Compile-time image labels and linked discriminator; binary roots fix the inspector alias.

/// Standard-only discovery in the image checker's ordered tool table.
const STANDARD: u8 = 0;
/// Manual INFO inspection without vehicle collection.
const IDENTITY: u8 = 1;
/// Separately confirmed fixed collection, distinct from the INFO-only image.
const COLLECTOR: u8 = 2;

/// Stable image discriminator; it selects application policy, never a peer or connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum ToolKind {
    /// Standard service inventory and allowlisted reads only, even with extra features.
    StandardProbe = STANDARD,
    /// Explicit selected-peer NGM identity trial; requires the `ngm-identity` feature.
    NgmIdentity = IDENTITY,
    /// Adapter Inspect plus separately confirmed fixed ECU reads, never automatic on boot.
    NgmCollector = COLLECTOR,
}

impl ToolKind {
    /// Returns the single byte embedded in `.probe_tool` for this image.
    /// The host image checker indexes its ordered tool table by this byte.
    pub(crate) const fn discriminator(self) -> u8 {
        match self {
            Self::StandardProbe => STANDARD,
            Self::NgmIdentity => IDENTITY,
            Self::NgmCollector => COLLECTOR,
        }
    }

    /// Returns a fixed ASCII display title for this image, at most 12 bytes.
    pub(crate) const fn title(self) -> &'static str {
        match self {
            Self::StandardProbe => "BLE probe",
            Self::NgmIdentity => "NGM identity",
            Self::NgmCollector => "NGM collect",
        }
    }

    /// Returns the manual inspection label for this image, at most 16 ASCII bytes.
    pub(crate) const fn inspect_label(self) -> &'static str {
        match self {
            Self::StandardProbe => "Inspect GATT",
            Self::NgmIdentity | Self::NgmCollector => "Inspect NGM INFO",
        }
    }

    /// Returns the USB product descriptor; this label does not change export protocol.
    pub(crate) const fn usb_product(self) -> &'static str {
        match self {
            Self::StandardProbe => "Pico BLE Probe Captures",
            Self::NgmIdentity => "Pico NGM Identity Captures",
            Self::NgmCollector => "Pico NGM Collector Captures",
        }
    }
}

/// Returns this binary's constant policy, including before hardware initialization.
/// Package features cannot change it. No side effects, runtime input or fallback.
pub(crate) const fn tool_kind() -> ToolKind { crate::TOOL_KIND }

#[cfg(test)]
/// Ensure all explicit image selectors retain distinct titles and USB labels.
mod tests {
    use super::ToolKind;

    /// A collector build must not relabel Inspect or a standard probe as an ECU operation.
    ///
    /// # Panics
    /// Fails if a marker byte, display title, USB product or INFO-only Inspect label changes.
    #[test]
    fn linked_discriminators_and_labels_are_independent() {
        assert_eq!(size_of::<ToolKind>(), 1, "one-byte policy selector");
        for (kind, id, label, product) in [
            (ToolKind::StandardProbe, 0, "BLE probe", "Pico BLE Probe Captures"),
            (ToolKind::NgmIdentity, 1, "NGM identity", "Pico NGM Identity Captures"),
            (ToolKind::NgmCollector, 2, "NGM collect", "Pico NGM Collector Captures"),
        ] {
            assert_eq!(kind.discriminator(), id);
            assert_eq!(kind.title(), label);
            assert_eq!(kind.usb_product(), product);
        }
        assert_eq!(
            ToolKind::NgmCollector.inspect_label(),
            ToolKind::NgmIdentity.inspect_label()
        );
    }
}
