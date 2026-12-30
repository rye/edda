//! Compose bounded route, public catalog and private journal evidence.
use crate::Bridge;
use anyhow::{Context, Result, ensure};
use edd_catalog::read::{MAX_ROUTE_BODIES_PER_SYSTEM, MAX_ROUTE_SYSTEMS, RouteBody, RouteBodyList};
use edd_domain::SystemAddress;
use rmcp::schemars;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
	collections::{BTreeSet, HashMap},
	sync::Arc,
	time::Duration,
};

const MAX_STARS_PER_SYSTEM: usize = 8;
const MAX_SCAN_QUERY_KEYS: usize = MAX_ROUTE_SYSTEMS * MAX_STARS_PER_SYSTEM;
const DEPENDENCY_DEADLINE: Duration = Duration::from_secs(3);
type BodyKey = (SystemAddress, u64);

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Args {
	/// Zero-based waypoint offset in the current plotted route.
	pub(crate) offset: Option<usize>,
	/// Waypoints per page. The tool description specifies the bound and default.
	pub(crate) limit: Option<usize>,
}

struct Waypoint {
	address: Option<SystemAddress>,
	name: Option<String>,
	star_class: Option<String>,
}

struct RoutePage {
	/// Passed on. Only an `active` route has waypoints.
	status: String,
	timestamp: Option<String>,
	snapshot_sha256: Option<String>,
	waypoints: Vec<Waypoint>,
	offset: usize,
	total: usize,
}

fn label(value: &Value, max: usize) -> Option<String> {
	value
		.as_str()
		.map(|text| text.chars().filter(|c| !c.is_control()).take(max).collect())
}

impl RoutePage {
	fn parse(source: &Value, offset: usize, limit: usize) -> Result<Self> {
		let status = source["status"].as_str().context("missing route status")?;
		let route = &source["route"];
		let (waypoints, total) = if status == "active" {
			let total = usize::try_from(
				route["waypoint_count"]
					.as_u64()
					.context("missing route waypoint count")?,
			)?;
			let waypoints = route["waypoints"]
				.as_array()
				.context("missing route waypoints")?
				.iter()
				.take(limit.min(total.saturating_sub(offset)))
				.map(|waypoint| Waypoint {
					address: serde_json::from_value(waypoint["system_address"].clone()).ok(),
					name: label(&waypoint["star_system"], 128),
					star_class: label(&waypoint["star_class"], 32),
				})
				.collect();
			(waypoints, total)
		} else {
			(Vec::new(), 0)
		};
		Ok(Self {
			status: status.to_owned(),
			timestamp: label(&route["file_timestamp"], 64),
			snapshot_sha256: label(&route["snapshot_sha256"], 64),
			waypoints,
			offset,
			total,
		})
	}
}

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum ScanStatus {
	Scanned,
	NotObservedInImportedJournals,
	/// Also a status that a newer server adds.
	#[default]
	#[serde(other)]
	Unknown,
}

#[derive(Deserialize, Serialize)]
struct ScanCoverage {
	processed_through: String,
	received_through: String,
	transport_gap: bool,
	index_truncated: bool,
	indexed_body_keys: String,
	unscoped_scan_events: String,
}

#[derive(Deserialize)]
struct ScanResult {
	system_address: SystemAddress,
	body_id: String,
	status: ScanStatus,
}

#[derive(Deserialize)]
struct ScanResponse {
	bodies: Vec<ScanResult>,
	coverage: ScanCoverage,
	limits: ScanLimits,
}

#[derive(Deserialize, Serialize)]
struct ScanLimits {
	query_bodies: usize,
	indexed_body_keys: usize,
}

struct JournalEvidence {
	statuses: HashMap<BodyKey, ScanStatus>,
	coverage: ScanCoverage,
	limits: ScanLimits,
}

impl JournalEvidence {
	fn from_response(keys: &[BodyKey], response: Value) -> Result<Self, &'static str> {
		let response: ScanResponse =
			serde_json::from_value(response).map_err(|_malformed| "invalid_response")?;
		if response.bodies.len() != keys.len() {
			return Err("invalid_response");
		}
		let mut statuses = HashMap::new();
		for (&key, scan) in keys.iter().zip(response.bodies) {
			if key.0 != scan.system_address || scan.body_id.parse() != Ok(key.1) {
				return Err("invalid_response");
			}
			statuses.insert(key, scan.status);
		}
		Ok(Self {
			statuses,
			coverage: response.coverage,
			limits: response.limits,
		})
	}
}

#[derive(Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum PublicCoverage {
	None,
	Partial,
	RetainedDetails,
}

struct Candidates<'a> {
	stars: Vec<&'a RouteBody>,
	coverage: PublicCoverage,
	body_list_truncated: bool,
	stars_truncated: bool,
}

fn candidates(list: Option<&RouteBodyList>) -> Candidates<'_> {
	let Some(list) = list else {
		return Candidates {
			stars: Vec::new(),
			coverage: PublicCoverage::None,
			body_list_truncated: false,
			stars_truncated: false,
		};
	};
	// Both adapters preserve the provider subType as supplied. This spelling
	// is defined in the Spansh StarSubType schema.
	let mut stars: Vec<_> = list
		.bodies
		.iter()
		.filter(|body| body.sub_type.as_deref() == Some("Neutron Star"))
		.take(MAX_STARS_PER_SYSTEM + 1)
		.collect();
	let stars_truncated = stars.len() > MAX_STARS_PER_SYSTEM;
	stars.truncate(MAX_STARS_PER_SYSTEM);
	Candidates {
		stars,
		coverage: if list.source_complete && !list.truncated && !stars_truncated {
			PublicCoverage::RetainedDetails
		} else {
			PublicCoverage::Partial
		},
		body_list_truncated: list.truncated,
		stars_truncated,
	}
}

fn compose(
	page: &RoutePage,
	(catalog_status, catalog_unavailable_reason): (&str, Option<&str>),
	matches: &HashMap<SystemAddress, Candidates<'_>>,
	journal: Result<Option<&JournalEvidence>, &str>,
) -> Value {
	let (journal_status, journal_unavailable_reason, journal) = match journal {
		Ok(Some(evidence)) => ("available", None, Some(evidence)),
		Ok(None) => ("not_requested", None, None),
		Err(reason) => ("unavailable", Some(reason), None),
	};
	let systems: Vec<_> = page
		.waypoints
		.iter()
		.enumerate()
		.map(|(index, waypoint)| {
			let empty = candidates(None);
			let candidates = waypoint
				.address
				.and_then(|address| matches.get(&address))
				.unwrap_or(&empty);
			let stars = candidates
				.stars
				.iter()
				.map(|star| {
					let status = waypoint
						.address
						.and_then(|address| journal?.statuses.get(&(address, star.body_id)))
						.copied()
						.unwrap_or_default();
					json!({
						"body_id": star.body_id.to_string(),
						"name": star.name,
						"sub_type": star.sub_type,
						"public_observed_at": star.observed_at,
						"scan_status": status,
					})
				})
				.collect::<Vec<_>>();
			let known_stars = (candidates.coverage != PublicCoverage::None).then_some(stars);
			json!({
				"waypoint_index": page.offset + index,
				"system_address": waypoint.address,
				"route_system_name": waypoint.name,
				"route_star_class": waypoint.star_class,
				"public_coverage": candidates.coverage,
				"body_list_truncated": candidates.body_list_truncated,
				"neutron_star_results_truncated": candidates.stars_truncated,
				"known_neutron_stars": known_stars,
			})
		})
		.collect();
	let next = page.offset.saturating_add(systems.len());
	json!({
		"route": {"status": page.status, "timestamp": page.timestamp, "snapshot_sha256": page.snapshot_sha256},
		"page": {"offset": page.offset, "total_waypoints": page.total, "next_offset": (next < page.total).then_some(next)},
		"catalog_status": catalog_status,
		"catalog_unavailable_reason": catalog_unavailable_reason,
		"journal_status": journal_status,
		"journal_unavailable_reason": journal_unavailable_reason,
		"journal_coverage": journal.map(|evidence| &evidence.coverage),
		"journal_limits": journal.map(|evidence| &evidence.limits),
		"limits": {
			"systems_per_page": MAX_ROUTE_SYSTEMS,
			"catalog_systems_per_lookup": MAX_ROUTE_SYSTEMS,
			"catalog_bodies_per_system": MAX_ROUTE_BODIES_PER_SYSTEM,
			"neutron_stars_per_system": MAX_STARS_PER_SYSTEM,
			"keys_per_scan_request": MAX_SCAN_QUERY_KEYS,
		},
		"systems": systems,
	})
}

pub(crate) fn current_route_path(offset: usize, limit: usize) -> String {
	format!("/v1/commander/routes/current?offset={offset}&limit={limit}")
}

impl Bridge {
	pub(crate) async fn route_neutron_stars(&self, args: Args) -> Result<Value> {
		let _permit = Arc::clone(&self.slots)
			.try_acquire_owned()
			.context("too many concurrent bridge calls")?;
		let limit = args.limit.unwrap_or(MAX_ROUTE_SYSTEMS);
		ensure!(
			(1..=MAX_ROUTE_SYSTEMS).contains(&limit),
			"route limit must be 1..8"
		);
		let offset = args.offset.unwrap_or_default();
		let path = current_route_path(offset, limit);
		let source = tokio::time::timeout(DEPENDENCY_DEADLINE, self.get_response(&path))
			.await
			.context("current route request deadline exceeded")??;
		let page = RoutePage::parse(&source, offset, limit)?;
		let addresses: Vec<_> = page
			.waypoints
			.iter()
			.filter_map(|waypoint| waypoint.address)
			.collect::<BTreeSet<_>>()
			.into_iter()
			.collect();
		let (catalog, lists) = match &self.catalog {
			_ if addresses.is_empty() => (("not_requested", None), HashMap::new()),
			None => (("unconfigured", None), HashMap::new()),
			Some(catalog) => match tokio::time::timeout(
				DEPENDENCY_DEADLINE,
				catalog.route_body_lists(&addresses),
			)
			.await
			{
				Ok(Ok(lists)) => (("available", None), lists),
				Ok(Err(_)) => (("unavailable", Some("catalog_read_failed")), HashMap::new()),
				Err(_) => (("unavailable", Some("timeout")), HashMap::new()),
			},
		};
		let matches: HashMap<_, _> = lists
			.iter()
			.map(|(&address, list)| (address, candidates(Some(list))))
			.collect();
		let mut keys: Vec<_> = matches
			.iter()
			.flat_map(|(&address, candidates)| {
				candidates
					.stars
					.iter()
					.map(move |star| (address, star.body_id))
			})
			.collect();
		keys.sort_unstable();
		let journal = if keys.is_empty() {
			Ok(None)
		} else {
			match tokio::time::timeout(DEPENDENCY_DEADLINE, self.route_scan_evidence(&keys)).await {
				Ok(result) => result.map(Some),
				Err(_) => Err("timeout".to_owned()),
			}
		};
		let journal = journal.as_ref().map(Option::as_ref).map_err(String::as_str);
		Ok(compose(&page, catalog, &matches, journal))
	}

	async fn route_scan_evidence(&self, keys: &[BodyKey]) -> Result<JournalEvidence, String> {
		let bodies = keys
			.iter()
			.map(|(address, body)| format!("{address}:{body}"))
			.collect::<Vec<_>>()
			.join(",");
		let mut url = self
			.base
			.join("/v1/commander/body-scans")
			.map_err(|_invalid| "invalid_request")?;
		url.query_pairs_mut().append_pair("bodies", &bodies);
		JournalEvidence::from_response(keys, self.get_scan_response(url).await?)
			.map_err(str::to_owned)
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn page(offset: usize, limit: usize) -> RoutePage {
		let route = [
			json!({"system_address":u64::MAX.to_string(),"star_system":"First","star_class":"N"}),
			json!({"system_address":"5","star_system":"Second"}),
			json!({"system_address":"2","star_system":"Third","star_class":"N"}),
		];
		let waypoints: Vec<_> = route.iter().skip(offset).take(limit).collect();
		let source = json!({"status":"active","route":{
			"file_timestamp":"2026-11-01T00:00:00Z","waypoint_count":route.len(),"waypoints":waypoints
		}});
		RoutePage::parse(&source, offset, limit).unwrap()
	}

	fn body(body_id: u64, sub_type: &str) -> RouteBody {
		RouteBody {
			body_id,
			name: format!("Synthetic body {body_id}"),
			sub_type: Some(sub_type.into()),
			observed_at: None,
		}
	}

	#[test]
	fn a_status_of_a_newer_server_is_no_error() {
		let status: ScanStatus = serde_json::from_value(json!("new_status")).unwrap();
		assert_eq!(serde_json::to_value(status).unwrap(), "unknown");
		let page = RoutePage::parse(&json!({"status":"new_status"}), 0, 8).unwrap();
		assert_eq!((page.status.as_str(), page.total), ("new_status", 0));
	}

	#[test]
	fn route_order_and_scan_status_follow_scoped_body_keys() {
		let page = page(0, 8);
		let first = SystemAddress::new(u64::MAX);
		let second = SystemAddress::new(5);
		let list = RouteBodyList {
			bodies: vec![
				body(1, "Neutron Star"),
				body(2, "Neutron Star candidate"),
				body(3, "Rocky body"),
			],
			source_complete: true,
			truncated: false,
		};
		let matches = HashMap::from([
			(second, candidates(Some(&list))),
			(first, candidates(Some(&list))),
		]);
		let journal = JournalEvidence::from_response(
			&[(first, 1), (second, 1)],
			json!({
				"bodies":[
					{"system_address":first, "body_id":"1","status":"scanned"},
					{"system_address":second,"body_id":"1","status":"not_observed_in_imported_journals"}
				],
				"coverage":{"processed_through":"9","received_through":"9","transport_gap":false,
					"index_truncated":false,"indexed_body_keys":"1","unscoped_scan_events":"0"},
				"limits":{"query_bodies":64,"indexed_body_keys":1_000_000}
			}),
		)
		.unwrap();

		let result = compose(&page, ("available", None), &matches, Ok(Some(&journal)));
		let systems = result["systems"].as_array().unwrap();
		assert_eq!(result["route"]["timestamp"], "2026-11-01T00:00:00Z");
		assert_eq!(result["journal_coverage"]["processed_through"], "9");
		assert_eq!(systems[0]["system_address"], u64::MAX.to_string());
		assert_eq!(systems[1]["system_address"], "5");
		assert_eq!(systems[2]["system_address"], "2");
		for system in &systems[..2] {
			assert_eq!(system["known_neutron_stars"].as_array().unwrap().len(), 1);
			assert_eq!(system["known_neutron_stars"][0]["body_id"], "1");
		}
		assert_eq!(
			systems[0]["known_neutron_stars"][0]["scan_status"],
			"scanned"
		);
		assert_eq!(
			systems[1]["known_neutron_stars"][0]["scan_status"],
			"not_observed_in_imported_journals"
		);
	}

	#[test]
	fn missing_catalog_coverage_keeps_waypoint_and_unknown_candidates() {
		let result = compose(&page(2, 1), ("available", None), &HashMap::new(), Ok(None));
		let systems = result["systems"].as_array().unwrap();
		assert_eq!(systems.len(), 1);
		assert_eq!(systems[0]["waypoint_index"], 2);
		assert_eq!(systems[0]["route_star_class"], "N");
		assert_eq!(systems[0]["public_coverage"], "none");
		assert!(systems[0]["known_neutron_stars"].is_null());
		assert!(result["page"]["next_offset"].is_null());
	}

	#[test]
	fn retained_details_empty_candidates_make_no_absence_claim() {
		for bodies in [vec![body(1, "Rocky body")], Vec::new()] {
			let list = RouteBodyList {
				bodies,
				source_complete: true,
				truncated: false,
			};
			let matches = HashMap::from([(SystemAddress::new(u64::MAX), candidates(Some(&list)))]);
			let result = compose(&page(0, 1), ("available", None), &matches, Ok(None));
			assert_eq!(
				result["systems"][0],
				json!({
					"waypoint_index": 0,
					"system_address": u64::MAX.to_string(),
					"route_system_name": "First",
					"route_star_class": "N",
					"public_coverage": "retained_details",
					"body_list_truncated": false,
					"neutron_star_results_truncated": false,
					"known_neutron_stars": [],
				})
			);
		}
	}

	#[test]
	fn identity_mismatch_invalidates_the_entire_journal_response() {
		let address = SystemAddress::new(u64::MAX);
		let list = RouteBodyList {
			bodies: vec![body(1, "Neutron Star"), body(2, "Neutron Star")],
			source_complete: true,
			truncated: false,
		};
		let matches = HashMap::from([(address, candidates(Some(&list)))]);
		let journal = JournalEvidence::from_response(
			&[(address, 1), (address, 2)],
			json!({
				"bodies":[
					{"system_address":address,"body_id":"1","status":"scanned"},
					{"system_address":"5","body_id":"2","status":"not_observed_in_imported_journals"}
				],
				"coverage":{"processed_through":"9","received_through":"9","transport_gap":false,
					"index_truncated":false,"indexed_body_keys":"1","unscoped_scan_events":"0"},
				"limits":{"query_bodies":64,"indexed_body_keys":1_000_000}
			}),
		);
		let result = compose(
			&page(0, 1),
			("available", None),
			&matches,
			journal.as_ref().map(Some).map_err(|&reason| reason),
		);
		assert_eq!(result["journal_status"], "unavailable");
		assert_eq!(result["journal_unavailable_reason"], "invalid_response");
		assert!(result["journal_coverage"].is_null());
		let stars = result["systems"][0]["known_neutron_stars"]
			.as_array()
			.unwrap();
		assert_eq!(stars.len(), 2);
		assert!(stars.iter().all(|star| star["scan_status"] == "unknown"));
	}

	#[test]
	fn partial_catalog_keeps_known_candidates_when_scan_evidence_is_unavailable() {
		let list = RouteBodyList {
			bodies: (0..=MAX_STARS_PER_SYSTEM)
				.map(|id| body(id as u64, "Neutron Star"))
				.collect(),
			source_complete: true,
			truncated: true,
		};
		let matches = HashMap::from([(SystemAddress::new(u64::MAX), candidates(Some(&list)))]);
		let result = compose(&page(0, 1), ("available", None), &matches, Err("timeout"));
		let system = &result["systems"][0];
		assert_eq!(result["page"]["next_offset"], 1);
		assert_eq!(result["journal_status"], "unavailable");
		assert_eq!(system["public_coverage"], "partial");
		assert_eq!(system["body_list_truncated"], true);
		assert_eq!(system["neutron_star_results_truncated"], true);
		let stars = system["known_neutron_stars"].as_array().unwrap();
		assert_eq!(stars.len(), MAX_STARS_PER_SYSTEM);
		assert_eq!(stars[0]["scan_status"], "unknown");
	}
}
