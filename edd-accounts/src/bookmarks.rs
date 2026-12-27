//! Places that a user keeps. Nobody else sees them, administrators included.
use crate::{
	database::bookmarks::Bookmark,
	failure::Failure,
	service::{Accounts, Session},
};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// How many one account may keep, and change at once.
pub const MOST_BOOKMARKS: usize = 1000;
const MOST_TAGS: usize = 12;
const MAX_TAG: usize = 32;
const MAX_TITLE: usize = 100;
const MAX_NOTE: usize = 500;
const MAX_NAME: usize = 256;
/// Light-years from Sol. The galaxy ends far before that.
const MAX_COORDINATE: f64 = 200_000.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Color {
	Blue,
	Green,
	Yellow,
	Orange,
	Red,
	Purple,
}

impl Color {
	fn name(self) -> &'static str {
		match self {
			Self::Blue => "blue",
			Self::Green => "green",
			Self::Yellow => "yellow",
			Self::Orange => "orange",
			Self::Red => "red",
			Self::Purple => "purple",
		}
	}
}

/// A place to keep, with what was known about it at that time.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewBookmark {
	/// `system-<address>`, `body-<address>-<body ID>` or `station-<market ID>`.
	place: String,
	name: String,
	/// Unknown for a station that nobody has reported.
	system_address: Option<String>,
	system_name: Option<String>,
	position: Option<[f64; 3]>,
	title: String,
	#[serde(default)]
	note: String,
	color: Color,
	#[serde(default)]
	tags: Vec<String>,
	/// When it was added before it was removed. Now, if there is none.
	added_at_unix: Option<i64>,
}

/// One change to some bookmarks. What is left out stays as it is.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BookmarkChange {
	places: Vec<String>,
	title: Option<String>,
	note: Option<String>,
	color: Option<Color>,
	#[serde(default)]
	add_tags: Vec<String>,
	#[serde(default)]
	remove_tags: Vec<String>,
}

/// The places whose bookmarks go.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BookmarkRemoval {
	places: Vec<String>,
}

/// A number as the game's IDs are written, without a sign or leading zeros.
fn is_id<T: std::str::FromStr + ToString>(text: &str) -> bool {
	text.parse::<T>().is_ok_and(|id| id.to_string() == text)
}

fn is_place(place: &str, system: Option<&str>) -> bool {
	let is_there = |address: &str| is_id::<u64>(address) && system.is_none_or(|own| own == address);
	match place.split_once('-') {
		Some(("system", address)) => is_there(address),
		Some(("body", rest)) => rest
			.split_once('-')
			.is_some_and(|(address, body)| is_there(address) && is_id::<u16>(body)),
		Some(("station", market)) => is_id::<u64>(market),
		_ => false,
	}
}

fn places(places: &[String]) -> Result<(), Failure> {
	let is_fine = (1..=MOST_BOOKMARKS).contains(&places.len())
		&& places.iter().all(|place| is_place(place, None));
	is_fine.then_some(()).ok_or(Failure::Invalid)
}

fn line(text: &str, most: usize) -> Result<String, Failure> {
	let text = text.trim();
	if text.is_empty() || text.chars().count() > most || text.contains(char::is_control) {
		return Err(Failure::Invalid);
	}
	Ok(text.to_owned())
}

fn note(text: &str) -> Result<String, Failure> {
	let text = text.trim().replace("\r\n", "\n");
	let is_odd = |ch: char| ch.is_control() && ch != '\n';
	if text.chars().count() > MAX_NOTE || text.contains(is_odd) {
		return Err(Failure::Invalid);
	}
	Ok(text)
}

/// Each once, whatever its case. People type several with commas between them.
fn tags(tags: &[String]) -> Result<Vec<String>, Failure> {
	let mut seen = HashSet::new();
	let mut kept = Vec::new();
	for tag in tags.iter().take(MOST_BOOKMARKS) {
		let tag = line(tag, MAX_TAG)?;
		if tag.contains(',') {
			return Err(Failure::Invalid);
		}
		if seen.insert(tag.to_lowercase()) {
			kept.push(tag);
		}
	}
	if kept.len() > MOST_TAGS {
		return Err(Failure::Invalid);
	}
	Ok(kept)
}

impl NewBookmark {
	fn checked(self) -> Result<Self, Failure> {
		let address = self.system_address.as_deref();
		let is_known = address.map_or(self.place.starts_with("station-"), is_id::<u64>);
		let is_near = |axis: &f64| axis.abs() <= MAX_COORDINATE;
		if !is_known
			|| !is_place(&self.place, address)
			|| !self.position.iter().flatten().all(is_near)
			|| self.added_at_unix.is_some_and(|at| at < 0)
		{
			return Err(Failure::Invalid);
		}
		Ok(Self {
			name: line(&self.name, MAX_NAME)?,
			system_name: self
				.system_name
				.map(|name| line(&name, MAX_NAME))
				.transpose()?,
			title: line(&self.title, MAX_TITLE)?,
			note: note(&self.note)?,
			tags: tags(&self.tags)?,
			..self
		})
	}
}

impl Accounts {
	/// The bookmarks of the user, the newest first.
	///
	/// # Errors
	/// Returns an error if the database is unavailable.
	pub async fn bookmarks(&self, session: &Session) -> Result<Vec<Bookmark>, Failure> {
		self.database().bookmarks(session.account()).await
	}

	/// Adds those that the user doesn't have yet, all or none. The answer has those that the
	/// user had before as they are.
	///
	/// # Errors
	/// Returns an error if one is invalid, or if there would be too many.
	pub async fn add_bookmarks(
		&self,
		session: &Session,
		new: Vec<NewBookmark>,
	) -> Result<Vec<Bookmark>, Failure> {
		if !(1..=MOST_BOOKMARKS).contains(&new.len()) {
			return Err(Failure::Invalid);
		}
		let new = new
			.into_iter()
			.map(NewBookmark::checked)
			.collect::<Result<Vec<_>, _>>()?;
		let places: Vec<&str> = new.iter().map(|one| one.place.as_str()).collect();
		let new = serde_json::to_value(&new).map_err(|_never| Failure::Invalid)?;
		self.database()
			.add_bookmarks(session.account(), &places, new)
			.await
	}

	/// Returns those that were changed.
	///
	/// # Errors
	/// Returns an error and changes nothing if a value is invalid.
	pub async fn change_bookmarks(
		&self,
		session: &Session,
		change: BookmarkChange,
	) -> Result<Vec<Bookmark>, Failure> {
		places(&change.places)?;
		let change = BookmarkEdit {
			title: change
				.title
				.map(|title| line(&title, MAX_TITLE))
				.transpose()?,
			note: change.note.map(|text| note(&text)).transpose()?,
			color: change.color.map(Color::name),
			add_tags: tags(&change.add_tags)?,
			remove_tags: change.remove_tags,
			places: change.places,
		};
		self.database()
			.change_bookmarks(session.account(), &change)
			.await
	}

	/// # Errors
	/// Returns an error if a place is invalid or the database is unavailable.
	pub async fn remove_bookmarks(
		&self,
		session: &Session,
		removal: BookmarkRemoval,
	) -> Result<(), Failure> {
		places(&removal.places)?;
		self.database()
			.remove_bookmarks(session.account(), &removal.places)
			.await
	}
}

/// A [`BookmarkChange`] that was checked.
pub(crate) struct BookmarkEdit {
	pub(crate) places: Vec<String>,
	pub(crate) title: Option<String>,
	pub(crate) note: Option<String>,
	pub(crate) color: Option<&'static str>,
	pub(crate) add_tags: Vec<String>,
	pub(crate) remove_tags: Vec<String>,
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::{Value, json};

	fn checked(change: &Value) -> Result<NewBookmark, Failure> {
		let mut bookmark = json!({
			"place": "body-18446744073709551615-4", "name": "Test 1 a",
			"system_address": "18446744073709551615", "position": [1.5, -2.25, 200_000.0],
			"title": " Farm ", "color": "green",
		});
		let fields = bookmark.as_object_mut().unwrap();
		fields.extend(change.as_object().unwrap().clone());
		serde_json::from_value::<NewBookmark>(bookmark)
			.map_err(|_invalid| Failure::Invalid)?
			.checked()
	}

	#[test]
	fn a_bookmark_names_its_place_exactly() {
		assert_eq!(checked(&json!({})).unwrap().title, "Farm");
		let carrier = json!({"place": "station-3700000001", "system_address": null});
		checked(&carrier).unwrap();
		for wrong in [
			json!({"place": "body-1-4"}),
			json!({"place": "system-1"}),
			json!({"place": "body-18446744073709551615-04"}),
			json!({"place": "body-18446744073709551615"}),
			json!({"place": "station-18446744073709551616"}),
			json!({"place": "station--1"}),
			json!({"place": "cluster-1"}),
			json!({"system_address": null}),
			json!({"system_address": "+1"}),
			json!({"position": [0, 0, 200_001]}),
			json!({"position": [0, 0]}),
			json!({"color": "pink"}),
			json!({"account_id": "1"}),
		] {
			assert_eq!(checked(&wrong).err(), Some(Failure::Invalid), "{wrong}");
		}
	}

	#[test]
	fn what_people_write_has_limits() {
		let long = |length| "é".repeat(length);
		let kept = checked(&json!({
			"title": long(100), "note": format!("one\r\ntwo {}", long(492)),
			"tags": ["Farm ", "farm", "Raw"],
		}))
		.unwrap();
		assert_eq!(kept.tags, ["Farm", "Raw"]);
		assert!(kept.note.starts_with("one\ntwo"));
		let many: Vec<_> = (0..13).map(|tag| tag.to_string()).collect();
		for wrong in [
			json!({"title": " "}),
			json!({"title": long(101)}),
			json!({"title": "two\nlines"}),
			json!({"note": long(501)}),
			json!({"note": "\u{7}"}),
			json!({"tags": [""]}),
			json!({"tags": ["a,b"]}),
			json!({"tags": [long(33)]}),
			json!({"tags": many}),
		] {
			assert_eq!(checked(&wrong).err(), Some(Failure::Invalid), "{wrong}");
		}
	}
}
