//! Whom a commander supports or opposes. Nobody else sees it, administrators included.
use crate::{
	bookmarks::line,
	failure::Failure,
	permission::{Operation, Resource},
	service::{Accounts, Session},
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// How many stances one account can have for each commander, and one request can change.
pub const MOST_STANCES: usize = MOST_WIRE_STANCES as usize;
const MOST_WIRE_STANCES: u16 = 200;
const MAX_NAME: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
enum Kind {
	Power,
	Superpower,
	Faction,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
enum Side {
	Support,
	Oppose,
	/// The commander said no to a suggestion, or took a power off the list.
	Neither,
}

/// What a commander thinks of one power, minor faction or superpower.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
pub struct Stance {
	kind: Kind,
	name: String,
	side: Side,
}

/// The successful GET response for a commander's stances.
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(tag = "kept", rename_all = "snake_case")]
pub enum StancesResponse {
	/// Without accounts, the browser keeps the list; the server has no list to return.
	Browser {
		/// The API identifier used by the browser to select its own local list.
		commander: String,
		/// Maximum number of names allowed in the list.
		most: u16,
	},
	/// An account-backed list, including an explicitly empty list.
	Account {
		/// The account's opaque identifier, serialized by UUID as a string.
		#[cfg_attr(feature = "schemars", schemars(with = "String"))]
		account: Uuid,
		/// The API identifier of the commander whose list is returned.
		commander: String,
		/// Maximum number of names allowed in the list.
		most: u16,
		/// All current choices; empty if the account has none.
		stances: Vec<Stance>,
	},
}

impl StancesResponse {
	/// Build the response when the browser keeps the list.
	#[must_use]
	pub fn browser(commander: String) -> Self {
		Self::Browser {
			commander,
			most: MOST_WIRE_STANCES,
		}
	}

	/// Build the response for a signed-in account and a list already authorized by the caller.
	#[must_use]
	pub fn account(account: Uuid, commander: String, stances: Vec<Stance>) -> Self {
		Self::Account {
			account,
			commander,
			most: MOST_WIRE_STANCES,
			stances,
		}
	}
}

/// One change. Without a `side`, the name leaves the list.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct StanceChange {
	kind: Kind,
	name: String,
	/// What the page showed. The change is refused if another device has chosen something else.
	was: Option<Side>,
	side: Option<Side>,
}

/// Changes to the stances of one commander, for [`Accounts::change_stances`], as the
/// browser sends them in JSON.
///
/// ```json
/// {
///     "account": "00000000-0000-4000-8000-000000000001",
///     "commander": "example",
///     "changes": [
///         {"kind": "power", "name": "edmund_mahon", "side": "support"},
///         {"kind": "faction", "name": "Example Party", "was": "support", "side": "oppose"},
///         {"kind": "superpower", "name": "empire", "was": "oppose"}
///     ]
/// }
/// ```
///
/// - `kind` is `power`, `superpower` or `faction`.
/// - `name` is the lowercase code of a power or superpower, or the name of a minor faction
///   as the game writes it.
/// - `side` is the new choice: `support`, `oppose` or `neither`. Without it, the name
///   leaves the list.
/// - `was` is the choice that the page showed before. It is missing if the name was not on
///   the list. The change is refused if another device has chosen something else since.
///
/// A [`Stance`] in an answer has the same `kind`, `name` and `side`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StanceChanges {
	/// Whose they are. Another tab may have signed in as somebody else meanwhile.
	account: Uuid,
	/// The API's ID of the commander.
	///
	/// This crate does not check that there is such a commander. The caller has to.
	pub commander: String,
	changes: Vec<StanceChange>,
}

impl StanceChange {
	fn checked(self) -> Result<Self, Failure> {
		let name = line(&self.name, MAX_NAME)?;
		let is_code = name.chars().all(|ch| ch.is_ascii_lowercase() || ch == '_');
		if self.kind != Kind::Faction && !is_code {
			return Err(Failure::Invalid);
		}
		Ok(Self { name, ..self })
	}
}

impl StanceChanges {
	fn checked(self) -> Result<Vec<StanceChange>, Failure> {
		if !(1..=MOST_STANCES).contains(&self.changes.len()) {
			return Err(Failure::Invalid);
		}
		self.changes
			.into_iter()
			.map(StanceChange::checked)
			.collect()
	}
}

/// The list after the changes, in the order that people read it.
fn changed(mut list: Vec<Stance>, changes: Vec<StanceChange>) -> Result<Vec<Stance>, Failure> {
	for StanceChange {
		kind,
		name,
		was,
		side,
	} in changes
	{
		let same = name.to_lowercase();
		let place = list
			.iter()
			.position(|one| one.kind == kind && one.name.to_lowercase() == same);
		let now = place.map(|index| list[index].side);
		if now != was && now != side {
			return Err(Failure::ChangedElsewhere);
		}
		match (place, side) {
			(Some(index), Some(side)) => list[index].side = side,
			(Some(index), None) => drop(list.swap_remove(index)),
			(None, Some(side)) => list.push(Stance { kind, name, side }),
			(None, None) => {}
		}
	}
	if list.len() > MOST_STANCES {
		return Err(Failure::TooManyStances);
	}
	list.sort_by(|a, b| (a.kind, &a.name).cmp(&(b.kind, &b.name)));
	Ok(list)
}

impl Accounts {
	/// What the user has chosen for this commander.
	///
	/// `commander` is the API's ID. The list is empty if the user has chosen nothing, and
	/// also if there is no such commander.
	///
	/// # Errors
	/// Returns [`Failure::Unavailable`] if the database is unavailable.
	pub async fn stances(
		&self,
		session: &Session,
		commander: &str,
	) -> Result<Vec<Stance>, Failure> {
		self.database().stances(session.account(), commander).await
	}

	/// Makes all of the changes or none, and returns the whole list as it is afterwards.
	///
	/// # Errors
	/// Returns an error and changes nothing, for example [`Failure::Invalid`] if a value
	/// is invalid, [`Failure::TooManyStances`] if there would be too many,
	/// [`Failure::ChangedElsewhere`] if another device has chosen something else than the
	/// page showed, and [`Failure::OtherAccount`] if the request names another account.
	pub async fn change_stances(
		&self,
		session: &Session,
		changes: StanceChanges,
	) -> Result<Vec<Stance>, Failure> {
		if !session.can(Operation::Change, Resource::Stances(changes.account)) {
			return Err(Failure::OtherAccount);
		}
		let commander = changes.commander.clone();
		let changes = changes.checked()?;
		self.database()
			.change_stances(session.account(), &commander, |list| changed(list, changes))
			.await
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::{Value, json};

	fn after(list: Value, changes: Value) -> Result<Vec<Stance>, Failure> {
		let mut request = json!({"account": Uuid::nil(), "commander": "one"});
		request["changes"] = changes;
		let changes = serde_json::from_value::<StanceChanges>(request)
			.map_err(|_invalid| Failure::Invalid)?
			.checked()?;
		changed(serde_json::from_value(list).unwrap(), changes)
	}

	#[test]
	fn get_response_serialization_distinguishes_browser_and_account() {
		assert_eq!(
			serde_json::to_value(StancesResponse::browser("sample".into())).unwrap(),
			json!({"kept": "browser", "commander": "sample", "most": MOST_STANCES})
		);
		let account = Uuid::nil();
		let full = json!([
			{"kind": "power", "name": "edmund_mahon", "side": "support"},
			{"kind": "superpower", "name": "alliance", "side": "neither"},
			{"kind": "faction", "name": "Example Union", "side": "oppose"}
		]);
		for list in [json!([]), full] {
			let response = StancesResponse::account(
				account,
				"sample".into(),
				serde_json::from_value(list.clone()).unwrap(),
			);
			assert_eq!(
				serde_json::to_value(response).unwrap(),
				json!({
					"kept": "account", "account": account, "commander": "sample",
					"most": MOST_STANCES, "stances": list
				})
			);
		}
	}

	#[test]
	fn a_press_changes_one_name_and_no_other() {
		let list = json!([
			{"kind": "power", "name": "edmund_mahon", "side": "support"},
			{"kind": "faction", "name": "Étoile Test Union", "side": "oppose"},
		]);
		let after = |changes| after(list.clone(), changes);
		let names = |list: Vec<Stance>| {
			list.into_iter()
				.map(|one| (one.name, one.side))
				.collect::<Vec<_>>()
		};
		let mahon = |side| ("edmund_mahon".to_owned(), side);
		let union = |side| ("Étoile Test Union".to_owned(), side);

		// The name keeps its spelling, whatever its case in another place.
		let turned = json!([{"kind": "faction", "name": "étoile test UNION ", "was": "oppose", "side": "support"}]);
		assert_eq!(
			names(after(turned).unwrap()),
			[mahon(Side::Support), union(Side::Support)]
		);
		let gone = json!([{"kind": "faction", "name": "Étoile Test Union", "was": "oppose"}]);
		assert_eq!(names(after(gone).unwrap()), [mahon(Side::Support)]);
		// A faction can have the name of a power.
		let same = json!([{"kind": "faction", "name": "edmund_mahon", "side": "oppose"}]);
		assert_eq!(after(same).unwrap().len(), 3);
		// The same press, sent again because its answer was lost.
		let again = json!([{"kind": "faction", "name": "Étoile Test Union", "was": null, "side": "oppose"}]);
		assert_eq!(after(again).unwrap().len(), 2);
		let stale =
			json!([{"kind": "power", "name": "edmund_mahon", "was": null, "side": "oppose"}]);
		assert_eq!(after(stale), Err(Failure::ChangedElsewhere));
	}

	#[test]
	fn names_have_limits() {
		let faction = |name: String| json!([{"kind": "faction", "name": name, "side": "oppose"}]);
		assert_eq!(after(json!([]), faction("é".repeat(128))).unwrap().len(), 1);
		let many: Vec<_> = (0..=MOST_STANCES)
			.map(
				|index| json!({"kind": "faction", "name": format!("Test {index}"), "side": "support"}),
			)
			.collect();
		let full = after(json!([]), json!(many[1..])).unwrap();
		assert_eq!(full.len(), MOST_STANCES);
		assert_eq!(
			after(json!(full), json!([many[0]])),
			Err(Failure::TooManyStances)
		);
		for wrong in [
			faction("é".repeat(129)),
			faction(" ".to_owned()),
			faction("\u{200b}".to_owned()),
			faction("two\nlines".to_owned()),
			faction("\u{0}".to_owned()),
			json!([{"kind": "power", "name": "Edmund Mahon", "side": "support"}]),
			json!([{"kind": "system", "name": "Test", "side": "support"}]),
			json!([{"kind": "faction", "name": "Test", "side": "love"}]),
			json!([{"kind": "faction", "name": "Test", "note": "x"}]),
			json!([]),
			json!(many),
		] {
			assert_eq!(after(json!([]), wrong), Err(Failure::Invalid));
		}
	}
}
