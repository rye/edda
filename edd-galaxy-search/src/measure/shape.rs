//! What kind of question a request is, without what it asks for.
use crate::{Around, SearchFilter, SearchKind, WHOLE_GALAXY, kind::by_kind};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::collections::BTreeSet;

/// Whether a second search can give the same answer to a request without knowing the
/// commander.
///
/// `body` is the request as JSON. It must name its place, and no filter may need the
/// commander's journal. The answer is also `false` if the request cannot be read.
#[must_use]
pub fn can_compare(kind: SearchKind, body: &[u8]) -> bool {
	fn of<T: DeserializeOwned + Serialize + Default>(body: &[u8]) -> Option<bool> {
		let request: Around<T> = serde_json::from_slice(body).ok()?;
		let has_place = request.center.is_some() != request.near_system.is_some();
		let filter = serde_json::to_value(&request.filter).ok()?;
		Some(has_place && !has_private(&filter))
	}
	by_kind!(kind, Filter => of::<Filter>(body)).unwrap_or(false)
}

fn has_private(filter: &Value) -> bool {
	match filter {
		Value::Object(fields) => fields.iter().any(|(field, value)| match field.as_str() {
			"hide_completed" => value != false,
			name if is_private(name) => !value.is_null(),
			_ => has_private(value),
		}),
		Value::Array(values) => values.iter().any(has_private),
		_ => false,
	}
}

/// Whether a filter reads a commander's journal.
fn is_private(field: &str) -> bool {
	matches!(
		field,
		"hide_completed" | "technology_broker_type" | "max_broker_evidence_age_hours"
	)
}

/// The shape of a request. Every part is one of a few fixed words: no name, number
/// or place of the request is in it.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
pub struct Shape {
	/// The kinds of filters that differ from their defaults. A filter that depends
	/// on a commander's journal is left out.
	pub filters: BTreeSet<&'static str>,
	/// What decides which rows are the best.
	pub order: &'static str,
	/// Light-years, up to and including the second number.
	pub radius_ly: &'static str,
	/// How many rows were asked for, as a band with both numbers included, such as
	/// `11-20`, or `invalid`.
	pub limit: &'static str,
}

impl Shape {
	/// Reads the shape of a request, which is JSON. Returns `None` if it cannot be read,
	/// and then the search refuses it too.
	#[must_use]
	pub fn read(kind: SearchKind, body: &[u8]) -> Option<Self> {
		by_kind!(kind, Filter => Self::of::<Filter>(kind, body))
	}

	fn of<T: DeserializeOwned + Serialize + Default + SearchFilter>(
		kind: SearchKind,
		body: &[u8],
	) -> Option<Self> {
		let request: Around<T> = serde_json::from_slice(body).ok()?;
		let filter = serde_json::to_value(&request.filter).ok()?;
		let mut filters = BTreeSet::new();
		add_filters(
			&mut filters,
			&filter,
			&serde_json::to_value(T::default()).ok()?,
		);
		Some(Self {
			filters,
			order: order(kind, &filter),
			radius_ly: radius_band(request.effective_radius_ly()),
			limit: limit_band(request.limit),
		})
	}
}

fn add_filters(filters: &mut BTreeSet<&'static str>, filter: &Value, default: &Value) {
	let (Some(filter), Some(default)) = (filter.as_object(), default.as_object()) else {
		return;
	};
	for (field, value) in filter {
		let usual = default.get(field).unwrap_or(&Value::Null);
		if value == usual {
			continue;
		}
		if field == "station" {
			add_filters(filters, value, usual);
		} else if let Some(category) = category(field) {
			filters.insert(category);
		}
	}
}

/// What a filter is about. A field that is missing here counts as `other`.
pub(crate) fn category(field: &str) -> Option<&'static str> {
	Some(match field {
		// How the rows are ordered is told apart from what they must be like.
		"order" | "farming_order" => return None,
		// These read a commander's journal, so nobody is told that they were used.
		field if is_private(field) => return None,
		"name_prefix" => "name_prefix",
		"name" => "name",
		"min_population" | "max_population" => "population",
		"allegiances" | "governments" | "economies" | "securities" => "politics",
		"powers" | "power_states" | "departure_power" | "acquisition_power" => "powers",
		"faction"
		| "min_influence_percent"
		| "faction_states"
		| "conflicts"
		| "departure_faction"
		| "claim_faction"
		| "claim_allegiance" => "factions",
		"star_classes" => "star_class",
		"min_bodies" | "max_bodies" => "body_count",
		"bodies" => "bodies",
		"colonizable" => "colonizable",
		"weights" => "weights",
		"must_have" | "min_landable" => "must_have",
		"home_system" => "home",
		"support" | "oppose" => "sides",
		"kinds" => "kinds",
		"survey" => "survey",
		"catalog" => "catalog",
		"max_age_hours"
		| "min_age_hours"
		| "max_market_age_hours"
		| "hours"
		| "include_outdated" => "age",
		"classes" => "body_class",
		"landable" | "atmospheres" | "volcanism" | "volcanic" | "terraforming" => "surface",
		"min_gravity_g" | "max_gravity_g" | "min_temperature_k" | "max_temperature_k"
		| "min_mass_earths" | "max_mass_earths" | "min_radius_km" | "max_radius_km" => "physical",
		"max_arrival_ls" => "arrival",
		"material" | "materials" => "materials",
		"signals" | "min_count" => "signals",
		"ring_classes" | "reserves" => "rings",
		"no_footfall" => "footfall",
		"min_value_cr" => "value",
		"types" | "include_carriers" | "surface" | "min_pad" => "station_type",
		"services" | "material_trader" => "services",
		"modules" => "modules",
		"ships" => "ships",
		"commodity" | "mineral" => "commodity",
		"rare" => "rare_goods",
		"side" => "selling",
		"min_quantity" | "min_demand" | "cargo" => "quantity",
		"price_limit" => "price",
		"max_hop_ly" => "hop",
		"sell_radius_ly" => "sell_radius",
		"max_trader_ly" => "trader_distance",
		"farming" => "farming",
		"min_influence_points" | "min_price_percent" => "change",
		_ => "other",
	})
}

fn order(kind: SearchKind, filter: &Value) -> &'static str {
	let is = |field: &str, wanted: &str| filter[field] == wanted;
	match kind {
		SearchKind::Systems | SearchKind::Stations | SearchKind::Changes => "distance",
		SearchKind::Trades => "profit",
		SearchKind::Colonies | SearchKind::Opportunities => "score",
		SearchKind::Hotspots if filter["sell_radius_ly"].is_null() => "distance_and_price",
		SearchKind::Hotspots => "hotspots",
		SearchKind::Materials if is("farming_order", "distance") => "distance",
		SearchKind::Materials if filter["farming"] == true => "farming",
		SearchKind::Materials => "material",
		SearchKind::Bodies | SearchKind::CarrierMaterials | SearchKind::Markets => [
			"distance", "price", "material", "signal", "gravity", "value",
		]
		.into_iter()
		.find(|order| is("order", order))
		.unwrap_or("other"),
	}
}

fn radius_band(radius: f64) -> &'static str {
	match radius {
		r if !(0.0..=WHOLE_GALAXY).contains(&r) => "invalid",
		r if r <= 10.0 => "0-10",
		r if r <= 50.0 => "10-50",
		r if r <= 100.0 => "50-100",
		r if r <= 500.0 => "100-500",
		r if r <= 1000.0 => "500-1000",
		r if r < WHOLE_GALAXY => "over 1000",
		_ => "whole galaxy",
	}
}

fn limit_band(limit: usize) -> &'static str {
	match limit {
		1 => "1",
		2..=10 => "2-10",
		11..=20 => "11-20",
		21..=50 => "21-50",
		51..=100 => "51-100",
		_ => "invalid",
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use SearchKind::{Bodies, Hotspots, Markets, Materials, Stations, Systems, Trades};
	use serde_json::json;

	fn shape(kind: SearchKind, request: &Value) -> Shape {
		Shape::read(kind, request.to_string().as_bytes()).expect("a request")
	}

	fn filters(kind: SearchKind, filter: &Value) -> Vec<&'static str> {
		let shape = shape(kind, &json!({"filter": filter}));
		shape.filters.into_iter().collect()
	}

	#[test]
	fn a_shape_has_no_values() {
		let request = json!({
			"center": [12345.5, -6.25, 77.0], "radius_ly": 73.5, "limit": 17,
			"filter": {"name_prefix": "Secretname", "faction": "Private Pilots", "min_population": 987_654,
				"bodies": [{"like": {"classes": ["earthlike_world"]}}]}
		});
		let shape = shape(Systems, &request);
		let text = serde_json::to_string(&shape).expect("json");
		assert_eq!(
			text,
			r#"{"filters":["bodies","factions","name_prefix","population"],"order":"distance","radius_ly":"50-100","limit":"11-20"}"#
		);
		let elsewhere = json!({"near_system": "Secretplace", "radius_ly": 60, "limit": 20,
			"filter": {"name_prefix": "X", "faction": "Y", "max_population": 1, "bodies": [{"like": {}}]}});
		assert_eq!(
			Shape::read(Systems, elsewhere.to_string().as_bytes()),
			Some(shape),
			"the place and the values don't matter"
		);
	}

	#[test]
	fn catalog_coverage_is_grouped_without_its_values() {
		for state in ["undated", "no_total"] {
			assert_eq!(filters(Systems, &json!({"catalog": [state]})), ["catalog"]);
		}
	}

	#[test]
	fn defaults_and_private_filters_are_left_out() {
		assert_eq!(filters(Markets, &json!({})), [] as [&str; 0]);
		assert_eq!(
			filters(
				Markets,
				&json!({"commodity": "gold", "side": "buy", "rare": false, "order": "distance",
					"station": {"services": [], "min_pad": "large", "technology_broker_type": "guardian",
						"max_broker_evidence_age_hours": 3}})
			),
			["commodity", "station_type"]
		);
		let private = json!({"hide_completed": true, "signals": [{"name": "stratum"}]});
		assert_eq!(filters(Bodies, &private), ["signals"]);
	}

	#[test]
	fn only_requests_without_a_journal_can_be_compared() {
		let public = |kind, request: Value| can_compare(kind, request.to_string().as_bytes());
		for name in SearchKind::ALL {
			assert!(public(name, json!({"center": [0, 0, 0]})), "{name}");
			assert!(public(name, json!({"near_system": "Sol"})), "{name}");
			assert!(!public(name, json!({})), "{name} starts at the commander");
		}
		let near = |filter: Value| json!({"center": [0, 0, 0], "filter": filter});
		assert!(public(Bodies, near(json!({"hide_completed": false}))));
		assert!(!public(Bodies, near(json!({"hide_completed": true}))));
		for filter in [
			json!({"technology_broker_type": "human"}),
			json!({"max_broker_evidence_age_hours": 5}),
		] {
			assert!(!public(Stations, near(filter.clone())), "{filter}");
			for name in [Markets, Trades, Hotspots, Materials] {
				let nested = near(json!({"station": filter}));
				assert!(!public(name, nested), "{name} {filter}");
			}
		}
		let inside = json!({"bodies": [{"like": {"hide_completed": true}}]});
		assert!(!public(Systems, near(inside)));
		let ordinary = json!({"bodies": [{"like": {"landable": true}}]});
		assert!(public(Systems, near(ordinary)));
		assert!(!public(
			Systems,
			json!({"center": [1, 2, 3], "near_system": "Sol"})
		));
		assert!(!can_compare(Systems, b"not json"));
	}

	#[test]
	fn every_search_has_an_order_and_bands() {
		for name in SearchKind::ALL {
			let request = shape(name, &json!({"radius_ly": 1e9, "limit": 0}));
			assert_ne!(request.order, "other", "{name}");
			assert_eq!((request.radius_ly, request.limit), ("invalid", "invalid"));
		}
		assert_eq!(Shape::read(Systems, b"{\"center\": 5}"), None);
		for (request, band) in [
			(json!({}), "50-100"),
			(json!({"radius_ly": 0}), "0-10"),
			(json!({"radius_ly": 10}), "0-10"),
			(json!({"radius_ly": 100_000}), "whole galaxy"),
			(json!({"filter": {"name_prefix": "a"}}), "whole galaxy"),
		] {
			assert_eq!(shape(Systems, &request).radius_ly, band, "{request}");
		}
		for (kind, filter, expected) in [
			(Bodies, json!({"order": "value"}), "value"),
			(Markets, json!({}), "price"),
			(Materials, json!({"farming": true}), "farming"),
			(
				Materials,
				json!({"farming": true, "farming_order": "distance"}),
				"distance",
			),
			(Hotspots, json!({"sell_radius_ly": 5}), "hotspots"),
		] {
			assert_eq!(shape(kind, &json!({"filter": filter})).order, expected);
		}
	}
}
