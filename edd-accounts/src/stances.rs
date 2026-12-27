//! Whom a commander supports or opposes. Nobody else sees it, administrators included.
use crate::{
	bookmarks::line,
	failure::Failure,
	permission::{Operation, Resource},
	service::{Accounts, Session},
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// How many one account may have for each commander, and change at once.
pub const MOST_STANCES: usize = 200;
const MAX_NAME: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
	Power,
	Superpower,
	Faction,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Side {
	Support,
	Oppose,
	/// The commander said no to a suggestion, or took a power off the list.
	Neither,
}

/// What a commander thinks of one power, minor faction or superpower.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stance {
	kind: Kind,
	name: String,
	stance: Side,
}

/// One change. Without a `stance`, the name leaves the list.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct StanceChange {
	kind: Kind,
	name: String,
	/// What the page showed. The change is refused if another device has chosen something else.
	was: Option<Side>,
	stance: Option<Side>,
}

/// Changes to the list of one commander, all or none.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StanceChanges {
	/// Whose they are. Another tab may have signed in as somebody else meanwhile.
	account: Uuid,
	/// The API's ID of the commander. The caller has to know that there is one.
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
		stance,
	} in changes
	{
		let same = name.to_lowercase();
		let place = list
			.iter()
			.position(|one| one.kind == kind && one.name.to_lowercase() == same);
		let now = place.map(|index| list[index].stance);
		if now != was && now != stance {
			return Err(Failure::ChangedElsewhere);
		}
		match (place, stance) {
			(Some(index), Some(stance)) => list[index].stance = stance,
			(Some(index), None) => drop(list.swap_remove(index)),
			(None, Some(stance)) => list.push(Stance { kind, name, stance }),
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
	/// # Errors
	/// Returns an error if the database is unavailable.
	pub async fn stances(
		&self,
		session: &Session,
		commander: &str,
	) -> Result<Vec<Stance>, Failure> {
		self.database().stances(session.account(), commander).await
	}

	/// Returns the whole list as it is afterwards.
	///
	/// # Errors
	/// Returns an error and changes nothing if a value is invalid, if there would be too many,
	/// or if another device has chosen something else than the page showed.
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
		let changes = json!({"account": Uuid::nil(), "commander": "one", "changes": changes});
		let changes = serde_json::from_value::<StanceChanges>(changes)
			.map_err(|_invalid| Failure::Invalid)?
			.checked()?;
		changed(serde_json::from_value(list).unwrap(), changes)
	}

	#[test]
	fn a_press_changes_one_name_and_no_other() {
		let list = json!([
			{"kind": "power", "name": "edmund_mahon", "stance": "support"},
			{"kind": "faction", "name": "Étoile Test Union", "stance": "oppose"},
		]);
		let after = |changes| after(list.clone(), changes);
		let names = |list: Vec<Stance>| {
			list.into_iter()
				.map(|one| (one.name, one.stance))
				.collect::<Vec<_>>()
		};
		let mahon = |side| ("edmund_mahon".to_owned(), side);
		let union = |side| ("Étoile Test Union".to_owned(), side);

		// The name keeps its spelling, whatever its case in another place.
		let turned = json!([{"kind": "faction", "name": "étoile test UNION ", "was": "oppose", "stance": "support"}]);
		assert_eq!(
			names(after(turned).unwrap()),
			[mahon(Side::Support), union(Side::Support)]
		);
		let gone = json!([{"kind": "faction", "name": "Étoile Test Union", "was": "oppose"}]);
		assert_eq!(names(after(gone).unwrap()), [mahon(Side::Support)]);
		// A faction can have the name of a power.
		let same = json!([{"kind": "faction", "name": "edmund_mahon", "stance": "oppose"}]);
		assert_eq!(after(same).unwrap().len(), 3);
		// The same press, sent again because its answer was lost.
		let again = json!([{"kind": "faction", "name": "Étoile Test Union", "was": null, "stance": "oppose"}]);
		assert_eq!(after(again).unwrap().len(), 2);
		let stale =
			json!([{"kind": "power", "name": "edmund_mahon", "was": null, "stance": "oppose"}]);
		assert_eq!(after(stale), Err(Failure::ChangedElsewhere));
	}

	#[test]
	fn names_have_limits() {
		let faction = |name: String| json!([{"kind": "faction", "name": name, "stance": "oppose"}]);
		assert_eq!(after(json!([]), faction("é".repeat(128))).unwrap().len(), 1);
		let many: Vec<_> = (0..=MOST_STANCES)
			.map(
				|index| json!({"kind": "faction", "name": format!("Test {index}"), "stance": "support"}),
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
			json!([{"kind": "power", "name": "Edmund Mahon", "stance": "support"}]),
			json!([{"kind": "system", "name": "Test", "stance": "support"}]),
			json!([{"kind": "faction", "name": "Test", "stance": "love"}]),
			json!([{"kind": "faction", "name": "Test", "note": "x"}]),
			json!([]),
			json!(many),
		] {
			assert_eq!(after(json!([]), wrong), Err(Failure::Invalid));
		}
	}
}
