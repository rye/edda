//! Synthetic journals only.
use super::*;
use serde_json::json;

const RED: &str = "Synthetic Red";
const BLUE: &str = "Synthetic Blue";

/// The event at position `n` gets sequence `n + 1` and minute `n + 1`.
fn reduce_with(limits: Limits, events: &[Value]) -> Vouchers {
	let mut data = Vouchers::with_limits(limits);
	for (event, sequence) in events.iter().zip(1..) {
		apply(&mut data, event, sequence);
	}
	data
}

fn reduce(events: &[Value]) -> Vouchers {
	reduce_with(LIMITS, events)
}

/// A null event stands for a line that is not JSON.
fn apply(data: &mut Vouchers, event: &Value, sequence: u64) {
	if event.is_null() {
		return data.unreadable_line();
	}
	let mut event = event.clone();
	event["timestamp"] = json!(format!("2026-01-01T00:{sequence:02}:00Z"));
	data.apply(&event, sequence);
}

fn new_commander() -> Value {
	json!({"event":"NewCommander","Name":"Synthetic"})
}

fn bounty(rewards: &[(&str, u64)]) -> Value {
	let rows: Vec<_> = rewards
		.iter()
		.map(|(faction, reward)| json!({"Faction":faction,"Reward":reward}))
		.collect();
	let total: u64 = rewards.iter().map(|(_, reward)| reward).sum();
	json!({"event":"Bounty","Rewards":rows,"Target":"synthetic","VictimFaction":"Synthetic Victim","TotalReward":total})
}

fn bond(faction: &str, reward: u64) -> Value {
	json!({"event":"FactionKillBond","Reward":reward,"AwardingFaction":faction,"VictimFaction":"Synthetic Victim"})
}

fn redeem_bounties(factions: &[(&str, u64)]) -> Value {
	let rows: Vec<_> = factions
		.iter()
		.map(|(faction, amount)| json!({"Faction":faction,"Amount":amount}))
		.collect();
	let total: u64 = factions.iter().map(|(_, amount)| amount).sum();
	json!({"event":"RedeemVoucher","Type":"bounty","Amount":total,"Factions":rows})
}

fn redeem_bonds(faction: &str, amount: u64) -> Value {
	json!({"event":"RedeemVoucher","Type":"CombatBond","Amount":amount,"Faction":faction})
}

fn brokered(mut redemption: Value, percent: f64) -> Value {
	redemption["BrokerPercentage"] = json!(percent);
	redemption
}

fn in_ship() -> Value {
	json!({"event":"FSDJump","StarSystem":"Synthetic","SystemAddress":1})
}

fn on_foot() -> Value {
	json!({"event":"Disembark","SRV":false,"OnStation":true})
}

fn died() -> Value {
	json!({"event":"Died"})
}

fn resurrect(option: &str) -> Value {
	json!({"event":"Resurrect","Option":option,"Cost":0,"Bankrupt":false})
}

fn held(data: &Vouchers) -> Vec<(VoucherKind, &str, Option<u64>)> {
	data.held()
		.iter()
		.map(|row| (row.kind, row.faction, row.credits))
		.collect()
}

fn lost(data: &Vouchers) -> Vec<(VoucherKind, &str, Option<u64>, bool)> {
	data.lost()
		.iter()
		.map(|lost| {
			let row = &lost.row;
			(row.kind, row.faction, row.credits, lost.loss_is_certain)
		})
		.collect()
}

fn doubts(data: &Vouchers, kind: VoucherKind) -> Vec<Doubt> {
	data.totals(kind, false).doubts
}

fn credits(data: &Vouchers, kind: VoucherKind) -> Option<u64> {
	data.totals(kind, false).credits
}

use VoucherKind::{Bounty, CombatBond};

#[test]
fn awards_add_up_by_kind_and_faction() {
	let data = reduce(&[
		new_commander(),
		bounty(&[(RED, 1000), (BLUE, 200)]),
		bounty(&[(RED, 50)]),
		// A skimmer has one faction and no list.
		json!({"event":"Bounty","Faction":BLUE,"Reward":7,"Target":"Skimmer","VictimFaction":"Synthetic"}),
		bond(RED, 300),
		json!({"event":"CapShipBond","Reward":4000,"AwardingFaction":RED,"VictimFaction":"Synthetic"}),
	]);
	assert_eq!(
		held(&data),
		[
			(Bounty, RED, Some(1050)),
			(Bounty, BLUE, Some(207)),
			(CombatBond, RED, Some(4300)),
		]
	);
	let totals = data.totals(Bounty, false);
	assert_eq!(
		(totals.factions, totals.credits, totals.known_credits),
		(2, Some(1257), Some(1257))
	);
	assert_eq!(credits(&data, CombatBond), Some(4300));
	assert_eq!(totals.settled_by.unwrap().event, "NewCommander");
	assert_eq!(totals.doubts, []);
	let rows = data.held();
	assert_eq!(rows[0].first_award.sequence, 2);
	assert_eq!(rows[0].latest_award.sequence, 3);
	assert_eq!(rows[0].latest_redemption, None);
}

#[test]
fn a_redemption_removes_only_the_kind_and_factions_that_it_names() {
	let data = reduce(&[
		new_commander(),
		bounty(&[(RED, 1000), (BLUE, 200)]),
		bond(RED, 300),
		bond(BLUE, 40),
		redeem_bounties(&[(RED, 400)]),
		redeem_bonds(BLUE, 40),
		// Vouchers of other kinds.
		json!({"event":"RedeemVoucher","Type":"trade","Amount":300,"Faction":RED}),
		json!({"event":"RedeemVoucher","Type":"codex","Amount":300,"Faction":""}),
	]);
	assert_eq!(
		held(&data),
		[
			(Bounty, RED, Some(600)),
			(Bounty, BLUE, Some(200)),
			(CombatBond, RED, Some(300)),
		]
	);
	assert_eq!(data.held()[0].latest_redemption.unwrap().sequence, 5);
	assert_eq!(doubts(&data, Bounty), []);
	assert_eq!(doubts(&data, CombatBond), []);
	assert_eq!(data.omissions(), Omissions::default());
}

#[test]
fn redeeming_everything_leaves_a_known_zero_only_from_a_known_start() {
	let events = [bounty(&[(RED, 10)]), redeem_bounties(&[(RED, 10)])];
	let unknown = reduce(&events);
	assert_eq!(held(&unknown), []);
	assert_eq!(credits(&unknown, Bounty), None);
	assert_eq!(doubts(&unknown, Bounty), [Doubt::StartUnknown]);

	let mut from_start = vec![new_commander()];
	from_start.extend(events);
	let known = reduce(&from_start);
	assert_eq!(credits(&known, Bounty), Some(0));
	assert_eq!(credits(&known, CombatBond), Some(0));
	// Unread records can hold an award.
	let pending = known.totals(Bounty, true);
	assert_eq!((pending.credits, pending.known_credits), (None, None));
}

#[test]
fn a_broker_keeps_a_cut_of_what_the_vouchers_were_worth() {
	for (redemption, left) in [
		// The amounts by faction add up to what was received.
		(
			brokered(redeem_bounties(&[(RED, 750), (BLUE, 150)]), 25.0),
			vec![],
		),
		// They add up to what the vouchers were worth.
		(
			{
				let mut event = brokered(redeem_bounties(&[(RED, 1000), (BLUE, 200)]), 25.0);
				event["Amount"] = json!(900);
				event
			},
			vec![],
		),
		(
			brokered(redeem_bounties(&[(RED, 300)]), 25.0),
			vec![(Bounty, RED, Some(600)), (Bounty, BLUE, Some(200))],
		),
		(
			brokered(redeem_bounties(&[(RED, 1000)]), 0.0),
			vec![(Bounty, BLUE, Some(200))],
		),
	] {
		let data = reduce(&[
			new_commander(),
			bounty(&[(RED, 1000), (BLUE, 200)]),
			redemption.clone(),
		]);
		assert_eq!(held(&data), left, "{redemption}");
		assert_eq!(doubts(&data, Bounty), [], "{redemption}");
	}
	let bonds = reduce(&[
		new_commander(),
		bond(RED, 1000),
		brokered(redeem_bonds(RED, 750), 25.0),
	]);
	assert_eq!(credits(&bonds, CombatBond), Some(0));
}

#[test]
fn a_brokers_rounding_leaves_no_stray_credits() {
	for worth in 990_u64..1010 {
		for paid in [worth * 3 / 4, (worth * 3).div_ceil(4)] {
			let data = reduce(&[
				new_commander(),
				bond(RED, worth),
				brokered(redeem_bonds(RED, paid), 25.0),
			]);
			assert_eq!(credits(&data, CombatBond), Some(0), "{worth} for {paid}");
			assert_eq!(doubts(&data, CombatBond), [], "{worth} for {paid}");
		}
	}
	// What is left after one is an estimate, and can be redeemed exactly.
	let mut events = vec![
		new_commander(),
		bond(RED, 1001),
		brokered(redeem_bonds(RED, 376), 25.0),
	];
	let data = reduce(&events);
	assert!(data.held()[0].credits_are_estimated);
	assert!(data.totals(CombatBond, false).credits_are_estimated);
	assert_eq!(credits(&data, CombatBond), Some(500));
	events.push(redeem_bonds(RED, 501));
	let data = reduce(&events);
	assert_eq!(credits(&data, CombatBond), Some(0));
	assert_eq!(doubts(&data, CombatBond), []);
}

#[test]
fn a_redemption_larger_than_what_is_known_leaves_no_certain_zero() {
	for events in [
		vec![
			new_commander(),
			bounty(&[(RED, 100)]),
			redeem_bounties(&[(RED, 150)]),
		],
		vec![new_commander(), redeem_bounties(&[(RED, 150)])],
	] {
		let data = reduce(&events);
		assert_eq!(held(&data), []);
		assert_eq!(credits(&data, Bounty), None);
		assert_eq!(doubts(&data, Bounty), [Doubt::RedeemedMoreThanKnown]);
		assert_eq!(doubts(&data, CombatBond), []);
	}
}

#[test]
fn a_redemption_without_a_faction_stays_apart_from_the_rows() {
	let data = reduce(&[
		new_commander(),
		bounty(&[(RED, 1000), (BLUE, 200)]),
		brokered(redeem_bounties(&[("", 750)]), 25.0),
		brokered(redeem_bounties(&[("", 150)]), 25.0),
	]);
	assert_eq!(credits(&data, Bounty), Some(1200));
	let totals = data.totals(Bounty, false);
	assert_eq!(totals.doubts, [Doubt::RedeemedWithoutFaction]);
	assert_eq!(
		totals.redeemed_without_faction,
		Some(Unnamed {
			redemptions: 2,
			credits: Some(1200)
		})
	);
	assert_eq!(credits(&data, CombatBond), Some(0));
}

#[test]
fn unknown_amounts_are_null_and_never_zero() {
	let mut unread = bounty(&[(RED, 100), (BLUE, 5)]);
	unread["Rewards"][0]["Reward"] = json!("100");
	let data = reduce(&[new_commander(), unread, bounty(&[(RED, 30)])]);
	let rows = data.held();
	// The part that is known is stated beside it.
	assert_eq!((rows[0].credits, rows[0].known_credits), (None, Some(30)));
	let totals = data.totals(Bounty, false);
	assert_eq!((totals.credits, totals.known_credits), (None, Some(35)));
	assert_eq!(totals.factions_with_unknown_credits, 1);
	assert_eq!(totals.doubts, [Doubt::MalformedEvent]);

	// The unknown part can cover what a redemption takes beyond the known one.
	let mut data = data;
	apply(&mut data, &redeem_bounties(&[(RED, 90)]), 4);
	let red = |data: &Vouchers| {
		data.held()
			.iter()
			.find(|row| row.faction == RED)
			.map(|row| (row.credits, row.known_credits))
	};
	assert_eq!(red(&data), Some((None, None)));
	assert_eq!(doubts(&data, Bounty), [Doubt::MalformedEvent]);
}

#[test]
fn a_redemption_that_contradicts_itself_leaves_the_rest_unknown() {
	let mut disagreeing = redeem_bounties(&[(RED, 100), (BLUE, 100)]);
	disagreeing["Amount"] = json!(150);
	let mut without_total = brokered(redeem_bounties(&[(RED, 75)]), 25.0);
	without_total.as_object_mut().unwrap().remove("Amount");
	let mut negative = redeem_bounties(&[(RED, 75)]);
	negative["Factions"][0]["Amount"] = json!(-75);
	for event in [
		disagreeing,
		without_total,
		negative,
		brokered(redeem_bounties(&[(RED, 75)]), 100.0),
		brokered(redeem_bounties(&[(RED, 75)]), -1.0),
	] {
		let data = reduce(&[new_commander(), bounty(&[(RED, 1000)]), event.clone()]);
		assert_eq!(held(&data), [(Bounty, RED, None)], "{event}");
		assert_eq!(credits(&data, Bounty), None, "{event}");
		assert!(
			doubts(&data, Bounty).contains(&Doubt::MalformedEvent),
			"{event}"
		);
	}
	// The manual's own example has no total. Nothing contradicts its amounts.
	let mut example = redeem_bounties(&[(RED, 400)]);
	example.as_object_mut().unwrap().remove("Amount");
	let data = reduce(&[new_commander(), bounty(&[(RED, 1000)]), example]);
	assert_eq!(held(&data), [(Bounty, RED, Some(600))]);
	assert_eq!(doubts(&data, Bounty), []);
}

#[test]
fn malformed_events_raise_doubt_and_nothing_else() {
	let mut total = bounty(&[(RED, 10), (BLUE, 20)]);
	total["TotalReward"] = json!(31);
	let data = reduce(&[new_commander(), total]);
	assert_eq!(
		held(&data),
		[(Bounty, BLUE, None), (Bounty, RED, None)],
		"the factions are known and the amounts are not"
	);
	for (event, bounties, bonds) in [
		(json!({"event":"Bounty"}), true, false),
		(json!({"event":"Bounty","TotalReward":12}), true, false),
		(json!({"event":"Bounty","Rewards":"synthetic"}), true, false),
		(
			json!({"event":"Bounty","Rewards":[],"TotalReward":12}),
			true,
			false,
		),
		(bounty(&[("", 5)]), true, false),
		(bounty(&[(&"x".repeat(257), 5)]), true, false),
		(json!({"event":"FactionKillBond","Reward":5}), false, true),
		(json!({"event":"RedeemVoucher","Amount":5}), true, true),
		(
			json!({"event":"RedeemVoucher","Type":"bounty","Factions":1,"Amount":5}),
			true,
			false,
		),
		(json!({"timestamp":"2026-01-01T00:00:00Z"}), true, true),
		(Value::Null, true, true),
	] {
		let data = reduce(&[new_commander(), event.clone()]);
		assert_eq!(held(&data), [], "{event}");
		for (kind, doubted) in [(Bounty, bounties), (CombatBond, bonds)] {
			assert_eq!(!doubts(&data, kind).is_empty(), doubted, "{event}");
			assert_eq!(credits(&data, kind).is_none(), doubted, "{event}");
		}
	}
	// A kill that pays nothing is no voucher.
	let nothing = reduce(&[new_commander(), bounty(&[]), bounty(&[(RED, 0)])]);
	assert_eq!(held(&nothing), []);
	assert_eq!(credits(&nothing, Bounty), Some(0));
}

#[test]
fn losing_the_ship_costs_bounties_and_maybe_bonds() {
	let data = reduce(&[
		new_commander(),
		in_ship(),
		bounty(&[(RED, 100)]),
		bond(RED, 30),
		died(),
		resurrect("rebuy"),
	]);
	assert_eq!(held(&data), []);
	assert_eq!(
		lost(&data),
		[
			(Bounty, RED, Some(100), true),
			(CombatBond, RED, Some(30), false),
		]
	);
	let death = data.last_death().unwrap();
	assert_eq!(
		(death.vehicle, death.rule),
		(Vehicle::Ship, DeathRule::BountiesLost)
	);
	let totals = data.totals(Bounty, false);
	assert_eq!((totals.credits, totals.doubts), (Some(0), vec![]));
	assert_eq!(totals.settled_by.unwrap().evidence, death.evidence);
	assert_eq!(credits(&data, CombatBond), None);
	assert_eq!(doubts(&data, CombatBond), [Doubt::UncertainDeath]);
}

#[test]
fn a_death_elsewhere_or_a_way_back_with_the_ship_is_uncertain() {
	let base = |place: Value| vec![new_commander(), place, bounty(&[(RED, 100)]), died()];
	let srv = json!({"event":"LaunchSRV","PlayerControlled":true});
	for (events, certain) in [
		(base(on_foot()), false),
		(base(srv), false),
		(base(json!({"event":"Synthetic"})), false),
		([base(on_foot()), vec![resurrect("rebuy")]].concat(), false),
		(
			[base(in_ship()), vec![resurrect("recover")]].concat(),
			false,
		),
		([base(in_ship()), vec![resurrect("")]].concat(), false),
		(base(in_ship()), true),
		// Only the way back says that the ship was lost.
		(
			[base(json!({"event":"Synthetic"})), vec![resurrect("free")]].concat(),
			true,
		),
		// Another event came between, so this is another death's way back.
		(
			[
				base(json!({"event":"Synthetic"})),
				vec![in_ship(), resurrect("free")],
			]
			.concat(),
			false,
		),
	] {
		let data = reduce(&events);
		assert_eq!(
			lost(&data),
			[(Bounty, RED, Some(100), certain)],
			"{events:?}"
		);
		assert_eq!(credits(&data, Bounty), certain.then_some(0), "{events:?}");
		assert_eq!(
			doubts(&data, Bounty).contains(&Doubt::UncertainDeath),
			!certain,
			"{events:?}"
		);
	}
}

#[test]
fn a_death_without_vouchers_leaves_nothing_unclear() {
	let data = reduce(&[new_commander(), on_foot(), died()]);
	assert_eq!(lost(&data), []);
	assert_eq!(data.last_death().unwrap().vehicle, Vehicle::OnFoot);
	assert_eq!(credits(&data, Bounty), Some(0));
	assert_eq!(credits(&data, CombatBond), Some(0));
}

#[test]
fn a_loss_is_not_certain_when_the_voucher_may_have_been_redeemed_before() {
	for doubtful in [
		Value::Null,
		brokered(redeem_bounties(&[("", 75)]), 25.0),
		json!({"event":"RedeemVoucher","Amount":5}),
	] {
		let data = reduce(&[
			new_commander(),
			in_ship(),
			bounty(&[(RED, 100)]),
			doubtful.clone(),
			died(),
		]);
		assert_eq!(lost(&data), [(Bounty, RED, Some(100), false)], "{doubtful}");
		// Either way, no bounty is held any more.
		assert_eq!(credits(&data, Bounty), Some(0), "{doubtful}");
	}
}

#[test]
fn a_line_missed_around_a_death_stays_in_doubt() {
	for (place, option) in [
		(in_ship(), "rebuy"),
		(in_ship(), "recover"),
		(json!({"event":"Synthetic"}), "free"),
	] {
		let data = reduce(&[
			new_commander(),
			place.clone(),
			bounty(&[(RED, 100)]),
			died(),
			Value::Null,
			resurrect(option),
		]);
		assert!(
			doubts(&data, Bounty).contains(&Doubt::UnreadableLine),
			"{place} {option}"
		);
		assert_eq!(credits(&data, Bounty), None, "{place} {option}");
	}
}

#[test]
fn a_later_redemption_questions_an_uncertain_loss() {
	let mut events = vec![
		new_commander(),
		on_foot(),
		bounty(&[(RED, 100), (BLUE, 50)]),
		bond(RED, 30),
		died(),
		resurrect("recover"),
		redeem_bounties(&[(RED, 100)]),
	];
	let data = reduce(&events);
	let questioned: Vec<_> = data
		.lost()
		.iter()
		.map(|lost| {
			(
				lost.row.kind,
				lost.row.faction.to_owned(),
				lost.redeemed_later.map(|e| e.sequence),
			)
		})
		.collect();
	assert_eq!(
		questioned,
		[
			(Bounty, BLUE.to_owned(), None),
			(Bounty, RED.to_owned(), Some(7)),
			(CombatBond, RED.to_owned(), None),
		]
	);
	// The next lost ship settles bounties, so nothing after it is about them.
	events.extend([in_ship(), died(), redeem_bounties(&[(BLUE, 50)])]);
	let data = reduce(&events);
	assert_eq!(data.lost()[0].redeemed_later, None);
}

#[test]
fn a_lost_ship_settles_bounties_and_a_new_commander_settles_all() {
	let mut events = vec![
		bounty(&[(RED, 100)]),
		Value::Null,
		in_ship(),
		died(),
		resurrect("rebuy"),
	];
	let data = reduce(&events);
	assert_eq!(doubts(&data, Bounty), []);
	assert_eq!(credits(&data, Bounty), Some(0));
	assert_eq!(
		doubts(&data, CombatBond),
		[Doubt::StartUnknown, Doubt::UnreadableLine]
	);
	for kind in ["NewCommander", "ClearSavedGame"] {
		events.push(bond(RED, 9));
		events.push(json!({"event":kind,"Name":"Synthetic"}));
		let data = reduce(&events);
		assert_eq!((held(&data), lost(&data)), (vec![], vec![]), "{kind}");
		assert_eq!(data.last_death(), None);
		assert_eq!(data.omissions(), Omissions::default());
		for voucher in VoucherKind::ALL {
			let totals = data.totals(voucher, false);
			assert_eq!((totals.credits, totals.doubts), (Some(0), vec![]));
			assert_eq!(totals.settled_by.unwrap().event, kind);
		}
	}
}

#[test]
fn another_commander_has_other_vouchers() {
	let start = |name: &str| json!({"event":"LoadGame","Commander":name});
	let same = reduce(&[start("One"), bond(RED, 9), start("ONE")]);
	assert_eq!(held(&same), [(CombatBond, RED, Some(9))]);
	let other = reduce(&[
		start("One"),
		new_commander(),
		bond(RED, 9),
		start("Two"),
		start("Three"),
	]);
	assert_eq!(held(&other), []);
	assert_eq!(credits(&other, CombatBond), None);
	assert_eq!(doubts(&other, CombatBond), [Doubt::StartUnknown]);
}

#[test]
fn the_bounds_drop_awards_and_old_deaths_and_say_so() {
	let limits = Limits {
		held: 2,
		losses: 2,
		lost: 3,
	};
	let mut events = vec![
		new_commander(),
		bounty(&[(RED, 1), (BLUE, 2), ("Synthetic Green", 4)]),
		// A faction that is listed still counts.
		bounty(&[(RED, 10)]),
	];
	let data = reduce_with(limits, &events);
	assert_eq!(
		held(&data),
		[(Bounty, RED, Some(11)), (Bounty, BLUE, Some(2))]
	);
	assert_eq!(data.omissions().awards, 1);
	assert_eq!(doubts(&data, Bounty), [Doubt::LimitReached]);
	for faction in [RED, BLUE] {
		events.extend([died(), bond(faction, 5)]);
	}
	events.push(died());
	let data = reduce_with(limits, &events);
	assert_eq!(data.omissions().older_losses, 1);
	assert_eq!(
		lost(&data),
		[
			(CombatBond, BLUE, Some(5), false),
			(CombatBond, RED, Some(5), false),
		]
	);
	// The dropped death stays a doubt.
	assert!(doubts(&data, Bounty).contains(&Doubt::UncertainDeath));
}

#[test]
fn sums_that_do_not_fit_are_unknown() {
	let data = reduce(&[
		new_commander(),
		bond(RED, u64::MAX),
		bond(RED, 1),
		bond(BLUE, u64::MAX),
	]);
	assert_eq!(
		held(&data),
		[(CombatBond, BLUE, Some(u64::MAX)), (CombatBond, RED, None)]
	);
	let totals = data.totals(CombatBond, false);
	assert_eq!((totals.credits, totals.known_credits), (None, None));
	// Undoing a cut from such an amount doesn't fit either.
	let data = reduce(&[
		new_commander(),
		bond(RED, 5),
		brokered(redeem_bonds(RED, u64::MAX), 25.0),
	]);
	assert_eq!(held(&data), [(CombatBond, RED, None)]);
}
