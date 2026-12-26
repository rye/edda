//! Synthetic journals only.
use super::*;
use serde_json::json;

/// The event at position `n` gets sequence `n + 1` and minute `n + 1`. A null
/// stands for an unreadable line.
fn reduce(events: &[Value]) -> Profile {
	let mut profile = Profile::default();
	for (event, sequence) in events.iter().zip(1..) {
		if event.is_null() {
			profile.unreadable_line(sequence);
			continue;
		}
		let mut event = event.clone();
		event["timestamp"] = json!(format!("2026-01-01T00:{sequence:02}:00Z"));
		profile.apply(&event, sequence);
	}
	profile
}

fn load(name: &str, credits: u64) -> Value {
	json!({"event":"LoadGame","Commander":name,"FID":"F0000000","Credits":credits,"Loan":0,
		"GameMode":"Group","Group":"Synthetic Group"})
}

fn start() -> [Value; 3] {
	[
		json!({"event":"Commander","Name":"Synthetic","FID":"F0000000"}),
		load("Synthetic", 1_500),
		json!({"event":"Statistics","Bank_Account":{"Current_Wealth":9_000_000_000_u64,"Owned_Ship_Count":0},
			"Exploration":{"Time_Played":3600,"Greatest_Distance_From_Start":65222.472},
			"Trading":{"Average_Profit":12.5}}),
	]
}

fn total(profile: &Profile, section: &str, name: &str) -> Option<Total> {
	profile.statistics().unwrap().totals[section][name]
}

fn sequence(source: Option<&Source>) -> Option<u64> {
	source.map(|source| source.evidence.sequence)
}

#[test]
fn a_game_start_states_every_fact_with_its_time() {
	let profile = reduce(&start());
	assert_eq!(profile.name(), Some("Synthetic"));
	assert_eq!(
		profile.credits(),
		Some(Credits {
			balance: 1_500,
			loan: Some(0)
		})
	);
	assert_eq!(profile.game_mode(), Some("Group"));
	let source = profile.credits_source().unwrap();
	assert_eq!(source.event, "LoadGame");
	assert_eq!(
		source.evidence.observed_at.as_deref(),
		Some("2026-01-01T00:02:00Z")
	);
	// LoadGame states the name again.
	assert_eq!(sequence(profile.name_source()), Some(2));
	assert_eq!(sequence(profile.statistics_source()), Some(3));
	assert_eq!(
		total(&profile, "wealth", "current_wealth"),
		Some(Total::Whole(9_000_000_000))
	);
	// Zero is a stated amount. A total that is left out is unknown.
	assert_eq!(
		total(&profile, "wealth", "owned_ship_count"),
		Some(Total::Whole(0))
	);
	assert_eq!(total(&profile, "exobiology", "organic_data"), None);
	assert_eq!(
		total(&profile, "time", "played_seconds"),
		Some(Total::Whole(3600))
	);
	assert_eq!(
		total(&profile, "exploration", "greatest_distance_from_start_ly"),
		Some(Total::Decimal(65222.472))
	);
	assert!(!profile.name_may_be_outdated());
	assert!(!profile.credits_may_be_outdated());
	assert!(!profile.statistics_may_be_outdated());
	assert_eq!(profile.omissions(), Omissions::default());
}

#[test]
fn nothing_is_known_before_the_first_game_start() {
	let profile = reduce(&[]);
	assert_eq!(profile, Profile::default());
	assert_eq!(profile.name(), None);
	assert_eq!(profile.credits(), None);
	assert_eq!(profile.game_mode(), None);
	assert_eq!(profile.statistics(), None);
	assert!(profile.name_may_be_outdated());
	assert!(profile.credits_may_be_outdated());
	assert!(profile.statistics_may_be_outdated());
}

#[test]
fn neither_the_player_id_nor_the_group_name_is_kept() {
	let text = format!("{:?}", reduce(&start()));
	assert!(!text.contains("F0000000"), "{text}");
	assert!(!text.contains("Synthetic Group"), "{text}");
}

#[test]
fn later_income_does_not_change_the_credits() {
	let mut events = start().to_vec();
	events.push(json!({"event":"MarketSell","TotalSale":1_000}));
	events.push(json!({"event":"RedeemVoucher","Amount":500}));
	assert_eq!(reduce(&events), reduce(&start()));
}

#[test]
fn a_load_replaces_the_mode_and_the_loan_that_it_leaves_out() {
	let mut events = start().to_vec();
	events.push(json!({"event":"LoadGame","Commander":"Synthetic","Credits":7}));
	let profile = reduce(&events);
	assert_eq!(
		profile.credits(),
		Some(Credits {
			balance: 7,
			loan: None
		})
	);
	assert_eq!(profile.game_mode(), None);
	assert_eq!(sequence(profile.game_mode_source()), Some(4));
	// The totals are still those of the earlier start.
	assert_eq!(sequence(profile.statistics_source()), Some(3));
}

#[test]
fn malformed_events_change_nothing_and_are_flagged_until_the_next_statement() {
	let known = reduce(&start());
	for malformed in [
		json!({"event":"Commander"}),
		json!({"event":"Commander","Name":""}),
		json!({"event":"Commander","Name":"bad\nname"}),
		json!({"event":"LoadGame","Commander":"Synthetic"}),
		json!({"event":"LoadGame","Commander":"Synthetic","Credits":-1}),
		json!({"event":"LoadGame","Credits":1}),
		json!({"event":"Statistics"}),
		json!({"event":"Statistics","Bank_Account":[],"Trading":"none"}),
	] {
		let mut events = start().to_vec();
		events.push(malformed.clone());
		let profile = reduce(&events);
		assert_eq!(profile.name(), known.name(), "{malformed}");
		assert_eq!(profile.credits(), known.credits(), "{malformed}");
		assert_eq!(profile.statistics(), known.statistics(), "{malformed}");
		assert_eq!(profile.omissions().invalid_events, 1, "{malformed}");
		assert!(profile.name_may_be_outdated(), "{malformed}");
		assert!(profile.credits_may_be_outdated(), "{malformed}");
		assert!(profile.statistics_may_be_outdated(), "{malformed}");

		// Each statement settles its own facts.
		events.push(load("Synthetic", 2));
		let settled = reduce(&events);
		assert!(!settled.name_may_be_outdated());
		assert!(!settled.credits_may_be_outdated());
		assert!(settled.statistics_may_be_outdated());
	}
}

#[test]
fn an_unreadable_line_flags_everything() {
	let mut events = start().to_vec();
	events.push(Value::Null);
	events.push(json!({"no_event":true}));
	let profile = reduce(&events);
	assert_eq!(profile.omissions().unreadable_lines, 2);
	assert_eq!(profile.name(), Some("Synthetic"));
	assert!(profile.name_may_be_outdated());
	assert!(profile.credits_may_be_outdated());
	assert!(profile.statistics_may_be_outdated());
}

#[test]
fn an_unusable_optional_field_leaves_the_rest_of_the_load_good() {
	for (field, value, loan, mode) in [
		("GameMode", json!(""), Some(3), None),
		("GameMode", json!(3), Some(3), None),
		("Loan", json!("none"), None, Some("Open")),
		("Loan", json!(-1), None, Some("Open")),
	] {
		let mut event = json!({"event":"LoadGame","Commander":"Synthetic","Credits":9,"Loan":3,"GameMode":"Open"});
		event[field] = value;
		let mut events = start().to_vec();
		events.push(event.clone());
		let profile = reduce(&events);
		assert_eq!(
			profile.credits(),
			Some(Credits { balance: 9, loan }),
			"{event}"
		);
		assert_eq!(profile.game_mode(), mode, "{event}");
		assert_eq!(profile.unreadable_fields(), [field], "{event}");
		assert_eq!(profile.omissions().invalid_events, 0, "{event}");
		assert!(!profile.credits_may_be_outdated(), "{event}");
		events.push(load("Synthetic", 2));
		assert!(reduce(&events).unreadable_fields().is_empty(), "{event}");
	}
}

#[test]
fn an_amount_can_have_a_fraction_and_a_count_cannot() {
	let profile = reduce(&[json!({"event":"Statistics",
		"Bank_Account":{"Current_Wealth":7.0},
		"Combat":{"Bounty_Hunting_Profit":174_831.5,"Combat_Bond_Profits":0.25,"Combat_Bonds":2.5}})]);
	assert_eq!(
		total(&profile, "combat", "bounty_hunting_profit"),
		Some(Total::Decimal(174_831.5))
	);
	assert_eq!(
		total(&profile, "combat", "combat_bond_profits"),
		Some(Total::Decimal(0.25))
	);
	assert_eq!(
		total(&profile, "wealth", "current_wealth"),
		Some(Total::Whole(7))
	);
	assert_eq!(
		profile.statistics().unwrap().unreadable,
		["combat.combat_bonds"]
	);
}

#[test]
fn an_unusable_total_is_unknown_and_named() {
	let profile = reduce(&[json!({"event":"Statistics",
		"Bank_Account":{"Current_Wealth":-5,"Spent_On_Ships":10.0},
		"Exploration":{"Systems_Visited":1.5,"Total_Hyperspace_Distance":-1}})]);
	let statistics = profile.statistics().unwrap();
	assert_eq!(
		statistics.unreadable,
		[
			"wealth.current_wealth",
			"exploration.systems_visited",
			"exploration.hyperspace_distance_ly"
		]
	);
	assert_eq!(total(&profile, "wealth", "current_wealth"), None);
	assert_eq!(
		total(&profile, "wealth", "spent_on_ships"),
		Some(Total::Whole(10))
	);
	assert_eq!(profile.omissions().invalid_events, 0);
}

#[test]
fn another_commander_starts_with_nothing_known() {
	for kind in ["ClearSavedGame", "NewCommander"] {
		let mut events = start().to_vec();
		events.push(Value::Null);
		events.push(json!({"event":kind,"Name":"Synthetic","FID":"F0000000"}));
		assert_eq!(reduce(&events), Profile::default(), "{kind}");
	}
	// Another name without a reset: only the name is known.
	let mut events = start().to_vec();
	events.push(json!({"event":"Commander","Name":"Other"}));
	let other = reduce(&events);
	assert_eq!(other.name(), Some("Other"));
	assert_eq!(other.credits(), None);
	assert_eq!(other.game_mode(), None);
	assert_eq!(other.statistics(), None);
	assert!(other.credits_may_be_outdated());
	// The same name in other letters is the same commander.
	events[3]["Name"] = json!("SYNTHETIC");
	assert!(reduce(&events).statistics().is_some());
}

fn wealth(amount: u64) -> Value {
	json!({"event":"Statistics","Bank_Account":{"Current_Wealth":amount}})
}

fn whole(total: Total) -> u64 {
	match total {
		Total::Whole(total) => total,
		Total::Decimal(total) => panic!("{total}"),
	}
}

/// Credits, wealth and the sequences that gave them, the latest first.
fn starts(profile: &Profile) -> Vec<[Option<u64>; 4]> {
	profile
		.starts()
		.map(|start| {
			[
				start.credits,
				start.current_wealth.map(whole),
				sequence(start.credits_source.as_ref()),
				sequence(start.wealth_source.as_ref()),
			]
		})
		.collect()
}

#[test]
fn each_game_start_keeps_its_credits_and_wealth() {
	let profile = reduce(&[
		load("One", 5),
		wealth(50),
		load("One", 6),
		load("One", 0),
		wealth(70),
	]);
	assert_eq!(
		starts(&profile),
		[
			[Some(0), Some(70), Some(4), Some(5)],
			[Some(6), None, Some(3), None],
			[Some(5), Some(50), Some(1), Some(2)],
		]
	);
	assert!(!profile.may_miss_starts());
}

#[test]
fn wealth_after_a_lost_record_does_not_join_older_credits() {
	let profile = reduce(&[load("One", 5), Value::Null, wealth(70), wealth(80)]);
	assert_eq!(
		starts(&profile),
		[
			[None, Some(80), None, Some(4)],
			[None, Some(70), None, Some(3)],
			[Some(5), None, Some(1), None],
		]
	);
	assert!(profile.may_miss_starts());
}

#[test]
fn another_commander_has_another_history() {
	let profile = reduce(&[load("One", 5), wealth(50), load("Two", 6)]);
	assert_eq!(starts(&profile), [[Some(6), None, Some(3), None]]);
}

#[test]
fn the_history_is_bounded() {
	let mut profile = Profile::default();
	for sequence in 1..=MAX_STARTS as u64 + 1 {
		profile.apply(&load("One", sequence), sequence);
	}
	assert_eq!(profile.starts().len(), MAX_STARTS);
	assert_eq!(profile.starts().last().unwrap().credits, Some(2));
	assert_eq!(profile.omissions().starts_dropped, 1);
}

#[test]
fn career_counts_come_from_their_own_sections() {
	let profile = reduce(&[json!({"event":"Statistics",
		"Crime":{"Bounties_Received":2},
		"Passengers":{"Passengers_Missions_Delivered":3},
		"Search_And_Rescue":{"SearchRescue_Count":0},
		"Crafting":{"Recipes_Generated_Rank_5":4},
		"Material_Trader_Stats":{"Trades_Completed":5},
		"TG_ENCOUNTERS":{"TG_ENCOUNTER_KILLED":6}})]);
	for (section, name, expected) in [
		("crime", "bounties_received", Some(Total::Whole(2))),
		("passengers", "delivered", Some(Total::Whole(3))),
		("rescue", "count", Some(Total::Whole(0))),
		(
			"engineering",
			"recipes_generated_grade_5",
			Some(Total::Whole(4)),
		),
		(
			"material_trading",
			"trades_completed",
			Some(Total::Whole(5)),
		),
		("combat", "thargoids_killed", Some(Total::Whole(6))),
		("smuggling", "black_market_profits", None),
	] {
		assert_eq!(total(&profile, section, name), expected, "{section}.{name}");
	}
}

#[test]
fn a_fractional_wealth_stays_in_the_history() {
	let mut event = wealth(0);
	event["Bank_Account"]["Current_Wealth"] = json!(70.5);
	event["Crime"] = json!({"Total_Bounties":1.5,"Bounties_Received":1.5});
	let profile = reduce(&[load("One", 5), event]);
	let start = profile.starts().next().unwrap();
	assert_eq!(start.credits, Some(5));
	assert_eq!(start.current_wealth, Some(Total::Decimal(70.5)));
	assert_eq!(
		total(&profile, "crime", "total_bounties"),
		Some(Total::Decimal(1.5))
	);
	assert_eq!(
		profile.statistics().unwrap().unreadable,
		["crime.bounties_received"]
	);
}
