//! Frozen schema-three binary and JSON fixtures must match before and after migration.

use alloc::string::String;

use crate::VERSION;
use crate::codec::{Migration, inspect_v3};

#[test]
/// Both default and maximum records remain canonical and migrate without dropping widgets.
///
/// # Panics
///
/// Fail if either fixture has trailing bytes, changed JSON, a different
/// widget count or a migration to the wrong version.
fn frozen_v3_default_and_maximum_are_canonical() {
    for (bytes, expected_widgets, json) in [
        (
            include_bytes!("../../tests/fixtures/v3-default.eav").as_slice(),
            8,
            Some(include_str!("../../tests/fixtures/v3-default.json")),
        ),
        (
            include_bytes!("../../tests/fixtures/v3-maximum.eav").as_slice(),
            64,
            None,
        ),
    ] {
        assert_eq!(
            inspect_v3(bytes, json.is_some()),
            Ok(Migration {
                trailing: 0,
                before: expected_widgets,
                json: json.map(|text| String::from(text.trim_end())),
                after: expected_widgets,
                version: VERSION,
            })
        );
    }
}
