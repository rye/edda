//! The private read of construction depots: their latest requirements, their
//! state at an earlier point, or a page of their history.
use crate::read_models::Position;
use anyhow::{Context, Result, bail, ensure};
use chrono::DateTime;
use edd_commander_state::construction::{Construction, Observation, Resource, Site, commodity_key};
use edd_domain::query::ConstructionQuery as Query;
use serde_json::{Value, json};

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
	/// The latest observation of a site, or one at an earlier point.
	Latest,
	History,
	Sites,
}

pub(crate) fn view(data: &Construction, query: &Query, position: Position) -> Result<Value> {
	let (view, limit) = validate(query)?;
	let at_sequence = query.at_sequence.as_deref().map(sequence).transpose()?;
	let before = query.before_sequence.as_deref().map(sequence).transpose()?;
	let at_time = query.at_time.as_deref().map(unix_millis).transpose()?;
	let limits = data.limits();
	let mut out = json!({
		"schema_version": 1,
		"index_version": 1,
		"processed_through": position.processed_through.to_string(),
		"received_through": position.received_through.to_string(),
		"transport_gap": position.transport_gap,
		"history_truncated": data.truncated(),
		"invalid_reports": data.invalid_reports(),
		"limits": {
			"sites": limits.sites,
			"observations": limits.observations,
			"estimated_bytes": limits.bytes,
		},
		"semantics": "Requirements come from full depot reports. Contributions do not subtract a second time. Source timestamps and sequence order are retained independently; as-of results cover retained observations only.",
	});
	if view == View::Sites {
		ensure!(
			query.market_id.is_none() && query.station_name.is_none(),
			"sites view takes no site selector"
		);
		out["status"] = json!("ok");
		out["sites"] = data.sites().map(|(id, site)| summary(id, site)).collect();
		return Ok(out);
	}
	let (id, site) = match select(data, query)? {
		Selected::Site(id, site) => (id, site),
		Selected::Ambiguous(ids) => {
			out["status"] = json!("ambiguous_station");
			out["market_ids"] = ids.iter().map(u64::to_string).collect();
			return Ok(out);
		}
		Selected::None => {
			out["status"] = json!("no_observed_depot");
			out["hint"] = json!(
				"Select a retained market_id or exact station_name, or use view=sites. A docked station is not assumed to be a depot."
			);
			return Ok(out);
		}
	};
	out["site"] = summary(id, site);
	if view == View::History {
		add_history(&mut out, site, query, before, limit);
		return Ok(out);
	}
	let observation = if let Some(sequence) = at_sequence {
		site.as_of_sequence(sequence)
	} else if let Some(millis) = at_time {
		site.as_of_time(millis)
	} else {
		site.latest()
	};
	if let Some(observation) = observation {
		out["snapshot"] = render(observation, query, true);
		out["status"] = json!("ok");
	} else {
		out["status"] = json!("no_retained_observation_at_boundary");
	}
	Ok(out)
}

fn sequence(text: &str) -> Result<u64> {
	let parsed: u64 = text.parse().context("sequence must be a decimal string")?;
	ensure!(
		parsed.to_string() == text,
		"sequence must be canonical decimal"
	);
	Ok(parsed)
}

fn unix_millis(time: &str) -> Result<i64> {
	(time.len() <= 64)
		.then(|| DateTime::parse_from_rfc3339(time).ok())
		.flatten()
		.map(|time| time.timestamp_millis())
		.context("at_time must be RFC3339")
}

enum Selected<'a> {
	Site(u64, &'a Site),
	/// Several sites have the station name.
	Ambiguous(Vec<u64>),
	None,
}

/// The site that a query names, or else the one the commander is docked at.
fn select<'a>(data: &'a Construction, query: &Query) -> Result<Selected<'a>> {
	let id = if let Some(id) = &query.market_id {
		let parsed = id.parse::<u64>().context("market_id must be decimal")?;
		ensure!(
			parsed.to_string() == *id,
			"market_id must be canonical decimal"
		);
		Some(parsed)
	} else if let Some(name) = &query.station_name {
		ensure!(
			!name.is_empty() && name.len() <= 512,
			"invalid station name"
		);
		let matches: Vec<_> = data
			.sites()
			.filter(|(_, site)| {
				site.station()
					.and_then(|station| station.station_name.as_deref())
					.is_some_and(|label| label.eq_ignore_ascii_case(name))
			})
			.map(|(id, _)| id)
			.collect();
		if matches.len() > 1 {
			return Ok(Selected::Ambiguous(matches));
		}
		matches.first().copied()
	} else {
		data.docked().map(|station| station.market_id)
	};
	Ok(id
		.and_then(|id| Some((id, data.site(id)?)))
		.map_or(Selected::None, |(id, site)| Selected::Site(id, site)))
}

fn validate(query: &Query) -> Result<(View, usize)> {
	let view = match query.view.as_deref() {
		None | Some("latest") => View::Latest,
		Some("history") => View::History,
		Some("sites") => View::Sites,
		Some(_) => bail!("view must be latest, history or sites"),
	};
	let limit = query.limit.unwrap_or(25);
	ensure!((1..=100).contains(&limit), "limit must be 1..100");
	ensure!(
		query.market_id.is_none() || query.station_name.is_none(),
		"choose market_id or station_name"
	);
	ensure!(
		query.at_sequence.is_none() || query.at_time.is_none(),
		"choose at_sequence or at_time"
	);
	ensure!(
		query
			.commodity
			.as_ref()
			.is_none_or(|v| !v.is_empty() && v.len() <= 512),
		"invalid commodity filter"
	);
	ensure!(
		view == View::Latest
			|| (query.at_sequence.is_none() && query.at_time.is_none() && !query.remaining_only),
		"as-of/resource filters require latest view"
	);
	ensure!(
		view == View::History || (query.before_sequence.is_none() && !query.changes_only),
		"history filters require history view"
	);
	Ok((view, limit))
}

fn add_history(out: &mut Value, site: &Site, query: &Query, before: Option<u64>, limit: usize) {
	let mut rows = site
		.observations_before(before.unwrap_or(u64::MAX))
		.rev()
		.filter(|observation| !query.changes_only || observation.changed());
	let page: Vec<_> = rows.by_ref().take(limit).collect();
	let has_more = rows.next().is_some();
	out["next_before_sequence"] = page
		.last()
		.filter(|_| has_more)
		.map_or(Value::Null, |last| {
			json!(last.evidence().sequence.to_string())
		});
	out["observations"] = page
		.into_iter()
		.map(|observation| render(observation, query, false))
		.collect();
	out["has_more"] = json!(has_more);
	out["status"] = json!("ok");
}

fn summary(id: u64, site: &Site) -> Value {
	let mut retained = site.observations();
	let status = site.latest().map(Observation::status);
	json!({
		"market_id": id.to_string(),
		"identity": site.station(),
		"observations_indexed": site.reports(),
		"status_changes": site.changes(),
		"observations_retained": retained.len(),
		"first_retained_sequence": retained.next().map(|first| first.evidence().sequence.to_string()),
		"latest_observation": site.latest().map(Observation::evidence),
		"construction_progress": status.and_then(|status| status.construction_progress),
		"construction_complete": status.and_then(|status| status.construction_complete),
		"construction_failed": status.and_then(|status| status.construction_failed),
		"total_remaining": status.and_then(|status| status.total_remaining),
		"history_truncated": site.truncated(),
		"newer_invalid_report": site.invalid_report(),
		"latest_contribution": site.latest_contribution(),
		"awaiting_report_after_contribution": site.awaits_report(),
	})
}

fn matches(resource: &Resource, commodity: &str) -> bool {
	let key = commodity_key(commodity);
	(!key.is_empty() && (key == resource.name || key == commodity_key(&resource.display_name)))
		|| commodity.eq_ignore_ascii_case(&resource.display_name)
}

fn render(observation: &Observation, query: &Query, resources: bool) -> Value {
	let status = observation.status();
	let mut out = json!({
		"evidence": observation.evidence(),
		"changed": observation.changed(),
		"change_sequence": observation.change_sequence().to_string(),
		"construction_progress": status.construction_progress,
		"construction_complete": status.construction_complete,
		"construction_failed": status.construction_failed,
		"total_remaining": status.total_remaining,
		"resources_reported": status.resources.len(),
	});
	let commodity = query.commodity.as_deref();
	if resources || commodity.is_some() {
		let mut rows: Vec<_> = status.resources.iter().collect();
		if let Some(commodity) = commodity {
			rows.retain(|resource| matches(resource, commodity));
		}
		out["commodity_match"] = json!(commodity.map(|_| !rows.is_empty()));
		rows.retain(|resource| !query.remaining_only || resource.remaining > 0);
		out["resources"] = json!(rows);
	}
	out
}

#[cfg(test)]
mod tests {
	use super::*;
	use edd_commander_state::{Journal, construction::LIMITS};
	use edd_journal_archive::StoredRecord;
	use edd_journal_protocol::{JournalBatch, JournalRecord, event_id};
	fn stored(seq: u64, value: &Value) -> StoredRecord {
		let raw_line = format!("{value}\n");
		let record = JournalRecord {
			sequence: seq,
			file_id: "fixture".into(),
			byte_offset: seq * 100,
			event_id: event_id("fixture", seq * 100, &raw_line),
			raw_line,
		};
		StoredRecord {
			record,
			received_at_unix: 1000 + seq,
		}
	}
	fn report(time: &str, provided: u64) -> Value {
		json!({"event":"ColonisationConstructionDepot","timestamp":time,"MarketID":4_397_861_635_u64,"ConstructionProgress":0.034_348,"ConstructionComplete":false,"ConstructionFailed":false,"ResourcesRequired":[{"Name":"$structuralregulators_name;","Name_Localised":"Structural Regulators","RequiredAmount":678,"ProvidedAmount":provided,"Payment":2503}]})
	}
	fn query() -> Query {
		Query {
			market_id: Some("4397861635".into()),
			commodity: Some("structuralregulators".into()),
			..Default::default()
		}
	}
	fn read(journal: &Journal, query: &Query, received: u64, gap: bool) -> Result<Value> {
		let position = Position::at(journal.processed_through(), received, gap);
		view(journal.commander().construction(), query, position)
	}
	fn apply(journal: &mut Journal, value: &Value) {
		let stored = stored(journal.processed_through() + 1, value);
		journal.read(&stored).unwrap();
	}
	#[test]
	fn periodic_reports_and_delivery_have_exact_latest_asof_and_paged_history() {
		let mut journal = Journal::new(1);
		apply(
			&mut journal,
			&json!({"event":"Docked","MarketID":4_397_861_635_u64,"StationName":"Planetary Construction Site: Crumbling Castle","StarSystem":"HIP 76875"}),
		);
		apply(&mut journal, &report("2026-10-31T22:46:15Z", 143));
		apply(&mut journal, &report("2026-10-31T22:46:30Z", 143));
		let site = journal
			.commander()
			.construction()
			.site(4_397_861_635)
			.unwrap();
		let [first, second] = site.observations().collect::<Vec<_>>()[..] else {
			panic!("two reports");
		};
		assert!(std::ptr::eq(first.status(), second.status()));
		apply(
			&mut journal,
			&json!({"event":"ColonisationContribution","MarketID":4_397_861_635_u64,"Contributions":[{"Name":"$StructuralRegulators_name;","Amount":535}]}),
		);
		assert_eq!(
			read(&journal, &query(), 4, false).unwrap()["snapshot"]["resources"][0]["remaining"],
			535
		);
		apply(&mut journal, &report("2026-10-31T23:01:15Z", 678));
		let latest = read(&journal, &query(), 5, false).unwrap();
		assert_eq!(latest["snapshot"]["resources"][0]["remaining"], 0);
		assert_eq!(latest["snapshot"]["resources"][0]["provided"], 678);
		assert_eq!(latest["site"]["status_changes"], 2);
		assert_eq!(latest["site"]["observations_indexed"], 3);
		let mut finished = report("2026-10-31T23:05:15Z", 678);
		finished["ConstructionComplete"] = json!(true);
		let mut complete = journal.clone();
		apply(&mut complete, &finished);
		let sites = Query {
			view: Some("sites".into()),
			..Query::default()
		};
		for (journal, complete, remaining) in [(&journal, false, 0), (&complete, true, 0)] {
			let listed = read(journal, &sites, 6, false).unwrap();
			let site = &listed["sites"][0];
			assert_eq!(site["construction_progress"], 0.034_348);
			assert_eq!(site["construction_complete"], complete);
			assert_eq!(site["construction_failed"], false);
			assert_eq!(site["total_remaining"], remaining);
		}
		let mut q = query();
		q.at_time = Some("2026-10-31T22:46:30Z".into());
		let before = read(&journal, &q, 5, false).unwrap();
		assert_eq!(before["snapshot"]["evidence"]["sequence"], "3");
		assert_eq!(before["snapshot"]["resources"][0]["remaining"], 535);
		q.at_time = None;
		q.at_sequence = Some("4".into());
		assert_eq!(
			read(&journal, &q, 5, false).unwrap()["snapshot"]["evidence"]["sequence"],
			"3"
		);
		q.at_sequence = None;
		q.view = Some("history".into());
		q.limit = Some(1);
		let page = read(&journal, &q, 5, false).unwrap();
		assert_eq!(page["next_before_sequence"], "5");
		q.before_sequence = Some("5".into());
		assert_eq!(
			read(&journal, &q, 5, false).unwrap()["observations"][0]["evidence"]["sequence"],
			"3"
		);
		q.changes_only = true;
		assert_eq!(
			read(&journal, &q, 5, false).unwrap()["observations"][0]["evidence"]["sequence"],
			"2"
		);
		let current = read(&journal, &Query::default(), 5, false).unwrap();
		assert_eq!(current["status"], "ok");
		apply(&mut journal, &json!({"event":"Undocked"}));
		assert_eq!(
			read(&journal, &Query::default(), 6, false).unwrap()["status"],
			"no_observed_depot"
		);
	}
	#[test]
	fn invalid_reports_unknown_times_ambiguous_sites_and_limits_are_explicit() {
		let mut journal = Journal::new(1);
		apply(&mut journal, &report("2026-10-31T22:46:30Z", 143));
		let mut bad = report("2026-10-31T22:46:45Z", 143);
		bad["ResourcesRequired"][0]["ProvidedAmount"] = json!(-1);
		apply(&mut journal, &bad);
		let output = read(&journal, &query(), 2, false).unwrap();
		assert_eq!(output["invalid_reports"], 1);
		assert_eq!(output["site"]["newer_invalid_report"]["sequence"], "2");
		for _ in 0..LIMITS.observations {
			apply(&mut journal, &report("unknown", 143));
		}
		assert!(
			journal
				.commander()
				.construction()
				.site(4_397_861_635)
				.unwrap()
				.observations()
				.len()
				<= LIMITS.observations
		);
		let output = read(&journal, &query(), journal.processed_through(), false).unwrap();
		assert_eq!(output["history_truncated"], true);
		assert!(output["snapshot"]["evidence"]["observed_at"].is_null());
		assert_eq!(output["site"]["status_changes"], 1);
		read(
			&journal,
			&Query {
				limit: Some(101),
				..query()
			},
			journal.processed_through(),
			false,
		)
		.unwrap_err();
		let duplicate = stored(journal.processed_through(), &report("unknown", 143));
		journal.read(&duplicate).unwrap_err();
		for id in [1_u64, 2] {
			apply(
				&mut journal,
				&json!({"event":"Docked","MarketID":id,"StationName":"Shared Depot Label"}),
			);
			let mut value = report("2026-10-31T23:01:30Z", 143);
			value["MarketID"] = json!(id);
			apply(&mut journal, &value);
		}
		let ambiguous = read(
			&journal,
			&Query {
				station_name: Some("Shared Depot Label".into()),
				..Default::default()
			},
			journal.processed_through(),
			false,
		)
		.unwrap();
		assert_eq!(ambiguous["status"], "ambiguous_station");
		assert_eq!(ambiguous["market_ids"], json!(["1", "2"]));
		let mut localized = report("2026-10-31T23:02:00Z", 143);
		localized["ResourcesRequired"][0]["Name_Localised"] = json!("Регуляторы");
		apply(&mut journal, &localized);
		assert_eq!(
			read(
				&journal,
				&Query {
					commodity: Some("!!!".into()),
					..query()
				},
				journal.processed_through(),
				false
			)
			.unwrap()["snapshot"]["commodity_match"],
			false
		);
		assert_eq!(
			read(
				&journal,
				&Query {
					commodity: Some("Регуляторы".into()),
					..query()
				},
				journal.processed_through(),
				false
			)
			.unwrap()["snapshot"]["commodity_match"],
			true
		);
	}
	#[test]
	fn canonical_gap_replay_and_restart_rebuild_the_same_index_without_query_io() {
		let root = std::env::temp_dir().join(format!("edd-construction-{}", uuid::Uuid::new_v4()));
		let one = stored(1, &report("2026-10-31T22:46:30Z", 143));
		let two = stored(
			2,
			&json!({"event":"ColonisationContribution","MarketID":4_397_861_635_u64}),
		);
		let three = stored(3, &report("2026-10-31T23:01:15Z", 678));
		let batch = |records: Vec<JournalRecord>| JournalBatch {
			schema_version: 1,
			collector_id: "fixture".into(),
			stream_id: "fixture".into(),
			batch_id: uuid::Uuid::new_v4().to_string(),
			records,
		};
		let mut store = crate::Store::open(root.clone(), "fixture".into()).unwrap();
		store
			.ingest(batch(vec![one.record.clone(), three.record.clone()]))
			.unwrap();
		let gap = read(
			&store.journal,
			&query(),
			store.received_through,
			store.has_gaps(),
		)
		.unwrap();
		assert_eq!(gap["snapshot"]["resources"][0]["remaining"], 535);
		assert_eq!(gap["processed_through"], "1");
		drop(store);
		let mut store = crate::Store::open(root.clone(), "fixture".into()).unwrap();
		store.ingest(batch(vec![two.record])).unwrap();
		store.ingest(batch(vec![one.record, three.record])).unwrap();
		let expected = read(
			&store.journal,
			&query(),
			store.received_through,
			store.has_gaps(),
		)
		.unwrap();
		assert_eq!(expected["snapshot"]["resources"][0]["remaining"], 0);
		assert_eq!(expected["site"]["observations_indexed"], 2);
		drop(store);
		let store = crate::Store::open(root.clone(), "fixture".into()).unwrap();
		assert_eq!(
			read(
				&store.journal,
				&query(),
				store.received_through,
				store.has_gaps()
			)
			.unwrap(),
			expected
		);
		std::fs::rename(root.join("batches"), root.join("offline-batches")).unwrap();
		assert_eq!(
			read(
				&store.journal,
				&query(),
				store.received_through,
				store.has_gaps()
			)
			.unwrap(),
			expected
		);
		drop(store);
		std::fs::remove_dir_all(root).unwrap();
	}
}
