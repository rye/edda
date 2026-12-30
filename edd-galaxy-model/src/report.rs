//! What one record or message says about a system, in Eddington's own terms.
//!
//! A source states some facts about some things at some time. Each group of
//! facts that a source always states together has its own time, and `None`
//! always means that the source said nothing.
//!
//! A group is complete if it has the facts that define it. Only a complete
//! group may replace an older one. An incomplete group fills in what is
//! missing.
mod codes;
use crate::{
	address::{SystemAddress, is_body_id},
	names::Naming,
	vocabulary::{Code, FIRST_NEW_CODE},
};
use chrono::{DateTime, Utc};
pub use codes::Visit;
use serde_json::Value;
use std::{
	collections::BTreeMap,
	sync::LazyLock,
	time::{Duration, SystemTime},
};

pub type Time = DateTime<Utc>;

pub(crate) fn parse_time(text: &str) -> Option<Time> {
	Some(DateTime::parse_from_rfc3339(text).ok()?.to_utc())
}

/// Whether a time can be right. Some senders have wrong clocks, and a report
/// from the future would win over every later one.
pub(crate) fn is_plausible_time(time: Time) -> bool {
	const DAY: Duration = Duration::from_hours(24);
	// Saves looking at the clock for every time in a dump.
	static START: LazyLock<Time> = LazyLock::new(|| SystemTime::now().into());
	time >= EARLIEST && (time <= *START || time <= DateTime::<Utc>::from(SystemTime::now() + DAY))
}

/// When the game came out. A system whose time cannot be right is dated so, and
/// any other report about it is newer.
pub(crate) const EARLIEST: Time = match DateTime::from_timestamp(1_418_688_000, 0) {
	Some(time) => time,
	None => DateTime::UNIX_EPOCH,
};

/// Where a report came from. The numbers are stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(i16)]
pub enum Source {
	Spansh = 1,
	Eddn = 3,
}

/// Where somebody was who sent a report about a system.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Witness {
	/// In the system. Dumps pass on what such people reported.
	InSystem,
	/// Anywhere. They plotted a route through the system.
	OnRoute,
	/// At a station that was in the system at some time. The report does not say
	/// where the station is now.
	AtStation {
		/// What [`can_move`] says of the station.
		can_move: bool,
	},
}

/// Whether a station with this type code can be in another system by now.
///
/// The codes are those of [`STATION_TYPE`](crate::vocabulary::STATION_TYPE). Carriers and
/// megaships can, and so can a station of which nobody knows what it is.
#[must_use]
pub fn can_move(kind: Option<i16>) -> bool {
	matches!(kind, None | Some(7..=9 | FIRST_NEW_CODE..))
}

/// Whether a station with this code of [`STATION_TYPE`](crate::vocabulary::STATION_TYPE)
/// is on the ground of a planet or moon.
#[must_use]
pub fn is_on_ground(kind: i16) -> bool {
	matches!(kind, 10..=14 | 16)
}

#[derive(Clone, Debug, PartialEq)]
pub struct SystemReport {
	pub address: SystemAddress,
	pub source: Source,
	/// When the report was made. [`SystemReport::seen_at`] says whether somebody was
	/// in the system then.
	pub observed_at: Time,
	/// Where the one who sent the report was.
	pub witness: Witness,
	/// The system's name and how it relates to the address.
	pub name: Option<(Box<str>, Naming)>,
	/// Light-years from Sol. The game places systems on a grid of 1/32
	/// light-year, so these are exact.
	pub position: Option<[f32; 3]>,
	/// The name and the position did not come from the one who made the report.
	/// They cannot introduce a system, and its row does not get them.
	///
	/// A program that relayed the report can have added them, and sometimes those
	/// are of another system. A store also sets this if it looked up the system
	/// itself, for a message that has only a station.
	pub place_is_hearsay: bool,
	pub society: Option<Society>,
	pub factions: Option<Factions>,
	pub power: Option<PowerReport>,
	pub body_count: Option<i16>,
	pub non_body_count: Option<i16>,
	/// The class of the star at which ships arrive.
	pub star_class: Option<Code>,
	/// One entry per body, by its ID in the system.
	pub bodies: BTreeMap<i16, BodyReport>,
	/// Signals on rings that are known only by their names.
	pub ring_signals: Vec<RingSignals>,
	pub organisms: Vec<Organism>,
	pub codex: Vec<CodexSighting>,
	pub stations: Vec<StationReport>,
	pub signals: Vec<SystemSignal>,
	/// Carriers that somebody noticed in the system.
	pub carriers: Vec<CarrierSighting>,
	pub unmapped: Vec<Unmapped>,
}

/// A fact that the model has no place for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unmapped {
	/// What the fact is about, such as `body 4`. Empty for the system.
	pub subject: Box<str>,
	/// The source's field, such as `rings.albedo`.
	pub path: Box<str>,
	pub value: Value,
}

/// The inhabited side of a system.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Society {
	pub observed_at: Time,
	pub complete: bool,
	pub population: Option<i64>,
	pub allegiance: Option<Code>,
	pub government: Option<Code>,
	pub economy: Option<Code>,
	pub second_economy: Option<Code>,
	pub security: Option<Code>,
}

/// Every minor faction in the system.
#[derive(Clone, Debug, PartialEq)]
pub struct Factions {
	pub observed_at: Time,
	pub controlling: Option<Box<str>>,
	pub present: Vec<FactionPresence>,
	/// `None` if the source does not report conflicts.
	pub conflicts: Option<Vec<Conflict>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FactionPresence {
	pub name: Box<str>,
	pub allegiance: Option<Code>,
	pub government: Option<Code>,
	/// Share of the system's population, from 0 to 1.
	pub influence: Option<f32>,
	pub state: Option<Code>,
	pub happiness: Option<Code>,
	pub active_states: Vec<Code>,
	pub pending_states: Vec<Code>,
	pub recovering_states: Vec<Code>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conflict {
	pub kind: Option<Code>,
	pub status: Option<Code>,
	pub sides: [ConflictSide; 2],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConflictSide {
	pub faction: Box<str>,
	/// What the side loses with the conflict.
	pub stake: Option<Box<str>>,
	pub days_won: Option<i16>,
}

/// The galactic powers in the system.
#[derive(Clone, Debug, PartialEq)]
pub struct PowerReport {
	pub observed_at: Time,
	pub controlling: Option<Code>,
	pub state: Option<Code>,
	pub present: Vec<Code>,
	/// Progress within the current state, where 1 is the next one.
	pub progress: Option<f32>,
	pub reinforcement: Option<i32>,
	pub undermining: Option<i32>,
	/// Progress of each power that contends for the system.
	pub contenders: Vec<(Code, f32)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(i16)]
pub enum BodyKind {
	Barycenter = 1,
	Star = 2,
	Planet = 3,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct BodyReport {
	pub kind: Option<BodyKind>,
	pub name: Option<BodyName>,
	/// The body that this one orbits.
	pub parent: Option<i16>,
	pub scan: Option<Scan>,
	/// `None` if the source does not say what rings the body has.
	pub rings: Option<Vec<Ring>>,
	pub signals: Option<Signals>,
	pub claims: Option<Claims>,
}

/// What others had done at the body when somebody scanned it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Claims {
	pub observed_at: Time,
	pub discovered: Option<bool>,
	pub mapped: Option<bool>,
	/// Whether somebody had walked on it.
	pub footfall: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum BodyName {
	/// What follows the system's name. Empty if the names are equal.
	Designation(Box<str>),
	Own(Box<str>),
}

impl BodyName {
	/// Splits a reported name.
	pub(crate) fn new(system: &str, body: &str) -> Self {
		match body.strip_prefix(system) {
			Some("") => Self::Designation("".into()),
			Some(rest) if rest.starts_with(' ') => Self::Designation(rest[1..].into()),
			_ => Self::Own(body.into()),
		}
	}
}

/// The facts that scanning a body gives.
#[derive(Clone, Debug, PartialEq)]
pub struct Scan {
	pub observed_at: Time,
	pub complete: bool,
	/// Distance from the arrival star, in light-seconds.
	pub arrival_ls: Option<f32>,
	pub class: Option<Code>,
	/// The digit of a star's spectral class.
	pub subclass: Option<i16>,
	pub luminosity: Option<Code>,
	pub main_star: Option<bool>,
	/// Age in millions of years.
	pub age_my: Option<i32>,
	pub absolute_magnitude: Option<f32>,
	/// The mass of a star, in solar masses.
	pub mass_suns: Option<f32>,
	/// The mass of a planet, in Earth masses.
	pub mass_earths: Option<f32>,
	pub radius_km: Option<f32>,
	pub gravity_g: Option<f32>,
	pub temperature_k: Option<f32>,
	pub pressure_atm: Option<f32>,
	pub orbit: Orbit,
	pub rotation_days: Option<f32>,
	pub axial_tilt_deg: Option<f32>,
	pub tidally_locked: Option<bool>,
	pub landable: Option<bool>,
	pub terraforming: Option<Code>,
	pub volcanism: Option<Code>,
	pub atmosphere: Option<Code>,
	pub reserve: Option<Code>,
	/// Percent of the planet's mass.
	pub composition: Option<Composition>,
	/// Percent of the atmosphere, in the order of [`GASES`].
	pub gases: [Option<f32>; GASES.len()],
	/// Percent of the surface, in the order of [`MATERIALS`].
	pub materials: [Option<f32>; MATERIALS.len()],
}

impl Scan {
	#[must_use]
	pub fn new(observed_at: Time) -> Self {
		Self {
			observed_at,
			complete: false,
			arrival_ls: None,
			class: None,
			subclass: None,
			luminosity: None,
			main_star: None,
			age_my: None,
			absolute_magnitude: None,
			mass_suns: None,
			mass_earths: None,
			radius_km: None,
			gravity_g: None,
			temperature_k: None,
			pressure_atm: None,
			orbit: Orbit::default(),
			rotation_days: None,
			axial_tilt_deg: None,
			tidally_locked: None,
			landable: None,
			terraforming: None,
			volcanism: None,
			atmosphere: None,
			reserve: None,
			composition: None,
			gases: [None; GASES.len()],
			materials: [None; MATERIALS.len()],
		}
	}

	/// Whether the scan says what the body is. Sources leave out some facts of
	/// a body that nobody scanned closely.
	pub(crate) fn defines(&self, kind: Option<BodyKind>) -> bool {
		match kind {
			Some(BodyKind::Barycenter) => self.orbit.semi_major_axis_au.is_some(),
			Some(BodyKind::Star) => self.class.is_some() && self.mass_suns.is_some(),
			Some(BodyKind::Planet) => self.class.is_some() && self.mass_earths.is_some(),
			None => false,
		}
	}
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Orbit {
	pub period_days: Option<f32>,
	pub semi_major_axis_au: Option<f32>,
	pub eccentricity: Option<f32>,
	pub inclination_deg: Option<f32>,
	pub periapsis_deg: Option<f32>,
	pub ascending_node_deg: Option<f32>,
	/// The place on the orbit at the time of the scan.
	pub mean_anomaly_deg: Option<f32>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Composition {
	pub rock: f32,
	pub metal: f32,
	pub ice: f32,
}

/// Gases of an atmosphere, as column names.
pub const GASES: [&str; 13] = [
	"ammonia",
	"argon",
	"carbon_dioxide",
	"helium",
	"hydrogen",
	"iron",
	"methane",
	"neon",
	"nitrogen",
	"oxygen",
	"silicates",
	"sulfur_dioxide",
	"water",
];

/// Raw materials on the surface of landable planets, as column names.
pub const MATERIALS: [&str; 25] = [
	"antimony",
	"arsenic",
	"cadmium",
	"carbon",
	"chromium",
	"germanium",
	"iron",
	"manganese",
	"mercury",
	"molybdenum",
	"nickel",
	"niobium",
	"phosphorus",
	"polonium",
	"ruthenium",
	"selenium",
	"sulfur",
	"technetium",
	"tellurium",
	"tin",
	"tungsten",
	"vanadium",
	"yttrium",
	"zinc",
	"zirconium",
];

/// A ring of a body or a belt of a star.
#[derive(Clone, Debug, PartialEq)]
pub struct Ring {
	/// 1 for `A Ring`, 2 for `B Ring`, 101 for `A Belt`. See [`FIRST_BELT`].
	pub ordinal: i16,
	/// The name, unless the ordinal and the body's name give it.
	pub name: Option<Box<str>>,
	pub class: Option<Code>,
	/// Mass in megatonnes.
	pub mass_mt: Option<f32>,
	pub inner_radius_km: Option<f32>,
	pub outer_radius_km: Option<f32>,
	/// The ring's own ID among the bodies of the system.
	pub body_id: Option<i16>,
	pub signals: Option<Signals>,
}

/// The first ordinal of belts. Rings start from 1.
pub const FIRST_BELT: i16 = 101;

/// The place of a ring: 1 for `A Ring`, 2 for `B Ring`, 101 for `A Belt`. The
/// flag tells whether the body's name and the ordinal give the name back.
pub(crate) fn ring_ordinal(body: &str, ring: &str) -> Option<(i16, bool)> {
	let (rest, kind) = ring.rsplit_once(' ')?;
	let first = match kind {
		"Ring" => 1,
		"Belt" => FIRST_BELT,
		_ => return None,
	};
	let (rest, letter) = match rest.rsplit_once(' ') {
		Some((rest, letter)) => (rest, letter),
		None => ("", rest),
	};
	let &[letter @ b'A'..=b'Z'] = letter.as_bytes() else {
		return None;
	};
	Some((first + i16::from(letter - b'A'), rest == body))
}

/// What surface scans found on a body or ring.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signals {
	pub observed_at: Time,
	/// The number of signals of each kind.
	pub counts: Vec<(Code, i16)>,
	/// `None` if nobody mapped the body closely enough to tell.
	pub genera: Option<Vec<Code>>,
}

/// Signals of a ring whose body is known only by name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RingSignals {
	pub body: BodyName,
	pub ordinal: i16,
	/// The ring's own ID among the bodies of the system.
	pub ring_body_id: i16,
	pub signals: Signals,
}

/// A species that somebody sampled on a body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Organism {
	pub body_id: i16,
	pub observed_at: Time,
	/// The game's symbols, such as `$Codex_Ent_Bacterial_01_Name;`.
	pub species: Box<str>,
	pub variant: Option<Box<str>>,
	pub genus: Option<Code>,
}

/// An entry of the game's codex that somebody logged in a system.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodexSighting {
	/// The game's number of the entry.
	pub entry_id: i64,
	pub body_id: Option<i16>,
	pub observed_at: Time,
	/// The game's symbols, such as `$Codex_Ent_Standard_Water_Geysers_Name;`.
	pub name: Option<Box<str>>,
	pub category: Option<Box<str>>,
	pub subcategory: Option<Box<str>>,
	pub region: Option<Code>,
}

/// A signal source in space, such as a resource site.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SystemSignal {
	pub kind: Code,
	/// The name of a source that has one, such as a tourist beacon.
	pub name: Option<Box<str>>,
	/// How many of this kind one report listed.
	pub count: i16,
	pub seen_at: Time,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CarrierSighting {
	pub call_sign: Box<str>,
	pub name: Option<Box<str>>,
	pub seen_at: Time,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StationReport {
	/// The game's market ID, which carriers keep when they move.
	pub id: i64,
	pub observed_at: Time,
	pub name: Option<Box<str>>,
	/// The name of a colonization ship or carrier, if `name` is a symbol or
	/// call sign.
	pub given_name: Option<Box<str>>,
	pub kind: Option<Code>,
	pub body_id: Option<i16>,
	pub latitude_deg: Option<f32>,
	pub longitude_deg: Option<f32>,
	/// Distance from the arrival star, in light-seconds.
	pub arrival_ls: Option<f32>,
	pub faction: Option<Box<str>>,
	pub allegiance: Option<Code>,
	pub government: Option<Code>,
	pub economy: Option<Code>,
	/// Each economy with its strength, where 1 is full strength.
	pub economies: Option<Vec<(Code, f32)>>,
	pub services: Option<Vec<Code>>,
	pub pads: Option<Pads>,
	pub docking_access: Option<Code>,
	pub state: Option<Code>,
	pub market: Option<Market>,
	pub modules: Option<Stock>,
	pub ships: Option<Stock>,
	/// What the bar of a carrier sells to commanders on foot.
	pub material_sales: Option<MaterialOffers>,
	/// What the bar of a carrier buys from them.
	pub material_purchases: Option<MaterialOffers>,
}

impl StationReport {
	#[must_use]
	pub fn new(id: i64, observed_at: Time) -> Self {
		Self {
			id,
			observed_at,
			name: None,
			given_name: None,
			kind: None,
			body_id: None,
			latitude_deg: None,
			longitude_deg: None,
			arrival_ls: None,
			faction: None,
			allegiance: None,
			government: None,
			economy: None,
			economies: None,
			services: None,
			pads: None,
			docking_access: None,
			state: None,
			market: None,
			modules: None,
			ships: None,
			material_sales: None,
			material_purchases: None,
		}
	}

	/// Whether this is everything that docking at the station tells.
	#[must_use]
	pub fn is_complete(&self) -> bool {
		self.name.is_some() && self.kind.is_some() && self.services.is_some() && self.pads.is_some()
	}
}

/// The number of landing pads of each size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pads {
	pub small: i16,
	pub medium: i16,
	pub large: i16,
}

/// Everything that a station trades.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Market {
	pub observed_at: Time,
	pub items: Vec<MarketItem>,
	/// `None` if the source does not report it.
	pub prohibited: Option<Vec<Code>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MarketItem {
	pub commodity: Code,
	/// What the station asks for, and 0 if it does not sell.
	pub buy_price: i32,
	/// What the station pays.
	pub sell_price: i32,
	pub supply: i32,
	pub demand: i32,
}

/// Every module or ship that a station sells.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stock {
	pub observed_at: Time,
	pub items: Vec<Code>,
}

/// Every material that a carrier sells, or every one that it buys.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MaterialOffers {
	pub observed_at: Time,
	pub items: Vec<MaterialOffer>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MaterialOffer {
	pub material: Code,
	pub price: i32,
	/// How many are for sale, or how many the carrier still wants.
	pub quantity: i32,
}

impl SystemReport {
	/// When somebody was in the system, if the report proves that anybody was. This
	/// is the only rule for when a system was last seen, whatever the source.
	#[must_use]
	pub fn seen_at(&self) -> Option<Time> {
		match self.witness {
			Witness::InSystem | Witness::AtStation { can_move: false } => Some(self.observed_at),
			Witness::OnRoute | Witness::AtStation { can_move: true } => None,
		}
	}

	#[must_use]
	pub fn new(address: SystemAddress, source: Source, observed_at: Time) -> Self {
		Self {
			address,
			source,
			observed_at,
			witness: Witness::InSystem,
			name: None,
			position: None,
			place_is_hearsay: false,
			society: None,
			factions: None,
			power: None,
			body_count: None,
			non_body_count: None,
			star_class: None,
			bodies: BTreeMap::new(),
			ring_signals: Vec::new(),
			organisms: Vec::new(),
			codex: Vec::new(),
			stations: Vec::new(),
			signals: Vec::new(),
			carriers: Vec::new(),
			unmapped: Vec::new(),
		}
	}

	/// Adds the bodies that a chain of parents mentions, from the nearest to the
	/// root, and returns the nearest one. Sources often leave barycenters out.
	/// A chain with an ID that no body can have says nothing.
	pub(crate) fn add_ancestors(&mut self, chain: &[(BodyKind, i16)]) -> Option<i16> {
		if !chain.iter().all(|&(_, id)| is_body_id(id)) {
			return None;
		}
		for (place, &(kind, id)) in chain.iter().enumerate() {
			let parent = chain.get(place + 1).map(|&(_, parent)| parent);
			let body = self.bodies.entry(id).or_default();
			body.kind.get_or_insert(kind);
			if body.parent.is_none() && parent != Some(id) {
				body.parent = parent;
			}
		}
		chain.first().map(|&(_, parent)| parent)
	}
}
