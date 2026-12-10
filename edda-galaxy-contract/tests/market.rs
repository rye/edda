use anyhow::Result;
use edda_galaxy_contract::*;
use serde_json::{Value, json};

mod common;
use common::observation;

#[test]
fn auxiliary_kinds_share_the_same_clock_and_ordering_kernel() -> Result<()> {
	let clock = MarketClock::new("2026-11-01T20:00:00Z")?;
	assert_eq!(
		clock.classify_observation(None)?,
		MarketDisposition::UnknownTime
	);
	assert_eq!(
		clock.classify_observation(Some("2026-10-02T20:00:00Z"))?,
		MarketDisposition::Expired
	);
	assert_eq!(
		clock.classify_observation(Some("2026-11-02T00:00:00Z"))?,
		MarketDisposition::Future
	);
	let location = SystemKey {
		world: World::Live,
		address: SystemAddress::new(42),
	};
	for payload in [json!({"ships":[]}), json!({"modules":[]})] {
		let digest = semantic_hash(&(location, payload))?;
		assert!(
			compare_observation_rank(
				Some("2026-10-18T00:00:00Z"),
				&digest,
				Some("2026-11-01T00:00:00Z"),
				&digest
			)?
			.is_gt()
		);
		assert!(
			compare_observation_rank(
				Some("2026-11-01T00:00:00Z"),
				&digest,
				Some("2026-11-01T01:00:00+01:00"),
				&digest
			)?
			.is_eq()
		);
		assert!(
			compare_observation_rank(Some("2026-11-01T00:00:00Z"), &digest, None, &digest)?.is_lt()
		);
	}
	assert!(compare_observation_rank(None, "invalid", None, &"a".repeat(64)).is_err());
	Ok(())
}

#[test]
fn commodity_query_has_no_source_or_pool_selector() -> Result<()> {
	let mut query = json!({"commodity":"gold","center_ly":[0,0,0],"radius_ly":100,"limit":20,"min_stock":1,"max_age_seconds":null,"include_carriers":true});
	serde_json::from_value::<CommodityQuery>(query.clone())?;
	query["source"] = json!("companion-market-json");
	assert!(serde_json::from_value::<CommodityQuery>(query).is_err());
	Ok(())
}

#[test]
fn all_sources_use_one_reconciliation_before_stock_filtering() -> Result<()> {
	let f: Value = serde_json::from_str(include_str!("fixtures/market-reconciliation.json"))?;
	let clock = MarketClock::new(f["clock"].as_str().unwrap())?;
	for case in f["cases"].as_array().unwrap() {
		let old = observation(&f, &case["older"])?;
		let new = observation(&f, &case["newer"])?;
		let (head, _) = MarketHead::reconcile(None, old.clone(), &clock)?;
		let (a, _) = MarketHead::reconcile(head, new.clone(), &clock)?;
		let (head, _) = MarketHead::reconcile(None, new, &clock)?;
		let (b, _) = MarketHead::reconcile(head, old, &clock)?;
		assert_eq!(a, b, "{}", case["name"]);
		let current = a.as_ref().unwrap().current(&clock)?.unwrap();
		let stock = current
			.snapshot
			.value
			.commodities
			.get("gold")
			.and_then(|c| c.stock);
		assert_eq!(json!(stock), case["expected_stock"]);
		assert_eq!(
			stock.is_some_and(|stock| stock >= 1),
			case["expected_positive_result"].as_bool().unwrap()
		);
	}
	Ok(())
}

#[test]
fn eviction_and_expiry_do_not_resurrect_older_stock() -> Result<()> {
	let f: Value = serde_json::from_str(include_str!("fixtures/market-reconciliation.json"))?;
	let mut clock = MarketClock::new(f["clock"].as_str().unwrap())?;
	let new = observation(&f, &f["cases"][1]["newer"])?;
	let (head, _) = MarketHead::reconcile(None, new.clone(), &clock)?;
	let mut head = head.unwrap();
	head.evict_payload();
	let (head, disposition) = MarketHead::reconcile(Some(head), new.clone(), &clock)?;
	assert_eq!(disposition, MarketDisposition::EvictedReplay);
	assert!(head.as_ref().unwrap().current(&clock)?.is_none());
	let (head, disposition) =
		MarketHead::reconcile(head, observation(&f, &f["cases"][1]["older"])?, &clock)?;
	assert_eq!(disposition, MarketDisposition::Older);
	assert!(head.as_ref().unwrap().current(&clock)?.is_none());
	clock.advance("2026-12-01T19:13:24Z")?;
	assert!(head.as_ref().unwrap().marker_can_expire(&clock)?);
	let (_, disposition) = MarketHead::reconcile(None, new, &clock)?;
	assert_eq!(disposition, MarketDisposition::Expired);
	clock.advance("2026-11-01T20:00:00Z")?;
	assert_eq!(clock.high_water, "2026-12-01T19:13:24.000000000Z");
	Ok(())
}

#[test]
fn unknown_time_stock_and_future_observations_remain_unknown() -> Result<()> {
	let f: Value = serde_json::from_str(include_str!("fixtures/market-reconciliation.json"))?;
	let clock = MarketClock::new(f["clock"].as_str().unwrap())?;
	let mut unknown = observation(&f, &f["cases"][0]["newer"])?;
	unknown.snapshot.observed_at = None;
	let (head, disposition) = MarketHead::reconcile(None, unknown, &clock)?;
	assert!(head.is_none());
	assert_eq!(disposition, MarketDisposition::UnknownTime);
	let mut future = observation(&f, &f["cases"][0]["newer"])?;
	future.snapshot.observed_at = Some("2026-11-02T00:00:00Z".into());
	let (_, disposition) = MarketHead::reconcile(None, future, &clock)?;
	assert_eq!(disposition, MarketDisposition::Future);
	let mut unknown_stock = observation(&f, &f["cases"][0]["newer"])?;
	unknown_stock
		.snapshot
		.value
		.commodities
		.get_mut("gold")
		.unwrap()
		.stock = None;
	let (head, _) = MarketHead::reconcile(None, unknown_stock, &clock)?;
	assert_eq!(
		head.unwrap()
			.current(&clock)?
			.unwrap()
			.snapshot
			.value
			.commodities["gold"]
			.stock,
		None
	);
	Ok(())
}

#[test]
fn newer_position_hides_inventory_until_an_observation_at_that_position() -> Result<()> {
	let f: Value = serde_json::from_str(include_str!("fixtures/market-reconciliation.json"))?;
	let clock = MarketClock::new(f["clock"].as_str().unwrap())?;
	let observed = observation(&f, &f["cases"][0]["newer"])?;
	let position = MarketPosition {
		key: observed.key,
		location: Fact {
			value: observed.location,
			observed_at: observed.snapshot.observed_at.clone(),
			support: observed.snapshot.support.clone(),
		},
	};
	let (head, _) = MarketHead::reconcile(None, observed, &clock)?;
	let head = head.unwrap();
	assert!(head.current_at_position(&clock, &position)?.is_some());
	let mut moved = position.clone();
	moved.location.value.address = SystemAddress::new(42);
	moved.location.observed_at = Some("2026-11-01T19:30:00Z".into());
	assert!(head.current_at_position(&clock, &moved)?.is_none());
	let mut same_system_newer = position;
	same_system_newer.location.observed_at = Some("2026-11-01T19:30:00Z".into());
	assert!(
		head.current_at_position(&clock, &same_system_newer)?
			.is_none()
	);
	Ok(())
}

#[test]
fn station_names_use_context_and_cannot_change_snapshot_or_evicted_marker() -> Result<()> {
	let f: Value = serde_json::from_str(include_str!("fixtures/market-reconciliation.json"))?;
	let clock = MarketClock::new(f["clock"].as_str().unwrap())?;
	let mut inputs = Vec::new();
	let mut contexts = Vec::new();
	for (source, name) in [
		("named", Some("Synthetic Port")),
		("unnamed", None),
		("renamed", Some("Another Label")),
	] {
		let mut row = f["cases"][0]["newer"].clone();
		row["source"] = json!(source);
		let observation = observation(&f, &row)?;
		let context = MarketContext {
			key: observation.key,
			name: name.map(|name| Fact {
				value: name.into(),
				observed_at: observation.snapshot.observed_at.clone(),
				support: observation.snapshot.support.clone(),
			}),
			station_type: None,
			carrier_docking_access: None,
			location: None,
		};
		contexts.push(context);
		inputs.push(observation);
	}
	let digest = inputs[0].payload_digest()?;
	for input in &inputs {
		assert_eq!(input.payload_digest()?, digest);
	}
	let mut wire = serde_json::to_value(&inputs[0])?;
	wire["station_name"] = json!("Synthetic Port");
	assert!(serde_json::from_value::<MarketObservation>(wire).is_err());
	let mut expected = None;
	for order in [
		[0, 1, 2],
		[0, 2, 1],
		[1, 0, 2],
		[1, 2, 0],
		[2, 0, 1],
		[2, 1, 0],
	] {
		let mut head = None;
		let mut context = contexts[order[0]].clone();
		for index in order {
			context.reconcile(&contexts[index])?;
			let (next, disposition) = MarketHead::reconcile(head, inputs[index].clone(), &clock)?;
			assert!(matches!(
				disposition,
				MarketDisposition::Applied | MarketDisposition::Equivalent
			));
			head = next;
		}
		assert_eq!(
			head.as_ref()
				.unwrap()
				.payload
				.as_ref()
				.unwrap()
				.snapshot
				.support
				.len(),
			3
		);
		let state = (head.clone(), context);
		if let Some(expected) = &expected {
			assert_eq!(&state, expected);
		} else {
			expected = Some(state);
		}
		let mut evicted = head.unwrap();
		evicted.evict_payload();
		for input in &inputs {
			let (next, disposition) =
				MarketHead::reconcile(Some(evicted.clone()), input.clone(), &clock)?;
			assert_eq!(disposition, MarketDisposition::EvictedReplay);
			assert_eq!(next.as_ref(), Some(&evicted));
		}
	}
	Ok(())
}
