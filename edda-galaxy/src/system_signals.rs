//! The signals of a system that EDDN `fsssignaldiscovered/1` messages report.
//!
//! One scan of a system often arrives as several messages with the same
//! observation time, from one sender or several, and each lists only some of
//! the signals. Lists with the same time are therefore united; a newer list
//! still replaces an older one.
//!
//! The result does not depend on the order or number of arrivals: a list maps
//! each identity to its ranked occurrences, two lists keep the better entry for
//! each occurrence, and both limits depend only on the entry or its position.
use crate::{Patch, PgConnection, Precedence, expand_provenance, hash, normalize_jsonb};
use anyhow::Result;
use serde_json::{Map, Value};
use std::collections::BTreeMap;

#[cfg(test)]
mod tests;

/// Entries kept for one system, about three times the longest list observed.
const MAX_ENTRIES: usize = 2_000;
/// Encoded bytes of one entry; observed entries stay below 300.
const MAX_ENTRY_BYTES: usize = 1_024;

/// Fields that tell apart signals with the same name. The entry time, the
/// signal type and the station flag only describe a signal.
const IDENTITY: [&str; 6] = [
	"USSType",
	"ThreatLevel",
	"SpawningFaction",
	"SpawningState",
	"SpawningPower",
	"OpposingPower",
];

/// A symbol such as `$MULTIPLAYER_SCENARIO14_TITLE;` names a kind of signal. A
/// list repeats it for each site of that kind. Any other name, such as that of
/// a station or carrier, belongs to one signal.
///
/// Symbols sort first, so the entry limit drops named signals before them.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Identity {
	named: bool,
	name: String,
	details: [String; IDENTITY.len()],
}

/// Occurrences of each signal, best described first.
#[derive(Debug, PartialEq)]
struct Signals(BTreeMap<Identity, Vec<Value>>);

impl Signals {
	/// Entries without a name, beyond the size limit, or that PostgreSQL cannot
	/// store are left out.
	fn read(list: &Value) -> Self {
		let mut signals = BTreeMap::<_, Vec<_>>::new();
		for entry in list.as_array().into_iter().flatten() {
			if let Some((identity, entry)) = read_entry(entry) {
				signals.entry(identity).or_default().push(entry);
			}
		}
		for (identity, entries) in &mut signals {
			entries.sort_by_cached_key(|entry| std::cmp::Reverse(rank(entry)));
			if identity.named {
				entries.truncate(1);
			}
		}
		Self(signals).bounded()
	}

	fn unite(mut self, other: Self) -> Self {
		for (identity, entries) in other.0 {
			let known = self.0.entry(identity).or_default();
			for (index, entry) in entries.into_iter().enumerate() {
				match known.get_mut(index) {
					Some(known) if entry != *known && rank(&entry) > rank(known) => *known = entry,
					Some(_) => {}
					None => known.push(entry),
				}
			}
		}
		self.bounded()
	}

	fn bounded(mut self) -> Self {
		let mut left = MAX_ENTRIES;
		self.0.retain(|_, entries| {
			entries.truncate(left);
			left -= entries.len();
			!entries.is_empty()
		});
		self
	}

	fn into_list(self) -> Value {
		self.0.into_values().flatten().collect()
	}
}

fn read_entry(entry: &Value) -> Option<(Identity, Value)> {
	let mut entry = entry.clone();
	let fields = entry.as_object_mut()?;
	// The message already names the event. The schema forbids the remaining
	// time, which is short-lived and can identify the sender.
	fields.remove("event");
	fields.remove("TimeRemaining");
	normalize_jsonb(&mut entry).ok()?;
	if entry.to_string().len() > MAX_ENTRY_BYTES {
		return None;
	}
	let name = entry["SignalName"].as_str()?.to_owned();
	let identity = Identity {
		named: !name.starts_with('$'),
		name,
		details: IDENTITY.map(|field| entry.get(field).map_or_default(Value::to_string)),
	};
	Some((identity, entry))
}

/// Of two entries for the same signal the one with more fields wins, then the
/// later one. The hash only makes the choice total.
fn rank(entry: &Value) -> (usize, String, String) {
	(
		entry.as_object().map_or(0, Map::len),
		entry["timestamp"].as_str().unwrap_or("").to_owned(),
		hash(entry),
	)
}

/// Whether a field of an entity is such a list. Body signals are counts.
pub(crate) fn is_list(kind: &str, field: &str) -> bool {
	kind == "system" && field == "signals"
}

/// What an incoming list does to the stored one, and the list to store when it
/// wins. A list that adds nothing keeps the stored value, whatever its order,
/// and so does a value that is not a list.
pub(crate) fn reconcile(
	time: &str,
	incoming: &Value,
	stored_time: &str,
	stored: &Value,
) -> (Precedence, Value) {
	match time.cmp(stored_time) {
		std::cmp::Ordering::Less => (Precedence::Older, Value::Null),
		_ if !incoming.is_array() => (Precedence::Keep, Value::Null),
		std::cmp::Ordering::Greater => (Precedence::Incoming, Signals::read(incoming).into_list()),
		std::cmp::Ordering::Equal => {
			let known = Signals::read(stored);
			let united = Signals::read(stored).unite(Signals::read(incoming));
			if united == known {
				(Precedence::Keep, Value::Null)
			} else {
				(Precedence::Incoming, united.into_list())
			}
		}
	}
}

/// Whether a repeated observation holds signals that the stored list of the
/// same time lacks. Earlier builds kept only one of several such lists, so
/// repeating the observations completes it.
///
/// Reads without a lock, and only for observations with a signal list.
pub(crate) async fn missing(
	db: &mut PgConnection,
	world: &str,
	patches: &[&Patch],
) -> Result<bool> {
	for patch in patches {
		let Some(list) = patch
			.data
			.get("signals")
			.filter(|_| is_list(patch.kind, "signals"))
		else {
			continue;
		};
		let stored: Option<(Value, Value)> = sqlx::query_as(
			"SELECT data,provenance FROM edda_galaxy.entity WHERE world=$1 AND kind=$2 AND key=$3",
		)
		.bind(world)
		.bind(patch.kind)
		.bind(&patch.key)
		.fetch_optional(&mut *db)
		.await?;
		let Some((data, provenance)) = stored else {
			continue;
		};
		let provenance = expand_provenance(&provenance, &data)?;
		if provenance["signals"][0].as_str() == Some(&patch.time)
			&& reconcile(&patch.time, list, &patch.time, &data["signals"]).0 == Precedence::Incoming
		{
			return Ok(true);
		}
	}
	Ok(false)
}
