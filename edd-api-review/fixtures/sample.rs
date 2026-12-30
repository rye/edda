//! Matches and near misses for every rule. `src/tests.rs` lists the matches.
#![allow(unused, dead_code)]

mod hidden {
	pub struct Leaky {
		pub count: u64,
		private: u64,
	}
	impl Leaky {
		pub fn add(&mut self) {}
	}
	pub struct Unreachable {
		pub count: u64,
	}
	impl Unreachable {
		pub fn add(&mut self) {}
	}
	pub fn reexported(left: u8, right: u8) {}
}
pub use hidden::Leaky as Renamed;
pub mod facade {
	pub use crate::hidden::reexported;
}
pub mod glob {
	mod inner {
		// Reexports in a circle must not hang the report.
		pub use super::*;
		pub fn swapped(a: &str, b: &str) {}
	}
	pub use inner::*;
}

pub struct ReadOnly {
	pub count: u64,
}
impl ReadOnly {
	pub fn read(&self) {}
	fn add(&mut self) {}
	pub fn json(&self) -> Option<serde_json::Value> {
		None
	}
}
pub struct Closed {
	count: u64,
}
impl Closed {
	pub fn add(&mut self) {}
}
pub struct Tuple(pub u64, u64);
impl Tuple {
	pub fn add(&mut self) {}
}

pub fn direct() -> serde_json::Value {
	serde_json::Value
}
pub fn nested() -> Result<Vec<serde_json::Map>, ()> {
	Err(())
}
pub fn iterator() -> impl Iterator<Item = serde_json::Value> {
	std::iter::empty()
}
pub fn callback() -> Box<dyn Fn() -> serde_json::Value> {
	Box::new(direct)
}
pub fn accepts(value: &serde_json::Value) {}
fn private() -> serde_json::Value {
	serde_json::Value
}

pub fn strings(a: String, b: String, c: u8) {}
pub fn apart(a: u64, b: &str, c: u64) {}
pub fn different(a: u32, b: u64, c: &str, d: String, e: &mut u64, f: &u64) {}
pub fn named(a: &Closed, b: &Closed) {}

/// Describes a documented module.
pub mod documentary {
	/// A documented callable.
	///
	/// ```rust
	/// let value = 1;
	/// assert_eq!(value, 1);
	/// ```
	pub fn documented() {}
	pub fn undocumented() {}
	/// Shown as text, not a Rust example.
	///
	/// ```text
	/// not Rust
	/// ```
	pub fn text_example() {}
	/// This example is intentionally ignored.
	///
	/// ```ignore
	/// not checked
	/// ```
	pub fn ignored_example() {}
	fn helper() {}
	#[derive(Debug)]
	pub struct Record {
		pub exposed: u32,
		hidden: u32,
	}
	pub enum Variant {
		One { field: u32 },
		Two(u32),
	}
	pub trait Contract {
		fn operation(&self);
		type Output;
		const VALUE: u32;
	}
	impl Contract for Record {
		fn operation(&self) {}
		type Output = u32;
		const VALUE: u32 = 1;
	}
	pub use Record as Alias;
}
mod undocumented_module {
	pub fn internal_only() {}
}

/// JSON inside of returned types.
pub mod carried {
	use serde_json::Value;

	pub struct Found {
		pub rows: Vec<Value>,
		pub complete: bool,
		notes: Value,
	}
	impl Found {
		pub fn empty() -> Option<Self> {
			None
		}
	}
	pub struct Page {
		pub found: Found,
	}
	pub enum Answer {
		Page(Box<Page>),
		Raw { json: Value },
		None,
	}
	pub type Rows = Vec<Value>;
	/// Only private JSON.
	pub struct Opaque {
		json: Value,
	}
	/// No function returns it.
	pub struct Request {
		pub filter: Value,
	}

	pub fn find() -> Result<Found, ()> {
		Err(())
	}
	pub fn page() -> Vec<Page> {
		Vec::new()
	}
	pub fn answer(request: Request) -> Answer {
		Answer::None
	}
	pub fn rows() -> Rows {
		Rows::new()
	}
	pub fn opaque() -> Option<Opaque> {
		None
	}
}

/// Arguments and fields whose types say less than their names.
pub mod plain {
	use std::{borrow::Cow, collections::HashMap, fmt, sync::Arc, time::Duration};

	pub struct Job {
		pub state: String,
		pub note: String,
		/// Code compares it with literals.
		pub priority: Option<Cow<'static, str>>,
		phase: Arc<str>,
		pub states: Vec<String>,
	}
	pub enum Event {
		Moved { name: String, last_state: Option<Box<str>> },
		Text(String),
	}
	struct Private {
		kind: &'static str,
	}
	pub fn finish(state: &str, job: &mut Job, name: &str) {}
	pub fn labels(kind: &HashMap<String, String>) {}

	pub struct Queue;
	impl Queue {
		pub fn set_paused(&mut self, paused: bool) {}
		pub fn strict(self, strict: bool) {}
		pub fn set_limit(&mut self, limit: u32, force: bool) {}
		pub fn run(&self, dry_run: bool) {}
	}
	pub fn check(strict: bool, name: &str) -> bool {
		strict
	}
	pub fn three_flags(a: bool, b: bool, c: bool, d: bool) {}

	pub fn wait(timeout_ms: u64, name: &str, max_seconds: Option<u64>) {}
	pub fn sleep(seconds: Duration, items: u64) {}

	#[derive(Debug)]
	pub struct Plain;
	#[derive(Debug)]
	pub struct Proper;
	impl fmt::Display for Proper {
		fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
			Ok(())
		}
	}
	impl std::error::Error for Proper {}
	pub fn text_error() -> Result<u8, String> {
		Ok(1)
	}
	pub fn plain_error() -> Result<u8, Plain> {
		Ok(1)
	}
	pub fn proper_error() -> Result<u8, Proper> {
		Ok(1)
	}
	pub fn foreign_error() -> std::io::Result<u8> {
		Ok(1)
	}
	pub use Event::*;
	pub use super::glob as other_glob;
}

/// Enums that are read from data.
pub mod read {
	use derive::Deserialize;
	pub trait Deserialize {}
	pub trait JsonSchema {}

	#[derive(Deserialize)]
	#[serde(rename_all = "snake_case")]
	pub enum Closed {
		#[serde(rename = "other")]
		One,
		Two,
	}
	#[derive(Deserialize)]
	enum PrivateClosed {
		One,
	}
	#[derive(Deserialize)]
	pub enum Open {
		One,
		#[serde(alias = "none", other)]
		Unknown,
	}
	#[derive(Deserialize)]
	#[serde(try_from = "String")]
	pub enum Converted {
		One,
	}
	#[derive(Deserialize)]
	pub enum WithData {
		One,
		#[serde(untagged)]
		New(String),
	}
	#[derive(Deserialize)]
	pub enum Choice {
		One,
	}
	impl JsonSchema for Choice {}
	pub enum Written {
		One,
	}
	impl Deserialize for Written {}
}

/// Tuples in signatures and fields.
pub mod tuples {
	use std::collections::HashMap;

	pub fn range() -> Option<(String, String)> {
		None
	}
	pub fn three() -> Vec<(bool, String, u8)> {
		Vec::new()
	}
	pub fn numbers(ends: &[(u8, i64)], name: (&str, u8)) {}
	pub fn clear() -> (Vec<u8>, bool) {
		(Vec::new(), true)
	}
	pub struct Seen {
		pub first: Option<(u64, u64)>,
		pub by_name: HashMap<String, (String, u8)>,
		hidden: (u8, u8),
	}
	pub type Cell = (u32, u32);
	pub trait Reach {
		fn reach(&self) -> (usize, f64);
		fn name(&self) -> (&str, bool);
	}
	pub fn lifetimes<'a, 'b>(pair: (&'a str, &'b str)) {}
}

/// Enums that callers copy and compare, or can't.
pub mod values {
	#[derive(Clone, Copy, PartialEq, Eq)]
	pub enum Complete {
		One,
	}
	#[derive(Clone, PartialEq, Eq)]
	pub enum NotCopy {
		One,
	}
	pub enum Neither {
		One,
	}
	pub enum WithData {
		One(u8),
	}
	pub enum Never {}
	#[derive(Debug)]
	pub enum Failure {
		One,
	}
	impl std::fmt::Display for Failure {
		fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
			Ok(())
		}
	}
	impl std::error::Error for Failure {}
}

/// Documentation with and without a summary.
pub mod summaries {
	/// Does one thing.
	///
	/// # Errors
	/// Never.
	pub fn first() -> Result<(), std::fmt::Error> {
		Ok(())
	}
	/// # Errors
	/// Never.
	pub fn heading() -> Result<(), std::fmt::Error> {
		Ok(())
	}
	/// Does another thing.
	/// # Errors
	/// Never. A heading ends the paragraph before it even without an empty line, so this text does
	/// not make the summary longer than the 200 characters that it can have, however much is here.
	pub fn heading_after_text() -> Result<(), std::fmt::Error> {
		Ok(())
	}
	pub struct Parts {
		/// - A list.
		pub list: u8,
		/// A field with a paragraph that is longer than the summary of a function can be. Lists of
		/// items show it only together with its type, where the whole text of every field is, so that
		/// nobody has to open a page of its own to read the rest of what it says.
		pub long: u8,
	}
	impl Parts {
		/// A method with a paragraph that is longer than a summary can be. Lists of items cut it
		/// off, or show all of it between the short texts of the other methods, and an editor shows
		/// more of it than anybody wants to read while they choose a method.
		pub fn long_text(&self) {}
		pub fn without(&self) {}
	}
}

pub mod foreign {
	pub use serde_json::{Map, Value as Json};
	pub(crate) use serde_json::map;
}

pub mod threads {
	pub struct Local {
		pub shared: std::rc::Rc<u8>,
	}
	pub struct Inside(pub Local);
	/// Only as good as what the caller puts in.
	pub struct Generic<T>(pub T);
}
