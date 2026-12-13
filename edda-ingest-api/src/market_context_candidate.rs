//! Pure private semantic candidate contract. This is NOT retained-authority
//! verification or permission to normalize. No route or collector consumes it.
use anyhow::{Context, Result, ensure};
use edda_galaxy_contract::{SystemAddress, SystemKey, World, normalized_time};
use edda_journal_protocol::{CompanionSnapshot, JournalRecord, MarketContextAttachmentV2};
use serde::Deserialize;
use std::str::FromStr;

const MAX_SEGMENT_RECORDS: usize = 16_384;
const MAX_SEGMENT_BYTES: usize = 16 * 1024 * 1024;
const MIN_WORLD_MAPPING_TIME: &str = "2023-01-01T00:00:00.000000000Z";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Deferral {
	UnsupportedMapping,
	LimitReached,
	IncompleteSegment,
	UnknownWorld,
	UnknownEvent,
	MalformedEvent,
	InvalidClockOrder,
	NoStationAnchor,
	ConflictingAddress,
}
/// Not Serialize/Deserialize: private journal witnesses never become normalized
/// market provenance. A server authority verifier must still enumerate candidates
/// and establish complete, immutable retained evidence under enrollment.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Candidate {
	pub key: SystemKey,
	pub snapshot_sha256: String,
}
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Verdict {
	Candidate(Candidate),
	Deferred(Deferral),
}
#[derive(Deserialize)]
#[serde(untagged)]
enum SourceId {
	Number(u64),
	Decimal(String),
}
impl SourceId {
	fn get(&self) -> Result<SystemAddress> {
		match self {
			Self::Number(value) => Ok(SystemAddress::new(*value)),
			Self::Decimal(value) => SystemAddress::from_str(value),
		}
	}
}
#[derive(Deserialize)]
#[expect(
	clippy::struct_field_names,
	reason = "the event field matches the deserialized journal format"
)]
struct Event {
	event: String,
	timestamp: String,
	gameversion: Option<String>,
	#[serde(rename = "MarketID")]
	market_id: Option<SourceId>,
	#[serde(rename = "SystemAddress")]
	system_address: Option<SourceId>,
	#[serde(rename = "Docked")]
	docked: Option<bool>,
}
fn header(event: &str) -> bool {
	matches!(event, "Fileheader" | "FileHeader" | "fileheader")
}
fn world(version: Option<&str>, timestamp: &str) -> Option<World> {
	// Deliberately a supported-observation floor, not an invented split instant.
	if timestamp < MIN_WORLD_MAPPING_TIME {
		return None;
	}
	let version = version?;
	if version.len() > 64 {
		return None;
	}
	let parts: Vec<_> = version.split('.').collect();
	if !(2..=4).contains(&parts.len())
		|| !parts
			.iter()
			.all(|p| !p.is_empty() && p.bytes().all(|c| c.is_ascii_digit()))
	{
		return None;
	}
	match parts[..2] {
		["4", _] => Some(World::Live),
		["3", "8"] => Some(World::Legacy),
		_ => None,
	}
}
fn neutral(event: &str) -> bool {
	matches!(
		event,
		"Cargo"
			| "Materials"
			| "Loadout"
			| "Rank"
			| "Progress"
			| "Reputation"
			| "Statistics"
			| "Missions"
			| "EngineerProgress"
			| "Powerplay"
			| "Passengers"
			| "Music"
			| "Friends"
			| "ReceiveText"
			| "SendText"
			| "ShipLocker"
			| "Backpack"
			| "SuitLoadout"
			| "SuitLoadouts"
			| "LoadoutEquipModule"
			| "SetUserShipName"
			| "ShipyardBuy"
			| "ShipyardSell"
			| "ShipyardSwap"
			| "MarketBuy"
			| "MarketSell"
			| "BuyDrones"
			| "SellDrones"
			| "ModuleBuy"
			| "ModuleSell"
			| "ModuleStore"
			| "ModuleRetrieve"
			| "RefuelAll"
			| "RefuelPartial"
			| "Repair"
			| "RepairAll"
			| "RestockVehicle"
			| "Resupply"
			| "MissionAccepted"
			| "MissionCompleted"
			| "MissionAbandoned"
			| "MissionFailed"
			| "CommunityGoal"
			| "Market"
			| "Outfitting"
			| "Shipyard"
	)
}
fn clears_station(event: &str) -> bool {
	matches!(
		event,
		"Undocked"
			| "StartJump"
			| "FSDJump"
			| "CarrierJump"
			| "CarrierJumpRequest"
			| "CarrierJumpCancelled"
			| "SupercruiseEntry"
			| "SupercruiseExit"
			| "DockingCancelled"
			| "DockingDenied"
			| "DockingRequested"
			| "DockingGranted"
			| "Liftoff"
			| "Touchdown"
			| "Died"
			| "Resurrect"
			| "Shutdown"
			| "Commander"
			| "JoinACrew"
			| "QuitACrew"
			| "EndCrewSession"
			| "Continued"
			| "BookTaxi"
			| "BookDropship"
			| "Embark"
			| "Disembark"
	)
}
/// Shared fixed policy for key enumeration. An unknown event name is not proof
/// of absence; only reviewed non-Market kinds can be discarded from that lookup.
pub(super) fn known_non_market(event: &str) -> bool {
	event != "Market"
		&& (header(event)
			|| neutral(event)
			|| clears_station(event)
			|| matches!(event, "LoadGame" | "Docked" | "Location"))
}
/// A single same-file header-to-Market segment, inclusive. This intentionally
/// cannot decide whether other matching observations exist before/after it.
/// Caller MUST NOT turn Candidate into verified context or normalize directly.
pub(super) fn evaluate(
	snapshot: &CompanionSnapshot,
	attachment: &MarketContextAttachmentV2,
	records: &[JournalRecord],
) -> Result<Verdict> {
	evaluate_limited(
		snapshot,
		attachment,
		records,
		MAX_SEGMENT_RECORDS,
		MAX_SEGMENT_BYTES,
	)
}
fn evaluate_limited(
	snapshot: &CompanionSnapshot,
	attachment: &MarketContextAttachmentV2,
	records: &[JournalRecord],
	record_cap: usize,
	byte_cap: usize,
) -> Result<Verdict> {
	if let Some(reason) = validate_segment(snapshot, attachment, records, record_cap, byte_cap)? {
		return Ok(Verdict::Deferred(reason));
	}
	let first = records.first().context("validated segment has no header")?;
	let mut offset = 0u64;
	let mut sequence = first.sequence;
	let mut previous = None::<String>;
	let mut header_world = None;
	let mut selected_world = None;
	let mut anchor = None::<(SystemAddress, SystemAddress)>;
	for (index, record) in records.iter().enumerate() {
		ensure!(
			record.event_id == record.expected_event_id(),
			"journal record identity mismatch"
		);
		if record.file_id != first.file_id
			|| record.byte_offset != offset
			|| record.sequence != sequence
			|| record.raw_line.len() > edda_journal_protocol::MAX_RECORD_BYTES
			|| !record.raw_line.ends_with('\n')
			|| record.raw_line[..record.raw_line.len() - 1].contains('\n')
		{
			return Ok(Verdict::Deferred(Deferral::IncompleteSegment));
		}
		offset = offset
			.checked_add(record.raw_line.len() as u64)
			.context("source offset overflow")?;
		let Ok(event) = serde_json::from_str::<Event>(&record.raw_line) else {
			return Ok(Verdict::Deferred(Deferral::MalformedEvent));
		};
		if event.event.len() > 128 || event.timestamp.len() > 64 {
			return Ok(Verdict::Deferred(Deferral::MalformedEvent));
		}
		let Ok(Some(time)) = normalized_time(Some(&event.timestamp)) else {
			return Ok(Verdict::Deferred(Deferral::InvalidClockOrder));
		};
		if previous.as_ref().is_some_and(|p| p > &time) {
			return Ok(Verdict::Deferred(Deferral::InvalidClockOrder));
		}
		previous = Some(time.clone());
		if index == 0 {
			if !header(&event.event) {
				return Ok(Verdict::Deferred(Deferral::IncompleteSegment));
			}
			selected_world = world(event.gameversion.as_deref(), &time);
			header_world = selected_world;
			if selected_world.is_none() {
				return Ok(Verdict::Deferred(Deferral::UnknownWorld));
			}
		} else if header(&event.event) {
			return Ok(Verdict::Deferred(Deferral::IncompleteSegment));
		} else if event.event == "LoadGame" {
			let loaded = world(event.gameversion.as_deref(), &time);
			if loaded.is_none() || loaded != header_world {
				return Ok(Verdict::Deferred(Deferral::UnknownWorld));
			}
			anchor = None;
			selected_world = loaded;
		} else if event.event == "Docked" || event.event == "Location" {
			anchor = if event.event == "Docked" || event.docked == Some(true) {
				let Ok(anchor) = event
					.market_id
					.as_ref()
					.zip(event.system_address.as_ref())
					.map(|(m, s)| Ok::<_, anyhow::Error>((m.get()?, s.get()?)))
					.transpose()
				else {
					return Ok(Verdict::Deferred(Deferral::MalformedEvent));
				};
				anchor
			} else {
				None
			};
		} else if clears_station(&event.event) {
			anchor = None;
			if matches!(event.event.as_str(), "Commander" | "Shutdown" | "Continued") {
				selected_world = None;
			}
		} else if !neutral(&event.event) {
			return Ok(Verdict::Deferred(Deferral::UnknownEvent));
		}
		if index + 1 == records.len() {
			return finish_candidate(snapshot, attachment, &event, &time, anchor, selected_world);
		}
		sequence = sequence
			.checked_add(1)
			.context("source sequence overflow")?;
	}
	Ok(Verdict::Deferred(Deferral::IncompleteSegment))
}

fn validate_segment(
	snapshot: &CompanionSnapshot,
	attachment: &MarketContextAttachmentV2,
	records: &[JournalRecord],
	record_cap: usize,
	byte_cap: usize,
) -> Result<Option<Deferral>> {
	ensure!(
		record_cap > 0
			&& record_cap <= MAX_SEGMENT_RECORDS
			&& byte_cap > 0
			&& byte_cap <= MAX_SEGMENT_BYTES,
		"invalid private segment budget"
	);
	ensure!(
		attachment.valid_for(snapshot),
		"companion wire/attachment binding mismatch"
	);
	if !attachment.mapping_supported() {
		return Ok(Some(Deferral::UnsupportedMapping));
	}
	if records.len() > record_cap {
		return Ok(Some(Deferral::LimitReached));
	}
	let bytes = records
		.iter()
		.try_fold(0usize, |sum, r| sum.checked_add(r.raw_line.len()))
		.context("segment byte overflow")?;
	if bytes > byte_cap {
		return Ok(Some(Deferral::LimitReached));
	}
	if records.iter().any(|r| {
		r.raw_line.len() > edda_journal_protocol::MAX_RECORD_BYTES
			|| r.file_id.is_empty()
			|| r.file_id.len() > 256
	}) {
		return Ok(Some(Deferral::LimitReached));
	}
	let (Some(first), Some(last)) = (records.first(), records.last()) else {
		return Ok(Some(Deferral::IncompleteSegment));
	};
	ensure!(
		attachment.fileheader.matches(first) && attachment.market_event.matches(last),
		"referenced segment identity mismatch"
	);
	if first.byte_offset != 0 || first.file_id.is_empty() || first.file_id.len() > 256 {
		return Ok(Some(Deferral::IncompleteSegment));
	}
	Ok(None)
}

#[derive(Deserialize)]
struct SnapshotAddress {
	#[serde(rename = "SystemAddress")]
	address: Option<SourceId>,
	#[serde(rename = "systemAddress")]
	lower: Option<SourceId>,
}

fn finish_candidate(
	snapshot: &CompanionSnapshot,
	attachment: &MarketContextAttachmentV2,
	event: &Event,
	time: &str,
	anchor: Option<(SystemAddress, SystemAddress)>,
	selected_world: Option<World>,
) -> Result<Verdict> {
	ensure!(
		event.event == "Market",
		"reference does not identify a Market event"
	);
	let expected: SystemAddress = attachment.market_id.parse()?;
	let Ok(market) = event.market_id.as_ref().map(SourceId::get).transpose() else {
		return Ok(Verdict::Deferred(Deferral::MalformedEvent));
	};
	ensure!(
		market == Some(expected),
		"Market observation identity mismatch"
	);
	let Ok(Some(original)) = normalized_time(Some(&attachment.original_timestamp)) else {
		return Ok(Verdict::Deferred(Deferral::InvalidClockOrder));
	};
	if time != original {
		return Ok(Verdict::Deferred(Deferral::InvalidClockOrder));
	}
	let Some((_, address)) = anchor.filter(|(m, _)| *m == expected) else {
		return Ok(Verdict::Deferred(Deferral::NoStationAnchor));
	};
	let Ok(raw) = serde_json::from_str::<SnapshotAddress>(&snapshot.content) else {
		return Ok(Verdict::Deferred(Deferral::MalformedEvent));
	};
	for claimed in [
		event.system_address.as_ref(),
		raw.address.as_ref(),
		raw.lower.as_ref(),
	]
	.into_iter()
	.flatten()
	{
		let Ok(claimed) = claimed.get() else {
			return Ok(Verdict::Deferred(Deferral::MalformedEvent));
		};
		if claimed != address {
			return Ok(Verdict::Deferred(Deferral::ConflictingAddress));
		}
	}
	let Some(world) = selected_world else {
		return Ok(Verdict::Deferred(Deferral::UnknownWorld));
	};
	Ok(Verdict::Candidate(Candidate {
		key: SystemKey { world, address },
		snapshot_sha256: snapshot.sha256.clone(),
	}))
}

#[cfg(test)]
#[path = "market_context_candidate_tests.rs"]
mod tests;
