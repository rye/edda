//! Synthetic journals only.
use super::*;
use DebtKind::{Bounty, Fine};
use serde_json::json;

const RED: &str = "Synthetic Red";
const BLUE: &str = "Synthetic Blue";
const POWER: &str = "Synthetic Power";

/// The event at position `n` gets sequence `n + 1` and minute `n + 1`.
fn reduce_with(limits: Limits, events: &[Value]) -> CrimeDebts {
	let mut data = CrimeDebts::with_limits(limits);
	for (event, sequence) in events.iter().zip(1..) {
		apply(&mut data, event, sequence);
	}
	data
}

fn reduce(events: &[Value]) -> CrimeDebts {
	reduce_with(LIMITS, events)
}

/// A null event stands for a line that is not JSON.
fn apply(data: &mut CrimeDebts, event: &Value, sequence: u64) {
	if event.is_null() {
		return data.unreadable_line();
	}
	let mut event = event.clone();
	event["timestamp"] = json!(format!("2026-01-01T00:{sequence:02}:00Z"));
	data.apply(&event, sequence);
}

/// The events after a new commander, who owes nothing.
fn from_start(events: &[Value]) -> CrimeDebts {
	reduce(&[&[new_commander()], events].concat())
}

fn new_commander() -> Value {
	json!({"event":"NewCommander","Name":"Synthetic"})
}

/// The shape from before game update 4.5.
fn crime(kind: DebtKind, faction: &str, credits: u64) -> Value {
	json!({"event":"CommitCrime","CrimeType":"assault","Faction":faction,"Victim":"Synthetic Victim",
		field(kind):credits})
}

fn field(kind: DebtKind) -> &'static str {
	match kind {
		Bounty => "Bounty",
		Fine => "Fine",
	}
}

fn faction(name: &str, fields: &Value) -> Value {
	let mut row = json!({"Type":"Faction","Name":name,"FactionID":u64::MAX});
	for (key, value) in fields.as_object().unwrap() {
		row[key] = value.clone();
	}
	row
}

fn with_jurisdictions(kind: &str, rows: &[Value]) -> Value {
	json!({"event":kind,"CrimeType":"murder","WasGlobalPayoff":0,"MaxTierPaidOff":2,"Jurisdictions":rows})
}

/// The shape since game update 4.5.
fn unconfirmed(name: &str, credits: u64) -> Value {
	let fields = json!({"Bounty":credits,"Confirmed":false,"Hostile":true});
	with_jurisdictions("CommitCrime", &[faction(name, &fields)])
}

fn confirm(name: &str, bounty: u64) -> Value {
	let fields = json!({"ConfirmedBounty":bounty,"ConfirmedFine":0});
	with_jurisdictions("CrimeConfirm", &[faction(name, &fields)])
}

fn payoff(name: &str, bounty: u64, fine: u64) -> Value {
	let fields = json!({"CrimeTier":2,"Bounty":bounty,"Fine":fine});
	with_jurisdictions("CrimeBountyPayoff", &[faction(name, &fields)])
}

fn pay(kind: DebtKind, faction: &str, amount: u64) -> Value {
	json!({"event":event_of(kind),"Amount":amount,"AllFines":false,"Faction":faction,"ShipID":1})
}

fn pay_all(kind: DebtKind, amount: u64) -> Value {
	json!({"event":event_of(kind),"Amount":amount,"AllFines":true,"ShipID":1})
}

fn event_of(kind: DebtKind) -> &'static str {
	match kind {
		Bounty => "PayBounties",
		Fine => "PayFines",
	}
}

fn brokered(mut payment: Value, percent: f64) -> Value {
	payment["BrokerPercentage"] = json!(percent);
	payment
}

fn died() -> Value {
	json!({"event":"Died","KillerName":"Synthetic"})
}

fn resurrect(option: &str) -> Value {
	json!({"event":"Resurrect","Option":option,"Cost":100,"Bankrupt":false})
}

/// Confirmed debts.
fn owed(data: &CrimeDebts) -> Vec<(DebtKind, &str, Option<u64>)> {
	rows(data, true)
}

fn rows(data: &CrimeDebts, confirmed: bool) -> Vec<(DebtKind, &str, Option<u64>)> {
	data.debts()
		.iter()
		.filter(|row| row.confirmed == confirmed)
		.map(|row| (row.kind, row.name, row.credits))
		.collect()
}

fn doubts(data: &CrimeDebts, kind: DebtKind) -> Vec<Doubt> {
	data.totals(kind, false).doubts
}

fn standing(data: &CrimeDebts, kind: DebtKind) -> Standing {
	data.totals(kind, false).standing
}

#[test]
fn crimes_add_up_by_kind_and_faction_and_keep_their_crime_and_time() {
	let mut both = crime(Bounty, RED, 1000);
	both["Fine"] = json!(50);
	let data = from_start(&[
		both,
		crime(Bounty, RED, 200),
		crime(Fine, BLUE, 100),
		// Vouchers earned are no debt, and somebody else's crime isn't either.
		json!({"event":"Bounty","TotalReward":9,"Rewards":[{"Faction":RED,"Reward":9}]}),
		json!({"event":"RedeemVoucher","Type":"bounty","Amount":9,"Factions":[{"Faction":RED,"Amount":9}]}),
		json!({"event":"CrimeVictim","Offender":"Synthetic","CrimeType":"assault","Bounty":7}),
	]);
	assert_eq!(
		owed(&data),
		[
			(Bounty, RED, Some(1200)),
			(Fine, BLUE, Some(100)),
			(Fine, RED, Some(50)),
		]
	);
	let bounties = data.totals(Bounty, false);
	assert_eq!(
		(
			bounties.standing,
			bounties.jurisdictions,
			bounties.credits,
			bounties.known_credits
		),
		(Standing::Owes, 1, Some(1200), Some(1200))
	);
	assert_eq!(bounties.doubts, []);
	assert_eq!(bounties.settled_by.unwrap().event, "NewCommander");
	assert_eq!(data.totals(Fine, false).credits, Some(150));
	let crimes: Vec<_> = data
		.crimes()
		.iter()
		.map(|row| {
			assert!(row.confirmed && !row.may_be_paid);
			let time = row.committed.observed_at.as_deref().unwrap();
			(row.kind, row.name, row.crime.unwrap(), row.credits, time)
		})
		.collect();
	assert_eq!(
		crimes,
		[
			(Fine, BLUE, "assault", Some(100), "2026-01-01T00:04:00Z"),
			(Bounty, RED, "assault", Some(200), "2026-01-01T00:03:00Z"),
			(Bounty, RED, "assault", Some(1000), "2026-01-01T00:02:00Z"),
			(Fine, RED, "assault", Some(50), "2026-01-01T00:02:00Z"),
		]
	);
	let red = &data.debts()[0];
	assert_eq!((red.crimes, red.latest_crime.unwrap().sequence), (2, 3));
}

#[test]
fn paying_one_faction_leaves_the_others_and_the_other_kind() {
	let data = from_start(&[
		crime(Bounty, RED, 1000),
		crime(Fine, RED, 300),
		crime(Fine, RED, 100),
		crime(Fine, BLUE, 100),
		pay(Fine, RED, 400),
	]);
	assert_eq!(
		owed(&data),
		[(Bounty, RED, Some(1000)), (Fine, BLUE, Some(100))]
	);
	assert_eq!(doubts(&data, Fine), []);
	let data = from_start(&[
		crime(Bounty, RED, 1000),
		crime(Fine, RED, 300),
		pay(Bounty, RED, 1000),
	]);
	assert_eq!(owed(&data), [(Fine, RED, Some(300))]);
	assert_eq!(standing(&data, Bounty), Standing::Clean);
}

#[test]
fn paying_all_removes_every_debt_of_that_kind() {
	let crimes = [
		crime(Fine, RED, 300),
		crime(Fine, BLUE, 100),
		crime(Bounty, RED, 1000),
	];
	for payment in [
		pay_all(Fine, 400),
		brokered(pay_all(Fine, 500), 25.0),
		brokered(pay_all(Fine, 400), 0.0),
	] {
		let data = from_start(&[&crimes[..], std::slice::from_ref(&payment)].concat());
		assert_eq!(owed(&data), [(Bounty, RED, Some(1000))], "{payment}");
		assert_eq!(standing(&data, Fine), Standing::Clean, "{payment}");
		assert_eq!(data.totals(Fine, false).credits, Some(0), "{payment}");
	}
	// Before update 4.5 debts belonged to a ship. This doesn't say which are left.
	let data = from_start(&[&crimes[..], &[pay_all(Fine, 100)]].concat());
	let totals = data.totals(Fine, false);
	assert_eq!(totals.credits, Some(400));
	assert_eq!(totals.doubts, [Doubt::UnmatchedPayment]);
	assert_eq!(
		totals.unmatched_payments,
		Some(Unmatched {
			payments: 1,
			credits: Some(100)
		})
	);
	assert_eq!(doubts(&data, Bounty), []);
	// It says that all is paid, but it proves that a fine is missing.
	let data = from_start(&[&crimes[..], &[pay_all(Fine, 900)]].concat());
	assert_eq!(doubts(&data, Fine), [Doubt::MoreThanKnown]);
	assert_eq!(standing(&data, Fine), Standing::NoKnownDebt);
}

#[test]
fn a_brokers_percentage_pays_no_debt() {
	let data = from_start(&[
		crime(Bounty, RED, 1000),
		brokered(pay(Bounty, RED, 500), 25.0),
	]);
	let row = &data.debts()[0];
	assert_eq!((row.credits, row.credits_are_estimated), (Some(600), true));
	assert_eq!(row.latest_payment.unwrap().sequence, 3);
	assert_eq!(doubts(&data, Bounty), [Doubt::LessThanKnown]);
	// Whatever way it rounds, nothing is left of a debt paid in full.
	for debt in 990_u64..1010 {
		for paid in [debt * 5 / 4, (debt * 5).div_ceil(4)] {
			let data = from_start(&[crime(Fine, RED, debt), brokered(pay(Fine, RED, paid), 25.0)]);
			assert_eq!(standing(&data, Fine), Standing::Clean, "{debt} for {paid}");
		}
	}
	// The fee alone never looks like a larger debt.
	let data = from_start(&[crime(Fine, RED, 1000), brokered(pay(Fine, RED, 1250), 25.0)]);
	assert_eq!(doubts(&data, Fine), []);
}

#[test]
fn a_payment_for_an_unknown_debt_shows_that_a_crime_is_missing() {
	for events in [
		vec![pay(Fine, RED, 100)],
		vec![crime(Fine, RED, 40), pay(Fine, RED, 100)],
		vec![crime(Fine, BLUE, 40), pay_all(Fine, 100)],
		vec![payoff(RED, 0, 100)],
	] {
		let data = from_start(&events);
		assert_eq!(owed(&data), []);
		assert_eq!(doubts(&data, Fine), [Doubt::MoreThanKnown]);
		let totals = data.totals(Fine, false);
		assert_eq!(
			(totals.standing, totals.credits),
			(Standing::NoKnownDebt, None)
		);
		assert_eq!(standing(&data, Bounty), Standing::Clean);
	}
}

#[test]
fn a_payment_without_a_faction_stays_apart_from_the_rows() {
	let mut nameless = pay(Fine, "", 100);
	let data = from_start(&[crime(Fine, RED, 500), nameless.clone()]);
	assert_eq!(owed(&data), [(Fine, RED, Some(500))]);
	assert_eq!(doubts(&data, Fine), [Doubt::UnmatchedPayment]);
	nameless["Amount"] = json!("100");
	let data = from_start(&[crime(Fine, RED, 500), pay(Fine, "", 100), nameless]);
	assert_eq!(
		data.totals(Fine, false).unmatched_payments,
		Some(Unmatched {
			payments: 2,
			credits: None
		})
	);
}

#[test]
fn a_payoff_pays_only_the_jurisdictions_that_it_lists() {
	let crimes = [
		crime(Bounty, RED, 3000),
		crime(Fine, RED, 20),
		crime(Bounty, BLUE, 500),
	];
	let mut global = payoff(RED, 3000, 20);
	global["WasGlobalPayoff"] = json!(1);
	for event in [payoff(RED, 3000, 20), global] {
		// Even a global one leaves the crime tiers that the contact can't clear.
		let data = from_start(&[&crimes[..], &[event]].concat());
		assert_eq!(owed(&data), [(Bounty, BLUE, Some(500))]);
		assert_eq!(doubts(&data, Bounty), []);
		assert_eq!(standing(&data, Fine), Standing::Clean);
	}
	let mut nobody = payoff(RED, 0, 0);
	nobody["Jurisdictions"] = json!([]);
	let data = from_start(&[&crimes[..], &[nobody]].concat());
	assert_eq!(owed(&data).len(), 3);
	assert_eq!(doubts(&data, Bounty), [Doubt::UnmatchedPayment]);
	assert_eq!(doubts(&data, Fine), [Doubt::UnmatchedPayment]);
}

#[test]
fn a_power_and_a_faction_of_one_name_are_owed_apart() {
	let power = json!({"Type":"Power","Name":RED,"PowerID":200,"Bounty":5,"Confirmed":true,"Hostile":false});
	let mut named = faction(RED, &json!({"Bounty":20,"Fine":0,"Confirmed":true}));
	named["Name_Localised"] = json!("Synthetic Display");
	let data = from_start(&[with_jurisdictions("CommitCrime", &[named, power.clone()])]);
	let found: Vec<_> = data
		.debts()
		.iter()
		.map(|row| (row.jurisdiction, row.id, row.display_name, row.credits))
		.collect();
	assert_eq!(
		found,
		[
			(
				JurisdictionKind::Faction,
				Some(u64::MAX),
				Some("Synthetic Display"),
				Some(20)
			),
			(JurisdictionKind::Power, Some(200), None, Some(5)),
		]
	);
	let mut paid = power;
	paid["Fine"] = json!(0);
	let mut data = data;
	apply(
		&mut data,
		&with_jurisdictions("CrimeBountyPayoff", &[paid]),
		3,
	);
	assert_eq!(owed(&data), [(Bounty, RED, Some(20))]);
}

#[test]
fn an_unconfirmed_crime_is_no_debt_on_the_record_until_it_is_confirmed() {
	let crimes = [unconfirmed(RED, 3000), unconfirmed(RED, 500)];
	let data = from_start(&crimes);
	assert_eq!(owed(&data), []);
	assert_eq!(rows(&data, false), [(Bounty, RED, Some(3500))]);
	let totals = data.totals(Bounty, false);
	assert_eq!((totals.standing, totals.credits), (Standing::MayOwe, None));
	assert_eq!(totals.unconfirmed.unwrap().credits, Some(3500));
	assert_eq!(totals.doubts, [Doubt::UnconfirmedCrime]);

	let data = from_start(&[&crimes[..], &[confirm(RED, 3500)]].concat());
	assert_eq!(owed(&data), [(Bounty, RED, Some(3500))]);
	assert_eq!(standing(&data, Bounty), Standing::Owes);
	assert_eq!(doubts(&data, Bounty), []);
	let crimes_listed = data.crimes();
	assert_eq!(crimes_listed.len(), 2);
	assert_eq!(crimes_listed[0].crime, Some("murder"));
	assert_eq!(crimes_listed[0].confirmed_by.unwrap().sequence, 4);

	// The earlier one lapsed, or still waits.
	let data = from_start(&[&crimes[..], &[confirm(RED, 500)]].concat());
	assert_eq!(owed(&data), [(Bounty, RED, Some(500))]);
	assert_eq!(rows(&data, false), [(Bounty, RED, Some(3000))]);
	assert_eq!(data.crimes()[0].committed.sequence, 3);
	assert_eq!(data.crimes()[0].confirmed_by.unwrap().sequence, 4);
	// No crimes add up to this one, so none is named.
	let data = from_start(&[&crimes[..], &[confirm(RED, 700)]].concat());
	assert_eq!(owed(&data), [(Bounty, RED, Some(700))]);
	assert_eq!(rows(&data, false), [(Bounty, RED, Some(2800))]);
	assert_eq!(data.crimes()[0].crime, None);

	// A payment shows that it was confirmed.
	let data = from_start(&[&crimes[..], &[payoff(RED, 3500, 0)]].concat());
	assert_eq!(standing(&data, Bounty), Standing::Clean);
}

#[test]
fn a_confirmation_of_an_unknown_crime_counts_once() {
	let data = from_start(&[confirm(RED, 500)]);
	assert_eq!(owed(&data), [(Bounty, RED, Some(500))]);
	assert_eq!(doubts(&data, Bounty), [Doubt::MoreThanKnown]);
	// This one was on the record already.
	let data = from_start(&[crime(Bounty, RED, 500), confirm(RED, 500)]);
	assert_eq!(owed(&data), [(Bounty, RED, Some(500))]);
	assert_eq!(doubts(&data, Bounty), [Doubt::MoreThanKnown]);
	let data = from_start(&[unconfirmed(RED, 200), confirm(RED, 500)]);
	assert_eq!(owed(&data), [(Bounty, RED, Some(500))]);
	let listed: Vec<_> = data.crimes().iter().map(|row| row.credits).collect();
	assert_eq!(listed, [Some(300), Some(200)]);
}

#[test]
fn a_death_pays_nothing_that_is_known() {
	for events in [
		vec![died()],
		vec![died(), resurrect("rebuy")],
		vec![died(), resurrect("handin")],
		// Surrendering is a respawn without a death.
		vec![resurrect("handin")],
	] {
		let data = from_start(&[&[crime(Bounty, RED, 1000)], &events[..]].concat());
		assert_eq!(owed(&data), [(Bounty, RED, Some(1000))]);
		assert_eq!(standing(&data, Bounty), Standing::MayOwe);
		assert_eq!(doubts(&data, Bounty), [Doubt::UncertainDeath]);
		assert!(data.crimes()[0].may_be_paid);
		let last = 2 + events.len() as u64;
		assert_eq!(data.debts()[0].death_since.unwrap().sequence, last);
		let death = data.last_death().unwrap();
		assert_eq!(death.source.evidence.sequence, last);
		// Nothing was owed, so nothing could be paid.
		assert_eq!(standing(&data, Fine), Standing::Clean);
	}
	let data = from_start(&[
		crime(Bounty, RED, 1000),
		died(),
		resurrect("rebuy"),
		crime(Bounty, RED, 5),
	]);
	assert_eq!(
		data.last_death().unwrap().respawn_option.as_deref(),
		Some("rebuy")
	);
	assert_eq!(standing(&data, Bounty), Standing::Owes);
	let paid: Vec<_> = data.crimes().iter().map(|row| row.may_be_paid).collect();
	assert_eq!(paid, [false, true]);
	// Paying the faction settles what the death left unclear.
	let mut data = data;
	apply(&mut data, &pay(Bounty, RED, 1005), 6);
	assert_eq!(standing(&data, Bounty), Standing::Clean);
}

#[test]
fn no_known_debt_is_not_a_clean_record() {
	let unknown = reduce(&[crime(Fine, RED, 10), pay(Fine, RED, 10)]);
	for data in [CrimeDebts::default(), unknown] {
		for kind in DebtKind::ALL {
			let totals = data.totals(kind, false);
			assert_eq!(totals.standing, Standing::NoKnownDebt);
			assert_eq!((totals.credits, totals.known_credits), (None, None));
			assert_eq!(totals.doubts, [Doubt::StartUnknown]);
		}
	}
	let known = from_start(&[crime(Fine, RED, 10), pay(Fine, RED, 10)]);
	let totals = known.totals(Fine, false);
	assert_eq!(
		(totals.standing, totals.credits),
		(Standing::Clean, Some(0))
	);
	// Unread records can hold a crime.
	let pending = known.totals(Fine, true);
	assert_eq!(
		(pending.standing, pending.credits),
		(Standing::NoKnownDebt, None)
	);
}

#[test]
fn an_unknown_amount_is_null_until_a_payment_settles_it() {
	let mut unread = crime(Fine, RED, 1);
	unread["Fine"] = json!("1");
	let data = from_start(&[crime(Fine, RED, 30), unread, crime(Fine, BLUE, 5)]);
	let red = data.debts();
	assert_eq!((red[0].credits, red[0].known_credits), (None, Some(30)));
	let totals = data.totals(Fine, false);
	assert_eq!((totals.credits, totals.known_credits), (None, Some(35)));
	assert_eq!(totals.jurisdictions_with_unknown_credits, 1);
	assert_eq!(totals.doubts, [Doubt::MalformedEvent]);
	assert_eq!(data.crimes()[1].credits, None);
	assert_eq!(doubts(&data, Bounty), []);
	assert_eq!(data.omissions().invalid_events, 1);
	let mut data = data;
	apply(&mut data, &pay(Fine, RED, 77), 5);
	assert_eq!(owed(&data), [(Fine, BLUE, Some(5))]);
	assert_eq!(doubts(&data, Fine), []);

	// A payment of an unknown amount leaves an unknown rest.
	for (key, value) in [
		("Amount", json!(-5)),
		("Amount", Value::Null),
		("BrokerPercentage", json!("25")),
		("BrokerPercentage", json!(-25.0)),
	] {
		let mut payment = pay(Fine, RED, 100);
		payment[key] = value;
		let data = from_start(&[crime(Fine, RED, 100), payment.clone()]);
		assert_eq!(owed(&data), [(Fine, RED, None)], "{payment}");
		let totals = data.totals(Fine, false);
		assert_eq!(totals.known_credits, None, "{payment}");
		assert_eq!(totals.standing, Standing::MayOwe, "{payment}");
		assert_eq!(totals.doubts, [Doubt::MalformedEvent], "{payment}");
	}
}

#[test]
fn what_can_not_be_read_raises_doubt_until_a_reset() {
	let no_name = faction("", &json!({"Bounty":5,"Confirmed":true}));
	let mut other_type = faction(RED, &json!({"Bounty":5,"Confirmed":true}));
	other_type["Type"] = json!("Synthetic");
	for event in [
		Value::Null,
		json!({"timestamp":"2026-01-01T00:00:00Z"}),
		json!({"event":"CommitCrime","CrimeType":"assault"}),
		json!({"event":"CommitCrime","CrimeType":"assault","Faction":RED}),
		json!({"event":"CommitCrime","CrimeType":"assault","Bounty":5}),
		crime(Bounty, &"x".repeat(257), 5),
		with_jurisdictions("CommitCrime", &[no_name]),
		with_jurisdictions("CommitCrime", &[other_type]),
		with_jurisdictions("CommitCrime", &[json!(5)]),
		json!({"event":"CommitCrime","Jurisdictions":"synthetic"}),
		json!({"event":"CrimeConfirm"}),
		json!({"event":"CrimeBountyPayoff","WasGlobalPayoff":0}),
	] {
		let events = [new_commander(), crime(Bounty, BLUE, 1), event.clone()];
		let mut data = reduce(&events);
		assert_eq!(owed(&data), [(Bounty, BLUE, Some(1))], "{event}");
		let expected = if event["event"].is_null() {
			Doubt::UnreadableLine
		} else {
			Doubt::MalformedEvent
		};
		assert_eq!(doubts(&data, Bounty), [expected], "{event}");
		assert_eq!(standing(&data, Fine), Standing::NoKnownDebt, "{event}");
		// Payments say nothing about what was missed.
		apply(&mut data, &pay(Bounty, BLUE, 1), 4);
		apply(&mut data, &died(), 5);
		assert_eq!(standing(&data, Bounty), Standing::NoKnownDebt, "{event}");
		apply(&mut data, &json!({"event":"ClearSavedGame"}), 6);
		assert_eq!(standing(&data, Bounty), Standing::Clean, "{event}");
		assert_eq!(data.omissions(), Omissions::default());
	}
	// Nothing was charged here, and the journal says so.
	let data = from_start(&[
		crime(Bounty, RED, 0),
		with_jurisdictions("CommitCrime", &[]),
	]);
	assert_eq!(standing(&data, Bounty), Standing::Clean);
}

#[test]
fn another_commander_starts_without_the_debts_and_without_a_clean_record() {
	for start in [
		json!({"event":"Commander","Name":"Synthetic Other"}),
		json!({"event":"LoadGame","Commander":"Synthetic Other"}),
	] {
		let data = reduce(&[
			new_commander(),
			json!({"event":"Commander","Name":"Synthetic"}),
			crime(Bounty, RED, 10),
			json!({"event":"LoadGame","Commander":"SYNTHETIC"}),
		]);
		assert_eq!(owed(&data).len(), 1);
		let mut data = data;
		apply(&mut data, &start, 5);
		assert_eq!(owed(&data), []);
		assert_eq!(standing(&data, Bounty), Standing::NoKnownDebt);
		assert_eq!(doubts(&data, Bounty), [Doubt::StartUnknown]);
	}
}

#[test]
fn the_bounds_hold_and_say_what_they_left_out() {
	let limits = Limits {
		debts: 2,
		crimes: 3,
	};
	let mut events = vec![new_commander()];
	events.extend((0..5).map(|_| crime(Fine, RED, 10)));
	events.extend([crime(Fine, BLUE, 1), crime(Bounty, POWER, 1)]);
	let mut data = reduce_with(limits, &events);
	// Older crimes still count.
	assert_eq!(owed(&data), [(Fine, RED, Some(50)), (Fine, BLUE, Some(1))]);
	assert_eq!(data.debts()[0].crimes, 5);
	assert_eq!(data.crimes().len(), 4);
	assert_eq!(data.omissions().debts, 1);
	assert_eq!(doubts(&data, Bounty), [Doubt::LimitReached]);
	assert_eq!(doubts(&data, Fine), []);
	apply(&mut data, &crime(Fine, RED, u64::MAX), 9);
	let red = &data.debts();
	let red = red.iter().find(|row| row.name == RED).unwrap();
	assert_eq!((red.credits, red.known_credits), (None, Some(50)));
}
