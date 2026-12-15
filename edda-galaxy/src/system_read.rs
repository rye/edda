//! One read of everything retained about a system: the complete dump record
//! merged with newer facts from the entity rows.
//!
//! Each field name keeps one JSON shape and unit, the dump's, whichever source
//! is newer. Observations reported in another shape are converted first.
use crate::{
	Precedence, body_values, chunks, commodities, expand_provenance, id, observation_precedence,
	signals, stations::capability, symbol,
};
use anyhow::{Context, Result, ensure};
use futures_util::TryStreamExt;
use serde_json::{Map, Value, json};
use sqlx::{
	Connection, PgConnection, Postgres, Row, Transaction,
	postgres::{PgArguments, PgRow},
	query::Query,
};
use std::collections::BTreeMap;

pub(crate) mod changes;
#[cfg(test)]
mod tests;

type Fields = Map<String, Value>;
type Stamps = BTreeMap<String, Value>;

/// Encoded entity rows accepted for one system, matching the record bound.
const MAX_OBSERVED: usize = chunks::MAX_DECODED;
/// Sorts at or after every decimal `u64` in any collation that orders digits.
const LAST_BODY: &str = "99999999999999999999";

// Punctuation order depends on the collation: `;` sorts after `:` in C but
// before it in ICU. Both bounds therefore share the whole `address:` prefix and
// differ only in digits. A collation that ignores punctuation can also admit
// keys of other addresses, which the prefix check removes.
const SYSTEM_AND_BODIES: &str = "SELECT kind,key,data,provenance FROM edda_galaxy.entity
	WHERE world='live' AND kind='system' AND key=$1
	UNION ALL
	SELECT kind,key,data,provenance FROM edda_galaxy.entity
	WHERE world='live' AND kind='body' AND key>=$2 AND key<=$3 AND starts_with(key,$1||':')";

// A market report names its system without the address. As in commodity
// searches, such a position counts only while that name is unique.
const STATIONS: &str = "SELECT kind,key,data,provenance FROM edda_galaxy.entity
	WHERE world='live' AND kind='station' AND key=ANY($1)
	UNION ALL
	SELECT kind,key,data,provenance FROM edda_galaxy.entity
	WHERE world='live' AND kind='station'
		AND data->'position'->>'systemAddress'=$2 AND key<>ALL($1)
	UNION ALL
	SELECT kind,key,data,provenance FROM edda_galaxy.entity
	WHERE world='live' AND kind='station'
		AND data->'position'->>'system'=$3 AND NOT(data->'position' ? 'systemAddress')
		AND key<>ALL($1)
		AND NOT EXISTS(
			SELECT 1 FROM edda_galaxy.entity other
			WHERE other.world='live' AND other.kind='system'
				AND other.data->>'name'=$3 AND other.key<>$2
		)";

/// The winning observations of one entity row.
#[derive(Clone)]
struct Observed {
	data: Fields,
	provenance: Value,
}

impl Observed {
	fn time(&self, field: &str) -> &str {
		self.provenance[field][0].as_str().unwrap_or("")
	}
}

/// Observation times of one object in the dump record.
struct Clocks<'a> {
	stamps: &'a Stamps,
	prefix: String,
}

impl Clocks<'_> {
	/// Time of a possibly nested field, or the empty string when unknown.
	fn at(&self, fields: &[&str]) -> &str {
		let path = fields.iter().fold(self.prefix.clone(), |path, field| {
			chunks::path(&path, field)
		});
		self.stamps
			.get(&path)
			.and_then(|stamp| stamp[0].as_str())
			.unwrap_or("")
	}
}

fn wins(time: &str, value: &Value, current_time: &str, current: Option<&Value>) -> bool {
	observation_precedence(time, value, current_time, current.unwrap_or(&Value::Null))
		== Precedence::Incoming
}

fn replace(fields: &mut Fields, field: &str, value: Value, time: &str, clocks: &Clocks<'_>) {
	if wins(time, &value, clocks.at(&[field]), fields.get(field)) {
		fields.insert(field.into(), value);
	}
}

/// Merge the fields that need no conversion.
fn merge_fields(fields: &mut Fields, observed: &Observed, clocks: &Clocks<'_>, except: &[&str]) {
	for (field, value) in &observed.data {
		if !except.contains(&field.as_str()) {
			replace(fields, field, value.clone(), observed.time(field), clocks);
		}
	}
}

/// Split a journal symbol such as `MetalRich` into words.
fn words(symbol: &str) -> String {
	let mut words = String::new();
	for (index, letter) in symbol.char_indices() {
		if index > 0 && letter.is_ascii_uppercase() {
			words.push(' ');
		}
		words.push(letter);
	}
	words
}

/// Star system coordinates `[x,y,z]` as `{"x":x,"y":y,"z":z}`.
fn coordinates(value: &Value) -> Option<Value> {
	let [x, y, z] = value.as_array()?.as_slice() else {
		return None;
	};
	[x, y, z]
		.iter()
		.all(|axis| axis.is_number())
		.then(|| json!({"x":x,"y":y,"z":z}))
}

/// A journal faction with the dump's field names and state names.
fn faction(value: &Value) -> Option<Value> {
	value["Name"].as_str()?;
	let state = |value: &Value| Some(json!(words(value.as_str()?)));
	let fields = value.as_object()?.iter().map(|(field, value)| {
		let (first, rest) = field.split_at_checked(1)?;
		let name = format!("{}{rest}", first.to_ascii_lowercase());
		Some(match field.as_str() {
			"FactionState" => ("state".into(), state(value)?),
			"ActiveStates" | "PendingStates" | "RecoveringStates" => {
				let states = value.as_array()?.iter().map(|entry| {
					let mut converted = Fields::new();
					converted.insert("state".into(), state(&entry["State"])?);
					if let Some(trend) = entry.get("Trend") {
						converted.insert("trend".into(), trend.clone());
					}
					Some(Value::Object(converted))
				});
				(name, states.collect::<Option<Vec<_>>>()?.into())
			}
			_ => (name, value.clone()),
		})
	});
	fields.collect::<Option<Fields>>().map(Value::Object)
}

/// The controlling faction is reported by name and state only. Its allegiance
/// and government stay known while the name is the same.
fn controlling_faction(value: &Value, known: Option<&Value>) -> Option<Value> {
	let mut faction = faction(value)?;
	if let Some(known) = known.filter(|known| known["name"] == faction["name"]) {
		for field in ["allegiance", "government"] {
			if let (None, Some(value)) = (faction.get(field), known.get(field)) {
				faction[field] = value.clone();
			}
		}
	}
	Some(faction)
}

fn merge_system(system: &mut Fields, observed: &Observed, clocks: &Clocks<'_>) {
	let converted = ["coords", "factions", "controllingFaction"];
	merge_fields(system, observed, clocks, &converted);
	for field in converted {
		let Some(value) = observed.data.get(field) else {
			continue;
		};
		let value = match field {
			"coords" => coordinates(value),
			"factions" => value
				.as_array()
				.and_then(|factions| factions.iter().map(faction).collect()),
			_ => controlling_faction(value, system.get(field)),
		};
		if let Some(value) = value {
			replace(system, field, value, observed.time(field), clocks);
		}
	}
}

/// `[{"Name":"SulphurDioxide","Percent":1.5}]` as `{"Sulphur dioxide":1.5}`.
fn composition(value: &Value) -> Option<Value> {
	let parts = value.as_array()?.iter().map(|part| {
		let name = words(part["Name"].as_str()?);
		let (first, rest) = name.split_at_checked(1)?;
		let name = format!("{first}{}", rest.to_ascii_lowercase());
		Some((name, part.get("Percent").filter(|v| v.is_number())?.clone()))
	});
	parts.collect::<Option<Fields>>().map(Value::Object)
}

/// Journal proportions are fractions; the dump's economies are percentages.
fn economies(value: &Value) -> Option<Value> {
	let parts = value.as_array()?.iter().map(|part| {
		let name = part["Name"].as_str()?;
		let name = name.strip_prefix("$economy_").unwrap_or(name);
		let name = match name.strip_suffix(';').unwrap_or(name) {
			"Agri" => "Agriculture".into(),
			"Carrier" => "Private Enterprise".into(),
			name => words(name),
		};
		// Rounding removes the binary error of the multiplication.
		let percent = (part["Proportion"].as_f64()? * 1e8).round() / 1e6;
		Some((name, json!(percent)))
	});
	parts.collect::<Option<Fields>>().map(Value::Object)
}

/// Both sources report ring radii in meters and masses in megatons.
fn ring(value: &Value) -> Option<Fields> {
	let class = value["RingClass"].as_str()?;
	let class = match class.strip_prefix("eRingClass_").unwrap_or(class) {
		"Metalic" => "Metallic".into(),
		class => words(class),
	};
	let mut ring = Fields::new();
	ring.insert("name".into(), json!(value["Name"].as_str()?));
	ring.insert("type".into(), json!(class));
	for (from, to) in [
		("MassMT", "mass"),
		("InnerRad", "innerRadius"),
		("OuterRad", "outerRadius"),
	] {
		if let Some(number) = value.get(from).filter(|value| value.is_number()) {
			ring.insert(to.into(), number.clone());
		}
	}
	Some(ring)
}

/// Journal scans report asteroid belts as rings; the dump lists them apart. A
/// ring keeps its dump-only facts, such as separately dated signals.
fn merge_rings(body: &mut Fields, observed: &Observed, clocks: &Clocks<'_>) {
	let Some(reported) = observed
		.data
		.get("rings")
		.and_then(Value::as_array)
		.and_then(|rings| rings.iter().map(ring).collect::<Option<Vec<_>>>())
	else {
		return;
	};
	let (belts, rings): (Vec<_>, Vec<_>) = reported.into_iter().partition(|ring| {
		ring["name"]
			.as_str()
			.is_some_and(|name| name.ends_with(" Belt"))
	});
	for (field, reported) in [("rings", rings), ("belts", belts)] {
		if reported.is_empty() {
			continue;
		}
		let known = body.get(field).and_then(Value::as_array);
		let merged: Value = reported
			.into_iter()
			.map(|ring| {
				let mut merged = known
					.into_iter()
					.flatten()
					.find(|known| known["name"] == ring["name"])
					.and_then(Value::as_object)
					.cloned()
					.unwrap_or_default();
				merged.extend(ring);
				Value::Object(merged)
			})
			.collect();
		replace(body, field, merged, observed.time("rings"), clocks);
	}
}

/// Journal counts and genera use the same symbols as the dump's `signals`
/// object, so they merge into it. Counts and genera keep separate clocks.
fn merge_signals(body: &mut Fields, observed: &Observed, clocks: &Clocks<'_>) {
	let list = |field| observed.data.get(field).and_then(Value::as_array);
	let counts = list("signals").and_then(|entries| {
		let counts = entries.iter().map(|entry| {
			let count = entry.get("Count").filter(|count| count.is_u64())?;
			Some((entry["Type"].as_str()?.to_owned(), count.clone()))
		});
		counts.collect::<Option<Fields>>().map(Value::Object)
	});
	// An empty list adds no evidence about genera.
	let genera = list("genuses")
		.filter(|genera| !genera.is_empty())
		.map(|genera| signals::genus_list(genera));
	let mut merged = body
		.get("signals")
		.and_then(Value::as_object)
		.cloned()
		.unwrap_or_default();

	let updated = clocks.at(&["signals", "updateTime"]);
	let mut counted = clocks.at(&["signals", "signals"]);
	if counted.is_empty() && merged.contains_key("signals") {
		// Counts stamped one by one share the time of their snapshot.
		counted = updated;
	}
	let mut sampled = clocks.at(&["signals", "genuses"]);
	let mut newest = None;
	if let Some(counts) = counts {
		let time = observed.time("signals");
		if wins(time, &counts, counted, merged.get("signals")) {
			merged.insert("signals".into(), counts);
			counted = time;
			newest = Some(time);
		}
	}
	if let Some(genera) = genera {
		let time = observed.time("genuses");
		if wins(time, &genera, sampled, merged.get("genuses")) {
			merged.insert("genuses".into(), genera);
			sampled = time;
			newest = newest.max(Some(time));
		}
	}
	let Some(newest) = newest else {
		return;
	};
	// Genera cannot outlive a later count without biology.
	if sampled <= counted
		&& merged
			.get("signals")
			.is_some_and(|counts| !signals::has_biology(counts))
	{
		merged.remove("genuses");
	}
	if newest > updated {
		merged.insert("updateTime".into(), json!(newest));
	}
	body.insert("signals".into(), merged.into());
}

fn merge_body(body: &mut Fields, observed: &Observed, clocks: &Clocks<'_>) {
	const COMPOSITION: &str = "atmosphereComposition";
	merge_fields(
		body,
		observed,
		clocks,
		&[
			body_values::SCAN_FIELD,
			"signals",
			"genuses",
			"rings",
			COMPOSITION,
		],
	);
	merge_signals(body, observed, clocks);
	merge_rings(body, observed, clocks);
	if let Some(value) = observed.data.get(COMPOSITION).and_then(composition) {
		replace(body, COMPOSITION, value, observed.time(COMPOSITION), clocks);
	}
}

/// The dump's `type` of a body known only from observations. A barycentre scan
/// reports an orbit and no name.
fn observed_type(body: &Fields) -> Option<&'static str> {
	if body.contains_key("starType") {
		Some("Star")
	} else if body.contains_key("subType") {
		Some("Planet")
	} else if body.contains_key("SemiMajorAxis") && !body.contains_key("name") {
		Some("Barycentre")
	} else {
		None
	}
}

/// Rewrite a retained commodity snapshot as the dump's commodity list. Rows the
/// record already knows keep their display name, category and commodity ID.
fn commodity_list(snapshot: &Fields, known: &Value) -> Value {
	let known: BTreeMap<String, &Value> = known
		.as_array()
		.into_iter()
		.flatten()
		.filter_map(|row| {
			let name = row["symbol"].as_str().or_else(|| row["name"].as_str())?;
			Some((symbol(name), row))
		})
		.collect();
	snapshot
		.iter()
		.map(|(key, commodity)| {
			let mut row = Fields::new();
			for (field, value) in commodity.as_object().into_iter().flatten() {
				let field = if field == "stock" { "supply" } else { field };
				row.insert(field.into(), value.clone());
			}
			row.insert("symbol".into(), json!(key));
			for field in ["name", "symbol", "category", "commodityId"] {
				if let Some(value) = known.get(key).and_then(|known| known.get(field)) {
					row.insert(field.into(), value.clone());
				}
			}
			Value::Object(row)
		})
		.collect()
}

fn merge_market(station: &mut Fields, observed: &Observed, clocks: &Clocks<'_>) {
	let Some(snapshot) = observed
		.data
		.get("market")
		.and_then(|market| market.get("commodities"))
	else {
		return;
	};
	let Some(rows) = snapshot.as_object() else {
		return;
	};
	let known = station
		.get("market")
		.map_or(Value::Null, |market| market["commodities"].clone());
	let time = observed.time("market");
	// The dump's own snapshot is also retained as an entity. Compare both in
	// that form, so an equal snapshot keeps the record's fuller rows.
	let comparable = commodities(&known).ok();
	if !wins(
		time,
		snapshot,
		clocks.at(&["market", "commodities"]),
		comparable.as_ref(),
	) {
		return;
	}
	let market = station.entry("market").or_insert_with(|| json!({}));
	market["commodities"] = commodity_list(rows, &known);
	market["updateTime"] = json!(time);
}

fn merge_station(station: &mut Fields, observed: &Observed, clocks: &Clocks<'_>) {
	merge_fields(
		station,
		observed,
		clocks,
		// A position decides where the station is listed, and an inferred pad
		// is derived from the type. Neither is a fact of the station itself.
		&[
			"position",
			"padInferredFromType",
			"services",
			"economies",
			"market",
		],
	);
	if let Some(services) = observed.data.get("services") {
		// Retained names are canonical and sorted. The same services keep the
		// record's order.
		let current = station
			.get("services")
			.and_then(|current| capability("services", current));
		if wins(
			observed.time("services"),
			services,
			clocks.at(&["services"]),
			current.as_ref(),
		) {
			station.insert("services".into(), services.clone());
		}
	}
	if let Some(value) = observed.data.get("economies").and_then(economies) {
		let time = observed.time("economies");
		replace(station, "economies", value, time, clocks);
	}
	merge_market(station, observed, clocks);
}

/// The system being read, as station positions refer to it.
struct Place<'a> {
	address: &'a str,
	names: Vec<String>,
	listings: BTreeMap<u64, String>,
}

/// Path of each station's newest listing. A station whose dump moved it between
/// bodies, or between a body and the system, is still recorded in both places.
fn newest_listings(system: &Value, stamps: &Stamps) -> Result<BTreeMap<u64, String>> {
	let mut newest = BTreeMap::<u64, (&str, String)>::new();
	for (path, station) in chunks::stations(system)? {
		let market = station["id"].as_u64().context("invalid station identity")?;
		let time = stamps
			.get(&chunks::path(&path, "id"))
			.and_then(|stamp| stamp[0].as_str())
			.unwrap_or("");
		if newest.get(&market).is_none_or(|(known, _)| time > *known) {
			newest.insert(market, (time, path));
		}
	}
	Ok(newest
		.into_iter()
		.map(|(market, (_, path))| (market, path))
		.collect())
}

impl Place<'_> {
	/// Whether a station that the record does not list reports a position here.
	fn holds(&self, station: &Observed) -> bool {
		station.data.contains_key("position") && !self.left_by(station, "")
	}

	/// Whether a position at or after the listing puts the station elsewhere.
	fn left_by(&self, station: &Observed, listed_at: &str) -> bool {
		let Some(position) = station.data.get("position") else {
			return false;
		};
		if station.time("position") < listed_at {
			return false;
		}
		match position["systemAddress"].as_str() {
			Some(address) => address != self.address,
			None => position["system"]
				.as_str()
				.is_some_and(|system| !self.names.iter().any(|name| name == system)),
		}
	}
}

fn object(value: &mut Value) -> Result<&mut Fields> {
	value
		.as_object_mut()
		.context("retained member must be an object")
}

/// The members listed in `field`, adding an empty list when it is missing.
fn members<'a>(parent: &'a mut Fields, field: &str) -> Result<&'a mut Vec<Value>> {
	parent
		.entry(field)
		.or_insert_with(|| json!([]))
		.as_array_mut()
		.context("retained members must be an array")
}

/// Merge the stations listed in one object, dropping those that have left and
/// those with a newer listing elsewhere in the record.
fn merge_listed_stations(
	parent: &mut Fields,
	prefix: &str,
	stamps: &Stamps,
	place: &Place<'_>,
	observed: &BTreeMap<u64, Observed>,
) -> Result<()> {
	if !parent.contains_key("stations") {
		return Ok(());
	}
	let prefix = chunks::path(prefix, "stations");
	let listed = members(parent, "stations")?;
	for mut station in std::mem::take(listed) {
		let market = station["id"].as_u64().context("invalid station identity")?;
		let prefix = chunks::path(&prefix, &market.to_string());
		if place.listings.get(&market) != Some(&prefix) {
			continue;
		}
		if let Some(observed) = observed.get(&market) {
			let clocks = Clocks { stamps, prefix };
			if place.left_by(observed, clocks.at(&["id"])) {
				continue;
			}
			merge_station(object(&mut station)?, observed, &clocks);
		}
		listed.push(station);
	}
	Ok(())
}

/// Material names are lowercase whichever source observed them.
fn lowercase_materials(body: &mut Fields) {
	if let Some(materials) = body.get_mut("materials").and_then(Value::as_object_mut) {
		*materials = std::mem::take(materials)
			.into_iter()
			.map(|(name, percent)| (name.to_ascii_lowercase(), percent))
			.collect();
	}
}

#[derive(Clone, Default)]
struct Observations {
	system: Option<Observed>,
	bodies: BTreeMap<u64, Observed>,
	stations: BTreeMap<u64, Observed>,
	bytes: usize,
}

impl Observations {
	async fn fetch(
		&mut self,
		db: &mut PgConnection,
		query: Query<'_, Postgres, PgArguments>,
	) -> Result<()> {
		let mut rows = query.fetch(db);
		while let Some(row) = rows.try_next().await? {
			self.add(&row).with_context(|| {
				let column = |name| row.try_get::<&str, _>(name).unwrap_or("unreadable");
				format!("read entity {} {}", column("kind"), column("key"))
			})?;
		}
		Ok(())
	}

	fn add(&mut self, row: &PgRow) -> Result<()> {
		for column in ["data", "provenance"] {
			let value = row.try_get_raw(column)?;
			self.bytes += value.as_bytes().map_err(anyhow::Error::from_boxed)?.len();
		}
		ensure!(
			self.bytes <= MAX_OBSERVED,
			"system observations exceed bound"
		);
		let data: Value = row.try_get("data")?;
		let provenance = expand_provenance(&row.try_get("provenance")?, &data)?;
		let Value::Object(data) = data else {
			anyhow::bail!("invalid entity data");
		};
		let observed = Observed { data, provenance };
		let key: &str = row.try_get("key")?;
		match row.try_get("kind")? {
			"system" => self.system = Some(observed),
			"body" => {
				let (_, body) = key.split_once(':').context("invalid body key")?;
				self.bodies.insert(body.parse()?, observed);
			}
			_ => {
				self.stations.insert(key.parse()?, observed);
			}
		}
		Ok(())
	}

	/// Merge bodies and stations into the record's lists, then append the ones
	/// the record does not list, in numeric order.
	fn merge_members(
		mut self,
		system: &mut Fields,
		stamps: &Stamps,
		place: &Place<'_>,
		listed: &[String],
	) -> Result<()> {
		if system.contains_key("bodies") {
			for body in members(system, "bodies")? {
				let prefix = chunks::path("/bodies", &chunks::member_key(body, true)?);
				let number = body["bodyId"].as_u64();
				let body = object(body)?;
				merge_listed_stations(body, &prefix, stamps, place, &self.stations)?;
				lowercase_materials(body);
				if let Some(observed) = number.and_then(|number| self.bodies.remove(&number)) {
					merge_body(body, &observed, &Clocks { stamps, prefix });
				}
			}
		}
		merge_listed_stations(system, "", stamps, place, &self.stations)?;

		let unlisted = Stamps::new();
		let clocks = Clocks {
			stamps: &unlisted,
			prefix: String::new(),
		};
		for observed in self.bodies.values() {
			let mut body = Fields::new();
			merge_body(&mut body, observed, &clocks);
			if let Some(kind) = observed_type(&body) {
				body.insert("type".into(), json!(kind));
			}
			members(system, "bodies")?.push(body.into());
		}
		for (market, observed) in &self.stations {
			if listed.contains(&market.to_string()) {
				continue;
			}
			let mut station = Fields::new();
			station.insert("id".into(), json!(market));
			merge_station(&mut station, observed, &clocks);
			members(system, "stations")?.push(station.into());
		}
		Ok(())
	}
}

/// A dump record merged with the observations of its system row. The stations it
/// lists and the names it carries decide which station rows to merge next.
struct Merge<'a> {
	system: Value,
	stamps: Stamps,
	place: Place<'a>,
	listed: Vec<String>,
}

impl<'a> Merge<'a> {
	/// Start with the whole record, or with `only` just the parts that affect
	/// one body.
	fn start(
		address: &'a str,
		record: chunks::Record,
		only: Option<u64>,
		observed: Option<&Observed>,
	) -> Result<Self> {
		let chunks::Record { mut system, stamps } = record;
		if system.is_null() {
			system = json!({});
		}
		let listings = newest_listings(&system, &stamps)?;
		let fields = object(&mut system)?;
		if let Some(only) = only {
			fields.remove("stations");
			if fields.contains_key("bodies") {
				members(fields, "bodies")?.retain(|body| body["bodyId"].as_u64() == Some(only));
			}
		}
		let name = |fields: &Fields| fields.get("name")?.as_str().map(str::to_owned);
		let recorded_name = name(fields);
		if let Some(observed) = observed {
			let clocks = Clocks {
				stamps: &stamps,
				prefix: String::new(),
			};
			merge_system(fields, observed, &clocks);
		}
		let names = recorded_name.into_iter().chain(name(fields)).collect();
		let listed = chunks::stations(&system)?
			.into_iter()
			.map(|(_, station)| id(&station["id"]))
			.collect::<Result<_>>()?;
		Ok(Self {
			system,
			stamps,
			place: Place {
				address,
				names,
				listings,
			},
			listed,
		})
	}

	fn current_name(&self) -> Option<&str> {
		self.system["name"].as_str()
	}

	/// Merge the body and station rows.
	fn finish(mut self, observed: Observations) -> Result<Value> {
		observed.merge_members(
			object(&mut self.system)?,
			&self.stamps,
			&self.place,
			&self.listed,
		)?;
		Ok(self.system)
	}
}

/// Merge the whole system, or with `only` just the parts that affect one body.
async fn read(db: &mut PgConnection, address: u64, only: Option<u64>) -> Result<Option<Value>> {
	let address = address.to_string();
	let record = chunks::record(db, &address).await?;
	let mut known = record.is_some();

	let mut observed = Observations::default();
	let only_text = only.map(|body| body.to_string());
	let first = only_text.as_deref().unwrap_or("0");
	let last = only_text.as_deref().unwrap_or(LAST_BODY);
	let query = sqlx::query(SYSTEM_AND_BODIES)
		.bind(&address)
		.bind(format!("{address}:{first}"))
		.bind(format!("{address}:{last}"));
	observed.fetch(db, query).await?;

	let merge = Merge::start(
		&address,
		record.unwrap_or_default(),
		only,
		observed.system.as_ref(),
	)?;
	// One body needs only the stations it lists.
	if only.is_none() || !merge.listed.is_empty() {
		let query = sqlx::query(STATIONS)
			.bind(&merge.listed)
			.bind(only.is_none().then_some(&address))
			.bind(merge.current_name().filter(|_| only.is_none()));
		observed.fetch(db, query).await?;
	}
	known |=
		observed.system.is_some() || !observed.bodies.is_empty() || !observed.stations.is_empty();
	if !known {
		return Ok(None);
	}
	merge.finish(observed).map(Some)
}

/// Open the transaction for a system read. Its statements share one snapshot
/// unless the caller already chose an isolation level.
pub(crate) async fn begin(db: &mut PgConnection) -> Result<Transaction<'_, Postgres>> {
	Ok(if db.is_in_transaction() {
		db.begin().await?
	} else {
		db.begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
			.await?
	})
}

pub(crate) async fn read_system(db: &mut PgConnection, address: u64) -> Result<Option<Value>> {
	let mut tx = begin(db).await?;
	let system = read(&mut tx, address, None).await?;
	tx.commit().await?;
	Ok(system)
}

pub(crate) async fn read_body(
	db: &mut PgConnection,
	address: u64,
	body_id: u64,
) -> Result<Option<Value>> {
	let mut tx = begin(db).await?;
	let system = read(&mut tx, address, Some(body_id)).await?;
	tx.commit().await?;
	Ok(system.and_then(|mut system| {
		system["bodies"]
			.as_array_mut()?
			.iter_mut()
			.find(|body| body["bodyId"].as_u64() == Some(body_id))
			.map(Value::take)
	}))
}
