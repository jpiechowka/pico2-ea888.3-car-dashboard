//! Documentation inventory and literal include ownership.
pub mod includes;
pub mod visitor;
pub(crate) use self::visitor::inspect_source;
