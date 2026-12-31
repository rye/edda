//! Reads the messages of EDDN, the network on which players' programs share what they
//! see.
//!
//! A message is a JSON object, called an *envelope*, with three parts. `$schemaRef` names
//! the kind of message. `header` says which program sent it and for which version of the
//! game. `message` has the facts, often an event of the game's journal. [`read`] turns it
//! into a [`Message`].
//!
//! The programs send what the game wrote on somebody's computer. So the times are of that
//! computer, and a program can make mistakes, for example attach the wrong system.
//! [`read`] doesn't accept a message whose address, name and position contradict each
//! other.
//!
//! | Schema | What it gives |
//! | --- | --- |
//! | `journal/1`, events `FSDJump`, `Location` and `CarrierJump` | Society, factions and powers, and the station if the sender was docked |
//! | `journal/1`, event `Docked` | The station |
//! | `journal/1`, event `Scan` | A body with its rings. For a ring or belt cluster only the bodies above it. |
//! | `journal/1`, event `SAASignalsFound`, and `fssbodysignals/1` | Signals of a body or ring |
//! | `scanbarycentre/1` | The orbit of a barycenter |
//! | `fssdiscoveryscan/1`, `fssallbodiesfound/1` | The number of bodies |
//! | `fsssignaldiscovered/1` | Signals and carriers in space |
//! | `navroute/1` | The systems of a route, with the class of their stars |
//! | `approachsettlement/1` | A settlement, or something else on the ground with a market ID |
//! | `scanorganic/1` | A species |
//! | `codexentry/1` | An entry of the codex |
//! | `navbeaconscan/1` | Only that somebody was in the system |
//! | `commodity/3`, `outfitting/2`, `outfitting/3`, `shipyard/2` | [`Message::Station`] with the name of the system |
//! | `fcmaterials_journal/1`, `fcmaterials_capi/1`, `dockinggranted/1`, `dockingdenied/1` | [`Message::Station`] without it |
//!
//! ```
//! use edd_galaxy_model::eddn::{self, Message};
//!
//! let envelope = br#"{
//!     "$schemaRef": "https://eddn.edcd.io/schemas/fssdiscoveryscan/1",
//!     "header": {"gameversion": "4.1.0.0", "uploaderID": "somebody"},
//!     "message": {
//!         "timestamp": "2026-01-02T03:04:05Z",
//!         "event": "FSSDiscoveryScan",
//!         "SystemName": "Col 359 Sector IL-V c3-9",
//!         "SystemAddress": 2557351138058,
//!         "StarPos": [-251.25, 130.75, 294.6875],
//!         "BodyCount": 12,
//!         "NonBodyCount": 3
//!     }
//! }"#;
//! match eddn::read(envelope)? {
//!     Message::Systems(reports) => assert_eq!(reports[0].body_count, Some(12)),
//!     Message::Station { station, .. } => println!("only about station {}", station.id),
//!     Message::Nothing(reason) => println!("ignored: {reason}"),
//! }
//! # Ok::<_, anyhow::Error>(())
//! ```
use crate::{
	address::{SystemAddress, is_body_id},
	names::{Naming, address_of, naming},
	report::{
		BodyKind, BodyName, CarrierSighting, Claims, CodexSighting, Composition, Conflict,
		ConflictSide, FactionPresence, Factions, Market, MarketItem, MaterialOffer, MaterialOffers,
		Orbit, Organism, Pads, PowerReport, Ring, RingSignals, Scan, Signals, Society, Source,
		StationReport, Stock, SystemReport, SystemSignal, Time, Unmapped, Witness, is_on_ground,
		is_plausible_time, parse_time, ring_ordinal,
	},
	source::{Pairs, Text, source},
	units::{GRAVITY_G, METERS_PER_AU, PASCALS_PER_ATM, SECONDS_PER_DAY, on_grid, real},
	vocabulary::{
		ALLEGIANCE, ATMOSPHERE, BODY_CLASS, BODY_SIGNAL, CODEX_REGION, COMMODITY, CONFLICT_STATUS,
		CONFLICT_TYPE, Code, DOCKING_ACCESS, ECONOMY, FACTION_STATE, GAS, GOVERNMENT, HAPPINESS,
		LUMINOSITY, MATERIAL, MODULE, ONFOOT_MATERIAL, POWER, POWER_STATE, RESERVE, RING_CLASS,
		SECURITY, SHIP, STATION_SERVICE, STATION_STATE, STATION_TYPE, SYSTEM_SIGNAL, TERRAFORMING,
		VOLCANISM, Vocabulary,
	},
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::value::RawValue;
use std::collections::{BTreeMap, BTreeSet};

/// What a message says.
///
/// To merge a [`Message::Station`], find the address of its system and make a report. How
/// to find it depends on what the message has:
///
/// - The name of the system: look for the system with that name.
/// - No name: look up where the station was last. If the station can move, the report
///   doesn't prove that anybody is in that system now, so set another [`Witness`].
///
/// ```
/// use edd_galaxy_model::{
///     address::SystemAddress,
///     report::{Source, StationReport, SystemReport, Unmapped, Witness, can_move},
///     vocabulary::Code,
/// };
///
/// /// `is_named` tells whether the message had the name of the system.
/// fn report_of(
///     address: SystemAddress,
///     is_named: bool,
///     station: StationReport,
///     unmapped: Vec<Unmapped>,
/// ) -> SystemReport {
///     let mut report = SystemReport::new(address, Source::Eddn, station.observed_at);
///     if !is_named {
///         // The type can also come from an earlier report about the station.
///         let kind = station.kind.as_ref().and_then(Code::known);
///         report.witness = Witness::AtStation { can_move: can_move(kind) };
///     }
///     report.place_is_hearsay = true;
///     report.stations.push(station);
///     report.unmapped = unmapped;
///     report
/// }
/// ```
#[derive(Clone, Debug, PartialEq)]
pub enum Message {
	/// Facts about systems, usually about one.
	///
	/// A route has a report for each system on it, in the order of the route, and can be
	/// empty.
	Systems(Vec<SystemReport>),
	/// A station in a system that the message only names, or does not name at all. See
	/// [`Message`] for what to do with it.
	Station {
		/// The name of the system, which is not always unique. Lists of goods, modules
		/// and ships have it. The messages about requests to dock and about the bar of a
		/// carrier don't.
		system: Option<Box<str>>,
		/// What the message says about the station.
		station: Box<StationReport>,
		/// What the message has and the model has no place for.
		unmapped: Vec<Unmapped>,
	},
	/// The message has nothing for the model, for the reason given. That is not an error.
	///
	/// The reasons are, for example, [`TEST`], [`MISPLACED`], [`UNKNOWN_SCHEMA`] and
	/// [`UNKNOWN_EVENT`]. Another one is that the message is from the *legacy* version of
	/// the game, whose galaxy is not the one that this model describes: see [`is_live`].
	Nothing(&'static str),
}

/// Why a message has [`Message::Nothing`]: senders mark it as a test.
pub const TEST: &str = "a test message";
/// Why a message has [`Message::Nothing`]: it lists signals, and its system's name or
/// position contradicts the address.
///
/// Programs can attach the system that the player just left. Then nobody can say where
/// the signals are.
pub const MISPLACED: &str = "a signal list attached to the wrong system";
/// Why a message has [`Message::Nothing`]: the model does not know the schema. New kinds
/// of messages show up here first.
pub const UNKNOWN_SCHEMA: &str = "an unknown schema";
/// Why a message has [`Message::Nothing`]: it is an event of the journal that the model
/// does not read.
pub const UNKNOWN_EVENT: &str = "an event without facts for the model";

#[derive(Deserialize)]
struct Envelope<'a> {
	#[serde(rename = "$schemaRef", borrow)]
	schema: Text<'a>,
	#[serde(borrow)]
	header: Header<'a>,
	#[serde(borrow)]
	message: &'a RawValue,
}

#[derive(Deserialize)]
struct Header<'a> {
	#[serde(rename = "gameversion", borrow, default)]
	game_version: Option<Text<'a>>,
}

#[derive(Deserialize)]
struct Event<'a> {
	#[serde(borrow, default)]
	event: Option<Text<'a>>,
}

source! {
	struct Jump {
		"timestamp" => observed_at: Text<'a>,
		"StarSystem" => system: Text<'a>,
		"SystemAddress" => address: u64,
		"StarPos" => position: [f64; 3],
		"Population" => population: i64,
		"SystemAllegiance" => allegiance: Text<'a>,
		"SystemGovernment" => government: Text<'a>,
		"SystemEconomy" => economy: Text<'a>,
		"SystemSecondEconomy" => second_economy: Text<'a>,
		"SystemSecurity" => security: Text<'a>,
		"SystemFaction" => controlling_faction: NamedFaction<'a>,
		"Factions" => factions: Vec<Faction<'a>>,
		"Conflicts" => conflicts: Vec<RawConflict<'a>>,
		"ControllingPower" => controlling_power: Text<'a>,
		"Powers" => powers: Vec<Text<'a>>,
		"PowerplayState" => power_state: Text<'a>,
		"PowerplayStateControlProgress" => power_progress: f64,
		"PowerplayStateReinforcement" => reinforcement: i32,
		"PowerplayStateUndermining" => undermining: i32,
		"PowerplayConflictProgress" => contenders: Vec<Contender<'a>>,
		"Docked" => docked: bool,
		"MarketID" => market_id: i64,
		"StationName" => station_name: Text<'a>,
		"StationType" => station_type: Text<'a>,
		"StationFaction" => station_faction: NamedFaction<'a>,
		"StationGovernment" => station_government: Text<'a>,
		"StationAllegiance" => station_allegiance: Text<'a>,
		"StationEconomy" => station_economy: Text<'a>,
		"StationEconomies" => station_economies: Vec<EconomyShare<'a>>,
		"StationServices" => station_services: Vec<Text<'a>>,
		"StationState" => station_state: Text<'a>,
		"DistFromStarLS" => arrival: f64,
		"LandingPads" => pads: RawPads<'a>,
		// Any number, so that a strange one doesn't cost the rest of the message.
		"BodyID" => body_id: i64,
		"BodyType" => body_type: Text<'a>,
	}
	// How the sender traveled, and the name of the body.
	ignore "event", "horizons", "odyssey", "Body", "Taxi", "Multicrew", "OnFoot", "InSRV";

	struct NamedFaction { "Name" => name: Text<'a>, }
	ignore "FactionState";

	struct Faction {
		"Name" => name: Text<'a>,
		"Allegiance" => allegiance: Text<'a>,
		"Government" => government: Text<'a>,
		"Influence" => influence: f64,
		"Happiness" => happiness: Text<'a>,
		"FactionState" => state: Text<'a>,
		"ActiveStates" => active: Vec<FactionState<'a>>,
		"PendingStates" => pending: Vec<FactionState<'a>>,
		"RecoveringStates" => recovering: Vec<FactionState<'a>>,
	}

	// The trend is always zero.
	struct FactionState { "State" => state: Text<'a>, }
	ignore "Trend";

	struct RawConflict {
		"WarType" => kind: Text<'a>,
		"Status" => status: Text<'a>,
		"Faction1" => first: RawSide<'a>,
		"Faction2" => second: RawSide<'a>,
	}

	struct RawSide { "Name" => name: Text<'a>, "Stake" => stake: Text<'a>, "WonDays" => days_won: i16, }

	struct Contender { "Power" => power: Text<'a>, "ConflictProgress" => progress: f64, }

	struct EconomyShare { "Name" => name: Text<'a>, "Proportion" => share: f64, }

	struct RawPads { "Small" => small: i16, "Medium" => medium: i16, "Large" => large: i16, }

	struct RawScan {
		"timestamp" => observed_at: Text<'a>,
		"StarSystem" => system: Text<'a>,
		"SystemAddress" => address: u64,
		"StarPos" => position: [f64; 3],
		"BodyID" => id: i16,
		"BodyName" => name: Text<'a>,
		"Parents" => parents: Vec<Pairs<'a, i16>>,
		"DistanceFromArrivalLS" => arrival: f64,
		"StarType" => star_class: Text<'a>,
		"Subclass" => subclass: i16,
		"Luminosity" => luminosity: Text<'a>,
		"StellarMass" => mass_suns: f64,
		"Age_MY" => age: i32,
		"AbsoluteMagnitude" => absolute_magnitude: f64,
		"PlanetClass" => planet_class: Text<'a>,
		"MassEM" => mass_earths: f64,
		"Radius" => radius_m: f64,
		"SurfaceGravity" => gravity: f64,
		"SurfaceTemperature" => temperature: f64,
		"SurfacePressure" => pressure: f64,
		"OrbitalPeriod" => period: f64,
		"SemiMajorAxis" => semi_major_axis: f64,
		"Eccentricity" => eccentricity: f64,
		"OrbitalInclination" => inclination: f64,
		"Periapsis" => periapsis: f64,
		"AscendingNode" => ascending_node: f64,
		"MeanAnomaly" => mean_anomaly: f64,
		"RotationPeriod" => rotation: f64,
		"AxialTilt" => axial_tilt: f64,
		"TidalLock" => tidally_locked: bool,
		"Landable" => landable: bool,
		"TerraformState" => terraforming: Text<'a>,
		"Volcanism" => volcanism: Text<'a>,
		"Atmosphere" => atmosphere: Text<'a>,
		"AtmosphereType" => atmosphere_type: Text<'a>,
		"AtmosphereComposition" => gases: Vec<Share<'a>>,
		"Composition" => composition: Solid<'a>,
		"Materials" => materials: Vec<Share<'a>>,
		"ReserveLevel" => reserve: Text<'a>,
		"Rings" => rings: Vec<RawRing<'a>>,
		"WasDiscovered" => discovered: bool,
		"WasMapped" => mapped: bool,
		"WasFootfalled" => footfall: bool,
	}
	ignore "event", "horizons", "odyssey", "ScanType";

	struct Share { "Name" => name: Text<'a>, "Percent" => percent: f64, }

	struct Solid { "Rock" => rock: f64, "Metal" => metal: f64, "Ice" => ice: f64, }

	struct RawRing {
		"Name" => name: Text<'a>,
		"RingClass" => class: Text<'a>,
		"MassMT" => mass: f64,
		"InnerRad" => inner_radius_m: f64,
		"OuterRad" => outer_radius_m: f64,
	}

	struct BodySignals {
		"timestamp" => observed_at: Text<'a>,
		"StarSystem" => system: Text<'a>,
		"SystemAddress" => address: u64,
		"StarPos" => position: [f64; 3],
		"BodyID" => id: i16,
		"BodyName" => name: Text<'a>,
		"Signals" => signals: Vec<SignalCount<'a>>,
		"Genuses" => genera: Vec<RawGenus<'a>>,
	}
	ignore "event", "horizons", "odyssey";

	struct SignalCount { "Type" => kind: Text<'a>, "Count" => count: i16, }
	ignore "Type_Localised";

	struct RawGenus { "Genus" => genus: Text<'a>, }
	ignore "Genus_Localised";

	struct SystemScan {
		"timestamp" => observed_at: Text<'a>,
		"StarSystem" => system: Text<'a>,
		"SystemName" => system_name: Text<'a>,
		"SystemAddress" => address: u64,
		"StarPos" => position: [f64; 3],
		"BodyCount" => body_count: i16,
		"NonBodyCount" => non_body_count: i16,
		"Count" => count: i16,
		"signals" => signals: Vec<RawSystemSignal<'a>>,
	}
	// A beacon counts belt clusters among its bodies.
	ignore "event", "horizons", "odyssey", "NumBodies";

	struct RawSystemSignal {
		"SignalName" => name: Text<'a>,
		"SignalType" => kind: Text<'a>,
		"IsStation" => is_station: bool,
		"USSType" => unidentified_kind: Text<'a>,
	}
	// What caused a conflict zone or a short-lived source.
	ignore "timestamp", "ThreatLevel", "SpawningFaction", "SpawningState", "SpawningPower",
		"OpposingPower";

	struct RawRoute { "timestamp" => observed_at: Text<'a>, "Route" => route: Vec<Hop<'a>>, }
	ignore "event", "horizons", "odyssey";

	struct Hop {
		"StarSystem" => system: Text<'a>,
		"SystemAddress" => address: u64,
		"StarPos" => position: [f64; 3],
		"StarClass" => star_class: Text<'a>,
	}

	struct Settlement {
		"timestamp" => observed_at: Text<'a>,
		"StarSystem" => system: Text<'a>,
		"SystemAddress" => address: u64,
		"StarPos" => position: [f64; 3],
		"BodyID" => body_id: i16,
		"MarketID" => market_id: i64,
		"Name" => name: Text<'a>,
		"Latitude" => latitude: f64,
		"Longitude" => longitude: f64,
		"StationFaction" => faction: NamedFaction<'a>,
		"StationGovernment" => government: Text<'a>,
		"StationAllegiance" => allegiance: Text<'a>,
		"StationEconomy" => economy: Text<'a>,
		"StationEconomies" => economies: Vec<EconomyShare<'a>>,
		"StationServices" => services: Vec<Text<'a>>,
	}
	ignore "event", "horizons", "odyssey", "BodyName";

	struct OrganicScan {
		"timestamp" => observed_at: Text<'a>,
		"StarSystem" => system: Text<'a>,
		"SystemAddress" => address: u64,
		"StarPos" => position: [f64; 3],
		"BodyID" => body_id: i16,
		"ScanType" => step: Text<'a>,
		"Species" => species: Text<'a>,
		"Variant" => variant: Text<'a>,
		"Genus" => genus: Text<'a>,
	}
	// Where on the surface the sample was taken is not kept.
	ignore "event", "horizons", "odyssey", "BodyName", "Latitude", "Longitude";

	// Which pad was free, or why the ship could not land, is about the ship.
	struct Docking {
		"timestamp" => observed_at: Text<'a>,
		"MarketID" => market_id: i64,
		"StationName" => name: Text<'a>,
		"StationType" => station_type: Text<'a>,
	}
	ignore "event", "horizons", "odyssey", "LandingPad", "Reason";

	// What the sender was paid, and where on the surface they were.
	struct CodexEntry {
		"timestamp" => observed_at: Text<'a>,
		"System" => system: Text<'a>,
		"SystemAddress" => address: u64,
		"StarPos" => position: [f64; 3],
		"BodyID" => body_id: i16,
		"EntryID" => entry_id: i64,
		"Name" => name: Text<'a>,
		"Category" => category: Text<'a>,
		"SubCategory" => subcategory: Text<'a>,
		"Region" => region: Text<'a>,
	}
	ignore "event", "horizons", "odyssey", "BodyName", "Latitude", "Longitude",
		"NearestDestination", "VoucherAmount", "Traits";

	struct Trade {
		"timestamp" => observed_at: Text<'a>,
		"systemName" => system: Text<'a>,
		"stationName" => station: Text<'a>,
		"stationType" => station_type: Text<'a>,
		"marketId" => market_id: i64,
		"carrierDockingAccess" => docking_access: Text<'a>,
		"commodities" => commodities: Vec<RawCommodity<'a>>,
		"prohibited" => prohibited: Vec<Text<'a>>,
		"economies" => economies: Vec<MarketEconomy<'a>>,
		"modules" => modules: Vec<RawModule<'a>>,
		"ships" => ships: Vec<Text<'a>>,
	}
	ignore "horizons", "odyssey", "allowCobraMkIV";

	struct MarketEconomy { "name" => name: Text<'a>, "proportion" => share: f64, }

	// The average price, the brackets and the flags follow from other facts.
	struct RawCommodity {
		"name" => name: Text<'a>,
		"buyPrice" => buy_price: i32,
		"sellPrice" => sell_price: i32,
		"stock" => supply: i32,
		"demand" => demand: i32,
	}
	ignore "meanPrice", "stockBracket", "demandBracket", "statusFlags";

	struct Materials {
		"timestamp" => observed_at: Text<'a>,
		"MarketID" => market_id: i64,
		"CarrierID" => call_sign: Text<'a>,
		"CarrierName" => name: Text<'a>,
		"Items" => items: &'a RawValue,
	}
	ignore "event", "horizons", "odyssey";

	// An entry of the journal, in one list of sales and purchases.
	struct Order {
		"Name" => name: Text<'a>,
		"Price" => price: i32,
		"Stock" => stock: i32,
		"Demand" => demand: i32,
	}
	ignore "id", "Name_Localised";

	// The interface for companion apps has a list for each side.
	struct Sides { "sales" => sales: &'a RawValue, "purchases" => purchases: &'a RawValue, }

	struct Offer {
		"name" => name: Text<'a>,
		"price" => price: i32,
		"stock" => stock: i32,
		"outstanding" => outstanding: i32,
	}
	ignore "id", "total", "locName";
}

/// A module is a symbol, or from `outfitting/3` on an object with its price.
#[derive(Debug)]
pub(crate) struct RawModule<'a>(Text<'a>);

impl<'de: 'a, 'a> Deserialize<'de> for RawModule<'a> {
	fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
		#[derive(Deserialize)]
		#[serde(untagged)]
		enum Either<'a> {
			Symbol(#[serde(borrow)] Text<'a>),
			Module {
				#[serde(rename = "Name", borrow)]
				name: Text<'a>,
			},
		}
		Ok(Self(match Either::deserialize(deserializer)? {
			Either::Symbol(name) | Either::Module { name } => name,
		}))
	}
}

/// Whether the `gameversion` of a message names the live galaxy, which began with version
/// 4. [`read`] asks this itself.
///
/// Later versions count too: a new one must not stop the reports before Eddington knows
/// it. So does a version that starts with `CAPI-Live-`. Programs write that for facts
/// from the game's web interface, the CAPI, instead of the journal. An empty or unknown
/// text is not live.
#[must_use]
pub fn is_live(game_version: &str) -> bool {
	game_version.starts_with("CAPI-Live-")
		|| game_version
			.split('.')
			.next()
			.and_then(|major| major.parse::<u32>().ok())
			.is_some_and(|major| major >= 4)
}

/// Reads one message with its envelope.
///
/// What can't be used for this model gives [`Message::Nothing`] with the reason, also a
/// message without a `gameversion`. Fields that the model has no place for are in
/// [`Unmapped`].
///
/// # Errors
///
/// Returns an error if the message is not valid JSON, has a value of the wrong type or
/// lacks what identifies its subject, such as the address of the system or the ID of the
/// body. A [`Message::Station`] needs a market ID instead. It also returns an error if a
/// value is impossible, for example:
///
/// - the time is before the game came out, or more than a day in the future
/// - the position is outside the part of the galaxy that the address names, or the name
///   is that of another system
/// - no body can have the ID
///
/// For messages that list signals, a contradiction about the place is no error but gives
/// [`MISPLACED`].
pub fn read(envelope: &[u8]) -> Result<Message> {
	let envelope: Envelope<'_> = serde_json::from_slice(envelope)?;
	let Some(schema) = envelope
		.schema
		.strip_prefix("https://eddn.edcd.io/schemas/")
	else {
		return Ok(Message::Nothing("not an EDDN schema"));
	};
	if schema.ends_with("/test") {
		return Ok(Message::Nothing(TEST));
	}
	// Legacy is another galaxy. Interfaces of the live game name themselves.
	let version = envelope.header.game_version.as_deref().unwrap_or_default();
	if !is_live(version) {
		return Ok(Message::Nothing("not the live galaxy"));
	}
	let text = envelope.message.get();
	let read = || -> Result<Message> {
		Ok(match schema {
			"journal/1" => {
				let event: Event<'_> = serde_json::from_str(text)?;
				match event.event.as_deref() {
					Some("FSDJump" | "Location" | "CarrierJump" | "Docked") => {
						jump(serde_json::from_str(text)?)?
					}
					Some("Scan") => scan(serde_json::from_str(text)?)?,
					Some("SAASignalsFound") => {
						signal_list(body_signals(serde_json::from_str(text)?))?
					}
					_ => Message::Nothing(UNKNOWN_EVENT),
				}
			}
			"scanbarycentre/1" => barycenter(serde_json::from_str(text)?)?,
			"fssbodysignals/1" => signal_list(body_signals(serde_json::from_str(text)?))?,
			"fsssignaldiscovered/1" => signal_list(system_scan(serde_json::from_str(text)?))?,
			"fssdiscoveryscan/1" | "fssallbodiesfound/1" | "navbeaconscan/1" => {
				system_scan(serde_json::from_str(text)?)?
			}
			"navroute/1" => route(serde_json::from_str(text)?)?,
			"approachsettlement/1" => settlement(serde_json::from_str(text)?)?,
			"scanorganic/1" => organism(serde_json::from_str(text)?)?,
			"commodity/3" | "outfitting/2" | "outfitting/3" | "shipyard/2" => {
				trade(serde_json::from_str(text)?)?
			}
			"fcmaterials_journal/1" | "fcmaterials_capi/1" => {
				materials(serde_json::from_str(text)?)?
			}
			"codexentry/1" => codex(serde_json::from_str(text)?)?,
			"dockinggranted/1" | "dockingdenied/1" => docking(serde_json::from_str(text)?)?,
			_ => Message::Nothing(UNKNOWN_SCHEMA),
		})
	};
	read().with_context(|| schema.to_owned())
}

/// The parts of an envelope that [`read`] uses, without who sent it.
///
/// The result is an envelope that [`read`] can read again. Use it to keep a message
/// without the ID of its sender, or to recognize a message that arrives twice: the same
/// message gives the same text, whoever sent it. The fields must be written in the same
/// way and order for that.
///
/// # Errors
///
/// Returns an error if this is not the envelope of a message. The message itself is not
/// checked.
pub fn without_sender(envelope: &[u8]) -> Result<String> {
	let envelope: Envelope<'_> = serde_json::from_slice(envelope)?;
	let schema = serde_json::to_string(&*envelope.schema)?;
	let version = serde_json::to_string(&envelope.header.game_version.as_deref())?;
	let message = envelope.message;
	Ok(format!(
		r#"{{"$schemaRef":{schema},"header":{{"gameversion":{version}}},"message":{message}}}"#
	))
}

fn time(text: Option<&Text<'_>>) -> Result<Time> {
	let text = text.context("the message has no time")?;
	parse_time(text)
		.filter(|&time| is_plausible_time(time))
		.with_context(|| format!("invalid time {:?}", &**text))
}

fn code(vocabulary: &Vocabulary, text: Option<&Text<'_>>) -> Option<Code> {
	vocabulary.read(text?)
}

/// Reads a field in which the journal writes an empty string for "none".
fn code_or_none(vocabulary: &Vocabulary, text: Option<&Text<'_>>) -> Option<Code> {
	Some(vocabulary.read(text?).unwrap_or(Code::Known(0)))
}

fn codes<'a>(vocabulary: &Vocabulary, texts: impl IntoIterator<Item = &'a str>) -> Vec<Code> {
	let mut codes: Vec<_> = texts
		.into_iter()
		.filter_map(|text| vocabulary.read(text))
		.collect();
	codes.sort_unstable();
	codes.dedup();
	codes
}

fn boxed(text: &Text<'_>) -> Box<str> {
	(&**text).into()
}

type Fields = Vec<(Box<str>, serde_json::Value)>;

fn keep(unmapped: &mut Vec<Unmapped>, subject: &str, path: &str, fields: Fields) {
	unmapped.extend(fields.into_iter().map(|(field, value)| Unmapped {
		subject: subject.into(),
		path: format!("{path}{field}").into(),
		value,
	}));
}

#[derive(Debug)]
struct PlaceConflict(&'static str);

impl std::fmt::Display for PlaceConflict {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.write_str(self.0)
	}
}

/// A relay can attach the previous system's location to a signal list.
/// As with a mismatch found in the store, none of the list can be placed.
fn signal_list(result: Result<Message>) -> Result<Message> {
	match result {
		Err(error) if error.is::<PlaceConflict>() => Ok(Message::Nothing(MISPLACED)),
		other => other,
	}
}

/// A report about the system that a message names, checked against its address.
fn system(
	name: Option<&Text<'_>>,
	address: Option<u64>,
	position: Option<[f64; 3]>,
	observed_at: Time,
) -> Result<SystemReport> {
	let address = address.context("the message has no system address")?;
	let address = SystemAddress::new(address).context("not a system address")?;
	let name = name.context("the message has no system name")?;
	ensure!(!name.trim().is_empty(), "the system name is blank");
	let position = position.context("the message has no system position")?;
	ensure!(
		address.cube().contains(position),
		PlaceConflict("the position is outside the cube of the system address")
	);
	let naming = naming(address, name);
	ensure!(
		naming != Naming::Own || address_of(name).is_none(),
		PlaceConflict("the name is of another system")
	);
	let mut report = SystemReport::new(address, Source::Eddn, observed_at);
	report.name = Some((boxed(name), naming));
	report.position = Some(position.map(on_grid));
	Ok(report)
}

fn jump(mut raw: Jump<'_>) -> Result<Message> {
	let observed_at = time(raw.observed_at.as_ref())?;
	let mut report = system(raw.system.as_ref(), raw.address, raw.position, observed_at)?;
	let mut unmapped = Vec::new();
	keep(&mut unmapped, "", "", std::mem::take(&mut raw.unmapped));
	// `Docked` only describes the station.
	if raw.government.is_some() {
		society(&mut report, &mut raw, observed_at, &mut unmapped);
	}
	if let Some(id) = raw.market_id
		&& raw.docked != Some(false)
	{
		let mut station = StationReport::new(id, observed_at);
		station.name = raw.station_name.as_ref().map(boxed);
		station.kind = station_type(raw.station_type.as_ref());
		station.body_id = body_below(&raw);
		station.arrival_ls = raw.arrival.map(real);
		station.faction = raw
			.station_faction
			.and_then(|faction| faction.name.as_ref().map(boxed));
		station.government = code(&GOVERNMENT, raw.station_government.as_ref());
		station.allegiance = code(&ALLEGIANCE, raw.station_allegiance.as_ref());
		station.economy = code(&ECONOMY, raw.station_economy.as_ref());
		station.economies = raw.station_economies.as_deref().map(economies);
		station.services = raw
			.station_services
			.map(|services| codes(&STATION_SERVICE, services.iter().map(|text| &**text)));
		station.state = code(&STATION_STATE, raw.station_state.as_ref());
		station.pads = raw.pads.map(|pads| Pads {
			small: pads.small.unwrap_or_default(),
			medium: pads.medium.unwrap_or_default(),
			large: pads.large.unwrap_or_default(),
		});
		report.stations.push(station);
	}
	report.unmapped = unmapped;
	Ok(Message::Systems(vec![report]))
}

/// The planet or moon that a port stands on, if the sender is docked there.
///
/// At a station in space the body is the station itself, and at a carrier it is what the
/// carrier circles for now. Only a type that is always on the ground counts: the game also
/// writes `SurfaceStation` for ships and for some stations in space.
fn body_below(raw: &Jump<'_>) -> Option<i16> {
	let kind = station_type(raw.station_type.as_ref())?.known()?;
	let is_port = is_on_ground(kind) && raw.station_type.as_deref() != Some("SurfaceStation");
	if !is_port || raw.docked != Some(true) || raw.body_type.as_deref() != Some("Planet") {
		return None;
	}
	i16::try_from(raw.body_id?)
		.ok()
		.filter(|&id| is_body_id(id))
}

/// Some messages write the type of a station that the game cannot tell.
fn station_type(text: Option<&Text<'_>>) -> Option<Code> {
	code(&STATION_TYPE, text.filter(|text| &***text != "Unknown"))
}

fn economies(shares: &[EconomyShare<'_>]) -> Vec<(Code, f32)> {
	shares
		.iter()
		.filter_map(|raw| Some((code(&ECONOMY, raw.name.as_ref())?, real(raw.share?))))
		.collect()
}

/// A jump always reports all of this. What it leaves out does not exist.
fn society(
	report: &mut SystemReport,
	raw: &mut Jump<'_>,
	observed_at: Time,
	unmapped: &mut Vec<Unmapped>,
) {
	report.society = Some(Society {
		observed_at,
		complete: raw.population.is_some() && raw.economy.is_some() && raw.security.is_some(),
		population: raw.population,
		allegiance: code_or_none(&ALLEGIANCE, raw.allegiance.as_ref()),
		government: code(&GOVERNMENT, raw.government.as_ref()),
		economy: code(&ECONOMY, raw.economy.as_ref()),
		second_economy: code(&ECONOMY, raw.second_economy.as_ref()),
		security: code(&SECURITY, raw.security.as_ref()),
	});
	let states = |states: Option<Vec<FactionState<'_>>>| {
		let states = states.unwrap_or_default();
		codes(
			&FACTION_STATE,
			states.iter().filter_map(|state| state.state.as_deref()),
		)
	};
	let mut present = Vec::new();
	for faction in raw.factions.take().unwrap_or_default() {
		keep(unmapped, "", "Factions.", faction.unmapped);
		let Some(name) = &faction.name else { continue };
		present.push(FactionPresence {
			name: boxed(name),
			allegiance: code(&ALLEGIANCE, faction.allegiance.as_ref()),
			government: code(&GOVERNMENT, faction.government.as_ref()),
			influence: faction.influence.map(real),
			state: code(&FACTION_STATE, faction.state.as_ref()),
			happiness: code(&HAPPINESS, faction.happiness.as_ref()),
			active_states: states(faction.active),
			pending_states: states(faction.pending),
			recovering_states: states(faction.recovering),
		});
	}
	let side = |raw: Option<RawSide<'_>>| {
		let raw = raw?;
		Some(ConflictSide {
			faction: boxed(raw.name.as_ref()?),
			stake: raw
				.stake
				.filter(|stake| !stake.is_empty())
				.as_ref()
				.map(boxed),
			days_won: raw.days_won,
		})
	};
	let mut conflicts = Vec::new();
	for conflict in raw.conflicts.take().unwrap_or_default() {
		keep(unmapped, "", "Conflicts.", conflict.unmapped);
		if let (Some(first), Some(second)) = (side(conflict.first), side(conflict.second)) {
			conflicts.push(Conflict {
				kind: code(&CONFLICT_TYPE, conflict.kind.as_ref()),
				status: code_or_none(&CONFLICT_STATUS, conflict.status.as_ref()),
				sides: [first, second],
			});
		}
	}
	report.factions = Some(Factions {
		observed_at,
		controlling: raw
			.controlling_faction
			.take()
			.and_then(|faction| faction.name.as_ref().map(boxed)),
		present,
		conflicts: Some(conflicts),
	});
	report.power = Some(PowerReport {
		observed_at,
		controlling: code(&POWER, raw.controlling_power.as_ref()),
		state: code(&POWER_STATE, raw.power_state.as_ref()),
		present: codes(&POWER, raw.powers.iter().flatten().map(|power| &**power)),
		progress: raw.power_progress.map(real),
		reinforcement: raw.reinforcement,
		undermining: raw.undermining,
		contenders: raw
			.contenders
			.iter()
			.flatten()
			.filter_map(|contender| {
				Some((
					code(&POWER, contender.power.as_ref())?,
					real(contender.progress?),
				))
			})
			.collect(),
	});
}

/// The ID of the body, barycenter or ring that a message is about.
fn subject_id(id: Option<i16>) -> Result<i16> {
	let id = id.context("the body has no ID")?;
	ensure!(is_body_id(id), "no body can have the ID {id}");
	Ok(id)
}

/// The chain of bodies that a body orbits, and whether a belt is among them.
fn parents(raw: Option<Vec<Pairs<'_, i16>>>, id: i16) -> (Vec<(BodyKind, i16)>, bool) {
	let mut chain = Vec::new();
	let mut in_ring = false;
	for (kind, parent) in raw.into_iter().flatten().flat_map(|pairs| pairs.0) {
		let kind = match &*kind {
			"Null" => BodyKind::Barycenter,
			"Star" => BodyKind::Star,
			"Planet" => BodyKind::Planet,
			_ => {
				in_ring = true;
				continue;
			}
		};
		if parent != id {
			chain.push((kind, parent));
		}
	}
	(chain, in_ring)
}

fn scan(mut raw: RawScan<'_>) -> Result<Message> {
	let observed_at = time(raw.observed_at.as_ref())?;
	let mut report = system(raw.system.as_ref(), raw.address, raw.position, observed_at)?;
	let id = subject_id(raw.id)?;
	let subject = format!("body {id}");
	keep(
		&mut report.unmapped,
		&subject,
		"",
		std::mem::take(&mut raw.unmapped),
	);
	let (chain, _) = parents(raw.parents.take(), id);
	let parent = report.add_ancestors(&chain);
	let kind = if raw.star_class.is_some() {
		BodyKind::Star
	} else if raw.planet_class.is_some() {
		BodyKind::Planet
	} else {
		// A ring or a cluster of a belt, which are not bodies here.
		return Ok(Message::Systems(vec![report]));
	};
	let name = raw.name.take();
	let name = name.as_deref().unwrap_or_default();
	let rings = raw.rings.take().map(|rings| {
		let mut found = Vec::<Ring>::new();
		for raw in rings {
			keep(&mut report.unmapped, &subject, "Rings.", raw.unmapped);
			let Some(ring) = raw.name else { continue };
			let (ordinal, regular) = ring_ordinal(name, &ring).unwrap_or((1, false));
			let free = (ordinal..i16::MAX)
				.find(|&ordinal| found.iter().all(|ring| ring.ordinal != ordinal))
				.unwrap_or(ordinal);
			found.push(Ring {
				ordinal: free,
				name: (!regular || free != ordinal).then(|| boxed(&ring)),
				class: code(&RING_CLASS, raw.class.as_ref()),
				mass_mt: raw.mass.map(real),
				inner_radius_km: raw.inner_radius_m.map(|radius| real(radius / 1_000.0)),
				outer_radius_km: raw.outer_radius_m.map(|radius| real(radius / 1_000.0)),
				body_id: None,
				signals: None,
			});
		}
		found
	});
	let claims = Claims {
		observed_at,
		discovered: raw.discovered,
		mapped: raw.mapped,
		footfall: raw.footfall,
	};
	let scan = scanned(raw, kind, observed_at, &subject, &mut report.unmapped);
	if scan.main_star == Some(true) {
		report.star_class.clone_from(&scan.class);
	}
	let system_name = report.name.as_ref().map_or("", |(name, _)| &**name);
	let body_name = (!name.is_empty()).then(|| BodyName::new(system_name, name));
	let body = report.bodies.entry(id).or_default();
	body.kind = Some(kind);
	body.name = body_name;
	body.parent = parent;
	body.scan = Some(scan);
	body.rings = rings.filter(|rings| !rings.is_empty());
	body.claims = Some(claims);
	Ok(Message::Systems(vec![report]))
}

fn scanned(
	raw: RawScan<'_>,
	kind: BodyKind,
	observed_at: Time,
	subject: &str,
	unmapped: &mut Vec<Unmapped>,
) -> Scan {
	let mut scan = Scan::new(observed_at);
	let star = kind == BodyKind::Star;
	scan.arrival_ls = raw.arrival.map(real);
	scan.main_star = star.then(|| raw.arrival == Some(0.0));
	scan.class = code(&BODY_CLASS, raw.star_class.or(raw.planet_class).as_ref());
	scan.subclass = raw.subclass;
	scan.luminosity = code(&LUMINOSITY, raw.luminosity.as_ref());
	scan.age_my = raw.age;
	scan.absolute_magnitude = raw.absolute_magnitude.map(real);
	scan.mass_suns = raw.mass_suns.map(real);
	scan.mass_earths = raw.mass_earths.map(real);
	scan.radius_km = raw.radius_m.map(|radius| real(radius / 1_000.0));
	scan.gravity_g = raw.gravity.map(|gravity| real(gravity / GRAVITY_G));
	scan.temperature_k = raw.temperature.map(real);
	scan.pressure_atm = raw
		.pressure
		.map(|pressure| real(pressure / PASCALS_PER_ATM));
	scan.orbit = orbit(
		raw.period,
		raw.semi_major_axis,
		[
			raw.eccentricity,
			raw.inclination,
			raw.periapsis,
			raw.ascending_node,
			raw.mean_anomaly,
		],
	);
	scan.rotation_days = raw.rotation.map(|period| real(period / SECONDS_PER_DAY));
	scan.axial_tilt_deg = raw.axial_tilt.map(|tilt| real(tilt.to_degrees()));
	scan.tidally_locked = raw.tidally_locked;
	scan.landable = raw.landable;
	scan.terraforming = code_or_none(&TERRAFORMING, raw.terraforming.as_ref());
	scan.volcanism = code_or_none(&VOLCANISM, raw.volcanism.as_ref());
	scan.atmosphere = atmosphere(raw.atmosphere_type.as_ref(), raw.atmosphere.as_ref());
	scan.reserve = code(&RESERVE, raw.reserve.as_ref());
	scan.composition = raw.composition.and_then(|solid| {
		Some(Composition {
			rock: real(solid.rock? * 100.0),
			metal: real(solid.metal? * 100.0),
			ice: real(solid.ice? * 100.0),
		})
	});
	for (columns, shares, raw, path) in [
		(
			&GAS,
			&mut scan.gases[..],
			raw.gases,
			"AtmosphereComposition.",
		),
		(
			&MATERIAL,
			&mut scan.materials[..],
			raw.materials,
			"Materials.",
		),
	] {
		for share in raw.into_iter().flatten() {
			let (Some(name), Some(percent)) = (share.name, share.percent) else {
				continue;
			};
			match columns.code(&name).and_then(|at| usize::try_from(at).ok()) {
				Some(column) => shares[column] = Some(real(percent)),
				None => keep(
					unmapped,
					subject,
					path,
					vec![(boxed(&name), percent.into())],
				),
			}
		}
	}
	scan.complete = scan.defines(Some(kind));
	scan
}

/// The last five are eccentricity, inclination, periapsis, ascending node and
/// mean anomaly.
fn orbit(period: Option<f64>, semi_major_axis: Option<f64>, rest: [Option<f64>; 5]) -> Orbit {
	let [
		eccentricity,
		inclination,
		periapsis,
		ascending_node,
		mean_anomaly,
	] = rest.map(|value| value.map(real));
	Orbit {
		period_days: period.map(|period| real(period / SECONDS_PER_DAY)),
		semi_major_axis_au: semi_major_axis.map(|axis| real(axis / METERS_PER_AU)),
		eccentricity,
		inclination_deg: inclination,
		periapsis_deg: periapsis,
		ascending_node_deg: ascending_node,
		mean_anomaly_deg: mean_anomaly,
	}
}

/// One field names the gas, and the other describes the atmosphere but leaves
/// some gases out. Giants have neither.
fn atmosphere(gas: Option<&Text<'_>>, description: Option<&Text<'_>>) -> Option<Code> {
	let gas = match ATMOSPHERE.read(gas?)? {
		Code::Known(0) => return Some(Code::Known(0)),
		Code::Known(gas) => gas,
		new @ Code::New(_) => return Some(new),
	};
	let mut code = gas;
	for word in description.map_or("", |text| &**text).split(' ') {
		code += match word {
			"hot" => 4,
			"thin" => 1,
			"thick" => 2,
			_ => 0,
		};
	}
	Some(Code::Known(code))
}

fn barycenter(mut raw: RawScan<'_>) -> Result<Message> {
	let observed_at = time(raw.observed_at.as_ref())?;
	let mut report = system(raw.system.as_ref(), raw.address, raw.position, observed_at)?;
	let id = subject_id(raw.id)?;
	keep(
		&mut report.unmapped,
		&format!("body {id}"),
		"",
		std::mem::take(&mut raw.unmapped),
	);
	let mut scan = Scan::new(observed_at);
	scan.orbit = orbit(
		raw.period,
		raw.semi_major_axis,
		[
			raw.eccentricity,
			raw.inclination,
			raw.periapsis,
			raw.ascending_node,
			raw.mean_anomaly,
		],
	);
	scan.complete = scan.defines(Some(BodyKind::Barycenter));
	let body = report.bodies.entry(id).or_default();
	body.kind = Some(BodyKind::Barycenter);
	body.scan = Some(scan);
	Ok(Message::Systems(vec![report]))
}

fn body_signals(raw: BodySignals<'_>) -> Result<Message> {
	let observed_at = time(raw.observed_at.as_ref())?;
	let id = subject_id(raw.id)?;
	let mut report = system(raw.system.as_ref(), raw.address, raw.position, observed_at)?;
	keep(
		&mut report.unmapped,
		&format!("body {id}"),
		"",
		raw.unmapped,
	);
	let signals = Signals {
		observed_at,
		counts: raw
			.signals
			.iter()
			.flatten()
			.filter_map(|signal| Some((code(&BODY_SIGNAL, signal.kind.as_ref())?, signal.count?)))
			.collect(),
		genera: raw.genera.map(|genera| {
			codes(
				&BODY_SIGNAL,
				genera.iter().filter_map(|genus| genus.genus.as_deref()),
			)
		}),
	};
	let system_name = report.name.as_ref().map_or("", |(name, _)| &**name);
	let name = raw.name.as_deref().unwrap_or_default();
	if let Some((body, _)) = name.rsplit_once(' ').and_then(|(rest, kind)| {
		// `Sol 6 B Ring` is ring B of `Sol 6`.
		(kind == "Ring").then(|| rest.rsplit_once(' ')).flatten()
	}) && let Some((ordinal, true)) = ring_ordinal(body, name)
	{
		let body = BodyName::new(system_name, body);
		report.ring_signals.push(RingSignals {
			body,
			ordinal,
			ring_body_id: id,
			signals,
		});
	} else {
		let name = (!name.is_empty()).then(|| BodyName::new(system_name, name));
		let body = report.bodies.entry(id).or_default();
		body.name = name;
		body.signals = Some(signals);
	}
	Ok(Message::Systems(vec![report]))
}

fn system_scan(raw: SystemScan<'_>) -> Result<Message> {
	let observed_at = time(raw.observed_at.as_ref())?;
	let name = raw.system.or(raw.system_name);
	let mut report = system(name.as_ref(), raw.address, raw.position, observed_at)?;
	keep(&mut report.unmapped, "", "", raw.unmapped);
	report.place_is_hearsay = raw.signals.is_some();
	report.body_count = raw.body_count.or(raw.count);
	report.non_body_count = raw.non_body_count;
	let mut kinds = BTreeMap::<(Code, Option<Box<str>>), i16>::new();
	for signal in raw.signals.unwrap_or_default() {
		keep(&mut report.unmapped, "", "signals.", signal.unmapped);
		let Some(name) = &signal.name else { continue };
		match signal.kind.as_deref() {
			Some("FleetCarrier" | "SquadronCarrier") => {
				report.carriers.extend(carrier(name, observed_at));
			}
			// Short-lived sources, and stations that docking reports describe.
			Some("USS") => {}
			_ if signal.unidentified_kind.is_some() || signal.is_station == Some(true) => {}
			Some(kind) if kind.starts_with("Station") || kind == "Outpost" => {}
			kind => {
				// A symbol names the kind. `#index` numbers the sites.
				let key = match name.split_once(":#") {
					Some((symbol, _)) => SYSTEM_SIGNAL.read(symbol).map(|kind| (kind, None)),
					None if name.starts_with('$') => {
						SYSTEM_SIGNAL.read(name).map(|kind| (kind, None))
					}
					None => {
						let known = SYSTEM_SIGNAL.code(name).or_else(|| {
							let kind = SYSTEM_SIGNAL.code(kind?)?;
							(kind != 0).then_some(kind)
						});
						let other = || SYSTEM_SIGNAL.code("other").unwrap_or_default();
						Some((Code::Known(known.unwrap_or_else(other)), Some(boxed(name))))
					}
				};
				if let Some(key) = key {
					*kinds.entry(key).or_default() += 1;
				}
			}
		}
	}
	report.signals = kinds
		.into_iter()
		.map(|((kind, name), count)| SystemSignal {
			kind,
			name,
			count,
			seen_at: observed_at,
		})
		.collect();
	Ok(Message::Systems(vec![report]))
}

/// Splits `NOSTROMO K7F-N1Y` or `Nostromo | NOST` into name and call sign.
fn carrier(signal: &str, seen_at: Time) -> Option<CarrierSighting> {
	let (name, call_sign) = signal.trim().rsplit_once(' ').unwrap_or(("", signal));
	let name = name.trim_end_matches('|').trim();
	let fleet = matches!(call_sign.as_bytes(), &[_, _, _, b'-', _, _, _]);
	let squadron = call_sign.len() == 4;
	((fleet || squadron) && call_sign.is_ascii()).then(|| CarrierSighting {
		call_sign: call_sign.into(),
		name: (!name.is_empty()).then(|| name.into()),
		seen_at,
	})
}

fn route(raw: RawRoute<'_>) -> Result<Message> {
	let observed_at = time(raw.observed_at.as_ref())?;
	let mut reports = raw
		.route
		.unwrap_or_default()
		.into_iter()
		.map(|hop| {
			let mut report = system(hop.system.as_ref(), hop.address, hop.position, observed_at)?;
			report.witness = Witness::OnRoute;
			keep(&mut report.unmapped, "", "Route.", hop.unmapped);
			report.star_class = code(&BODY_CLASS, hop.star_class.as_ref());
			Ok(report)
		})
		.collect::<Result<Vec<_>>>()?;
	if let Some(first) = reports.first_mut() {
		keep(&mut first.unmapped, "", "", raw.unmapped);
	}
	Ok(Message::Systems(reports))
}

fn settlement(raw: Settlement<'_>) -> Result<Message> {
	let observed_at = time(raw.observed_at.as_ref())?;
	let mut report = system(raw.system.as_ref(), raw.address, raw.position, observed_at)?;
	let Some(id) = raw.market_id else {
		return Ok(Message::Nothing("a surface site without a market"));
	};
	keep(
		&mut report.unmapped,
		&format!("station {id}"),
		"",
		raw.unmapped,
	);
	let mut station = StationReport::new(id, observed_at);
	station.name = raw.name.as_ref().map(boxed);
	station.body_id = raw.body_id.filter(|&id| is_body_id(id));
	station.latitude_deg = raw.latitude.map(real);
	station.longitude_deg = raw.longitude.map(real);
	station.faction = raw
		.faction
		.and_then(|faction| faction.name.as_ref().map(boxed));
	station.government = code(&GOVERNMENT, raw.government.as_ref());
	station.allegiance = code(&ALLEGIANCE, raw.allegiance.as_ref());
	station.economy = code(&ECONOMY, raw.economy.as_ref());
	station.economies = raw.economies.as_deref().map(economies);
	station.services = raw
		.services
		.map(|services| codes(&STATION_SERVICE, services.iter().map(|text| &**text)));
	report.stations.push(station);
	Ok(Message::Systems(vec![report]))
}

fn organism(raw: OrganicScan<'_>) -> Result<Message> {
	// Analyzing follows two samples that say the same, and can be done elsewhere.
	if !matches!(raw.step.as_deref(), Some("Log" | "Sample")) {
		return Ok(Message::Nothing("not a sample of an organism"));
	}
	let observed_at = time(raw.observed_at.as_ref())?;
	let mut report = system(raw.system.as_ref(), raw.address, raw.position, observed_at)?;
	let body_id = subject_id(raw.body_id)?;
	keep(
		&mut report.unmapped,
		&format!("body {body_id}"),
		"",
		raw.unmapped,
	);
	report.organisms.push(Organism {
		body_id,
		observed_at,
		species: boxed(
			raw.species
				.as_ref()
				.context("the organism has no species")?,
		),
		variant: raw.variant.as_ref().map(boxed),
		genus: code(&BODY_SIGNAL, raw.genus.as_ref()),
	});
	Ok(Message::Systems(vec![report]))
}

fn codex(raw: CodexEntry<'_>) -> Result<Message> {
	let observed_at = time(raw.observed_at.as_ref())?;
	let mut report = system(raw.system.as_ref(), raw.address, raw.position, observed_at)?;
	let entry_id = raw.entry_id.context("the codex entry has no ID")?;
	let subject = format!("codex entry {entry_id}");
	keep(&mut report.unmapped, &subject, "", raw.unmapped);
	let symbol = |text: Option<&Text<'_>>| text.filter(|text| !text.trim().is_empty()).map(boxed);
	report.codex.push(CodexSighting {
		entry_id,
		body_id: raw.body_id.filter(|&id| is_body_id(id)),
		observed_at,
		name: symbol(raw.name.as_ref()),
		category: symbol(raw.category.as_ref()),
		subcategory: symbol(raw.subcategory.as_ref()),
		region: code(&CODEX_REGION, raw.region.as_ref()),
	});
	Ok(Message::Systems(vec![report]))
}

fn trade(raw: Trade<'_>) -> Result<Message> {
	let observed_at = time(raw.observed_at.as_ref())?;
	let id = raw.market_id.context("the station has no market ID")?;
	let system = raw.system.context("the message has no system name")?;
	let mut unmapped = Vec::new();
	let subject = format!("station {id}");
	keep(&mut unmapped, &subject, "", raw.unmapped);
	let mut station = StationReport::new(id, observed_at);
	station.name = raw.station.as_ref().map(boxed);
	station.kind = station_type(raw.station_type.as_ref());
	station.docking_access = code(&DOCKING_ACCESS, raw.docking_access.as_ref());
	station.economies = raw.economies.map(|economies| {
		economies
			.iter()
			.filter_map(|raw| Some((code(&ECONOMY, raw.name.as_ref())?, real(raw.share?))))
			.collect()
	});
	station.market = raw.commodities.map(|items| Market {
		observed_at,
		items: items
			.into_iter()
			.filter_map(|item| {
				keep(&mut unmapped, &subject, "commodities.", item.unmapped);
				Some(MarketItem {
					commodity: code(&COMMODITY, item.name.as_ref())?,
					buy_price: item.buy_price.unwrap_or_default(),
					sell_price: item.sell_price.unwrap_or_default(),
					supply: item.supply.unwrap_or_default(),
					demand: item.demand.unwrap_or_default(),
				})
			})
			.collect(),
		prohibited: raw
			.prohibited
			.map(|names| codes(&COMMODITY, names.iter().map(|name| &**name))),
	});
	station.modules = raw.modules.map(|modules| Stock {
		observed_at,
		items: codes(&MODULE, modules.iter().map(|module| &*module.0)),
	});
	station.ships = raw.ships.map(|ships| Stock {
		observed_at,
		items: codes(&SHIP, ships.iter().map(|ship| &**ship)),
	});
	Ok(Message::Station {
		system: Some(boxed(&system)),
		station: Box::new(station),
		unmapped,
	})
}

/// An answer to a request to dock. It does not say where the station is.
fn docking(raw: Docking<'_>) -> Result<Message> {
	let observed_at = time(raw.observed_at.as_ref())?;
	let id = raw.market_id.context("the station has no market ID")?;
	let mut unmapped = Vec::new();
	keep(&mut unmapped, &format!("station {id}"), "", raw.unmapped);
	let mut station = StationReport::new(id, observed_at);
	station.name = raw
		.name
		.as_ref()
		.filter(|name| !name.trim().is_empty())
		.map(boxed);
	station.kind = station_type(raw.station_type.as_ref());
	Ok(Message::Station {
		system: None,
		station: Box::new(station),
		unmapped,
	})
}

/// The carrier is known by its market ID. Neither form says where it is.
fn materials(mut raw: Materials<'_>) -> Result<Message> {
	let observed_at = time(raw.observed_at.as_ref())?;
	let id = raw.market_id.context("the carrier has no market ID")?;
	let subject = format!("station {id}");
	let mut unmapped = Vec::new();
	keep(
		&mut unmapped,
		&subject,
		"",
		std::mem::take(&mut raw.unmapped),
	);
	let mut station = StationReport::new(id, observed_at);
	station.name = raw.call_sign.as_ref().map(boxed);
	station.given_name = raw.name.as_ref().map(boxed);
	let offers = |offers: Vec<(Option<Text<'_>>, Option<i32>, Option<i32>)>| {
		let mut seen = BTreeSet::new();
		let mut items = Vec::new();
		for (name, price, quantity) in offers {
			let material = onfoot_material(name.as_ref())?;
			let price = price.context("a material has no price")?;
			let quantity = quantity.context("a material has no quantity")?;
			ensure!(price >= 0 && quantity >= 0, "a negative offer");
			// Nothing is left of the order, and the journal does not say on which
			// side it was.
			if quantity > 0 {
				ensure!(seen.insert(material.clone()), "a material is there twice");
				items.push(MaterialOffer {
					material,
					price,
					quantity,
				});
			}
		}
		items.sort_by(|a, b| a.material.cmp(&b.material));
		anyhow::Ok(Some(MaterialOffers { observed_at, items }))
	};
	let text = raw.items.map_or("", RawValue::get);
	if text.starts_with('[') {
		let mut orders: Vec<Order<'_>> = serde_json::from_str(text).context("Items")?;
		for order in &mut orders {
			let fields = std::mem::take(&mut order.unmapped);
			keep(&mut unmapped, &subject, "Items.", fields);
		}
		let side = |quantity: fn(&Order<'_>) -> Option<i32>| {
			offers(
				orders
					.iter()
					.map(|order| (order.name.clone(), order.price, quantity(order)))
					.collect(),
			)
		};
		station.material_sales = side(|order| order.stock)?;
		station.material_purchases = side(|order| order.demand)?;
	} else if !text.is_empty() {
		let sides: Sides<'_> = serde_json::from_str(text).context("Items")?;
		keep(&mut unmapped, &subject, "Items.", sides.unmapped);
		let mut side = |raw: Option<&RawValue>, quantity: fn(&Offer<'_>) -> Option<i32>| {
			let Some(raw) = raw else { return Ok(None) };
			let found = entries(raw)?.into_iter().map(|mut offer| {
				let fields = std::mem::take(&mut offer.unmapped);
				keep(&mut unmapped, &subject, "Items.", fields);
				let quantity = quantity(&offer);
				(offer.name, offer.price, quantity)
			});
			offers(found.collect())
		};
		station.material_sales = side(sides.sales, |offer| offer.stock)?;
		station.material_purchases = side(sides.purchases, |offer| offer.outstanding)?;
	}
	Ok(Message::Station {
		system: None,
		station: Box::new(station),
		unmapped,
	})
}

/// Sales are an object by item ID, or an empty list if there are none.
fn entries(raw: &RawValue) -> Result<Vec<Offer<'_>>> {
	let text = raw.get();
	if text.starts_with('[') {
		return Ok(serde_json::from_str(text)?);
	}
	let pairs: Pairs<'_, Offer<'_>> = serde_json::from_str(text)?;
	Ok(pairs.0.into_iter().map(|(_, offer)| offer).collect())
}

/// `$Graphene_Name;` and `graphene` are the same symbol.
fn onfoot_material(name: Option<&Text<'_>>) -> Result<Code> {
	let name = name.context("a material has no name")?.to_ascii_lowercase();
	let symbol = name.trim().trim_start_matches('$');
	let symbol = symbol.strip_suffix("_name;").unwrap_or(symbol);
	ensure!(symbol.len() <= 128, "the name of a material is too long");
	ONFOOT_MATERIAL
		.read(symbol)
		.context("a material has no name")
}

#[cfg(test)]
mod tests;
