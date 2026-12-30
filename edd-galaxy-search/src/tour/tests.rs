use super::*;
use serde_json::{Value, json};

fn search(fields: Value) -> TourSearch {
	let mut request = json!({"aim": "payday", "minutes": 90, "rules": {"jump_range_ly": 50}});
	let (Value::Object(request), Value::Object(fields)) = (&mut request, fields) else {
		panic!()
	};
	for (name, value) in fields {
		request.insert(name, value);
	}
	request.retain(|_, value| !value.is_null());
	serde_json::from_value(Value::Object(request.clone())).unwrap()
}

#[test]
fn a_request_has_to_make_sense() {
	search(json!({})).check().unwrap();
	search(json!({"aim": "scenic_route", "minutes": null, "to_system": "Sol"}))
		.check()
		.unwrap();
	let largest = "36028797018963967";
	search(json!({"stops": [{"address": largest}], "dropped": [largest]}))
		.check()
		.unwrap();
	for (fields, hint) in [
		(json!({"aim": "scenic_route"}), "to_system"),
		(json!({"minutes": null}), "minutes"),
		(json!({"minutes": 5}), "10 to 1440"),
		(json!({"extra_jumps": 5}), "extra_jumps"),
		(json!({"look_for": "firsts"}), "credits"),
		(json!({"sell": true, "to_system": "Sol"}), "either"),
		(json!({"max_arrival_ls": 0}), "max_arrival_ls"),
		(json!({"stops": [{"address": "Sol"}]}), "address"),
		(
			json!({"stops": [{"address": "5"}, {"address": "5", "pinned": true}]}),
			"one stop",
		),
		(json!({"dropped": ["-1"]}), "address"),
		// One more than the largest address of a system.
		(
			json!({"stops": [{"address": "36028797018963968"}]}),
			"address",
		),
		(json!({"dropped": ["36028797018963968"]}), "address"),
		(json!({"rules": {"jump_range_ly": 0}}), "1 to 500"),
	] {
		let refused = search(fields).check().unwrap_err().to_string();
		assert!(refused.contains(hint), "{refused}");
	}
	let given = json!({"aim": "payday", "minutes": 90, "rules": {"jump_range_ly": 50}, "pace": {}});
	serde_json::from_value::<TourSearch>(given).unwrap_err();
}

#[test]
fn what_is_left_out_depends_on_the_aim() {
	let payday = search(json!({}));
	assert_eq!((payday.find(), payday.sells()), (Find::Credits, true));
	assert_eq!(payday.reserve(), 540.0);
	assert!(!search(json!({"to_system": "Sol"})).sells());
	let first = search(json!({"aim": "first_light"}));
	assert_eq!((first.find(), first.sells()), (Find::Firsts, false));
	assert_eq!(first.reserve(), 0.0);
	// The jumps of the detours say how far they go, and otherwise the time does.
	let scenic = search(json!({"aim": "scenic_route", "to_system": "Sol", "extra_jumps": 4}));
	assert_eq!(scenic.reach_ly(), 100.0);
	assert_eq!(payday.reach_ly(), FARTHEST);
	assert_eq!(search(json!({"minutes": 12})).reach_ly(), 200.0);
}
