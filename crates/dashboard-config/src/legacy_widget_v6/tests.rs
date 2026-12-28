//! Frozen widget wire boundaries reject schema-seven group tags before migration.

use crate::codec::read_frozen;
use crate::{Channel, Placement, Readout, Span, default_ignition_widget, default_widget};

#[test]
/// Historical advanced widgets reject every group readout/channel binary tag before upgrade.
///
/// # Panics
///
/// Fail on a changed scalar conversion or if any group tag crosses the
/// historical enum boundary without the expected Serde error.
fn new_tags_cannot_enter_the_frozen_wire_boundary() {
    let placement = Placement {
        column: 0,
        row: 0,
        span: Span::OneByOne,
    };
    let scalar = default_widget(Channel::Oil, 1, 1, placement);
    assert_eq!(read_frozen(&scalar, true), Ok(Ok(scalar.clone())));
    for readout in [
        Readout::IgnitionNumeric,
        Readout::IgnitionStatus,
        Readout::IgnitionStatusAndNumber,
    ] {
        let mut candidate = scalar.clone();
        candidate.advanced.readout = readout;
        assert_eq!(read_frozen(&candidate, false), Err(postcard::Error::SerdeDeCustom));
    }
    let group = default_ignition_widget(1, 1, placement);
    assert_eq!(read_frozen(&group, false), Err(postcard::Error::SerdeDeCustom));
}
