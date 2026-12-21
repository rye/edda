use super::*;
use crate::{MAX_OUTPUT_BYTES, event_args::EventCursor, tools::json_result};

const SOURCE: &str = "0123456789abcdef";

/// One row as the route serializes it, with the full message and envelope.
fn row(sequence: u64, system: &str, distance: f64) -> Value {
	let message = json!({
		"event":"FSDJump", "timestamp":"2026-12-01T10:00:00Z",
		"StarSystem":system, "SystemAddress":u64::MAX, "StarPos":[1.0, 2.0, 3.0],
	});
	json!({
		"source":"eddn", "sequence":sequence.to_string(), "id":format!("eddn:{sequence}"),
		"kind":"FSDJump", "observed_at":"2026-12-01T10:00:00Z", "received_at_unix":null,
		"payload":message,
		"envelope":{"header":{"uploaderID":"synthetic-uploader","softwareName":"synthetic"},"message":message},
		"processing":"worker_acknowledged", "outcome":{"private":"worker detail"}, "replay":null,
		"distance_ly":distance, "distance_center_ly":[0.0, 0.0, 0.0], "position_basis":"event_star_pos",
	})
}

fn page(events: &[Value], next_after: u64, through: u64) -> Value {
	json!({
		"status":"available", "source":"database", "source_host":"worker-host",
		"source_root":"/synthetic/private/spool", "live_only":false,
		"through":through.to_string(), "next_after":next_after.to_string(), "reset":false,
		"skipped":0, "skip_reasons":{}, "has_more":next_after < through,
		"pending":"0", "liveness":"live", "sampled_at_unix":1_765_000_000,
		"worker":{"root":"/synthetic/private/spool"}, "events":events,
		"source_id":SOURCE, "source_changed":false,
		"filter":{"scope":"nearby", "radius_ly":50.0, "center_ly":[0.0, 0.0, 0.0],
			"location":{"system_name":"Synthetic Home","system_address":"10477373803",
				"star_pos_ly":[0.0, 0.0, 0.0],"observed_at":"2026-12-01T09:00:00Z",
				"received_at_unix":1, "sequence":7},
			"transport_gap":false, "outside_radius":3, "unlocated":1, "lookup_status":"available"},
	})
}

fn args(after: Option<&str>, source: Option<&str>) -> NearbyArgs {
	NearbyArgs {
		scope: Scope::Nearby,
		radius_ly: None,
		after: after.map(|a| EventCursor::Decimal(a.into())),
		source: source.map(Into::into),
	}
}

#[test]
fn rows_keep_source_time_distance_and_lossless_ids_without_envelopes() {
	let out = compact(&page(&[row(41, "Synthetic A", 12.5)], 44, 50)).unwrap();
	assert_eq!(out["state"], "available");
	let event = &out["events"][0];
	assert_eq!(event["sequence"], "41");
	assert_eq!(event["observed_at"], "2026-12-01T10:00:00Z");
	assert_eq!(event["system_name"], "Synthetic A");
	assert_eq!(event["system_address"], u64::MAX.to_string());
	assert_eq!(event["distance_ly"], 12.5);
	assert_eq!(event["position_basis"], "event_star_pos");
	// The cursor covers every scanned record, including those filtered out.
	assert_eq!(out["next"], json!({"after":"44", "source":SOURCE}));
	assert_eq!(out["has_more"], true);
	assert_eq!(out["gap"], Value::Null);
	assert_eq!(out["filter"]["center_system_name"], "Synthetic Home");
	assert_eq!(out["filter"]["outside_radius"], 3);
	assert_eq!(out["filter"]["unlocated"], 1);
	let text = serde_json::to_string(&out).unwrap();
	for private in [
		"synthetic-uploader",
		"/synthetic/private/spool",
		"worker-host",
		"worker detail",
		"StarPos",
	] {
		assert!(!text.contains(private), "{private} leaked");
	}
}

#[test]
fn a_page_with_every_row_filtered_still_advances_the_cursor() {
	let out = compact(&page(&[], 128, 300)).unwrap();
	assert_eq!(out["events"], json!([]));
	assert_eq!(out["next"]["after"], "128");
	assert_eq!(out["has_more"], true);
	assert_eq!(out["compacted_page"], false);
}

#[test]
fn a_compacted_page_resumes_after_its_last_row_without_repeats_or_skips() {
	// Rows with the longest allowed text, more than fit one result.
	let long = "\u{1}".repeat(4096);
	let all: Vec<Value> = (1..=400)
		.map(|n| {
			let mut row = row(n, &long, 1.0);
			row["payload"]["StationName"] = json!(long);
			row["payload"]["BodyName"] = json!(long);
			row["kind"] = json!(long);
			row["observed_at"] = json!(long);
			row["classification"] = json!(long);
			row
		})
		.collect();
	let mut seen = Vec::new();
	let mut after = 0;
	while after < 400 {
		// The route returns the rows after the cursor, up to its own bounds.
		let rows: Vec<Value> = all
			.iter()
			.filter(|r| r["sequence"].as_str().unwrap().parse::<u64>().unwrap() > after)
			.take(300)
			.cloned()
			.collect();
		let scanned = after + rows.len() as u64;
		let out = compact(&page(&rows, scanned, 400)).unwrap();
		let result = json_result(Ok(out.clone())).unwrap();
		assert_ne!(result.is_error, Some(true));
		assert!(result.content[0].as_text().unwrap().text.len() <= MAX_OUTPUT_BYTES);
		for event in out["events"].as_array().unwrap() {
			seen.push(event["sequence"].as_str().unwrap().parse::<u64>().unwrap());
		}
		let next: u64 = out["next"]["after"].as_str().unwrap().parse().unwrap();
		assert!(next > after);
		if next < 400 {
			assert_eq!(out["has_more"], true);
		}
		after = next;
	}
	assert_eq!(seen, (1..=400).collect::<Vec<_>>());
}

#[test]
fn a_full_route_page_of_worst_case_rows_fits_the_result_limit() {
	let long = "\"🪐\\".repeat(2000);
	let rows: Vec<Value> = (1..=128)
		.map(|n| {
			let mut row = row(u64::MAX - 128 + n, &long, f64::MAX);
			for key in ["StationName", "BodyName"] {
				row["payload"][key] = json!(long);
			}
			row["payload"]["MarketID"] = json!(u64::MAX);
			row["kind"] = json!(long);
			row["observed_at"] = json!(long);
			row["position_basis"] = json!(long);
			row["classification"] = json!(long);
			row
		})
		.collect();
	let mut route = page(&rows, u64::MAX, u64::MAX);
	route["filter"]["location"]["system_name"] = json!(long);
	let out = compact(&route).unwrap();
	assert_eq!(out["events"].as_array().unwrap().len(), 128);
	assert_eq!(out["compacted_page"], false);
	assert_eq!(out["next"]["after"], u64::MAX.to_string());
	let text = serde_json::to_string(&out).unwrap();
	assert!(text.len() <= MAX_OUTPUT_BYTES, "{} bytes", text.len());
	assert!(
		out["events"][0]["system_name"]
			.as_str()
			.unwrap()
			.ends_with('…')
	);
}

#[test]
fn a_changed_source_or_unread_records_are_reported_as_a_gap() {
	let mut changed = page(&[], 10, 10);
	changed["source_changed"] = json!(true);
	let out = compact(&changed).unwrap();
	assert_eq!(out["source_changed"], true);
	assert_eq!(out["gap"]["source_changed"], true);
	assert_eq!(out["next"]["source"], SOURCE);

	let mut skipped = page(&[], 10, 10);
	skipped["skipped"] = json!(2);
	skipped["skip_reasons"] = json!({"not_retained":2});
	let out = compact(&skipped).unwrap();
	assert_eq!(out["gap"]["skipped"], 2);
	assert_eq!(out["gap"]["skip_reasons"]["not_retained"], 2);

	let mut reset = page(&[], 10, 10);
	reset["reset"] = json!(true);
	assert_eq!(compact(&reset).unwrap()["gap"]["cursor_reset"], true);
}

#[test]
fn unknown_position_unconfigured_feed_busy_and_unavailable_are_distinct() {
	let center = compact(&json!({"status":"center_unavailable","events":[],"radius_ly":50.0}));
	assert_eq!(center.unwrap()["state"], "position_unknown");
	for status in ["not_configured", "no_worker_status", "migration_required"] {
		let out = compact(&json!({"status":status,"events":[]})).unwrap();
		assert_eq!(out["state"], "not_configured");
		assert_eq!(out["code"], status);
	}
	let unavailable = StatusCode::SERVICE_UNAVAILABLE;
	let body = |code: &str| json!({"error":code});
	let busy = http_state(unavailable, Some(&body("store_read_busy"))).unwrap();
	assert_eq!(busy["state"], "busy");
	assert_eq!(
		http_state(StatusCode::TOO_MANY_REQUESTS, None).unwrap()["state"],
		"busy"
	);
	let down = http_state(unavailable, Some(&body("eddn_inspector_unavailable"))).unwrap();
	assert_eq!(down["state"], "unavailable");
	assert_eq!(down["code"], "eddn_inspector_unavailable");
	// Unknown codes are not relayed.
	let other = http_state(unavailable, Some(&body("private detail"))).unwrap();
	assert_eq!(other["code"], "http_503");
	assert!(http_state(StatusCode::UNAUTHORIZED, None).is_err());
}

#[test]
fn a_cursor_must_name_its_source_and_bounds_are_checked_locally() {
	assert_eq!(
		route_path(args(None, None)).unwrap(),
		"/v1/dashboard/eddn?scope=nearby"
	);
	assert_eq!(
		route_path(args(Some("18446744073709551615"), Some(SOURCE))).unwrap(),
		format!("/v1/dashboard/eddn?scope=nearby&source={SOURCE}&after=18446744073709551615")
	);
	assert!(route_path(args(Some("5"), None)).is_err());
	assert!(route_path(args(Some("-5"), Some(SOURCE))).is_err());
	assert!(route_path(args(None, Some("../x"))).is_err());
	for radius in [0.5, 501.0, f64::NAN] {
		let mut bad = args(None, None);
		bad.radius_ly = Some(radius);
		assert!(route_path(bad).is_err());
	}
	let mut all = args(None, None);
	all.scope = Scope::All;
	all.radius_ly = Some(25.0);
	assert_eq!(
		route_path(all).unwrap(),
		"/v1/dashboard/eddn?scope=all&radius_ly=25"
	);
}
