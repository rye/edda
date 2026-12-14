//! What a Spansh dump would add to the facts already retained.
//!
//! Two differences describe each system. The dump *reports* a fact when its
//! record differs from the retained dump record. The fact *changes* when the
//! merged system that readers see would differ too. A reported fact that
//! changes nothing already arrived another way, usually through EDDN.
//!
//! Both sides use the read-time merge, so precedence and unit conversions match
//! what readers get. Observation times alone are never a difference.
use super::{Merge, Observations, Observed, Place, begin, chunks, id};
use crate::commodities;
use anyhow::{Context, Result};
use edda_domain::query::{station_service, station_symbol};
use futures_util::TryStreamExt;
use serde::Serialize;
use serde_json::{Map, Value, json};
use sqlx::{PgConnection, Row};
use std::{
	borrow::Cow,
	collections::{BTreeMap, BTreeSet},
	ops::AddAssign,
};

#[cfg(test)]
mod tests;

// The bounds follow `SYSTEM_AND_BODIES`, for a list of addresses.
const SYSTEMS_AND_BODIES: &str = "SELECT a.address,e.kind,e.key,e.data,e.provenance
	FROM unnest($1::text[]) a(address) CROSS JOIN LATERAL (
		SELECT kind,key,data,provenance FROM edda_galaxy.entity
		WHERE world='live' AND kind='system' AND key=a.address
		UNION ALL
		SELECT kind,key,data,provenance FROM edda_galaxy.entity
		WHERE world='live' AND kind='body' AND key>=a.address||':0' AND key<=a.address||':'||$2
			AND starts_with(key,a.address||':')
	) e";
// A station that only its position places here reads the same before and after
// the import, so the listed stations are enough.
const LISTED_STATIONS: &str = "SELECT kind,key,data,provenance FROM edda_galaxy.entity
	WHERE world='live' AND kind='station' AND key=ANY($1)";

/// Outcomes of the facts that a dump reports for the first time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct FactTally {
	/// Nothing was known. The import adds the value.
	pub added: u64,
	/// Another value was known. The import replaces it.
	pub changed: u64,
	/// The same value was already known, perhaps in the journal's spelling or unit.
	pub known: u64,
	/// A newer, different value was already known and stays.
	pub newer: u64,
	/// The import would change the value, but reads take this field from dumps
	/// alone, so live observations could not have supplied it.
	pub dump_only: u64,
	/// The value is no longer read, for example because its station moved.
	pub removed: u64,
	/// Reads of a fact change although the dump reports nothing new for it.
	pub indirect: u64,
}

impl AddAssign for FactTally {
	fn add_assign(&mut self, other: Self) {
		self.added += other.added;
		self.changed += other.changed;
		self.known += other.known;
		self.newer += other.newer;
		self.dump_only += other.dump_only;
		self.removed += other.removed;
		self.indirect += other.indirect;
	}
}

/// Outcomes of the compared systems.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct SystemTally {
	pub compared: u64,
	/// No record and no observation existed.
	pub new: u64,
	/// At least one fact that live observations can supply would change.
	pub changed: u64,
	/// Only facts that reads take from dumps alone would change.
	pub dump_only: u64,
	/// The dump reports new facts, but all of them were already known.
	pub covered: u64,
	/// The dump reports only newer observation times.
	pub times_only: u64,
	/// The record is dated too far ahead to be imported.
	pub future: u64,
}

impl AddAssign for SystemTally {
	fn add_assign(&mut self, other: Self) {
		self.compared += other.compared;
		self.new += other.new;
		self.changed += other.changed;
		self.dump_only += other.dump_only;
		self.covered += other.covered;
		self.times_only += other.times_only;
		self.future += other.future;
	}
}

/// The changes one or more batches would make.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct SpanshChanges {
	pub systems: SystemTally,
	/// Facts of new systems, by kind: `system`, `body` or `station`.
	pub new_systems: BTreeMap<String, FactTally>,
	/// Facts of systems already known, by kind.
	pub known_systems: BTreeMap<String, FactTally>,
	/// Facts of systems already known, by kind and field, such as `body.gravity`.
	pub fields: BTreeMap<String, FactTally>,
}

impl AddAssign for SpanshChanges {
	fn add_assign(&mut self, other: Self) {
		self.systems += other.systems;
		for (mine, theirs) in [
			(&mut self.new_systems, other.new_systems),
			(&mut self.known_systems, other.known_systems),
			(&mut self.fields, other.fields),
		] {
			for (name, tally) in theirs {
				*mine.entry(name).or_default() += tally;
			}
		}
	}
}

/// One fact: its kind, the body or station it describes, and its field.
type Fact = (&'static str, String, String);
type Facts<'a> = BTreeMap<Fact, Cow<'a, Value>>;

/// Times say when a fact was seen, and identities are not facts of their own.
fn is_fact(field: &str) -> bool {
	!is_clock(field) && !["id", "id64", "bodyId", "bodies", "stations"].contains(&field)
}

fn is_clock(field: &str) -> bool {
	["date", "updateTime", "timestamps"].contains(&field)
}

fn is_empty(value: &Value) -> bool {
	match value {
		Value::Null => true,
		Value::Array(items) => items.is_empty(),
		Value::Object(fields) => fields
			.iter()
			.all(|(field, value)| is_clock(field) || is_empty(value)),
		_ => false,
	}
}

fn add_facts<'a>(facts: &mut Facts<'a>, kind: &'static str, member: &str, value: &'a Value) {
	let mut add = |field: String, value: Cow<'a, Value>| {
		if !is_empty(&value) {
			facts.insert((kind, member.to_owned(), field), value);
		}
	};
	for (field, value) in value.as_object().into_iter().flatten() {
		if !is_fact(field) {
			continue;
		}
		match (field.as_str(), value) {
			// These objects only group facts that have their own time.
			("signals" | "market" | "shipyard" | "outfitting", Value::Object(group)) => {
				for (name, value) in group.iter().filter(|(name, _)| is_fact(name)) {
					add(format!("{field}.{name}"), Cow::Borrowed(value));
				}
			}
			// The journal reports the signals of a ring apart from the ring.
			("rings" | "belts", Value::Array(rings)) => {
				let mut signals = Map::new();
				let mut shapes = Vec::new();
				for ring in rings {
					let mut shape = ring.clone();
					if let Some(shape) = shape.as_object_mut() {
						shape.remove("id64");
						if let Some(found) = shape.remove("signals") {
							signals.insert(ring["name"].as_str().unwrap_or("").into(), found);
						}
					}
					shapes.push(shape);
				}
				add(format!("{field}.signals"), Cow::Owned(signals.into()));
				add(field.clone(), Cow::Owned(shapes.into()));
			}
			_ => add(field.clone(), Cow::Borrowed(value)),
		}
	}
}

fn facts(system: &Value) -> Result<Facts<'_>> {
	let mut facts = Facts::new();
	add_facts(&mut facts, "system", "", system);
	for body in system["bodies"].as_array().into_iter().flatten() {
		add_facts(&mut facts, "body", &chunks::member_key(body, true)?, body);
	}
	for (_, station) in chunks::stations(system)? {
		add_facts(&mut facts, "station", &id(&station["id"])?, station);
	}
	Ok(facts)
}

/// One spelling for values that differ only in number format, list order or
/// nested observation times.
fn canonical(value: &Value) -> Value {
	match value {
		Value::Number(number) if number.as_u64().is_none() && number.as_i64().is_none() => {
			match number.as_f64() {
				#[expect(
					clippy::cast_possible_truncation,
					reason = "the range check keeps the value in bounds"
				)]
				Some(real) if real.fract() == 0.0 && real.abs() < 9.2e18 => (real as i64).into(),
				Some(real) => real.into(),
				None => value.clone(),
			}
		}
		Value::Array(items) => {
			let mut items: Vec<_> = items
				.iter()
				.map(|item| {
					let item = canonical(item);
					(item.to_string(), item)
				})
				.collect();
			items.sort_by(|a, b| a.0.cmp(&b.0));
			items.into_iter().map(|(_, item)| item).collect()
		}
		Value::Object(fields) => fields
			.iter()
			.filter(|(field, value)| !is_clock(field) && !value.is_null())
			.map(|(field, value)| (field.clone(), canonical(value)))
			.collect::<Map<_, _>>()
			.into(),
		_ => value.clone(),
	}
}

/// The journal field, and the number of its units in one dump unit, of body
/// facts that reads keep under both names.
fn journal_field(field: &str) -> Option<(&'static str, f64)> {
	Some(match field {
		"gravity" => ("surfaceGravity", 9.80665),
		"radius" => ("radiusMetres", 1000.0),
		"distanceToArrival" => ("distanceToArrivalLs", 1.0),
		"orbitalPeriod" => ("OrbitalPeriod", 86_400.0),
		"semiMajorAxis" => ("SemiMajorAxis", 149_597_870_700.0),
		"orbitalEccentricity" => ("Eccentricity", 1.0),
		"orbitalInclination" => ("OrbitalInclination", 1.0),
		"argOfPeriapsis" => ("Periapsis", 1.0),
		"meanAnomaly" => ("MeanAnomaly", 1.0),
		"ascendingNode" => ("AscendingNode", 1.0),
		"volcanismType" => ("volcanism", 1.0),
		"atmosphereType" => ("atmosphere", 1.0),
		// The dump describes a star's class, which journals report as a letter.
		"subType" => ("starType", 1.0),
		_ => return None,
	})
}

/// Whether reads can take this field from live observations.
fn is_live(kind: &str, field: &str) -> bool {
	match kind {
		"system" => [
			"name",
			"coords",
			"allegiance",
			"primaryEconomy",
			"secondaryEconomy",
			"government",
			"security",
			"population",
			"factions",
			"controllingFaction",
			"bodyCount",
		]
		.contains(&field),
		"body" => {
			journal_field(field).is_some()
				|| [
					"name",
					"type",
					"isLandable",
					"surfaceTemperature",
					"reserveLevel",
					"atmosphereComposition",
					"earthMasses",
					"rings",
					"belts",
					"materials",
					"parents",
					"signals.signals",
					"signals.genuses",
				]
				.contains(&field)
		}
		_ => [
			"name",
			"type",
			"economies",
			"government",
			"allegiance",
			"carrierDockingAccess",
			"services",
			"landingPads",
			"distanceToArrival",
			"market.commodities",
		]
		.contains(&field),
	}
}

/// Bodies and stations move along their orbits, so each visit reports another
/// position.
fn is_moving(field: &str) -> bool {
	[
		"meanAnomaly",
		"MeanAnomaly",
		"distanceToArrival",
		"distanceToArrivalLs",
	]
	.contains(&field)
}

/// The letters and digits of a label, without the parts that only one source
/// writes: `$economy_HighTech;` and `High Tech` agree.
fn label(text: &str) -> String {
	let text = text
		.trim_start_matches('$')
		.trim_end_matches(';')
		.to_ascii_lowercase();
	let text = [
		"economy_",
		"government_",
		"system_security_",
		"galaxy_map_info_state_",
		"galaxy_map_security_",
	]
	.iter()
	.find_map(|prefix| text.strip_prefix(prefix))
	.unwrap_or(&text);
	match text {
		"agri" => return "agriculture".into(),
		"prisoncolony" => return "prison".into(),
		_ => {}
	}
	text.replace("sulphur", "sulfur")
		.replace("earthlike", "earth like")
		.split(|c: char| !c.is_ascii_alphanumeric())
		.filter(|word| !["", "no", "atmosphere", "volcanism", "sudarsky"].contains(word))
		.map(|word| if word == "body" { "world" } else { word })
		.collect()
}

fn station_type(text: &str) -> String {
	match station_symbol(text).as_str() {
		"fleetcarrier" => "drakeclasscarrier",
		"crateroutpost" | "surfacestation" => "planetaryoutpost",
		"craterport" => "planetaryport",
		"onfootsettlement" => "settlement",
		"bernal" => "ocellus",
		kind => kind.trim_end_matches("starport"),
	}
	.to_owned()
}

fn service(text: &str) -> String {
	match station_symbol(text).as_str() {
		// The dump names the engineering workshop after its menu entry.
		"workshop" => "engineering".into(),
		"registeringcolonisation" => "systemcolonisation".into(),
		symbol => station_service(text).map_or_else(|| symbol.to_owned(), station_symbol),
	}
}

/// The part of a faction that both sources report.
fn faction(value: &Value) -> Value {
	let influence = value["influence"].as_f64().map(|part| (part * 1e4).round());
	json!([value["name"], influence, value["state"].as_str().map(label)])
}

/// A value without the differences in spelling and detail between the sources.
fn meaning(kind: &str, field: &str, value: &Value) -> Value {
	let meaning = match (kind, field) {
		("station", "government") => value.as_str().map(|text| match label(text).as_str() {
			"carrier" => json!("privateownership"),
			text => json!(text),
		}),
		(_, "government" | "primaryEconomy" | "secondaryEconomy" | "security")
		| ("body", "subType" | "atmosphereType" | "volcanismType" | "atmosphere" | "volcanism") => {
			value.as_str().map(|text| json!(label(text)))
		}
		("system", "factions") => value
			.as_array()
			.map(|all| all.iter().map(faction).collect()),
		("system", "controllingFaction") => value.get("name").cloned(),
		("station", "type") => value.as_str().map(|text| json!(station_type(text))),
		("station", "carrierDockingAccess") => value.as_str().map(|text| json!(label(text))),
		("station", "services") => value.as_array().map(|names| {
			let names: BTreeSet<_> = names
				.iter()
				.filter_map(Value::as_str)
				.map(service)
				.collect();
			json!(names)
		}),
		("station", "market.commodities") => commodities(value).ok().map(|mut goods| {
			for good in goods.as_object_mut().into_iter().flatten() {
				if let Some(good) = good.1.as_object_mut() {
					good.retain(|field, _| {
						["buyPrice", "sellPrice", "demand", "stock"].contains(&field.as_str())
					});
				}
			}
			goods
		}),
		_ => None,
	};
	canonical(meaning.as_ref().unwrap_or(value))
}

fn same(fact: &Fact, a: Option<&Cow<'_, Value>>, b: Option<&Cow<'_, Value>>) -> bool {
	let (kind, _, field) = fact;
	match (a, b) {
		(None, None) => true,
		(Some(a), Some(b)) => {
			a == b
				|| (*kind != "system" && is_moving(field))
				|| meaning(kind, field, a) == meaning(kind, field, b)
		}
		_ => false,
	}
}

/// Whether the journal's form of a dump fact was already known.
fn known_from_journal(before: &Facts<'_>, fact: &Fact, value: &Value) -> bool {
	// Journal and dump round the same measurement to different lengths.
	const TOLERANCE: f64 = 1e-4;
	let (kind, member, field) = fact;
	let Some((journal, units)) = journal_field(field).filter(|_| *kind == "body") else {
		return false;
	};
	let Some(known) = before.get(&(*kind, member.clone(), journal.to_owned())) else {
		return false;
	};
	if journal == "starType" || is_moving(field) {
		return true;
	}
	match (value, &**known) {
		(Value::Number(value), Value::Number(known)) => value
			.as_f64()
			.zip(known.as_f64())
			.is_some_and(|(value, known)| {
				let known = known / units;
				(value - known).abs() <= TOLERANCE * value.abs().max(known.abs())
			}),
		(Value::String(value), Value::String(known)) => label(value) == label(known),
		_ => false,
	}
}

/// The four views of one system that its differences are taken from.
struct Views {
	/// The retained dump record alone, and after the import.
	records: [Value; 2],
	/// The merged system that readers see, and after the import.
	reads: [Value; 2],
	/// Whether a record or an observation already existed.
	known: bool,
}

fn compare(views: &Views) -> Result<SpanshChanges> {
	let [old, new] = [facts(&views.records[0])?, facts(&views.records[1])?];
	let [before, after] = [facts(&views.reads[0])?, facts(&views.reads[1])?];
	let mut tallies = BTreeMap::<(&str, &str), FactTally>::new();
	let (mut reported, mut dump_only, mut changed) = (false, false, false);
	let every: BTreeSet<_> = new
		.keys()
		.chain(before.keys())
		.chain(after.keys())
		.collect();
	for fact in every {
		let (kind, _, field) = fact;
		let value = new.get(fact);
		let in_dump = value.is_some() && !same(fact, old.get(fact), value);
		let (was, is) = (before.get(fact), after.get(fact));
		let unchanged = same(fact, was, is)
			|| (was.is_none()
				&& value.is_some_and(|value| known_from_journal(&before, fact, value)));
		if unchanged && !in_dump {
			continue;
		}
		reported |= in_dump;
		let live = is_live(kind, field);
		changed |= !unchanged && live;
		dump_only |= !unchanged && !live;
		let tally = tallies.entry((*kind, field.as_str())).or_default();
		*match (was, is) {
			_ if unchanged && (was.is_none() || same(fact, is, value)) => &mut tally.known,
			_ if unchanged => &mut tally.newer,
			_ if !live => &mut tally.dump_only,
			(_, None) => &mut tally.removed,
			_ if !in_dump => &mut tally.indirect,
			(None, _) => &mut tally.added,
			_ => &mut tally.changed,
		} += 1;
	}

	let mut result = SpanshChanges::default();
	result.systems.compared = 1;
	*if !views.known {
		&mut result.systems.new
	} else if changed {
		&mut result.systems.changed
	} else if dump_only {
		&mut result.systems.dump_only
	} else if reported {
		&mut result.systems.covered
	} else {
		&mut result.systems.times_only
	} = 1;
	for ((kind, field), tally) in tallies {
		if views.known {
			*result.known_systems.entry(kind.into()).or_default() += tally;
			*result.fields.entry(format!("{kind}.{field}")).or_default() += tally;
		} else {
			*result.new_systems.entry(kind.into()).or_default() += tally;
		}
	}
	Ok(result)
}

/// Read a record with the rows observed for it, or the record alone.
fn view(address: &str, record: chunks::Record, observed: Option<&Observations>) -> Result<Value> {
	let mut observed = observed.cloned().unwrap_or_default();
	let merge = Merge::start(address, record, None, observed.system.as_ref())?;
	let place: &Place<'_> = &merge.place;
	observed.stations.retain(|market, station: &mut Observed| {
		merge.listed.contains(&market.to_string()) || place.holds(station)
	});
	merge.finish(observed)
}

/// Compare one batch of Spansh systems with the retained facts. Nothing is
/// written, and the facts are read in one snapshot. Facts that are derived
/// during projection, such as the class of the main star, are not compared.
///
/// # Errors
/// Returns an error for malformed or oversized input, an invalid retained record
/// or observation, or a failed database read.
pub async fn preview_spansh_changes(
	db: &mut PgConnection,
	systems: &[Value],
) -> Result<SpanshChanges> {
	let mut tx = begin(db).await?;
	let records = chunks::preview(&mut tx, systems).await?;
	let mut result = SpanshChanges::default();
	result.systems.future = (systems.len() - records.len()) as u64;

	let addresses: Vec<_> = records.keys().map(String::as_str).collect();
	let mut observed = BTreeMap::<&str, Observations>::new();
	{
		let mut rows = sqlx::query(SYSTEMS_AND_BODIES)
			.bind(&addresses)
			.bind(super::LAST_BODY)
			.fetch(&mut *tx);
		while let Some(row) = rows.try_next().await? {
			let (address, _) = records
				.get_key_value(row.try_get::<&str, _>("address")?)
				.context("unexpected system")?;
			observed.entry(address).or_default().add(&row)?;
		}
	}
	let mut listings = BTreeMap::<String, BTreeSet<&str>>::new();
	for (address, (old, new)) in &records {
		for record in old.iter().chain([new]) {
			for (_, station) in chunks::stations(&record.system)? {
				listings
					.entry(id(&station["id"])?)
					.or_default()
					.insert(address);
			}
		}
	}
	if !listings.is_empty() {
		let markets: Vec<_> = listings.keys().collect();
		let mut rows = sqlx::query(LISTED_STATIONS).bind(&markets).fetch(&mut *tx);
		while let Some(row) = rows.try_next().await? {
			for &address in &listings[row.try_get::<&str, _>("key")?] {
				observed.entry(address).or_default().add(&row)?;
			}
		}
	}
	tx.commit().await?;

	for (address, (old, new)) in &records {
		let observed = observed.remove(address.as_str()).unwrap_or_default();
		let known = old.is_some() || observed.system.is_some() || !observed.bodies.is_empty();
		let old = old.clone().unwrap_or_default();
		result += compare(&Views {
			records: [
				view(address, old.clone(), None)?,
				view(address, new.clone(), None)?,
			],
			reads: [
				view(address, old, Some(&observed))?,
				view(address, new.clone(), Some(&observed))?,
			],
			known,
		})
		.with_context(|| format!("compare system {address}"))?;
	}
	Ok(result)
}
