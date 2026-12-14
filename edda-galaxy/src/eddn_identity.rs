//! EDDN messages that identify systems and stations without visiting them.
//!
//! A `navroute/1` message lists the systems of a plotted route. A docking
//! message names a station by market ID and carries no location. An outfitting or
//! shipyard message names a station and, like a commodity message, its system. A
//! list of carrier materials has only the market ID and callsign of the carrier.
use crate::{
	IngestReport, Patch, Precedence, coords, expand_provenance, hash, id, ignored, merge,
	normalize_jsonb, patch, plausible, stock::Kind, text, world,
};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use sqlx::PgConnection;
use std::collections::BTreeMap;

/// Reserved prefix for field provenance taken from a plotted route.
const ROUTE_PREFIX: &str = "route:";

/// Half of the 1/32 Ly grid that system coordinates lie on.
const COORDINATE_TOLERANCE: f64 = 1.0 / 64.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Identity {
	Route,
	Docking,
	Stock(Kind),
	/// Materials that a fleet carrier's bartender sells and buys.
	Materials,
}

/// Outcome of a message whose system or station is not stored.
pub(crate) const DEFERRED: &str = "deferred_unlocated_or_ambiguous";

impl Identity {
	#[must_use]
	pub fn of(envelope: &Value) -> Option<Self> {
		Self::of_schema(
			envelope["$schemaRef"]
				.as_str()?
				.trim_end_matches('#')
				.strip_prefix("https://eddn.edcd.io/schemas/")?,
		)
	}

	pub(crate) fn of_schema(schema: &str) -> Option<Self> {
		match schema {
			"navroute/1" => Some(Self::Route),
			"dockinggranted/1" | "dockingdenied/1" => Some(Self::Docking),
			"fcmaterials_journal/1" | "fcmaterials_capi/1" => Some(Self::Materials),
			_ => Kind::of_schema(schema).map(Self::Stock),
		}
	}
}

/// The stored position of the station that a docking or materials message is
/// about. `None` means that the message has no usable identity or that the station
/// is not stored.
///
/// # Errors
/// Returns an error if the database read fails.
pub async fn station_position(db: &mut PgConnection, envelope: &Value) -> Result<Option<Value>> {
	let m = &envelope["message"];
	let Ok(market) = id(&m["MarketID"]) else {
		return Ok(None);
	};
	if Identity::of(envelope) == Some(Identity::Docking) && text(m, "StationName").is_err() {
		return Ok(None);
	}
	Ok(sqlx::query_scalar(
		"SELECT coalesce(data->'position','null'::jsonb) FROM edda_galaxy.entity
		 WHERE world=$1 AND kind='station' AND key=$2",
	)
	.bind(world(envelope))
	.bind(market)
	.fetch_optional(db)
	.await?)
}

/// Check a whole route before a scope removes any of its hops. A route with one
/// impossible position is not trusted for the others.
///
/// # Errors
/// Returns [`crate::Implausible`] if any part of the message is impossible.
pub fn check_route(message: &Value) -> Result<()> {
	plausible::check_message(message)?;
	for hop in message["Route"].as_array().into_iter().flatten() {
		if let Ok(position) = coords(&hop["StarPos"]) {
			plausible::check_coordinates(&position)?;
		}
	}
	Ok(())
}

pub(crate) fn patches(identity: Identity, m: &Value, time: &str) -> Result<Vec<Patch>> {
	let optional = |data: &mut Value, field: &str, value: &Value| {
		if value.as_str().is_some_and(|value| !value.is_empty()) {
			data[field] = value.clone();
		}
	};
	match identity {
		Identity::Route => m["Route"]
			.as_array()
			.context("Route must be an array")?
			.iter()
			.map(|hop| {
				let position = coords(&hop["StarPos"])?;
				plausible::check_coordinates(&position)?;
				let mut data = json!({"name": text(hop, "StarSystem")?, "coords": position});
				optional(&mut data, "mainStarClass", &hop["StarClass"]);
				// Compare with stored values in the spelling PostgreSQL returns.
				normalize_jsonb(&mut data)?;
				Ok(patch("system", id(&hop["SystemAddress"])?, time, data))
			})
			.collect(),
		// LandingPad is a pad number and a denial describes the requesting ship,
		// so neither says anything about the station's pads or services.
		Identity::Docking => {
			let mut data = json!({"name": text(m, "StationName")?});
			// The game sends "Unknown" for some stations. It is not a type.
			if m["StationType"] != "Unknown" {
				optional(&mut data, "type", &m["StationType"]);
			}
			Ok(vec![patch("station", id(&m["MarketID"])?, time, data)])
		}
		Identity::Stock(_) => Ok(vec![patch(
			"station",
			id(&m["marketId"])?,
			time,
			json!({"name": text(m, "stationName")?, "position": {"system": text(m, "systemName")?}}),
		)]),
		// The callsign is already the station's name, and CarrierName is a display
		// name. Neither changes the station.
		Identity::Materials => Ok(vec![patch("station", id(&m["MarketID"])?, time, json!({}))]),
	}
}

pub(crate) fn is_route(source: &str) -> bool {
	source.starts_with(ROUTE_PREFIX)
}

/// The source recorded on evidence rows, which describe the input and not the
/// strength of its fields.
pub(crate) fn evidence_source(source: &str) -> &str {
	source.strip_prefix(ROUTE_PREFIX).unwrap_or(source)
}

/// Precedence when a route value meets a stored value, or the reverse. Any
/// other source beats a route at any time. System identity does not change, so
/// two route values compare by content and a repeat never refreshes a stamp.
/// `None` leaves the decision to the observation times.
pub(crate) fn precedence(
	source: &str,
	value: &Value,
	stamp: &Value,
	stored: &Value,
) -> Option<Precedence> {
	if stamp.is_null() {
		return None;
	}
	match (is_route(source), route_stamp(stamp)) {
		(false, false) => None,
		(false, true) => Some(Precedence::Incoming),
		(true, true) if hash(value) > hash(stored) => Some(Precedence::Incoming),
		(true, _) => Some(Precedence::Keep),
	}
}

fn route_stamp(stamp: &Value) -> bool {
	stamp[2].as_str().is_some_and(is_route)
}

/// Whether two records of one system address disagree on its name or place.
pub(crate) fn contradicts(a: &Value, b: &Value) -> bool {
	let names = a["name"].as_str().zip(b["name"].as_str());
	let places = a["coords"].as_array().zip(b["coords"].as_array());
	names.is_some_and(|(a, b)| !a.eq_ignore_ascii_case(b))
		|| places.is_some_and(|(a, b)| {
			a.iter().zip(b).any(|(a, b)| {
				a.as_f64()
					.zip(b.as_f64())
					.is_none_or(|(a, b)| (a - b).abs() >= COORDINATE_TOLERANCE)
			})
		})
}

/// The identity to compare after a stronger source merges into a record that
/// holds route values.
pub(crate) fn routed(data: &Value, provenance: &Value) -> Option<Value> {
	provenance
		.as_object()?
		.values()
		.any(route_stamp)
		.then(|| json!({"name": data["name"], "coords": data["coords"]}))
}

/// Remove the remaining route fields of a system whose identity the last merge
/// corrected. In the other order, the route conflicts and supplies nothing.
pub(crate) fn drop_contradicted(before: &Value, data: &mut Value, provenance: &mut Value) -> u64 {
	if !contradicts(before, data) {
		return 0;
	}
	let (Some(data), Some(provenance)) = (data.as_object_mut(), provenance.as_object_mut()) else {
		return 0;
	};
	let count = provenance.len();
	provenance.retain(|field, stamp| {
		let keep = !route_stamp(stamp);
		if !keep {
			data.remove(field);
		}
		keep
	});
	(count - provenance.len()) as u64
}

/// A stock message has no system address. Repeating the stored system confirms
/// the stored position and must not replace it with less.
fn confirm_position(patch: &mut Patch, stored: &Value) {
	if stored["system"] == patch.data["position"]["system"] {
		patch.data["position"] = stored.clone();
	}
}

/// Apply only the patches that change a stored field. Most routes repeat known
/// systems, and those must not write entity or evidence rows.
pub(crate) async fn ingest(
	db: &mut PgConnection,
	identity: Identity,
	world: &str,
	patches: Vec<Patch>,
	source: &str,
	latest: &str,
) -> Result<IngestReport> {
	let source = match identity {
		Identity::Route => format!("{ROUTE_PREFIX}{source}"),
		Identity::Docking | Identity::Stock(_) | Identity::Materials => source.to_owned(),
	};
	let mut stored = stored(db, world, &patches).await?;
	let mut conflicts = Vec::new();
	let mut gains = Vec::new();
	let mut older = 0;
	for mut patch in patches {
		if matches!(identity, Identity::Docking | Identity::Materials)
			&& !stored.contains_key(&patch.key)
		{
			return Ok(IngestReport {
				classification: DEFERRED,
				..ignored()
			});
		}
		let (data, provenance) = stored
			.entry(patch.key.clone())
			.or_insert_with(|| (json!({}), json!({})));
		if identity == Identity::Route && contradicts(data, &patch.data) {
			conflicts.push(patch.key);
			continue;
		}
		if matches!(identity, Identity::Stock(_)) {
			confirm_position(&mut patch, &data["position"]);
		}
		let (changed, dropped) = merge(
			patch.kind,
			data,
			provenance,
			&patch.data,
			&patch.time,
			"",
			&source,
		);
		older += dropped;
		if changed > 0 {
			if matches!(identity, Identity::Stock(_)) {
				// A visit may have stored an address since the read above. The
				// caller's transaction keeps this lock until the patch is applied.
				let position: Option<Option<Value>> = sqlx::query_scalar(
					"SELECT data->'position' FROM edda_galaxy.entity
					 WHERE world=$1 AND kind=$2 AND key=$3 FOR UPDATE",
				)
				.bind(world)
				.bind(patch.kind)
				.bind(&patch.key)
				.fetch_optional(&mut *db)
				.await?;
				if let Some(position) = position.flatten() {
					confirm_position(&mut patch, &position);
				}
			}
			gains.push(patch);
		}
	}
	let mut report = if gains.is_empty() {
		IngestReport {
			reason: Some(crate::ignored_reason(older, 0)),
			dropped_older_fields: older,
			..ignored()
		}
	} else {
		crate::apply(
			db,
			world,
			&gains,
			&source,
			latest,
			crate::ApplyMode::Ingest(None),
		)
		.await?
	};
	if report.ignored && !conflicts.is_empty() {
		report.classification = "identity_conflict";
		report.reason = None;
	}
	report.identity_conflicts = conflicts;
	Ok(report)
}

type Stored = BTreeMap<String, (Value, Value)>;

/// The identity fields of the patched entities and their expanded provenance.
/// Station rows embed whole markets, so the projection stays in PostgreSQL. One
/// probe per key uses the primary key even before the table has statistics;
/// `key=ANY` then reads every system instead.
async fn stored(db: &mut PgConnection, world: &str, patches: &[Patch]) -> Result<Stored> {
	let Some(first) = patches.first() else {
		return Ok(Stored::new());
	};
	let keys: Vec<_> = patches.iter().map(|patch| patch.key.as_str()).collect();
	let rows: Vec<(String, Value, Value)> = sqlx::query_as(
		"SELECT e.key,coalesce(known.data,'{}'::jsonb),e.provenance
		 FROM unnest($3::text[]) AS wanted(key)
		 CROSS JOIN LATERAL (
			SELECT key,data,provenance FROM edda_galaxy.entity
			WHERE world=$1 AND kind=$2 AND key=wanted.key
			OFFSET 0
		 ) e
		 CROSS JOIN LATERAL (
			SELECT jsonb_object_agg(f.key,f.value) AS data FROM jsonb_each(e.data) f
			WHERE f.key IN ('name','coords','mainStarClass','type','position')
		 ) known",
	)
	.bind(world)
	.bind(first.kind)
	.bind(&keys)
	.fetch_all(db)
	.await?;
	rows.into_iter()
		.map(|(key, data, provenance)| {
			let provenance = expand_provenance(&provenance, &data)?;
			Ok((key, (data, provenance)))
		})
		.collect()
}

#[cfg(test)]
mod tests {
	use super::*;

	const EARLY: &str = "2026-01-01T00:00:00.000000000Z";
	const LATE: &str = "2026-02-01T00:00:00.000000000Z";

	fn merged(observations: &[(&Value, &str, &str)]) -> (Value, Value) {
		let (mut data, mut provenance) = (json!({}), json!({}));
		for (value, time, source) in observations {
			merge(
				"system",
				&mut data,
				&mut provenance,
				value,
				time,
				source,
				source,
			);
		}
		(data, provenance)
	}

	#[test]
	fn route_hops_carry_identity_only() -> Result<()> {
		let m = json!({"Route": [
			{"StarSystem":"A","SystemAddress":u64::MAX,"StarPos":[1.5,-2.0,3],"StarClass":"N","Extra":1},
			{"StarSystem":"B","SystemAddress":2,"StarPos":[0,0,0]},
		]});
		let hops = patches(Identity::Route, &m, EARLY)?;
		assert_eq!(hops.len(), 2);
		assert!(hops.iter().all(|p| p.kind == "system" && p.time == EARLY));
		assert_eq!(hops[0].key, u64::MAX.to_string());
		assert_eq!(
			hops[0].data,
			json!({"name":"A","coords":[1.5,-2.0,3],"mainStarClass":"N"})
		);
		assert_eq!(hops[1].data, json!({"name":"B","coords":[0,0,0]}));
		assert!(patches(Identity::Route, &json!({"Route":[]}), EARLY)?.is_empty());
		assert!(patches(Identity::Route, &json!({}), EARLY).is_err());
		Ok(())
	}

	#[test]
	fn docking_reads_neither_pads_nor_the_denial_reason() -> Result<()> {
		for extra in [json!({"LandingPad":7}), json!({"Reason":"TooLarge"})] {
			let mut m = json!({"MarketID":42,"StationName":"Port","StationType":"Outpost"});
			m.as_object_mut()
				.unwrap()
				.extend(extra.as_object().unwrap().clone());
			let patches = patches(Identity::Docking, &m, EARLY)?;
			assert_eq!(patches.len(), 1);
			assert_eq!(
				(patches[0].kind, patches[0].key.as_str()),
				("station", "42")
			);
			assert_eq!(patches[0].data, json!({"name":"Port","type":"Outpost"}));
		}
		for kind in ["", "Unknown"] {
			let untyped = json!({"MarketID":42,"StationName":"Port","StationType":kind});
			assert_eq!(
				patches(Identity::Docking, &untyped, EARLY)?[0].data,
				json!({"name":"Port"}),
				"{kind:?}"
			);
		}
		Ok(())
	}

	#[test]
	fn journal_envelopes_do_not_carry_dedicated_events() -> Result<()> {
		for event in ["NavRoute", "DockingGranted", "DockingDenied"] {
			let envelope = json!({
				"$schemaRef":"https://eddn.edcd.io/schemas/journal/1",
				"message":{"event":event,"timestamp":EARLY}
			});
			assert!(crate::eddn_patches(&envelope)?.is_empty(), "{event}");
		}
		let route = json!({
			"$schemaRef":"https://eddn.edcd.io/schemas/navroute/1#",
			"message":{"event":"NavRoute","StarSystem":"Not a field of this schema"}
		});
		assert!(crate::eddn_system_name(&route).is_err());
		Ok(())
	}

	#[test]
	fn any_other_source_beats_a_route_in_either_order() {
		let route = json!({"name":"A","coords":[1,2,3],"mainStarClass":"K"});
		let visit = json!({"name":"A","coords":[1.0,2.0,3.0],"population":5});
		let dump = json!({"name":"A","coords":[1,2,3],"mainStarClass":"K1V"});
		for other in [&visit, &dump] {
			for (route_time, time) in [(EARLY, LATE), (LATE, EARLY), (EARLY, EARLY)] {
				let a = (&route, route_time, "route:eddn");
				let b = (other, time, "other");
				let stored = merged(&[a, b]);
				assert_eq!(stored, merged(&[b, a]));
				for (field, value) in other.as_object().unwrap() {
					assert_eq!(&stored.0[field], value);
					assert_eq!(stored.1[field], json!([time, "other", "other"]));
				}
			}
		}
		// A visit has no star class, so the route supplies it.
		let filled = merged(&[(&visit, LATE, "eddn"), (&route, EARLY, "route:eddn")]);
		assert_eq!(filled.0["mainStarClass"], "K");
	}

	#[test]
	fn repeated_routes_keep_their_first_stamp_and_converge() {
		let k = json!({"name":"A","coords":[1,2,3],"mainStarClass":"K"});
		let m = json!({"name":"A","coords":[1,2,3],"mainStarClass":"M"});
		let (mut data, mut provenance) = merged(&[(&k, EARLY, "route:a")]);
		let before = provenance.clone();
		assert_eq!(
			merge(
				"system",
				&mut data,
				&mut provenance,
				&k,
				LATE,
				"later",
				"route:b"
			),
			(0, 0)
		);
		assert_eq!(provenance, before);
		let orders = [
			[(&k, EARLY, "route:a"), (&m, LATE, "route:b")],
			[(&m, LATE, "route:b"), (&k, EARLY, "route:a")],
			[(&m, EARLY, "route:b"), (&k, LATE, "route:a")],
		];
		let classes = orders.map(|order| merged(&order).0["mainStarClass"].clone());
		assert!(classes.windows(2).all(|pair| pair[0] == pair[1]));
	}

	#[test]
	fn contradicting_identity_discards_every_route_field_in_either_order() {
		let route = json!({"name":"A","coords":[9,9,9],"mainStarClass":"N"});
		let visit = json!({"name":"A","coords":[1,2,3]});
		for (route_time, time) in [(EARLY, LATE), (LATE, EARLY)] {
			let a = (&route, route_time, "route:eddn");
			let b = (&visit, time, "eddn");
			assert_eq!(merged(&[a, b]), merged(&[b, a]));
			assert_eq!(merged(&[a, b]).0, visit);
		}
	}

	#[test]
	fn coordinates_compare_on_the_game_grid() {
		let stored = json!({"name":"HIP 1","coords":[25.21875,-20.90625,25.5]});
		for (other, differs) in [
			(
				json!({"name":"HIP 1","coords":[25.21875,-20.90625,25.5]}),
				false,
			),
			(
				json!({"name":"hip 1","coords":[25.219,-20.906,25.50]}),
				false,
			),
			(
				json!({"name":"HIP 1","coords":[25.25,-20.90625,25.5]}),
				true,
			),
			(
				json!({"name":"HIP 2","coords":[25.21875,-20.90625,25.5]}),
				true,
			),
			(json!({"mainStarClass":"K"}), false),
		] {
			assert_eq!(contradicts(&stored, &other), differs, "{other}");
		}
	}
}
