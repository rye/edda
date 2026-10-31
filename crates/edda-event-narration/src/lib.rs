//! Pure, bounded journal-event confirmations. Subscription and delivery are caller-owned.
//! No raw payload forwarding, state totals, audio, network, or shell execution.
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Narration {
    pub kind: String,
    pub text: String,
}

/// Format an explicitly subscribed event; this function does not authorize a subscription.
/// Unknown kinds expose only their validated kind, never arbitrary payload content.
pub fn narrate(event: &Value) -> Option<Narration> {
    let kind = event.get("event")?.as_str()?;
    if kind.is_empty()
        || kind.len() > 64
        || !kind.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
    {
        return None;
    }
    let text = match kind {
        "Bounty" => match bounty_amount(event) {
            Some(amount) => format!("Bounty voucher awarded: {amount} credits."),
            None => "Bounty voucher awarded; amount unavailable.".into(),
        },
        "CommitCrime" => crime_text(event),
        "Disembark" => vehicle_transition_text(event, false),
        "Embark" => vehicle_transition_text(event, true),
        "LaunchSRV" => location_text("SRV deployed from the ship", event),
        "DockSRV" => location_text("SRV docked with the ship", event),
        "Touchdown" => {
            let confirmation = if event.get("OnPlanet").and_then(Value::as_bool) == Some(false)
                || event.get("OnStation").and_then(Value::as_bool) == Some(true)
            {
                "Touchdown recorded"
            } else {
                "Ship surface landing recorded"
            };
            with_name(confirmation, "on", field(event, "Body"))
        }
        "Docked" => with_name("Docking confirmed", "at", field(event, "StationName")),
        "FSDJump" => with_name("Arrival confirmed", "in", field(event, "StarSystem")),
        "MaterialCollected" => {
            let material = field(event, "Name_Localised").or_else(|| field(event, "Name"));
            match (event.get("Count").and_then(Value::as_u64), material) {
                (Some(count), Some(name)) => {
                    format!("Material collection recorded: {count} units of {name} collected.")
                }
                (Some(count), None) => {
                    format!("Material collection recorded: {count} units collected.")
                }
                (None, Some(name)) => {
                    format!("Material collection recorded for {name}; quantity unavailable.")
                }
                (None, None) => "Material collection recorded; quantity unavailable.".into(),
            }
        }
        "MaterialTrade" => "Material trade recorded.".into(),
        "Scan" => scan_text(event),
        "FSSBodySignals" | "SAASignalsFound" => signal_text(event),
        "FSSDiscoveryScan" => match event.get("BodyCount").and_then(Value::as_u64) {
            Some(count) => {
                format!("Discovery scan recorded. Reported bodies in system: {count}.")
            }
            None => "Discovery scan recorded; body count unavailable.".into(),
        },
        "SAAScanComplete" => with_name(
            "Detailed surface scan complete",
            "for",
            field(event, "BodyName"),
        ),
        "FSSAllBodiesFound" => "Full spectrum scan reports all bodies found in this system.".into(),
        "ScanOrganic" => match event.get("ScanType").and_then(Value::as_str) {
            Some("Log") => "Organic scan logged.".into(),
            Some("Sample") => "Organic sample recorded.".into(),
            Some("Analyse") => "Organic analysis recorded.".into(),
            _ => "Organic scan recorded.".into(),
        },
        _ => format!("Journal event {kind} received."),
    };
    Some(Narration {
        kind: kind.into(),
        text,
    })
}

fn with_name(confirmation: &str, preposition: &str, name: Option<String>) -> String {
    match name {
        Some(name) => format!("{confirmation} {preposition} {name}."),
        None => format!("{confirmation}."),
    }
}

fn vehicle_transition_text(event: &Value, boarding: bool) -> String {
    let srv = event.get("SRV").and_then(Value::as_bool);
    let taxi = event.get("Taxi").and_then(Value::as_bool);
    let multicrew = event.get("Multicrew").and_then(Value::as_bool);
    let vehicle = if taxi == Some(true) && (srv == Some(true) || multicrew == Some(true)) {
        None // contradictory hints must not become a confident vehicle claim
    } else if srv == Some(true) {
        Some("the SRV")
    } else if taxi == Some(true) {
        Some("a taxi")
    } else if multicrew == Some(true) {
        Some(if srv == Some(false) {
            "another player's ship"
        } else {
            "another player's vessel"
        })
    } else if srv == Some(false) {
        Some("the ship")
    } else {
        None
    };
    let confirmation = match (boarding, vehicle) {
        (true, Some(vehicle)) => format!("Boarded {vehicle}"),
        (true, None) => "Boarding recorded".into(),
        (false, Some(vehicle)) => format!("Disembarked from {vehicle}. Now on foot"),
        (false, None) => "Disembarked. Now on foot".into(),
    };
    location_text(&confirmation, event)
}

fn location_text(confirmation: &str, event: &Value) -> String {
    let station = field(event, "StationName");
    let body = field(event, "Body").or_else(|| field(event, "BodyName"));
    if event.get("OnStation").and_then(Value::as_bool) == Some(true) {
        return with_name(
            confirmation,
            "at",
            Some(station.unwrap_or_else(|| "a station".into())),
        );
    }
    if event.get("OnPlanet").and_then(Value::as_bool) == Some(true) {
        return with_name(
            confirmation,
            "on",
            Some(body.unwrap_or_else(|| "a planetary surface".into())),
        );
    }
    // Without the location flags, labels remain context rather than an invented
    // surface/station/point-of-interest assertion.
    if let Some(body) = body {
        return format!("{confirmation}. Body: {body}.");
    }
    if let Some(station) = station {
        return format!("{confirmation}. Location: {station}.");
    }
    if let Some(system) = field(event, "StarSystem") {
        return format!("{confirmation}. System: {system}.");
    }
    format!("{confirmation}.")
}

/// Prefer an explicit total. An invalid present amount must not silently become zero
/// or be replaced by an unrelated amount. The legacy single Reward covers skimmers.
fn bounty_amount(event: &Value) -> Option<u64> {
    if let Some(value) = event.get("TotalReward") {
        return value.as_u64();
    }
    if let Some(value) = event.get("Reward") {
        return value.as_u64();
    }
    let rewards = event.get("Rewards")?.as_array()?;
    if rewards.is_empty() {
        return None;
    }
    rewards.iter().try_fold(0_u64, |sum, item| {
        sum.checked_add(item.get("Reward")?.as_u64()?)
    })
}

fn crime_text(event: &Value) -> String {
    let mut text = "Crime recorded.".to_owned();
    let mut has_penalty_field = false;
    for (key, description) in [("Bounty", "Bounty incurred"), ("Fine", "Fine incurred")] {
        if let Some(value) = event.get(key) {
            has_penalty_field = true;
            match value.as_u64() {
                Some(amount) => text.push_str(&format!(" {description}: {amount} credits.")),
                None => text.push_str(&format!(" {description}; amount unavailable.")),
            }
        }
    }
    if !has_penalty_field {
        text.push_str(" Penalty amount unavailable.");
    }
    text
}

fn scan_text(event: &Value) -> String {
    let mut text = with_name("Scan recorded", "for", field(event, "BodyName"));
    if let Some(class) = field(event, "PlanetClass") {
        text.push_str(&format!(" Planet class: {class}."));
    } else if let Some(star_type) = field(event, "StarType") {
        text.push_str(&format!(" Star type: {star_type}."));
    } else if let Some(body_type) = field(event, "BodyType") {
        text.push_str(&format!(" Body type: {body_type}."));
    }
    if !is_ring(event) {
        text.push_str(match event.get("Landable").and_then(Value::as_bool) {
            Some(true) => " Reported landable.",
            Some(false) => " Reported not landable.",
            None => " Landability not reported.",
        });
    }
    // The raw event does not supply the population/reliability context needed to
    // interpret WasFootfalled=false. Do not narrate a first-footfall guarantee.
    text
}

fn is_ring(event: &Value) -> bool {
    event
        .get("BodyType")
        .and_then(Value::as_str)
        .is_some_and(|v| v.eq_ignore_ascii_case("ring"))
        || field(event, "BodyName").is_some_and(|name| name.to_ascii_lowercase().ends_with(" ring"))
}

/// Speak numeric identifiers digit by digit; quantities keep their ordinary pronunciation.
pub fn spoken_label(label: &str) -> String {
    const DIGITS: [&str; 10] = [
        "zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine",
    ];
    let mut output = String::new();
    for c in label.chars() {
        if c.is_ascii_digit() {
            if !output.is_empty() && !output.ends_with(' ') {
                output.push(' ');
            }
            output.push_str(DIGITS[(c as u8 - b'0') as usize]);
            output.push(' ');
        } else {
            if c.is_whitespace() && output.ends_with(' ') {
                continue;
            }
            output.push(c);
        }
    }
    output.trim_end().to_owned()
}

pub fn speech_text(event: &Value, narration: &Narration) -> String {
    let mut labels: Vec<_> = ["BodyName", "Body", "StarSystem", "StationName"]
        .into_iter()
        .filter_map(|key| field(event, key))
        .collect();
    labels.sort_by_key(|label| std::cmp::Reverse(label.len()));
    labels.dedup();
    labels
        .into_iter()
        .fold(narration.text.clone(), |text, label| {
            text.replace(&label, &spoken_label(&label))
        })
}

#[derive(Default)]
struct SignalCount {
    reported: bool,
    value: Option<u64>,
}

impl SignalCount {
    fn observe(&mut self, value: Option<u64>) {
        // A repeated category might be a duplicate observation rather than
        // disjoint signals. Do not invent a total by adding those counts.
        self.value = if self.reported { None } else { value };
        self.reported = true;
    }
}

fn signal_text(event: &Value) -> String {
    let mut text = with_name("Body signals recorded", "for", field(event, "BodyName"));
    let Some(signals) = event.get("Signals").and_then(Value::as_array) else {
        text.push_str(" Signal counts unavailable.");
        return text;
    };
    if signals.is_empty() {
        text.push_str(" No signal counts reported.");
        return text;
    }
    let mut counts: [SignalCount; 5] = std::array::from_fn(|_| SignalCount::default());
    for signal in signals {
        // Ring DSS observations identify individual commodity hotspot categories.
        // Keep unknown identifiers in the conservative aggregate below.
        if event.get("event").and_then(Value::as_str) == Some("SAASignalsFound")
            && is_ring(event)
            && let Some(name) = hotspot_name(signal.get("Type").and_then(Value::as_str))
        {
            match signal.get("Count").and_then(Value::as_u64) {
                Some(count) => text.push_str(&format!(" {name} hotspots: {count}.")),
                None => text.push_str(&format!(" {name} hotspots: count unavailable.")),
            }
            continue;
        }
        let category = match signal.get("Type").and_then(Value::as_str) {
            Some("$SAA_SignalType_Biological;") => 0,
            Some("$SAA_SignalType_Geological;") => 1,
            Some("$PlanetaryMiningLocation_Name;") => 2,
            Some("$SAA_SignalType_Human;") => 3,
            _ => 4,
        };
        counts[category].observe(signal.get("Count").and_then(Value::as_u64));
    }
    for (description, count) in [
        "Biological signals",
        "Geological signals",
        "Planetary mining locations",
        "Human signals",
        "Other reported signals",
    ]
    .into_iter()
    .zip(counts)
    {
        if !count.reported {
            continue;
        }
        match count.value {
            Some(value) => text.push_str(&format!(" {description}: {value}.")),
            None => text.push_str(&format!(" {description}: count unavailable.")),
        }
    }
    text
}

fn hotspot_name(kind: Option<&str>) -> Option<&'static str> {
    Some(match kind? {
        "Alexandrite" => "Alexandrite",
        "Benitoite" => "Benitoite",
        "Bromellite" => "Bromellite",
        "Grandidierite" => "Grandidierite",
        "LowTemperatureDiamond" => "Low temperature diamond",
        "Monazite" => "Monazite",
        "Musgravite" => "Musgravite",
        "Opal" => "Void opal",
        "Painite" => "Painite",
        "Platinum" => "Platinum",
        "Rhodplumsite" => "Rhodplumsite",
        "Serendibite" => "Serendibite",
        "Tritium" => "Tritium",
        _ => return None,
    })
}

fn field(event: &Value, key: &str) -> Option<String> {
    let source = event.get(key)?.as_str()?;
    let mut output = String::new();
    let mut pending_space = false;
    let mut count = 0;
    for c in source.chars() {
        // Keep private labels as text; remove control/format characters including
        // bidirectional overrides and invisible separators, and flatten whitespace.
        if c.is_whitespace() || c.is_control() {
            pending_space = !output.is_empty();
            continue;
        }
        if matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
        {
            continue;
        }
        if pending_space {
            if count == 100 {
                break;
            }
            output.push(' ');
            count += 1;
            pending_space = false;
        }
        if count == 100 {
            break;
        }
        output.push(c);
        count += 1;
    }
    let trimmed = output.trim_end();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn text(event: Value) -> String {
        narrate(&event).unwrap().text
    }

    #[test]
    fn earned_vouchers_and_incurred_penalties_are_distinct() {
        let earned = text(json!({"event":"Bounty", "TotalReward":1234}));
        assert_eq!(earned, "Bounty voucher awarded: 1234 credits.");
        assert!(!earned.contains("balance") && !earned.contains("cash"));
        let incurred = text(json!({"event":"CommitCrime", "Bounty":200, "Fine":100}));
        assert_eq!(
            incurred,
            "Crime recorded. Bounty incurred: 200 credits. Fine incurred: 100 credits."
        );
        assert!(!incurred.contains("awarded") && !incurred.contains("total"));
    }

    #[test]
    fn skimmer_and_checked_reward_sum_are_supported_without_double_counting() {
        assert_eq!(
            text(json!({"event":"Bounty", "Target":"Skimmer", "Reward":1000})),
            "Bounty voucher awarded: 1000 credits."
        );
        assert_eq!(
            text(json!({"event":"Bounty", "Rewards":[{"Reward":12}, {"Reward":30}]})),
            "Bounty voucher awarded: 42 credits."
        );
        assert_eq!(
            text(
                json!({"event":"Bounty", "TotalReward":42, "Reward":42, "Rewards":[{"Reward":42}]})
            ),
            "Bounty voucher awarded: 42 credits."
        );
    }

    #[test]
    fn missing_malformed_or_overflowing_amounts_never_become_false_zero() {
        for event in [
            json!({"event":"Bounty"}),
            json!({"event":"Bounty", "TotalReward":-1}),
            json!({"event":"Bounty", "TotalReward":"100"}),
            json!({"event":"Bounty", "TotalReward":1.5}),
            json!({"event":"Bounty", "TotalReward":null, "Reward":5}),
            json!({"event":"Bounty", "Rewards":[]}),
            json!({"event":"Bounty", "Rewards":[{"Reward":10}, {}]}),
            json!({"event":"Bounty", "Rewards":[{"Reward":u64::MAX}, {"Reward":1}]}),
        ] {
            assert_eq!(text(event), "Bounty voucher awarded; amount unavailable.");
        }
        assert_eq!(
            text(json!({"event":"Bounty", "TotalReward":0})),
            "Bounty voucher awarded: 0 credits."
        );
        assert_eq!(
            text(json!({"event":"CommitCrime", "Fine":-1})),
            "Crime recorded. Fine incurred; amount unavailable."
        );
        assert_eq!(
            text(json!({"event":"CommitCrime"})),
            "Crime recorded. Penalty amount unavailable."
        );
    }

    #[test]
    fn landing_docking_and_arrival_do_not_assert_footfall_or_planned_travel() {
        assert_eq!(
            text(json!({"event":"Touchdown", "Body":"Example 2", "PlayerControlled":false})),
            "Ship surface landing recorded on Example 2."
        );
        assert_eq!(
            text(json!({"event":"Touchdown", "OnPlanet":false})),
            "Touchdown recorded."
        );
        assert_eq!(
            text(json!({"event":"Docked", "StationName":"Example Station"})),
            "Docking confirmed at Example Station."
        );
        assert_eq!(text(json!({"event":"Docked"})), "Docking confirmed.");
        assert_eq!(
            text(json!({"event":"FSDJump", "StarSystem":"Example"})),
            "Arrival confirmed in Example."
        );
        assert_eq!(
            text(json!({"event":"StartJump", "StarSystem":"Example"})),
            "Journal event StartJump received."
        );
    }

    #[test]
    fn embarking_and_disembarking_distinguish_supported_vehicle_and_location_facts() {
        assert_eq!(
            text(json!({"event":"Disembark","SRV":false,"Taxi":false,
            "Multicrew":false,"OnPlanet":true,"Body":"Example 2"})),
            "Disembarked from the ship. Now on foot on Example 2."
        );
        assert_eq!(
            text(json!({"event":"Embark","SRV":true,"OnPlanet":true,"Body":"Example 2"})),
            "Boarded the SRV on Example 2."
        );
        assert_eq!(
            text(json!({"event":"Disembark","SRV":true})),
            "Disembarked from the SRV. Now on foot."
        );
        assert_eq!(
            text(json!({"event":"Disembark","Taxi":true,"OnStation":true,
            "StationName":" Example\nStation "})),
            "Disembarked from a taxi. Now on foot at Example Station."
        );
        assert_eq!(
            text(json!({"event":"Embark","SRV":false,"Multicrew":true})),
            "Boarded another player's ship."
        );
        assert_eq!(
            text(json!({"event":"Disembark","Body":"Example 2"})),
            "Disembarked. Now on foot. Body: Example 2."
        );
        assert_eq!(
            text(json!({"event":"Embark","SRV":"false"})),
            "Boarding recorded."
        );
        assert_eq!(
            text(json!({"event":"Disembark","SRV":true,"Taxi":true})),
            "Disembarked. Now on foot."
        );
    }

    #[test]
    fn srv_launch_and_docking_do_not_invent_on_foot_or_site_claims() {
        assert_eq!(
            text(json!({"event":"LaunchSRV","PlayerControlled":true})),
            "SRV deployed from the ship."
        );
        assert_eq!(
            text(json!({"event":"DockSRV"})),
            "SRV docked with the ship."
        );
        let output = text(json!({"event":"LaunchSRV","PlayerControlled":false,
            "Poi":"salvage impact site","Suit":"Maverick","ThreatLevel":5}));
        for unsupported in [
            "on foot", "salvage", "impact", "Maverick", "danger", "Human",
        ] {
            assert!(!output.contains(unsupported));
        }
    }

    #[test]
    fn human_signal_aggregate_does_not_identify_sites_or_contents() {
        for kind in ["FSSBodySignals", "SAASignalsFound"] {
            let summary = text(json!({"event":kind,"BodyName":"Example 2","Signals":[
                {"Type":"$SAA_SignalType_Human;","Count":1}
            ],"Poi":"salvage impact site","Contents":"cargo"}));
            assert_eq!(
                summary,
                "Body signals recorded for Example 2. Human signals: 1."
            );
            for unsupported in ["salvage", "impact", "cargo", "danger"] {
                assert!(!summary.contains(unsupported));
            }
        }
        assert_eq!(
            text(json!({"event":"SAASignalsFound","Signals":[
                {"Type":"$SAA_SignalType_Human;","Count":-1}
            ]})),
            "Body signals recorded. Human signals: count unavailable."
        );
    }

    #[test]
    fn material_counts_are_collection_deltas_and_organic_stages_are_literal() {
        assert_eq!(
            text(json!({"event":"MaterialCollected", "Count":3, "Name":"polonium"})),
            "Material collection recorded: 3 units of polonium collected."
        );
        assert_eq!(
            text(json!({"event":"MaterialCollected", "Count":-3})),
            "Material collection recorded; quantity unavailable."
        );
        assert_eq!(
            text(
                json!({"event":"MaterialTrade", "Paid":{"Quantity":1}, "Received":{"Quantity":6}})
            ),
            "Material trade recorded."
        );
        for (stage, expected) in [
            ("Log", "Organic scan logged."),
            ("Sample", "Organic sample recorded."),
            ("Analyse", "Organic analysis recorded."),
            ("Unknown", "Organic scan recorded."),
        ] {
            assert_eq!(
                text(json!({"event":"ScanOrganic", "ScanType":stage})),
                expected
            );
        }
        assert_eq!(
            text(json!({"event":"SAAScanComplete", "BodyName":"Example 2"})),
            "Detailed surface scan complete for Example 2."
        );
        assert_eq!(
            text(json!({"event":"FSSAllBodiesFound"})),
            "Full spectrum scan reports all bodies found in this system."
        );
    }

    #[test]
    fn scan_describes_observed_type_and_landability_without_footfall_claims() {
        let summary = text(
            json!({"event":"Scan", "BodyName":"Example 4", "PlanetClass":"Rocky body", "Landable":true, "WasFootfalled":false}),
        );
        assert_eq!(
            summary,
            "Scan recorded for Example 4. Planet class: Rocky body. Reported landable."
        );
        assert!(!summary.contains("footfall"));
        assert_eq!(
            text(json!({"event":"Scan", "BodyName":"Example 5", "Landable":false})),
            "Scan recorded for Example 5. Reported not landable."
        );
        assert_eq!(
            text(json!({"event":"Scan", "StarType":"G"})),
            "Scan recorded. Star type: G. Landability not reported."
        );
        assert_eq!(
            text(json!({"event":"Scan", "Landable":"false"})),
            "Scan recorded. Landability not reported."
        );
    }

    #[test]
    fn ring_scans_omit_landability_and_hotspots_keep_names_and_counts() {
        let scan = text(json!({"event":"Scan", "BodyName":"HIP 76875 AB 3 A Ring"}));
        assert_eq!(scan, "Scan recorded for HIP 76875 AB 3 A Ring.");
        assert_eq!(
            text(json!({"event":"Scan", "BodyType":"Ring", "Landable":false})),
            "Scan recorded. Body type: Ring."
        );
        assert_eq!(
            text(
                json!({"event":"SAASignalsFound", "BodyName":"HIP 76875 AB 3 A Ring", "Signals":[
                    {"Type":"Benitoite", "Count":2}, {"Type":"Musgravite", "Count":4},
                    {"Type":"Monazite", "Count":1}, {"Type":"Future", "Count":3}
                ]})
            ),
            "Body signals recorded for HIP 76875 AB 3 A Ring. Benitoite hotspots: 2. Musgravite hotspots: 4. Monazite hotspots: 1. Other reported signals: 3."
        );
        assert_eq!(
            text(
                json!({"event":"SAASignalsFound", "BodyName":"Example A Ring", "Signals":[
                    {"Type":"Opal", "Count":-1}
                ]})
            ),
            "Body signals recorded for Example A Ring. Void opal hotspots: count unavailable."
        );
    }

    #[test]
    fn speech_spells_identifiers_without_changing_display_or_quantities() {
        let event = json!({"event":"SAASignalsFound", "BodyName":"HIP 76875 AB 3 A Ring", "Signals":[
            {"Type":"Musgravite", "Count":12}
        ]});
        let narration = narrate(&event).unwrap();
        assert!(narration.text.contains("HIP 76875 AB 3 A Ring"));
        assert_eq!(
            speech_text(&event, &narration),
            "Body signals recorded for HIP seven six eight seven five AB three A Ring. Musgravite hotspots: 12."
        );
        assert_eq!(
            spoken_label("Sector c01-17"),
            "Sector c zero one - one seven"
        );
        let bounty = json!({"event":"Bounty", "TotalReward":12345});
        assert_eq!(
            speech_text(&bounty, &narrate(&bounty).unwrap()),
            "Bounty voucher awarded: 12345 credits."
        );
    }

    #[test]
    fn fss_and_surface_signal_reports_do_not_require_or_invent_biology() {
        for kind in ["FSSBodySignals", "SAASignalsFound"] {
            let summary = text(json!({"event":kind,"BodyName":"Example 4","Signals":[
                {"Type":"$PlanetaryMiningLocation_Name;","Type_Localised":"PlanetaryMiningLocation","Count":17},
                {"Type":"$SAA_SignalType_Geological;","Count":2}
            ]}));
            assert_eq!(
                summary,
                "Body signals recorded for Example 4. Geological signals: 2. Planetary mining locations: 17."
            );
            assert!(!summary.contains("Biological"));
        }
        assert_eq!(
            text(
                json!({"event":"FSSBodySignals","Signals":[{"Type":"$SAA_SignalType_Biological;","Count":3}]})
            ),
            "Body signals recorded. Biological signals: 3."
        );
        assert_eq!(
            text(
                json!({"event":"FSSBodySignals","Signals":[{"Type":"$FutureSignal;","Type_Localised":"Biological","Count":8}]})
            ),
            "Body signals recorded. Other reported signals: 8."
        );
    }

    #[test]
    fn missing_malformed_duplicate_signal_counts_stay_unavailable() {
        assert_eq!(
            text(json!({"event":"FSSBodySignals"})),
            "Body signals recorded. Signal counts unavailable."
        );
        assert_eq!(
            text(json!({"event":"FSSBodySignals","Signals":[]})),
            "Body signals recorded. No signal counts reported."
        );
        for count in [json!(-1), json!("4"), json!(1.5), Value::Null] {
            assert_eq!(
                text(
                    json!({"event":"FSSBodySignals","Signals":[{"Type":"$SAA_SignalType_Biological;","Count":count}]})
                ),
                "Body signals recorded. Biological signals: count unavailable."
            );
        }
        assert_eq!(
            text(json!({"event":"FSSBodySignals","Signals":[
                {"Type":"$SAA_SignalType_Biological;","Count":u64::MAX},
                {"Type":"$SAA_SignalType_Biological;","Count":1}
            ]})),
            "Body signals recorded. Biological signals: count unavailable."
        );
        assert_eq!(
            text(
                json!({"event":"FSSBodySignals","Signals":[{"Type":"$SAA_SignalType_Biological;","Count":0}]})
            ),
            "Body signals recorded. Biological signals: 0."
        );
    }

    #[test]
    fn discovery_scan_counts_system_bodies_without_claiming_complete_identification() {
        assert_eq!(
            text(json!({"event":"FSSDiscoveryScan","BodyCount":35,"Progress":0.2})),
            "Discovery scan recorded. Reported bodies in system: 35."
        );
        assert_eq!(
            text(json!({"event":"FSSDiscoveryScan"})),
            "Discovery scan recorded; body count unavailable."
        );
        assert_eq!(
            text(json!({"event":"FSSDiscoveryScan","BodyCount":-1})),
            "Discovery scan recorded; body count unavailable."
        );
    }

    #[test]
    fn text_fragments_are_bounded_and_control_characters_removed() {
        assert_eq!(
            text(json!({"event":"Docked", "StationName":"  Alpha\n\tBeta\u{0000}\u{202e}Gamma  "})),
            "Docking confirmed at Alpha Beta Gamma."
        );
        let name = "界".repeat(500);
        let output = text(json!({"event":"Docked", "StationName":name}));
        assert_eq!(output.matches('界').count(), 100);
        assert!(!output.chars().any(char::is_control));
        let almost_full = format!("{} next", "a".repeat(99));
        assert_eq!(
            text(json!({"event":"Docked", "StationName":almost_full})),
            format!("Docking confirmed at {}.", "a".repeat(99))
        );
    }

    #[test]
    fn unknown_kind_exposes_no_chat_friends_or_arbitrary_payload() {
        assert_eq!(
            text(
                json!({"event":"FutureEvent_42", "Message":"private chat", "Name":"private friend"})
            ),
            "Journal event FutureEvent_42 received."
        );
        assert_eq!(
            text(json!({"event":"ReceiveText", "Message":"private chat"})),
            "Journal event ReceiveText received."
        );
        for kind in ["", "Bad Kind", "bad\nkind", "èvent", &"a".repeat(65)] {
            assert!(narrate(&json!({"event":kind})).is_none());
        }
        assert!(narrate(&json!({})).is_none());
        assert!(narrate(&json!({"event":1})).is_none());
    }
}
