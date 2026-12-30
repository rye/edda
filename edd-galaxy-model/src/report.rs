//! What one record or message says about a system, in Eddington's own terms.
//!
//! [`SystemReport`] is the root of everything here. [`eddn::read`](crate::eddn::read) and
//! [`spansh::read`](crate::spansh::read) make it. It is not all that is known about a
//! system: a message can be about a single body, and the report then has nothing else.
//!
//! # Missing values
//!
//! `None` means that the report doesn't tell: the source left the value out, or wrote
//! `null` or, for a code, an empty text. A value of the wrong type is an error of the
//! reader instead. Sometimes a source leaves a value out because there is nothing. Where
//! that is certain, the readers fill in the code 0, such as `none` for a planet without an
//! atmosphere. The fields say where `None` means something else.
//!
//! A list in an [`Option`] is empty if the source says that there is nothing. A list
//! without an [`Option`] is also empty if the source doesn't tell.
//!
//! # Groups of facts, and which one wins
//!
//! A source states some facts together, for example everything about the powers in a
//! system. Each such *group* is a struct with its own time, `observed_at`, because one
//! record can have facts from different days. All times are UTC. Which clock they come
//! from depends on the source:
//!
//! - EDDN: the time in the message, which the sender's computer wrote. Messages with a
//!   time that can't be right are refused: before the game came out, or more than a day
//!   ahead.
//! - Spansh: the time that the record has for the group, or else that of the body or
//!   station, or else that of the system. A time that can't be right counts as missing.
//!   If that of the system can't be right, it becomes the day on which the game came out,
//!   so that any other report is newer.
//!
//! [`Society`] and [`Scan`] have the flag `complete`, and [`StationReport`] has
//! [`is_complete`](StationReport::is_complete). It says whether the facts that define the
//! group are there. `edd-galaxy-store` merges such a group like this:
//!
//! | The new group is | What happens |
//! | --- | --- |
//! | complete, and newer than the last complete one | Its values replace the stored ones. Where it has `None`, the stored value stays. |
//! | complete, and there was no complete one yet | The same, however old it is. |
//! | complete, but older | It only fills in values that nobody reported yet. |
//! | incomplete | The same, and the time of the stored group doesn't change. |
//!
//! If two complete ones have the same time, [`Source::Eddn`] wins over
//! [`Source::Spansh`].
//!
//! Some fields differ from the table. The type, body and system of a station have rules of
//! their own. [`Orbit::mean_anomaly_deg`] is only true at the time of the scan. So a newer
//! complete scan replaces it even with `None`, and once there was a complete scan, an
//! older or incomplete one doesn't fill it in.
//!
//! The groups without a flag, such as [`Factions`], [`PowerReport`] and [`Market`],
//! always count as complete, and are replaced as a whole: a newer one wins even where a
//! value is `None` or a list is empty. Only a list that is `None` leaves the stored one.
//! One that is older or has the same time changes nothing, except that it can fill in
//! [`Market::prohibited`] and [`Signals::genera`] if nobody reported them yet.
//!
//! [`Claims`], [`Organism`], [`CodexSighting`] and [`SystemSignal`] have other rules.
//!
//! # Units
//!
//! Distances within a system are in light-seconds (ls) from the arrival star, sizes of
//! orbits in astronomical units (au), and sizes of bodies in kilometers. Days have 86,400
//! seconds, angles are in degrees, and prices in credits. The unit is in the name of most
//! fields. Where the game's journal uses another unit, the field says so.
//!
//! Numbers are rounded to an [`f32`], which has about seven digits.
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

/// A time in UTC. [`report`](self#groups-of-facts-and-which-one-wins) says whose clock it
/// is from.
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

/// Where a report came from. Databases store the numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(i16)]
pub enum Source {
	/// A record of a Spansh dump, which sums up many earlier reports.
	Spansh = 1,
	/// An EDDN message, which is what one player's program just reported.
	Eddn = 3,
}

/// Where the sender of a report was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Witness {
	/// In the system. Dumps pass on what such people reported.
	InSystem,
	/// Anywhere. They plotted a route through the system, and need not have been there.
	OnRoute,
	/// At a station. The report doesn't say in which system that is, so the caller looked
	/// up where the station was last: see [`Message`](crate::eddn::Message).
	AtStation {
		/// What [`can_move`] says of the station.
		can_move: bool,
	},
}

/// Whether a station with this type code can be in another system by now.
///
/// The codes are those of [`STATION_TYPE`](crate::vocabulary::STATION_TYPE). Carriers and
/// megaships can. So can a station of a new type, or one whose type is not known: pass
/// `None` for that.
#[must_use]
pub fn can_move(kind: Option<i16>) -> bool {
	matches!(kind, None | Some(7..=9 | FIRST_NEW_CODE..))
}

/// Whether a station with this code of [`STATION_TYPE`](crate::vocabulary::STATION_TYPE)
/// is on the ground of a planet or moon.
///
/// With code 11 it is not certain: the game writes `SurfaceStation` for some stations in
/// space too.
#[must_use]
pub fn is_on_ground(kind: i16) -> bool {
	matches!(kind, 10..=14 | 16)
}

/// What one message or record says about one system.
#[derive(Clone, Debug, PartialEq)]
pub struct SystemReport {
	/// The system that this is about.
	pub address: SystemAddress,
	/// The kind of source that it came from.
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
	/// Whether the name and the position may be those of another system.
	///
	/// Then don't store them, and don't add a system to the store because of this report.
	/// The name is only good to compare with the stored one: if they differ, the report is
	/// about another system than it says.
	///
	/// [`eddn::read`](crate::eddn::read) sets it for lists of signals in space, because
	/// the program that sends them adds the place. Set it yourself in a report that you
	/// make from a [`Message::Station`](crate::eddn::Message::Station).
	pub place_is_hearsay: bool,
	/// Population, government and economy. `None` if the report doesn't say anything
	/// about them.
	pub society: Option<Society>,
	/// The minor factions in the system, and their conflicts.
	pub factions: Option<Factions>,
	/// What the galactic powers have in the system. `None` if the report doesn't say
	/// anything about them.
	pub power: Option<PowerReport>,
	/// The number of stars, planets and moons in the system, whether or not somebody
	/// scanned them. It doesn't count barycenters, rings or the clusters of a belt.
	///
	/// EDDN: `BodyCount` of `FSSDiscoveryScan`, or `Count` of `FSSAllBodiesFound`.
	/// Spansh: `bodyCount`.
	pub body_count: Option<i16>,
	/// How many other things a scan of the system found, such as the clusters of a belt.
	///
	/// EDDN: `NonBodyCount` of `FSSDiscoveryScan`. Spansh doesn't have it.
	pub non_body_count: Option<i16>,
	/// The class of the star at which ships arrive, of
	/// [`BODY_CLASS`](crate::vocabulary::BODY_CLASS).
	///
	/// It comes from a scan of that star, or from a route, which has the class of each
	/// star on it.
	pub star_class: Option<Code>,
	/// One entry per body, by its ID in the system.
	///
	/// A body is also there if it is only mentioned as the parent of another one. Then it
	/// only has a kind, and perhaps a parent of its own.
	pub bodies: BTreeMap<i16, BodyReport>,
	/// Signals on rings that were scanned from close by. The message names the ring but
	/// not the ID of its body, so they are not in [`Ring::signals`]. Only from EDDN.
	pub ring_signals: Vec<RingSignals>,
	/// Life that somebody took a sample of. Only from EDDN.
	pub organisms: Vec<Organism>,
	/// Entries of the codex, the game's encyclopedia, that somebody logged here. Only
	/// from EDDN.
	pub codex: Vec<CodexSighting>,
	/// Stations, settlements and carriers. A record of Spansh has all that it knows, and
	/// a message of EDDN at most one. A station that is missing here can still exist.
	///
	/// Messages that don't have the system's address give a
	/// [`Message::Station`](crate::eddn::Message::Station) instead.
	pub stations: Vec<StationReport>,
	/// Signal sources in space that last for days or longer. Only from EDDN.
	pub signals: Vec<SystemSignal>,
	/// Carriers that somebody noticed among the signals of the system. Only from EDDN.
	pub carriers: Vec<CarrierSighting>,
	/// What the source said and the other fields can't hold. See [`Unmapped`] for what is
	/// not in here.
	pub unmapped: Vec<Unmapped>,
}

/// A fact that the model has no place for.
///
/// It shows what a source has added since the model was written. The readers leave out
/// what is known to be of no use, `null`, and unknown fields of some nested objects.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unmapped {
	/// What the fact is about, for example `body 4`, `station 123` (the market ID) or
	/// `codex entry 5`. Empty for the system.
	pub subject: Box<str>,
	/// The source's field, such as `rings.albedo`.
	pub path: Box<str>,
	/// The value as the source wrote it.
	pub value: Value,
}

/// The people of a system, and how they live.
///
/// These are the values of the system as a whole. Its factions and stations have their
/// own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Society {
	/// When this was so.
	pub observed_at: Time,
	/// Whether population, government, economy and security are all there.
	pub complete: bool,
	/// The number of people, and 0 for an uninhabited system.
	pub population: Option<i64>,
	/// A code of [`ALLEGIANCE`](crate::vocabulary::ALLEGIANCE), and 0 if the system has
	/// none.
	pub allegiance: Option<Code>,
	/// A code of [`GOVERNMENT`](crate::vocabulary::GOVERNMENT).
	pub government: Option<Code>,
	/// The main economy, a code of [`ECONOMY`](crate::vocabulary::ECONOMY).
	pub economy: Option<Code>,
	/// The second economy, a code of the same vocabulary.
	pub second_economy: Option<Code>,
	/// A code of [`SECURITY`](crate::vocabulary::SECURITY).
	pub security: Option<Code>,
}

/// Every minor faction in the system.
///
/// Minor factions are local groups that compete for influence over the people of a
/// system, and for its stations. The *powers* of [`PowerReport`] are something else.
#[derive(Clone, Debug, PartialEq)]
pub struct Factions {
	/// When this was so.
	pub observed_at: Time,
	/// The name of the faction that controls the system.
	pub controlling: Option<Box<str>>,
	/// The factions in the system. Empty if there are none.
	pub present: Vec<FactionPresence>,
	/// The conflicts between factions in the system.
	///
	/// EDDN: `Conflicts`, and empty if the message has none. Spansh doesn't report them,
	/// so `None`.
	pub conflicts: Option<Vec<Conflict>>,
}

/// One minor faction as it is in one system. In another system it can have other values.
#[derive(Clone, Debug, PartialEq)]
pub struct FactionPresence {
	/// The name. It is all that the sources have to identify a faction.
	pub name: Box<str>,
	/// A code of [`ALLEGIANCE`](crate::vocabulary::ALLEGIANCE).
	pub allegiance: Option<Code>,
	/// A code of [`GOVERNMENT`](crate::vocabulary::GOVERNMENT).
	pub government: Option<Code>,
	/// The faction's share of the influence in the system, from 0 to 1.
	pub influence: Option<f32>,
	/// What the source gives as the one state of the faction, `FactionState` in the
	/// journal. A code of [`FACTION_STATE`](crate::vocabulary::FACTION_STATE). The lists
	/// of states say more.
	pub state: Option<Code>,
	/// How content the faction's people are, a code of
	/// [`HAPPINESS`](crate::vocabulary::HAPPINESS). Only from EDDN.
	pub happiness: Option<Code>,
	/// The states that the faction is in, of the same vocabulary as
	/// [`state`](Self::state).
	pub active_states: Vec<Code>,
	/// The states that will start soon.
	pub pending_states: Vec<Code>,
	/// The states that ended lately.
	pub recovering_states: Vec<Code>,
}

/// A war, civil war or election between two minor factions of a system.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conflict {
	/// A code of [`CONFLICT_TYPE`](crate::vocabulary::CONFLICT_TYPE).
	pub kind: Option<Code>,
	/// How far it has come, a code of
	/// [`CONFLICT_STATUS`](crate::vocabulary::CONFLICT_STATUS). It is `concluded` where
	/// the journal leaves the text empty.
	pub status: Option<Code>,
	/// The two factions, in the order of the source.
	pub sides: [ConflictSide; 2],
}

/// One of the two factions of a [`Conflict`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConflictSide {
	/// The name of the faction.
	pub faction: Box<str>,
	/// What the side puts at stake, for example a station. The journal's `Stake`, and
	/// `None` also if that is empty.
	pub stake: Option<Box<str>>,
	/// The days of the conflict that this side has won so far.
	pub days_won: Option<i16>,
}

/// What the galactic powers have in a system.
///
/// Powers are large groups that players can pledge to. A power holds a system at a level,
/// from `exploited` over `fortified` to `stronghold`. Once a week the system can move to
/// another level, depending on what players did for and against the power.
#[derive(Clone, Debug, PartialEq)]
pub struct PowerReport {
	/// When this was so.
	pub observed_at: Time,
	/// The power that controls the system, a code of [`POWER`](crate::vocabulary::POWER).
	/// `None` if the source names none, as for a system that no power controls: see
	/// [`state`](Self::state).
	pub controlling: Option<Code>,
	/// The level of the system, or that no power controls it. A code of
	/// [`POWER_STATE`](crate::vocabulary::POWER_STATE).
	pub state: Option<Code>,
	/// The powers that the source lists for the system, each one once and in the order of
	/// the codes.
	pub present: Vec<Code>,
	/// Progress within the current level, where 0 is its lower end and 1 the next level.
	///
	/// The journal's `PowerplayStateControlProgress`, not corrected. It can be above 1. In
	/// a system that has fallen below its level the game writes a number in the thousands
	/// instead of a negative one. To correct it, subtract 2³² / `width`, where `width` is
	/// how many control points the level has from its lower end to the next level.
	/// `docs/POLITICS.md` has the widths.
	pub progress: Option<f32>,
	/// Control points that were won for the controlling power in the current week.
	///
	/// The journal's `PowerplayStateReinforcement`.
	pub reinforcement: Option<i32>,
	/// Control points that were won against the controlling power in the current week, and
	/// those that the system loses each week by itself.
	///
	/// The journal's `PowerplayStateUndermining`.
	pub undermining: Option<i32>,
	/// How far each power has come that tries to win a system without a controlling
	/// power. At 1 it has enough to win. The journal's `PowerplayConflictProgress`.
	pub contenders: Vec<(Code, f32)>,
}

/// The kinds of bodies. Databases store the numbers.
///
/// [`Scan::class`] says more, for example that a planet is a water world.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(i16)]
pub enum BodyKind {
	/// The point that two or more bodies orbit together. Nothing is there.
	Barycenter = 1,
	/// A star, which can also be a brown dwarf, a neutron star or a black hole.
	Star = 2,
	/// A planet or a moon. A moon has a planet among the bodies above it: see
	/// [`BodyReport::parent`].
	Planet = 3,
}

/// What a report says about one body.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BodyReport {
	/// `None` if the report doesn't tell, for example because it only lists signals.
	pub kind: Option<BodyKind>,
	/// The name. `None` also for barycenters, which have none in the game.
	pub name: Option<BodyName>,
	/// The ID of the body that this one orbits directly, which is often a barycenter.
	///
	/// `None` for the body in the center of the system, and if the report doesn't tell.
	pub parent: Option<i16>,
	/// The physical facts of the body.
	pub scan: Option<Scan>,
	/// The rings of the body, and the belts of a star. `None` if the source lists none.
	/// That can also mean that it doesn't know of them.
	pub rings: Option<Vec<Ring>>,
	/// What was found on the surface.
	pub signals: Option<Signals>,
	/// Whether others had been there before. Only from EDDN.
	pub claims: Option<Claims>,
}

/// What others had done at the body when somebody scanned it.
///
/// Each value is `None` if the message lacks it. `edd-galaxy-store` merges the values one
/// by one: a newer value wins, but once somebody has walked on the body, that stays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Claims {
	/// When the body was scanned.
	pub observed_at: Time,
	/// Whether somebody had already discovered it. The journal's `WasDiscovered`.
	pub discovered: Option<bool>,
	/// Whether somebody had already mapped its surface. The journal's `WasMapped`.
	pub mapped: Option<bool>,
	/// Whether somebody had already walked on it. The journal's `WasFootfalled`.
	pub footfall: Option<bool>,
}

/// The name of a body, without the part that the system's name gives.
///
/// Most bodies are called after their system: `Sol 4 a` is the designation `4 a` in the
/// system `Sol`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum BodyName {
	/// What follows the system's name. Empty if the names are equal.
	Designation(Box<str>),
	/// The whole name, which does not start with the name of the system. For example
	/// `Earth`.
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

/// The physical facts of a body.
///
/// EDDN has them from the events `Scan` and `ScanBaryCentre`, and Spansh from its record
/// of the body. Many only apply to one [`BodyKind`], and are `None` for the others. A
/// scan from far away has fewer facts than one from close by.
#[derive(Clone, Debug, PartialEq)]
pub struct Scan {
	/// When the body was scanned. For Spansh it is when the record of the body last
	/// changed.
	pub observed_at: Time,
	/// Whether the scan says what the body is.
	///
	/// A star needs its class and mass for that, a planet the same, and a barycenter the
	/// size of its orbit. Without a kind it is never complete.
	pub complete: bool,
	/// The distance from the arrival star at the time of the scan, in light-seconds. It
	/// changes as the body moves.
	///
	/// The journal's `DistanceFromArrivalLS`, and `distanceToArrival` of Spansh. Spansh's
	/// published schema says kilometers for it, but distances computed from the orbits
	/// agree with it in light-seconds: see `docs/design/GALAXY-ORBITS.md`. The crate
	/// `edd-sources` doesn't rely on that, and leaves the value of Spansh out.
	pub arrival_ls: Option<f32>,
	/// The class of the star or planet, a code of
	/// [`BODY_CLASS`](crate::vocabulary::BODY_CLASS).
	///
	/// For a star the digit is missing: see [`Scan::subclass`].
	pub class: Option<Code>,
	/// The digit of a star's spectral class, from 0 (hottest) to 9: the 2 of `G2`.
	pub subclass: Option<i16>,
	/// The luminosity class of a star, such as `V`. A code of
	/// [`LUMINOSITY`](crate::vocabulary::LUMINOSITY).
	pub luminosity: Option<Code>,
	/// Whether this is the arrival star. `None` for planets from EDDN.
	///
	/// Spansh says so itself. For EDDN it is a star with an [arrival
	/// distance](Self::arrival_ls) of exactly 0.
	pub main_star: Option<bool>,
	/// The age of a star, in millions of years.
	pub age_my: Option<i32>,
	/// How bright a star is in itself, as astronomers count it. Smaller is brighter.
	pub absolute_magnitude: Option<f32>,
	/// The mass of a star, in solar masses.
	pub mass_suns: Option<f32>,
	/// The mass of a planet, in Earth masses.
	pub mass_earths: Option<f32>,
	/// The radius, in kilometers. The journal has meters.
	pub radius_km: Option<f32>,
	/// The gravity at the surface, where 1 is that of Earth. The journal has m/s².
	pub gravity_g: Option<f32>,
	/// The temperature at the surface, in kelvins.
	pub temperature_k: Option<f32>,
	/// The pressure of the atmosphere at the surface, in atmospheres. The journal has
	/// pascals.
	pub pressure_atm: Option<f32>,
	/// The orbit around the parent.
	pub orbit: Orbit,
	/// The time of one rotation, in days of 24 hours. It is negative if the body turns
	/// the other way. The journal has seconds.
	pub rotation_days: Option<f32>,
	/// The tilt of the axis, in degrees. Both sources have radians.
	pub axial_tilt_deg: Option<f32>,
	/// Whether the body always turns the same side to its parent. `None` if the source
	/// can't tell, as for most stars.
	pub tidally_locked: Option<bool>,
	/// Whether ships can land on it.
	pub landable: Option<bool>,
	/// Whether the planet can be or was made habitable, a code of
	/// [`TERRAFORMING`](crate::vocabulary::TERRAFORMING). 0 if the source says that it
	/// can't.
	pub terraforming: Option<Code>,
	/// The volcanism of the planet, a code of
	/// [`VOLCANISM`](crate::vocabulary::VOLCANISM). 0 if there is none.
	pub volcanism: Option<Code>,
	/// The kind of atmosphere, a code of [`ATMOSPHERE`](crate::vocabulary::ATMOSPHERE).
	///
	/// 0 if there is none. `None` if it has no name, as for gas giants: [`Scan::gases`]
	/// can still have what it consists of.
	pub atmosphere: Option<Code>,
	/// How much the rings still hold for miners, a code of
	/// [`RESERVE`](crate::vocabulary::RESERVE).
	pub reserve: Option<Code>,
	/// What the solid part of the planet consists of.
	pub composition: Option<Composition>,
	/// The gases of the atmosphere in percent, in the order of [`GASES`]. `None` for a
	/// gas that the source doesn't list.
	pub gases: [Option<f32>; GASES.len()],
	/// The raw materials on the surface in percent, in the order of [`MATERIALS`]. `None`
	/// for a material that the source doesn't list.
	pub materials: [Option<f32>; MATERIALS.len()],
}

impl Scan {
	/// A scan at this time without any facts.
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

/// The orbit of a body around its parent, by the usual orbital elements. The angles are
/// in degrees.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Orbit {
	/// The time of one orbit, in days of 24 hours. It is negative if the body moves
	/// backward. The journal has seconds.
	pub period_days: Option<f32>,
	/// Half of the longest diameter of the orbit, in astronomical units. The journal has
	/// meters.
	///
	/// It is the size of the orbit around the parent, which can be a barycenter, and not
	/// the distance from a star.
	pub semi_major_axis_au: Option<f32>,
	/// How far the orbit is from a circle, which has 0. It is below 1.
	pub eccentricity: Option<f32>,
	/// The angle between the orbit and the plane of reference. Between 90 and 270 degrees
	/// the body moves the other way. A small negative angle can come as one just below
	/// 360.
	pub inclination_deg: Option<f32>,
	/// The angle from the ascending node to the point of the orbit that is nearest to the
	/// parent.
	pub periapsis_deg: Option<f32>,
	/// The direction in which the orbit crosses the plane of reference. That plane is not
	/// the same for the whole system: see `docs/design/GALAXY-ORBITS.md`.
	pub ascending_node_deg: Option<f32>,
	/// The place on the orbit at [`Scan::observed_at`]: 0 at the point nearest to the
	/// parent, and 180 after half a period.
	///
	/// Spansh can have it from an earlier time. Then the reader moves it on to the time of
	/// the scan, and gives `None` if the period is not known. It is worth nothing without
	/// that time, so a store has to replace both together.
	pub mean_anomaly_deg: Option<f32>,
}

/// What the solid part of a planet consists of, in percent. The journal has shares from 0
/// to 1.
///
/// It is only there if the source has all three.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Composition {
	/// Percent of rock.
	pub rock: f32,
	/// Percent of metal.
	pub metal: f32,
	/// Percent of ice.
	pub ice: f32,
}

/// The gases of [`Scan::gases`]. Databases have a column for each, with this name.
///
/// In this order: ammonia, argon, `carbon_dioxide`, helium, hydrogen, iron, methane,
/// neon, nitrogen, oxygen, silicates, `sulfur_dioxide` and water.
///
/// ```
/// use edd_galaxy_model::report::{GASES, Scan};
///
/// fn oxygen(scan: &Scan) -> Option<f32> {
///     let column = GASES.iter().position(|&gas| gas == "oxygen")?;
///     scan.gases[column]
/// }
/// ```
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

/// The raw materials of [`Scan::materials`]. Databases have a column for each, with this
/// name.
///
/// In this order: antimony, arsenic, cadmium, carbon, chromium, germanium, iron,
/// manganese, mercury, molybdenum, nickel, niobium, phosphorus, polonium, ruthenium,
/// selenium, sulfur, technetium, tellurium, tin, tungsten, vanadium, yttrium, zinc and
/// zirconium. [`GASES`] shows how to find one.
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
	/// Which ring of the body this is: 1 for `A Ring`, 2 for `B Ring`, 101 for `A Belt`.
	/// See [`FIRST_BELT`].
	///
	/// A ring with another kind of name gets the first number that is free in the list.
	/// Another report can give it another number, so compare the [`name`](Self::name).
	pub ordinal: i16,
	/// The full name, if it isn't the name of the body with the letter of the
	/// [`ordinal`](Self::ordinal).
	pub name: Option<Box<str>>,
	/// What the ring consists of, a code of
	/// [`RING_CLASS`](crate::vocabulary::RING_CLASS).
	pub class: Option<Code>,
	/// The mass, in megatonnes.
	pub mass_mt: Option<f32>,
	/// The distance of its inner edge from the center of the body, in kilometers. Both
	/// sources have meters.
	pub inner_radius_km: Option<f32>,
	/// The distance of its outer edge from the center of the body, in kilometers. Both
	/// sources have meters.
	pub outer_radius_km: Option<f32>,
	/// The ring's own ID, which the game counts together with the bodies. Only from
	/// Spansh.
	pub body_id: Option<i16>,
	/// What was found in the ring. From EDDN it comes as [`SystemReport::ring_signals`]
	/// instead.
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

/// What a scan found on a body, or in a ring: life, sites, or minerals to mine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signals {
	/// When this was reported.
	pub observed_at: Time,
	/// The number of signals of each kind, with codes of
	/// [`BODY_SIGNAL`](crate::vocabulary::BODY_SIGNAL).
	pub counts: Vec<(Code, i16)>,
	/// The genera of the life on the body, with codes of the same vocabulary, each one
	/// once.
	///
	/// `None` if the source doesn't list any, for example because the body was only
	/// scanned from afar. There can be life then: see [`Signals::counts`].
	pub genera: Option<Vec<Code>>,
}

/// Signals of a ring whose body is known only by name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RingSignals {
	/// The body that has the ring.
	pub body: BodyName,
	/// Which ring of the body it is: see [`Ring::ordinal`].
	pub ordinal: i16,
	/// The ring's own ID among the bodies of the system.
	pub ring_body_id: i16,
	/// What was found in it.
	pub signals: Signals,
}

/// A species that somebody sampled on a body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Organism {
	/// The body on which it lives.
	pub body_id: i16,
	/// When the sample was taken.
	pub observed_at: Time,
	/// The game's symbol for the species, such as `$Codex_Ent_Bacterial_01_Name;`.
	pub species: Box<str>,
	/// The game's symbol for the variant of the species.
	pub variant: Option<Box<str>>,
	/// The genus to which the species belongs, a code of
	/// [`BODY_SIGNAL`](crate::vocabulary::BODY_SIGNAL).
	pub genus: Option<Code>,
}

/// An entry of the game's codex that somebody logged in a system.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodexSighting {
	/// The game's number of the entry.
	pub entry_id: i64,
	/// The body at which it was logged. `None` also for something in space.
	pub body_id: Option<i16>,
	/// When it was logged.
	pub observed_at: Time,
	/// The game's symbol for the entry, such as
	/// `$Codex_Ent_Standard_Water_Geysers_Name;`.
	pub name: Option<Box<str>>,
	/// The game's symbol for the part of the codex that has the entry.
	pub category: Option<Box<str>>,
	/// The game's symbol for the chapter within that part.
	pub subcategory: Option<Box<str>>,
	/// The region of the galaxy in which it was logged, a code of
	/// [`CODEX_REGION`](crate::vocabulary::CODEX_REGION). It is not a region of
	/// [`names`](crate::names).
	pub region: Option<Code>,
}

/// A signal source in space, such as a resource site.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SystemSignal {
	/// A code of [`SYSTEM_SIGNAL`](crate::vocabulary::SYSTEM_SIGNAL).
	pub kind: Code,
	/// The name of a source that has one, such as a tourist beacon.
	pub name: Option<Box<str>>,
	/// How many of this kind and name one report listed.
	pub count: i16,
	/// When somebody in the system received the signal.
	pub seen_at: Time,
}

/// A carrier that somebody noticed in a system without docking at it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CarrierSighting {
	/// The call sign: `K7F-N1Y` for a player's carrier, and four characters for that of a
	/// squadron. It is the [`name`](StationReport::name) of the station.
	pub call_sign: Box<str>,
	/// The name that the owner gave to it, as the signal shows it. An owner can change
	/// it.
	pub name: Option<Box<str>>,
	/// When it was there.
	pub seen_at: Time,
}

/// What a report says about a station: anything with a market ID, also settlements on a
/// planet, carriers and construction sites.
///
/// Messages differ much in what they have. One that lists the goods of a market says
/// nothing about the services. Lists are `None` if the report doesn't have them, and
/// empty if there is nothing in them.
#[derive(Clone, Debug, PartialEq)]
pub struct StationReport {
	/// The game's market ID, which carriers keep when they move.
	pub id: i64,
	/// When this was reported. The market and the lists of goods have times of their own.
	pub observed_at: Time,
	/// The name. For a carrier it is the call sign.
	pub name: Option<Box<str>>,
	/// The name that people gave to it, if [`name`](Self::name) is a call sign or a
	/// symbol of the game. For example that of a carrier or of a colonization ship.
	pub given_name: Option<Box<str>>,
	/// A code of [`STATION_TYPE`](crate::vocabulary::STATION_TYPE). See [`can_move`] and
	/// [`is_on_ground`].
	pub kind: Option<Code>,
	/// The body on which it stands, or that it orbits.
	///
	/// Spansh lists such stations with the body. EDDN only gives it for stations on the
	/// ground.
	pub body_id: Option<i16>,
	/// The latitude on the body, in degrees.
	pub latitude_deg: Option<f32>,
	/// The longitude on the body, in degrees.
	pub longitude_deg: Option<f32>,
	/// Distance from the arrival star, in light-seconds. About Spansh see
	/// [`Scan::arrival_ls`].
	pub arrival_ls: Option<f32>,
	/// The name of the minor faction that controls it.
	pub faction: Option<Box<str>>,
	/// A code of [`ALLEGIANCE`](crate::vocabulary::ALLEGIANCE).
	pub allegiance: Option<Code>,
	/// A code of [`GOVERNMENT`](crate::vocabulary::GOVERNMENT).
	pub government: Option<Code>,
	/// The main economy, a code of [`ECONOMY`](crate::vocabulary::ECONOMY).
	pub economy: Option<Code>,
	/// Each economy with its strength, where 1 is full strength. Together they can be
	/// more than 1.
	pub economies: Option<Vec<(Code, f32)>>,
	/// What a visitor can do there, each one once. Codes of
	/// [`STATION_SERVICE`](crate::vocabulary::STATION_SERVICE).
	pub services: Option<Vec<Code>>,
	/// The landing pads.
	pub pads: Option<Pads>,
	/// Who may dock at a carrier, a code of
	/// [`DOCKING_ACCESS`](crate::vocabulary::DOCKING_ACCESS).
	pub docking_access: Option<Code>,
	/// What is unusual about the station, for example that it is damaged. A code of
	/// [`STATION_STATE`](crate::vocabulary::STATION_STATE). That has no code for a normal
	/// state, so most stations have `None`.
	pub state: Option<Code>,
	/// What the market trades.
	pub market: Option<Market>,
	/// The ship modules for sale, with codes of [`MODULE`](crate::vocabulary::MODULE).
	pub modules: Option<Stock>,
	/// The ships for sale, with codes of [`SHIP`](crate::vocabulary::SHIP).
	pub ships: Option<Stock>,
	/// What the bar of a carrier sells to commanders on foot. Only from EDDN.
	pub material_sales: Option<MaterialOffers>,
	/// What the bar of a carrier buys from them. Only from EDDN.
	pub material_purchases: Option<MaterialOffers>,
}

impl StationReport {
	/// A report about the station with this market ID, without any facts.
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

	/// Whether the report has name, type, services and landing pads.
	///
	/// A report from somebody who docked usually has them all. The market and the lists of
	/// goods don't matter here, because each is a group of its own.
	#[must_use]
	pub fn is_complete(&self) -> bool {
		self.name.is_some() && self.kind.is_some() && self.services.is_some() && self.pads.is_some()
	}
}

/// The number of landing pads of each size. A size that the source leaves out counts as
/// 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pads {
	/// Pads for small ships.
	pub small: i16,
	/// Pads for medium ships.
	pub medium: i16,
	/// Pads for large ships.
	pub large: i16,
}

/// Everything that a station trades.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Market {
	/// When somebody saw these prices.
	pub observed_at: Time,
	/// The goods, in the order of the source.
	pub items: Vec<MarketItem>,
	/// The goods that are illegal at the station. `None` if the source doesn't report it,
	/// so not that everything is allowed.
	pub prohibited: Option<Vec<Code>>,
}

/// One commodity at a market.
///
/// The prices are in credits per ton, seen from the player: they buy at `buy_price`. A
/// number that the source leaves out is 0.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MarketItem {
	/// A code of [`COMMODITY`](crate::vocabulary::COMMODITY).
	pub commodity: Code,
	/// What the station asks for, and 0 if it does not sell.
	pub buy_price: i32,
	/// What the station pays.
	pub sell_price: i32,
	/// The tons that the station has for sale.
	pub supply: i32,
	/// The tons that the station wants to buy.
	pub demand: i32,
}

/// Every module or ship that a station sells.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stock {
	/// When somebody saw this list.
	pub observed_at: Time,
	/// Each module or ship once, in the order of the codes. The field of
	/// [`StationReport`] says which vocabulary they are of.
	pub items: Vec<Code>,
}

/// Every material that a carrier sells, or every one that it buys.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MaterialOffers {
	/// When somebody saw this list.
	pub observed_at: Time,
	/// Each material once, in the order of the codes. Offers of which nothing is left are
	/// not here.
	pub items: Vec<MaterialOffer>,
}

/// One on-foot material that a carrier sells or buys.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MaterialOffer {
	/// A code of [`ONFOOT_MATERIAL`](crate::vocabulary::ONFOOT_MATERIAL).
	pub material: Code,
	/// The price of one unit, in credits.
	pub price: i32,
	/// How many are for sale, or how many the carrier still wants.
	pub quantity: i32,
}

impl SystemReport {
	/// When somebody was in the system, if the report proves that anybody was.
	///
	/// `None` for a plotted route, and for a report from a station that can move, because
	/// it can have left the system.
	#[must_use]
	pub fn seen_at(&self) -> Option<Time> {
		match self.witness {
			Witness::InSystem | Witness::AtStation { can_move: false } => Some(self.observed_at),
			Witness::OnRoute | Witness::AtStation { can_move: true } => None,
		}
	}

	/// An empty report, as from somebody who was in the system: see
	/// [`Witness::InSystem`].
	///
	/// Set [`witness`](Self::witness) if that is not so.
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
