//! Stands in for `serde_json`, with the same paths for the types that a rule names.
pub mod map {
	pub struct Map;
}
pub mod value {
	pub struct Value;
}
pub use {map::Map, value::Value};
