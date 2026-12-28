//! Fallible fixture preparation for integration tests. Keep the original error
//! and the exact caller position when setup fails before behavioral assertions.
pub mod checks;
pub use self::checks::*;
