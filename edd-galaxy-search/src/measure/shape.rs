//! What kind of question a request is, without what it asks for.
use crate::{
	Around, BodySearch, CarrierMaterialSearch, ChangeSearch, ColonySearch, DEFAULT_RADIUS,
	HotspotSearch, MarketSearch, MaterialSearch, OpportunitySearch, StationSearch, SystemSearch,
	TradeSearch, WHOLE_GALAXY,
};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::collections::BTreeSet;

/// The searches near a point, as they are named in requests.
pub const KINDS: [&str; 11] = [
	"systems",
	"bodies",
	"stations",
	"markets",
	"trades",
	"hotspots",
	"materials",
	"carrier-materials",
	"changes",
	"colonies",
	"opportunities",
];

/// The name in [`KINDS`] that is this text.
#[must_use]
pub fn kind(name: &str) -> Option<&'static str> {
	KINDS.into_iter().find(|kind| *kind == name)
}

/// Does something with the type of the filter of a kind of search.
macro_rules! by_kind {
	($kind:expr, $Filter:ident => $then:expr, $otherwise:expr) => {
		match $kind {
			"systems" => by_kind!(@ $Filter = SystemSearch, $then),
			"bodies" => by_kind!(@ $Filter = BodySearch, $then),
			"stations" => by_kind!(@ $Filter = StationSearch, $then),
			"markets" => by_kind!(@ $Filter = MarketSearch, $then),
			"trades" => by_kind!(@ $Filter = TradeSearch, $then),
			"hotspots" => by_kind!(@ $Filter = HotspotSearch, $then),
			"materials" => by_kind!(@ $Filter = MaterialSearch, $then),
			"carrier-materials" => by_kind!(@ $Filter = CarrierMaterialSearch, $then),
			"changes" => by_kind!(@ $Filter = ChangeSearch, $then),
			"colonies" => by_kind!(@ $Filter = ColonySearch, $then),
			"opportunities" => by_kind!(@ $Filter = OpportunitySearch, $then),
			_ => $otherwise,
		}
	};
	(@ $Filter:ident = $type:ty, $then:expr) => {{
		type $Filter = $type;
		$then
	}};
}

/// Whether a request for a search in [`KINDS`] can be answered without a commander's
/// journal. This is only for comparisons that omit private enrichment. It grants
/// no access to the original handler or its response.
#[must_use]
pub fn can_compare(kind: &str, body: &[u8]) -> bool {
	fn of<T: DeserializeOwned + Serialize + Default>(body: &[u8]) -> Option<bool> {
		let request: Around<T> = serde_json::from_slice(body).ok()?;
		let has_place = request.center.is_some() != request.near_system.is_some();
		let filter = serde_json::to_value(&request.filter).ok()?;
		Some(has_place && !has_private(&filter))
	}
	by_kind!(kind, Filter => of::<Filter>(body), None).unwrap_or(false)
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
	pub limit: &'static str,
}

impl Shape {
	/// Reads a request for a search in [`KINDS`]. Returns nothing if it cannot be
	/// read, and then the search refuses it too.
	#[must_use]
	pub fn read(kind: &str, body: &[u8]) -> Option<Self> {
		by_kind!(kind, Filter => Self::of::<Filter>(kind, body), None)
	}

	fn of<T: DeserializeOwned + Serialize + Default>(kind: &str, body: &[u8]) -> Option<Self> {
		let request: Around<T> = serde_json::from_slice(body).ok()?;
		let filter = serde_json::to_value(&request.filter).ok()?;
		let mut filters = BTreeSet::new();
		add_filters(
			&mut filters,
			&filter,
			&serde_json::to_value(T::default()).ok()?,
		);
		// As the API does, a search by name without a radius looks everywhere.
		let radius = request
			.radius_ly
			.unwrap_or(if filters.contains("name_prefix") {
				WHOLE_GALAXY
			} else {
				DEFAULT_RADIUS
			});
		Some(Self {
			filters,
			order: order(kind, &filter),
			radius_ly: radius_band(radius),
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

fn order(kind: &str, filter: &Value) -> &'static str {
	let is = |field: &str, wanted: &str| filter[field] == wanted;
	match kind {
		"systems" | "stations" | "changes" => "distance",
		"trades" => "profit",
		"colonies" | "opportunities" => "score",
		"hotspots" if filter["sell_radius_ly"].is_null() => "distance_and_price",
		"hotspots" => "hotspots",
		"materials" if is("farming_order", "distance") => "distance",
		"materials" if filter["farming"] == true => "farming",
		"materials" => "material",
		_ => [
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
	use serde_json::json;

	fn shape(kind: &str, request: &Value) -> Shape {
		Shape::read(kind, request.to_string().as_bytes()).expect("a request")
	}

	fn filters(kind: &str, filter: &Value) -> Vec<&'static str> {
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
		let shape = shape("systems", &request);
		let text = serde_json::to_string(&shape).expect("json");
		assert_eq!(
			text,
			r#"{"filters":["bodies","factions","name_prefix","population"],"order":"distance","radius_ly":"50-100","limit":"11-20"}"#
		);
		let elsewhere = json!({"near_system": "Secretplace", "radius_ly": 60, "limit": 20,
			"filter": {"name_prefix": "X", "faction": "Y", "max_population": 1, "bodies": [{"like": {}}]}});
		assert_eq!(
			Shape::read("systems", elsewhere.to_string().as_bytes()),
			Some(shape),
			"the place and the values don't matter"
		);
	}

	#[test]
	fn catalog_coverage_is_grouped_without_its_values() {
		for state in ["undated", "no_total"] {
			assert_eq!(
				filters("systems", &json!({"catalog": [state]})),
				["catalog"]
			);
		}
	}

	#[test]
	fn defaults_and_private_filters_are_left_out() {
		assert_eq!(filters("markets", &json!({})), [] as [&str; 0]);
		assert_eq!(
			filters(
				"markets",
				&json!({"commodity": "gold", "side": "buy", "rare": false, "order": "distance",
					"station": {"services": [], "min_pad": "large", "technology_broker_type": "guardian",
						"max_broker_evidence_age_hours": 3}})
			),
			["commodity", "station_type"]
		);
		let private = json!({"hide_completed": true, "signals": [{"name": "stratum"}]});
		assert_eq!(filters("bodies", &private), ["signals"]);
	}

	#[test]
	fn only_requests_without_a_journal_can_be_compared() {
		let public = |kind: &str, request: Value| can_compare(kind, request.to_string().as_bytes());
		for name in KINDS {
			assert!(public(name, json!({"center": [0, 0, 0]})), "{name}");
			assert!(public(name, json!({"near_system": "Sol"})), "{name}");
			assert!(!public(name, json!({})), "{name} starts at the commander");
		}
		let near = |filter: Value| json!({"center": [0, 0, 0], "filter": filter});
		assert!(public("bodies", near(json!({"hide_completed": false}))));
		assert!(!public("bodies", near(json!({"hide_completed": true}))));
		for filter in [
			json!({"technology_broker_type": "human"}),
			json!({"max_broker_evidence_age_hours": 5}),
		] {
			assert!(!public("stations", near(filter.clone())), "{filter}");
			for name in ["markets", "trades", "hotspots", "materials"] {
				let nested = near(json!({"station": filter}));
				assert!(!public(name, nested), "{name} {filter}");
			}
		}
		let inside = json!({"bodies": [{"like": {"hide_completed": true}}]});
		assert!(!public("systems", near(inside)));
		let ordinary = json!({"bodies": [{"like": {"landable": true}}]});
		assert!(public("systems", near(ordinary)));
		assert!(!public(
			"systems",
			json!({"center": [1, 2, 3], "near_system": "Sol"})
		));
		assert!(!public("terms", json!({"center": [0, 0, 0]})));
		assert!(!can_compare("systems", b"not json"));
	}

	#[test]
	fn every_search_has_an_order_and_bands() {
		for name in KINDS {
			assert_eq!(kind(name), Some(name));
			let request = shape(name, &json!({"radius_ly": 1e9, "limit": 0}));
			assert_ne!(request.order, "other", "{name}");
			assert_eq!((request.radius_ly, request.limit), ("invalid", "invalid"));
		}
		assert_eq!(kind("terms"), None);
		assert_eq!(Shape::read("systems", b"{\"center\": 5}"), None);
		for (request, band) in [
			(json!({}), "50-100"),
			(json!({"radius_ly": 0}), "0-10"),
			(json!({"radius_ly": 10}), "0-10"),
			(json!({"radius_ly": 100_000}), "whole galaxy"),
			(json!({"filter": {"name_prefix": "a"}}), "whole galaxy"),
		] {
			assert_eq!(shape("systems", &request).radius_ly, band, "{request}");
		}
		for (kind, filter, expected) in [
			("bodies", json!({"order": "value"}), "value"),
			("markets", json!({}), "price"),
			("materials", json!({"farming": true}), "farming"),
			(
				"materials",
				json!({"farming": true, "farming_order": "distance"}),
				"distance",
			),
			("hotspots", json!({"sell_radius_ly": 5}), "hotspots"),
		] {
			assert_eq!(shape(kind, &json!({"filter": filter})).order, expected);
		}
	}
}
