//! What Eddington does with each kind of journal event. It is not needed to read a
//! journal.
//!
//! [`JOURNAL_EVENTS`] is a table with one row for each kind that Eddington knows. It says
//! which part of the commander reads the kind, or why nothing reads it. Use [`find`] for
//! a single kind.
//!
//! The table only describes. Changing it changes no part. Tests compare it with what the
//! parts really do, and with the published table in `docs/JOURNAL-EVENT-SUPPORT.md`,
//! which is made from it.
//!
//! A kind that is not in the table is unknown. No part reads it, and no [parser
//! version](crate#parser-versions) recognizes it.

/// A part of the [`Commander`](crate::Commander) that uses some kinds of events, or one
/// question that a part answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reader {
	/// Where the commander last arrived:
	/// [`Situation::location`](crate::Situation::location).
	Location,
	/// [`crate::commander_profile::Profile`].
	Profile,
	/// [`crate::Materials`], the only reader whose result depends on which kinds the
	/// parser version recognizes.
	Materials,
	/// `edd_exploration::ExplorationState`.
	Exploration,
	/// `edd_body_context::BodyContextState`.
	BodyContext,
	/// [`crate::construction::Construction`].
	Construction,
	/// Whether a `Scan` named a body: [`crate::body_scans::BodyScans::scanned`].
	BodyScans,
	/// How much of the current system is surveyed:
	/// [`crate::body_scans::BodyScans::current`].
	SystemSurvey,
	/// Where an expedition went and what it found:
	/// [`crate::body_scans::BodyScans::trail`].
	Expeditions,
	/// [`crate::route_journal::RouteJournal`].
	Routes,
	/// [`crate::unsold_data::UnsoldData`].
	UnsoldData,
	/// [`crate::owned_ships::OwnedShips`].
	OwnedShips,
	/// [`crate::missions::Missions`].
	Missions,
	/// [`crate::vouchers::Vouchers`].
	Vouchers,
	/// [`crate::crime_debts::CrimeDebts`].
	CrimeDebts,
	/// [`crate::trades::Trades`].
	Trades,
	/// [`crate::ranks::Ranks`].
	Ranks,
	/// [`crate::faction_reputation::FactionReputation`].
	FactionReputation,
	/// [`crate::engineers::Engineers`].
	Engineers,
	/// [`crate::community_goals::CommunityGoals`].
	CommunityGoals,
	/// [`crate::powerplay::Powerplay`].
	Powerplay,
	/// [`crate::technology_brokers::TechnologyBrokers`], read by station
	/// searches.
	TechnologyBrokers,
	/// [`crate::analyzed_organics::AnalyzedOrganics`], read by body searches
	/// that hide finished bodies.
	AnalyzedOrganics,
}

impl Reader {
	/// The name of the reader in the published table, such as `body context`.
	#[must_use]
	pub const fn label(self) -> &'static str {
		match self {
			Self::Location => "location",
			Self::Profile => "profile",
			Self::Materials => "materials",
			Self::Exploration => "exploration",
			Self::BodyContext => "body context",
			Self::Construction => "construction",
			Self::BodyScans => "body scans",
			Self::SystemSurvey => "system survey",
			Self::Expeditions => "expeditions",
			Self::Routes => "routes",
			Self::UnsoldData => "unsold data",
			Self::OwnedShips => "owned ships",
			Self::Missions => "missions",
			Self::Vouchers => "vouchers",
			Self::CrimeDebts => "crime debts",
			Self::Trades => "trades",
			Self::Ranks => "ranks",
			Self::FactionReputation => "faction reputation",
			Self::Engineers => "engineers",
			Self::CommunityGoals => "community goals",
			Self::Powerplay => "powerplay",
			Self::TechnologyBrokers => "technology brokers",
			Self::AnalyzedOrganics => "analyzed organics",
		}
	}
}

/// What the announcements do with an event at the moment when it arrives.
///
/// The announcements are short texts, shown or spoken while the commander plays. The
/// crate `edd-announcements` makes them. At each connection it forgets the system and the
/// ship from before, and it stores no facts. So a live use does not make a kind
/// [modeled](Support::Modeled).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LiveUse {
	/// It tells something about the current system that an exploration alert needs.
	Alerts,
	/// It sets or forgets the size of the cargo hold, which is used to count the loads
	/// for a construction site.
	LoadSize,
	/// It is announced with a sentence of its own. If any other kind is announced, the
	/// sentence only says that the event was received. An alert can come with both.
	Narrated,
}

impl LiveUse {
	/// The name of the use in the published table, such as `load size`.
	#[must_use]
	pub const fn label(self) -> &'static str {
		match self {
			Self::Alerts => "alerts",
			Self::LoadSize => "load size",
			Self::Narrated => "narrated",
		}
	}
}

/// A question that an event could help to answer, and that no reader answers yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Gap {
	/// The question in the words of a player. It ends with a question mark.
	pub question: &'static str,
	/// The numbers of the GitHub issues about the question, in rising order. Empty if
	/// there is none.
	pub issues: &'static [u32],
}

/// How far Eddington uses a kind of event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Support {
	/// At least one [`Reader`] uses the event.
	Modeled {
		/// What the event could still answer. `None` if nothing is known to be left.
		unread: Option<Gap>,
	},
	/// Nothing reads the event, on purpose. The text says why. The archive still has the
	/// record.
	RawOnly(&'static str),
	/// The event has useful facts, but nothing reads it yet.
	Unsupported(Gap),
}

impl Support {
	/// The name in the published table: `modeled`, `raw only` or `unsupported`.
	#[must_use]
	pub const fn label(self) -> &'static str {
		match self {
			Self::Modeled { .. } => "modeled",
			Self::RawOnly(_) => "raw only",
			Self::Unsupported(_) => "unsupported",
		}
	}
}

/// What Eddington does with one kind of journal event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JournalEvent {
	/// The game's name for the kind, such as `FSDJump`.
	pub kind: &'static str,
	/// The first [parser version](crate#parser-versions) that knows what the kind does to
	/// the materials. With an older one, or with every version if this is `None`, the
	/// event makes the counts of the materials incomplete.
	///
	/// It is about the materials only: a kind with `None` can have
	/// [`readers`](Self::readers).
	pub recognized_since: Option<u32>,
	/// Who reads the kind. Empty unless [`support`](Self::support) is
	/// [`Support::Modeled`].
	pub readers: &'static [Reader],
	/// What the announcements do with it. Empty for a kind that they treat like any
	/// other.
	pub live: &'static [LiveUse],
	/// How far the kind is used, and what is missing.
	pub support: Support,
}

/// Finds the row of a kind, by the exact name that the game writes, with its upper and
/// lower case. `None` if the table does not have the kind.
#[must_use]
pub fn find(kind: &str) -> Option<&'static JournalEvent> {
	JOURNAL_EVENTS
		.binary_search_by_key(&kind, |event| event.kind)
		.ok()
		.map(|index| &JOURNAL_EVENTS[index])
}

const fn gap(question: &'static str, issues: &'static [u32]) -> Gap {
	Gap { question, issues }
}

const ENGINEERING: Gap = gap("What did the engineering on each module take?", &[]);
const ENGINEERS: Gap = gap("What did I give each engineer to unlock them?", &[]);
const MISSION_REWARDS: Gap = gap(
	"Which permits, commodities and faction effects did this mission give?",
	&[],
);
const SAMPLES: Gap = gap(
	"How many samples of each species on this body are done?",
	&[205],
);
const GENERA: Gap = gap("Which genera on this body are still unsampled?", &[205]);
const TARGETS: Gap = gap("Which of my chosen scan targets are done?", &[200]);
const ROUTE: Gap = gap(
	"How far along the plotted route am I, and will the fuel last?",
	&[202],
);
const CODEX: Gap = gap("Which codex entries have I logged, and where?", &[]);
const SIGNALS: Gap = gap(
	"Which stations, sites and signal sources have I seen in this system?",
	&[],
);
const MINING: Gap = gap("What did I mine, where, and at what rate?", &[203]);
const POWERPLAY_GOODS: Gap = gap(
	"Which Powerplay goods did I collect and deliver, and where?",
	&[],
);
const COMMUNITY_GOALS: Gap = gap(
	"Which community goals have I joined, and what reward have I reached?",
	&[],
);
const CLAIMS: Gap = gap("Which systems have I claimed for colonization?", &[]);
const DELIVERIES: Gap = gap("How much have I delivered to each depot?", &[]);
const FOOTFALL: Gap = gap("Which bodies have I walked on?", &[]);
const STATISTICS: Gap = gap(
	"What are my lifetime crew, theft, suit and on-foot kill totals, and what did I spend on fuel and repairs?",
	&[],
);
const CARRIER: Gap = gap("Is a fleet carrier jump pending, and to where?", &[]);

const RUNNING_COST: &str = "Service cost; only a full credit ledger would need it.";
const COMBAT_MOMENT: &str = "Momentary ship or combat state.";
const DOCKING: &str = "Momentary clearance; Docked records an arrival.";
const MODULE_HEALTH: &str = "Momentary repair; Loadout reports the current module health.";
const SOCIAL: &str = "Social activity involving other players.";
const ON_FOOT: &str = "On-foot gear; no read covers on-foot play.";
const CREW: &str = "NPC crew; no read depends on it.";
const SRV_FIGHTER: &str = "Vehicle change; Status.json reports the current vehicle.";

const fn modeled(
	kind: &'static str,
	recognized_since: u32,
	readers: &'static [Reader],
	live: &'static [LiveUse],
	unread: Option<Gap>,
) -> JournalEvent {
	JournalEvent {
		kind,
		recognized_since: Some(recognized_since),
		readers,
		live,
		support: Support::Modeled { unread },
	}
}

const fn raw(kind: &'static str, recognized_since: u32, reason: &'static str) -> JournalEvent {
	JournalEvent {
		kind,
		recognized_since: Some(recognized_since),
		readers: &[],
		live: &[],
		support: Support::RawOnly(reason),
	}
}

const fn open(kind: &'static str, recognized_since: u32, missing: Gap) -> JournalEvent {
	JournalEvent {
		kind,
		recognized_since: Some(recognized_since),
		readers: &[],
		live: &[],
		support: Support::Unsupported(missing),
	}
}

/// Not recognized by any parser version. Adding one needs a new version.
const fn unrecognized_raw(kind: &'static str, reason: &'static str) -> JournalEvent {
	JournalEvent {
		kind,
		recognized_since: None,
		readers: &[],
		live: &[],
		support: Support::RawOnly(reason),
	}
}

/// Read by an index although no parser version recognizes it.
const fn index_only(kind: &'static str, readers: &'static [Reader]) -> JournalEvent {
	JournalEvent {
		kind,
		recognized_since: None,
		readers,
		live: &[],
		support: Support::Modeled { unread: None },
	}
}

use LiveUse::{Alerts, LoadSize, Narrated};
use Reader::{
	AnalyzedOrganics, BodyContext, BodyScans, CommunityGoals, Construction, CrimeDebts, Engineers,
	Expeditions, Exploration, FactionReputation, Location, Materials, Missions, OwnedShips,
	Powerplay, Profile, Ranks, Routes, SystemSurvey, TechnologyBrokers, Trades, UnsoldData,
	Vouchers,
};

/// The table, sorted by [`JournalEvent::kind`]. Each kind is there once.
pub const JOURNAL_EVENTS: &[JournalEvent] = &[
	raw("AfmuRepairs", 3, MODULE_HEALTH),
	modeled("ApproachBody", 1, &[BodyContext], &[], None),
	raw(
		"ApproachSettlement",
		3,
		"Public settlement facts; the galaxy store takes them from EDDN.",
	),
	open("AsteroidCracked", 3, MINING),
	raw(
		"Backpack",
		3,
		"The collector captures the contents from Backpack.json.",
	),
	raw("BookTaxi", 3, RUNNING_COST),
	modeled("Bounty", 3, &[Vouchers], &[Narrated], None),
	raw("BuyAmmo", 3, RUNNING_COST),
	raw("BuyDrones", 3, RUNNING_COST),
	raw("BuyExplorationData", 3, RUNNING_COST),
	raw("BuyMicroResources", 5, ON_FOOT),
	index_only("CapShipBond", &[Vouchers]),
	modeled("Cargo", 3, &[Trades], &[], None),
	modeled("CargoDepot", 3, &[Missions, Trades], &[], None),
	index_only("CargoTransfer", &[Trades]),
	index_only("CarrierDepositFuel", &[Trades]),
	modeled(
		"CarrierJump",
		1,
		&[
			Location,
			Exploration,
			BodyContext,
			Construction,
			SystemSurvey,
			Expeditions,
			UnsoldData,
			OwnedShips,
			Vouchers,
			Trades,
			FactionReputation,
			Powerplay,
		],
		&[Alerts],
		None,
	),
	open("CarrierJumpCancelled", 4, CARRIER),
	open("CarrierJumpRequest", 4, CARRIER),
	raw(
		"ClearImpound",
		4,
		"Releases an impounded ship; StoredShips lists the result.",
	),
	index_only(
		"ClearSavedGame",
		&[
			Profile,
			SystemSurvey,
			Expeditions,
			UnsoldData,
			OwnedShips,
			Missions,
			Vouchers,
			CrimeDebts,
			Trades,
			Ranks,
			FactionReputation,
			Engineers,
			CommunityGoals,
			Powerplay,
			TechnologyBrokers,
			AnalyzedOrganics,
		],
	),
	open("CodexEntry", 3, CODEX),
	modeled("CollectCargo", 3, &[Trades], &[], None),
	raw(
		"ColonisationBeaconDeployed",
		3,
		"Carries no fields that identify the site.",
	),
	modeled(
		"ColonisationConstructionDepot",
		3,
		&[Construction],
		&[Narrated],
		None,
	),
	modeled(
		"ColonisationContribution",
		3,
		&[Construction, Trades],
		&[Narrated],
		Some(DELIVERIES),
	),
	open("ColonisationSystemClaim", 3, CLAIMS),
	modeled(
		"Commander",
		1,
		&[
			Profile,
			Vouchers,
			CrimeDebts,
			Trades,
			FactionReputation,
			Engineers,
		],
		&[],
		None,
	),
	modeled("CommitCrime", 3, &[CrimeDebts], &[Narrated], None),
	modeled("CommunityGoal", 3, &[CommunityGoals], &[], None),
	modeled("CommunityGoalDiscard", 3, &[CommunityGoals], &[], None),
	modeled("CommunityGoalJoin", 3, &[CommunityGoals], &[], None),
	modeled("CommunityGoalReward", 3, &[CommunityGoals], &[], None),
	raw(
		"CompleteConstruction",
		3,
		"Carries no fields; the depot report says when a site is complete.",
	),
	raw("Continued", 4, "Marks the next file of the same session."),
	raw("CrewAssign", 3, CREW),
	raw("CrewFire", 4, CREW),
	raw("CrewHire", 4, CREW),
	modeled("CrimeBountyPayoff", 5, &[CrimeDebts], &[Narrated], None),
	index_only("CrimeConfirm", &[CrimeDebts]),
	raw(
		"CrimeVictim",
		3,
		"Crime by somebody else; the commander owes nothing.",
	),
	raw(
		"DataScanned",
		3,
		"Type of a scanned data link, without its contents.",
	),
	modeled(
		"Died",
		3,
		&[UnsoldData, OwnedShips, Vouchers, CrimeDebts, Trades],
		&[],
		None,
	),
	modeled(
		"Disembark",
		3,
		&[Expeditions, UnsoldData, OwnedShips, Vouchers, Trades],
		&[Alerts, Narrated],
		Some(FOOTFALL),
	),
	raw("DockFighter", 3, SRV_FIGHTER),
	modeled(
		"DockSRV",
		3,
		&[UnsoldData, OwnedShips, Vouchers, Trades],
		&[Narrated],
		None,
	),
	modeled(
		"Docked",
		3,
		&[Construction, OwnedShips, Trades],
		&[Narrated],
		None,
	),
	raw("DockingCancelled", 4, DOCKING),
	raw(
		"DockingDenied",
		3,
		"Momentary refusal; a later request can succeed.",
	),
	raw("DockingGranted", 3, DOCKING),
	raw("DockingRequested", 3, DOCKING),
	raw("DockingTimeout", 4, DOCKING),
	modeled("EjectCargo", 3, &[Trades], &[], None),
	modeled(
		"Embark",
		3,
		&[UnsoldData, OwnedShips, Vouchers, Trades],
		&[Narrated],
		None,
	),
	modeled(
		"EngineerContribution",
		5,
		&[Materials, Trades],
		&[],
		Some(ENGINEERS),
	),
	modeled(
		"EngineerCraft",
		3,
		&[Materials, OwnedShips],
		&[],
		Some(ENGINEERING),
	),
	modeled("EngineerProgress", 3, &[Engineers], &[], None),
	raw("EscapeInterdiction", 3, COMBAT_MOMENT),
	unrecognized_raw(
		"FCMaterials",
		"Announces FCMaterials.json, which holds the offers of a carrier's bartender.",
	),
	modeled(
		"FSDJump",
		1,
		&[
			Location,
			Exploration,
			BodyContext,
			Construction,
			SystemSurvey,
			Expeditions,
			UnsoldData,
			OwnedShips,
			Vouchers,
			Trades,
			FactionReputation,
			Powerplay,
		],
		&[Alerts, Narrated],
		Some(ROUTE),
	),
	open("FSDTarget", 1, ROUTE),
	modeled(
		"FSSAllBodiesFound",
		3,
		&[SystemSurvey, Expeditions],
		&[Alerts, Narrated],
		None,
	),
	modeled(
		"FSSBodySignals",
		1,
		&[Exploration, BodyContext],
		&[Alerts, Narrated],
		None,
	),
	modeled(
		"FSSDiscoveryScan",
		3,
		&[SystemSurvey, Expeditions, UnsoldData],
		&[Narrated],
		None,
	),
	open("FSSSignalDiscovered", 3, SIGNALS),
	modeled("FactionKillBond", 3, &[Vouchers], &[], None),
	modeled("FetchRemoteModule", 3, &[OwnedShips], &[], None),
	raw("FighterDestroyed", 3, SRV_FIGHTER),
	raw("FighterRebuilt", 3, SRV_FIGHTER),
	raw(
		"Fileheader",
		1,
		"Game version and language of the journal file.",
	),
	raw("Friends", 3, SOCIAL),
	open("FuelScoop", 3, ROUTE),
	raw("GameModeChange", 3, "Session setting."),
	raw("HeatDamage", 3, COMBAT_MOMENT),
	raw("HeatWarning", 3, COMBAT_MOMENT),
	raw("HullDamage", 3, COMBAT_MOMENT),
	raw("Interdicted", 4, COMBAT_MOMENT),
	raw("Interdiction", 3, COMBAT_MOMENT),
	raw(
		"JetConeBoost",
		3,
		"FSDJump records whether the jump used a boost.",
	),
	index_only("JoinACrew", &[UnsoldData, OwnedShips, Vouchers, Trades]),
	raw("JoinedSquadron", 3, SOCIAL),
	raw(
		"LaunchDrone",
		3,
		"Limpet launch; Cargo.json has the remaining count.",
	),
	raw("LaunchFighter", 3, SRV_FIGHTER),
	modeled(
		"LaunchSRV",
		3,
		&[UnsoldData, OwnedShips, Vouchers, Trades],
		&[Narrated],
		None,
	),
	modeled("LeaveBody", 1, &[BodyContext], &[], None),
	modeled(
		"Liftoff",
		1,
		&[BodyContext, UnsoldData, OwnedShips, Vouchers, Trades],
		&[],
		None,
	),
	modeled(
		"LoadGame",
		1,
		&[
			Profile,
			Expeditions,
			Vouchers,
			CrimeDebts,
			Trades,
			FactionReputation,
			Engineers,
		],
		&[],
		None,
	),
	modeled("Loadout", 3, &[OwnedShips], &[LoadSize], None),
	modeled(
		"Location",
		1,
		&[
			Location,
			Exploration,
			BodyContext,
			Construction,
			SystemSurvey,
			Expeditions,
			UnsoldData,
			OwnedShips,
			Vouchers,
			Trades,
			FactionReputation,
			Powerplay,
		],
		&[Alerts],
		None,
	),
	raw(
		"Market",
		3,
		"Announces Market.json, which holds the prices.",
	),
	modeled("MarketBuy", 3, &[Trades], &[], None),
	modeled("MarketSell", 3, &[Trades], &[], None),
	modeled("MassModuleStore", 4, &[OwnedShips], &[LoadSize], None),
	modeled("MaterialCollected", 1, &[Materials], &[Narrated], None),
	modeled("MaterialDiscarded", 1, &[Materials], &[], None),
	raw(
		"MaterialDiscovered",
		3,
		"First sighting of a material; MaterialCollected has the counts.",
	),
	modeled("MaterialTrade", 1, &[Materials], &[Narrated], None),
	modeled("Materials", 1, &[Materials], &[], None),
	modeled("MiningRefined", 3, &[Trades], &[], Some(MINING)),
	modeled("MissionAbandoned", 3, &[Missions], &[], None),
	modeled("MissionAccepted", 3, &[Missions, Trades], &[], None),
	modeled(
		"MissionCompleted",
		3,
		&[Materials, Missions, Trades],
		&[],
		Some(MISSION_REWARDS),
	),
	modeled("MissionFailed", 3, &[Missions], &[], None),
	modeled("MissionRedirected", 3, &[Missions], &[], None),
	modeled("Missions", 3, &[Missions], &[], None),
	modeled("ModuleBuy", 3, &[OwnedShips], &[LoadSize], None),
	raw(
		"ModuleInfo",
		3,
		"Announces ModulesInfo.json, which holds the modules.",
	),
	modeled("ModuleRetrieve", 3, &[OwnedShips], &[LoadSize], None),
	modeled("ModuleSell", 3, &[OwnedShips], &[LoadSize], None),
	modeled("ModuleSellRemote", 4, &[OwnedShips], &[], None),
	modeled("ModuleStore", 3, &[OwnedShips], &[LoadSize], None),
	modeled("ModuleSwap", 3, &[OwnedShips], &[LoadSize], None),
	modeled("MultiSellExplorationData", 3, &[UnsoldData], &[], None),
	raw("Music", 3, "Soundtrack cue."),
	modeled("NavBeaconScan", 3, &[SystemSurvey, Expeditions], &[], None),
	modeled("NavRoute", 3, &[Routes], &[], None),
	modeled("NavRouteClear", 3, &[Routes], &[], None),
	index_only(
		"NewCommander",
		&[
			Profile,
			SystemSurvey,
			Expeditions,
			UnsoldData,
			OwnedShips,
			Missions,
			Vouchers,
			CrimeDebts,
			Trades,
			Ranks,
			FactionReputation,
			Engineers,
			CommunityGoals,
			Powerplay,
			TechnologyBrokers,
			AnalyzedOrganics,
		],
	),
	raw("NpcCrewPaidWage", 3, CREW),
	raw(
		"Outfitting",
		3,
		"Announces Outfitting.json, which holds the stock.",
	),
	raw(
		"Passengers",
		3,
		"Passengers aboard at startup; MissionAccepted has the count.",
	),
	modeled("PayBounties", 3, &[CrimeDebts], &[], None),
	modeled("PayFines", 3, &[CrimeDebts], &[], None),
	modeled("Powerplay", 3, &[Powerplay], &[], None),
	modeled("PowerplayCollect", 3, &[Trades], &[], Some(POWERPLAY_GOODS)),
	index_only("PowerplayDefect", &[Powerplay]),
	modeled("PowerplayDeliver", 3, &[Trades], &[], Some(POWERPLAY_GOODS)),
	index_only("PowerplayJoin", &[Powerplay]),
	index_only("PowerplayLeave", &[Powerplay]),
	modeled("PowerplayMerits", 3, &[Powerplay], &[], None),
	modeled("PowerplayRank", 3, &[Powerplay], &[], None),
	modeled("Progress", 3, &[Ranks], &[], None),
	modeled("Promotion", 3, &[Ranks], &[], None),
	open("ProspectedAsteroid", 3, MINING),
	modeled("Rank", 3, &[Ranks], &[], None),
	raw("RebootRepair", 3, MODULE_HEALTH),
	raw("ReceiveText", 3, "Private messages and NPC chatter."),
	modeled("RedeemVoucher", 3, &[Vouchers], &[], None),
	open("RefuelAll", 3, ROUTE),
	open("RefuelPartial", 4, ROUTE),
	raw("Repair", 3, RUNNING_COST),
	raw("RepairAll", 3, RUNNING_COST),
	raw("RepairDrone", 4, COMBAT_MOMENT),
	modeled("Reputation", 3, &[Ranks], &[], None),
	open("ReservoirReplenished", 3, ROUTE),
	raw("RestockVehicle", 3, RUNNING_COST),
	modeled(
		"Resurrect",
		3,
		&[UnsoldData, OwnedShips, Vouchers, CrimeDebts, Trades],
		&[],
		None,
	),
	modeled(
		"SAAScanComplete",
		1,
		&[Exploration, SystemSurvey, Expeditions, UnsoldData],
		&[Alerts, Narrated],
		None,
	),
	modeled(
		"SAASignalsFound",
		1,
		&[Exploration, BodyContext],
		&[Alerts, Narrated],
		Some(GENERA),
	),
	modeled(
		"SRVDestroyed",
		4,
		&[UnsoldData, OwnedShips, Vouchers, Trades],
		&[],
		None,
	),
	modeled(
		"Scan",
		1,
		&[
			Exploration,
			BodyContext,
			BodyScans,
			SystemSurvey,
			Expeditions,
			UnsoldData,
		],
		&[Alerts, Narrated],
		Some(TARGETS),
	),
	raw(
		"ScanBaryCentre",
		3,
		"Orbit of a barycenter; body reads have no use for it.",
	),
	modeled(
		"ScanOrganic",
		3,
		&[Expeditions, UnsoldData, AnalyzedOrganics],
		&[Alerts, Narrated],
		Some(SAMPLES),
	),
	raw("Scanned", 3, COMBAT_MOMENT),
	modeled(
		"ScientificResearch",
		5,
		&[Materials],
		&[],
		Some(COMMUNITY_GOALS),
	),
	raw("Screenshot", 4, "Local image file name."),
	modeled("SearchAndRescue", 3, &[Trades], &[], None),
	raw("SellDrones", 3, RUNNING_COST),
	modeled("SellExplorationData", 4, &[UnsoldData], &[], None),
	modeled("SellOrganicData", 4, &[UnsoldData], &[], None),
	modeled("SellShipOnRebuy", 4, &[OwnedShips], &[], None),
	raw("SendText", 3, "Private messages."),
	modeled("SetUserShipName", 3, &[OwnedShips], &[], None),
	raw("ShieldState", 3, COMBAT_MOMENT),
	raw(
		"ShipLocker",
		3,
		"The collector captures the contents from ShipLocker.json.",
	),
	modeled("ShipRedeemed", 3, &[OwnedShips], &[], None),
	raw(
		"ShipTargeted",
		3,
		"Momentary target lock; often repeats for one ship.",
	),
	raw(
		"Shipyard",
		3,
		"Announces Shipyard.json, which holds the stock.",
	),
	modeled("ShipyardBuy", 4, &[OwnedShips], &[], None),
	modeled("ShipyardNew", 4, &[OwnedShips], &[LoadSize], None),
	raw(
		"ShipyardRedeem",
		3,
		"ShipRedeemed follows with the new ship.",
	),
	modeled("ShipyardSell", 3, &[OwnedShips], &[], None),
	modeled("ShipyardSwap", 3, &[OwnedShips], &[LoadSize], None),
	modeled("ShipyardTransfer", 3, &[OwnedShips], &[], None),
	modeled("Shutdown", 1, &[Construction, Expeditions], &[], None),
	raw("SquadronCreated", 3, SOCIAL),
	raw("SquadronStartup", 3, SOCIAL),
	modeled("StartJump", 1, &[BodyContext, Construction], &[], None),
	modeled("Statistics", 3, &[Profile], &[], Some(STATISTICS)),
	modeled("StoredModules", 3, &[OwnedShips], &[], None),
	modeled("StoredShips", 3, &[OwnedShips], &[], None),
	raw("SuitLoadout", 3, ON_FOOT),
	raw(
		"SupercruiseDestinationDrop",
		3,
		"Arrival label; SupercruiseExit and Docked record the place.",
	),
	raw(
		"SupercruiseEntry",
		3,
		"Flight phase; jumps and SupercruiseExit record the place.",
	),
	modeled("SupercruiseExit", 1, &[BodyContext], &[], None),
	modeled("Synthesis", 3, &[Materials], &[], None),
	modeled(
		"TechnologyBroker",
		5,
		&[Materials, TechnologyBrokers, Trades],
		&[],
		None,
	),
	modeled("Touchdown", 1, &[BodyContext], &[Alerts, Narrated], None),
	raw(
		"USSDrop",
		3,
		"Arrival label of a short-lived signal source.",
	),
	raw("UnderAttack", 3, COMBAT_MOMENT),
	modeled("Undocked", 3, &[Construction, OwnedShips], &[], None),
	raw("VehicleSwitch", 3, SRV_FIGHTER),
	raw("WingAdd", 4, SOCIAL),
	raw("WingInvite", 4, SOCIAL),
	raw("WingJoin", 4, SOCIAL),
	raw("WingLeave", 4, SOCIAL),
];

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{
		Checkpoint, Commander, Disposition, Journal, MATERIAL_SPEND_PARSER_VERSION,
		MaterialCategory, Progress, REDUCER_VERSION, require_supported_versions,
	};
	use edd_journal_archive::StoredRecord;
	use serde_json::{Value, json};
	use std::collections::BTreeSet;

	/// One synthetic payload with the fields that the readers look for, so
	/// only the event kind decides who uses it.
	fn payload(kind: &str) -> Value {
		let iron = json!([{"Name":"iron","Category":"Raw","Count":1}]);
		let mut payload = json!({
			"event":kind, "timestamp":"2026-01-01T00:00:00Z",
			"StarSystem":"Synthetic", "SystemAddress":2, "StarPos":[0.0,0.0,0.0], "Population":1,
			"BodyID":5, "BodyName":"Synthetic 5", "OnPlanet":true, "Landable":true, "WasMapped":false,
			"Signals":[{"Type":"$SAA_SignalType_Biological;","Count":2}],
			"Raw":iron, "Category":"Raw", "Name":"iron", "Count":1,
			"Paid":{"Category":"Raw","Material":"iron","Quantity":1},
			"Received":{"Category":"Raw","Material":"iron","Quantity":1},
			"Ingredients":iron, "Materials":iron, "MaterialsReward":iron,
			"Type":"Materials", "Material":"iron", "Quantity":1,
			"ScanType":"Analyse", "Body":5, "Species":"$Synthetic_Name;",
			"ProbesUsed":1, "EfficiencyTarget":4, "BodyCount":3,
			"Systems":["Synthetic"], "Discovered":[{"SystemName":"Synthetic","NumBodies":1}],
			"BioData":[{"Species":"$Synthetic_Name;","Value":1,"Bonus":0}],
			"Commander":"Synthetic Other", "Credits":1, "Bank_Account":{"Current_Wealth":1},
			"CGID":9, "CurrentGoals":[], "Reward":1, "NumBodies":3,
		});
		payload["Engineer"] = json!("Synthetic");
		payload["Factions"] = json!([{"Name":"Synthetic","MyReputation":1.5}]);
		let ship = json!({
			"MarketID":7, "StationName":"Synthetic", "ShipID":1, "Ship":"adder", "ShipType":"adder",
			"StoreShipID":1, "StoreOldShip":"adder", "SellShipID":1, "NewShipID":2,
			"ShipsHere":[], "ShipsRemote":[], "Items":[], "Modules":[], "Option":"rebuy",
		});
		let station = json!({
			"Genus":"$Codex_Ent_Stratum_Genus_Name;",
			"Docked":true, "ConstructionProgress":0.5,
			"ResourcesRequired":[{"Name":"$steel_name;","RequiredAmount":10,"ProvidedAmount":5}],
			"BrokerType":"guardian", "ItemsUnlocked":[{"Name":"Synthetic_Item"}],
		});
		let mission = json!({
			"MissionID":1, "Active":[], "Complete":[], "Failed":[], "NewDestinationSystem":"Synthetic",
			"ItemsDelivered":1, "TotalItemsToDeliver":2,
		});
		let pledge = json!({
			"Power":"Synthetic Power", "FromPower":"Synthetic Power", "ToPower":"Synthetic Rival",
			"Rank":2, "Merits":20, "TimePledged":60, "MeritsGained":5, "TotalMerits":25,
		});
		let cargo = json!({
			"Commodity":"Synthetic", "Commodities":iron, "UpdateType":"Deliver", "CargoType":"Synthetic",
			"Contributions":[{"Name":"Synthetic","Amount":1}],
			"Transfers":[{"Type":"Synthetic","Count":1,"Direction":"toship"}],
		});
		let [ship, station, mission, pledge, cargo] =
			[&ship, &station, &mission, &pledge, &cargo].map(|value| value.as_object().unwrap());
		for (key, value) in [ship, station, mission, pledge, cargo]
			.into_iter()
			.flatten()
		{
			payload[key] = value.clone();
		}
		payload
	}

	fn stored(sequence: u64, value: &Value) -> StoredRecord {
		serde_json::from_value(json!({"record":{
			"sequence":sequence, "file_id":"synthetic", "byte_offset":sequence * 100,
			"raw_line":format!("{value}\n"), "event_id":"0".repeat(64)},
			"received_at_unix":100 + sequence}))
		.unwrap()
	}

	fn apply(checkpoint: &mut Checkpoint, value: &Value) -> Disposition {
		let record = stored(checkpoint.processed_through() + 1, value);
		checkpoint.advance(Some(value), &record)
	}

	/// A commander at a body, with material counts to consume.
	fn checkpoint(parser_version: u32) -> Checkpoint {
		let mut checkpoint = Checkpoint::new(parser_version);
		let mut location = payload("Location");
		location["Population"] = json!(0);
		apply(&mut checkpoint, &location);
		apply(&mut checkpoint, &payload("ApproachBody"));
		let mut materials = payload("Materials");
		materials["Raw"][0]["Count"] = json!(10);
		apply(&mut checkpoint, &materials);
		checkpoint
	}

	/// A commander in whom every event read can change something: docked at a
	/// construction depot that has reported, with a ship, stored modules, an open
	/// mission, a broker unlock, an analysis on another body, a name, a rank, a joined
	/// community goal, a Powerplay pledge and mined cargo, after a death that `Resurrect` can
	/// explain.
	fn commander() -> Commander {
		let mut location = payload("Location");
		location["Population"] = json!(0);
		let mut materials = payload("Materials");
		materials["Raw"][0]["Count"] = json!(10);
		let mut analysis = payload("ScanOrganic");
		analysis["Body"] = json!(6);
		let events = [
			json!({"event":"Commander","Name":"Synthetic"}),
			json!({"event":"Rank","Combat":1}),
			json!({"event":"Powerplay","Power":"Synthetic Power","Rank":1,"Merits":10,"TimePledged":1}),
			json!({"event":"CommunityGoal","CurrentGoals":[{"CGID":9,"PlayerContribution":0}]}),
			json!({"event":"EngineerProgress","Engineer":"Synthetic","Progress":"Known"}),
			payload("FSDJump"),
			location,
			payload("ApproachBody"),
			payload("Docked"),
			payload("ColonisationConstructionDepot"),
			payload("Loadout"),
			payload("StoredModules"),
			payload("MissionAccepted"),
			payload("TechnologyBroker"),
			analysis,
			materials,
			json!({"event":"Cargo","Vessel":"Ship","Count":0}),
			json!({"event":"MiningRefined","Type":"$tritium_name;"}),
			payload("Died"),
		];
		let mut journal = Journal::new(MATERIAL_SPEND_PARSER_VERSION);
		for (event, sequence) in events.iter().zip(1..) {
			journal.read(&stored(sequence, event)).unwrap();
		}
		journal.commander().clone()
	}

	/// The readers whose state one event changes.
	fn changed(before: &Commander, event: &Value) -> Vec<Reader> {
		let mut after = before.clone();
		let mut progress = Progress::new(MATERIAL_SPEND_PARSER_VERSION);
		after.read(Some(event), &stored(100, event), &mut progress);
		let [old, new] = [before.situation(), after.situation()];
		let body = (2, 5);
		assert!(!before.body_scans().scanned(body));
		[
			(Location, old.location() != new.location()),
			(Profile, before.profile() != after.profile()),
			(
				Materials,
				MaterialCategory::ALL.iter().any(|&category| {
					old.materials().evidence(category) != new.materials().evidence(category)
				}),
			),
			(
				Exploration,
				json!(old.exploration()) != json!(new.exploration()),
			),
			(
				BodyContext,
				json!(old.body_context()) != json!(new.body_context()),
			),
			(Construction, before.construction() != after.construction()),
			(BodyScans, after.body_scans().scanned(body)),
			(
				SystemSurvey,
				!before.body_scans().surveys_like(after.body_scans()),
			),
			(
				Expeditions,
				!before.body_scans().trips_like(after.body_scans()),
			),
			(Routes, before.routes() != after.routes()),
			(UnsoldData, before.unsold_data() != after.unsold_data()),
			(OwnedShips, before.ships() != after.ships()),
			(Missions, before.missions() != after.missions()),
			(Vouchers, before.vouchers() != after.vouchers()),
			(CrimeDebts, before.crime_debts() != after.crime_debts()),
			(Trades, before.trades() != after.trades()),
			(Ranks, before.ranks() != after.ranks()),
			(
				FactionReputation,
				before.faction_reputation() != after.faction_reputation(),
			),
			(Engineers, before.engineers() != after.engineers()),
			(
				CommunityGoals,
				before.community_goals() != after.community_goals(),
			),
			(Powerplay, before.powerplay() != after.powerplay()),
			(
				TechnologyBrokers,
				before.technology_brokers() != after.technology_brokers(),
			),
			(
				AnalyzedOrganics,
				before.analyzed_organics() != after.analyzed_organics(),
			),
		]
		.into_iter()
		.filter_map(|(reader, changed)| changed.then_some(reader))
		.collect()
	}

	/// Tries every registered kind, and every quoted word in the source of each
	/// part, so a newly read kind can't be left out of the registry.
	#[test]
	fn readers_are_the_ones_whose_state_changes() {
		let kinds: BTreeSet<&str> = [
			include_str!("analyzed_organics.rs"),
			include_str!("body_scans.rs"),
			include_str!("commander_profile.rs"),
			include_str!("community_goals.rs"),
			include_str!("construction.rs"),
			include_str!("crime_debts.rs"),
			include_str!("crime_debts/debt.rs"),
			include_str!("engineers.rs"),
			include_str!("event.rs"),
			include_str!("faction_reputation.rs"),
			include_str!("missions.rs"),
			include_str!("owned_ships.rs"),
			include_str!("powerplay.rs"),
			include_str!("ranks.rs"),
			include_str!("route_journal.rs"),
			include_str!("technology_brokers.rs"),
			include_str!("trades.rs"),
			include_str!("trades/cargo_events.rs"),
			include_str!("trades/hold.rs"),
			include_str!("unsold_data.rs"),
			include_str!("vehicle.rs"),
			include_str!("vouchers.rs"),
			include_str!("vouchers/holding.rs"),
		]
		.into_iter()
		.flat_map(words)
		.chain(JOURNAL_EVENTS.iter().map(|event| event.kind))
		.collect();
		let before = commander();
		for kind in kinds {
			let changed = changed(&before, &payload(kind));
			let readers = find(kind).map_or(&[][..], |event| event.readers);
			assert!(
				changed.len() == readers.len()
					&& changed.iter().all(|reader| readers.contains(reader)),
				"{kind} changed {changed:?}, but the registry names {readers:?}"
			);
		}
	}

	/// The quoted words in a source file that could be an event kind.
	fn words(source: &str) -> BTreeSet<&str> {
		source
			.split('"')
			.filter(|word| !word.is_empty() && word.bytes().all(|b| b.is_ascii_alphanumeric()))
			.collect()
	}

	fn recognized_since(kind: &str) -> Option<u32> {
		(1..=u32::MAX)
			.take_while(|version| require_supported_versions(*version, REDUCER_VERSION).is_ok())
			.find(|version| {
				apply(&mut checkpoint(*version), &payload(kind)) != Disposition::UnsupportedEvent
			})
	}

	#[test]
	fn kinds_are_strictly_sorted_and_found_exactly() {
		assert!(
			JOURNAL_EVENTS
				.windows(2)
				.all(|pair| pair[0].kind < pair[1].kind)
		);
		for event in JOURNAL_EVENTS {
			assert_eq!(find(event.kind), Some(event));
		}
		assert_eq!(find("scan"), None);
		assert_eq!(find("FutureMaterialMechanic"), None);
	}

	#[test]
	fn support_agrees_with_readers_and_every_note_is_usable() {
		for event in JOURNAL_EVENTS {
			let modeled = matches!(event.support, Support::Modeled { .. });
			assert_eq!(modeled, !event.readers.is_empty(), "{}", event.kind);
			let (note, issues) = match event.support {
				Support::Modeled { unread: None } => continue,
				Support::RawOnly(reason) => (reason, &[][..]),
				Support::Modeled { unread: Some(gap) } | Support::Unsupported(gap) => {
					assert!(gap.question.ends_with('?'), "{}", event.kind);
					(gap.question, gap.issues)
				}
			};
			assert!(!note.is_empty() && !note.contains(['|', '\n']));
			assert!(issues.windows(2).all(|pair| pair[0] < pair[1]));
		}
	}

	#[test]
	fn every_kind_names_the_first_parser_that_recognizes_it() {
		for event in JOURNAL_EVENTS {
			assert_eq!(
				recognized_since(event.kind),
				event.recognized_since,
				"{}",
				event.kind
			);
		}
	}

	/// Tries every quoted word in the parser's sources as an event kind, so a
	/// newly recognized kind can't be left out of the registry.
	#[test]
	fn every_recognized_kind_is_registered() {
		let recognized: BTreeSet<&str> = [
			include_str!("situation.rs"),
			include_str!("materials/events.rs"),
			include_str!("materials/neutral.rs"),
		]
		.into_iter()
		.flat_map(words)
		.filter(|word| recognized_since(word).is_some())
		.collect();
		let registered: BTreeSet<&str> = JOURNAL_EVENTS
			.iter()
			.filter(|event| event.recognized_since.is_some())
			.map(|event| event.kind)
			.collect();
		assert_eq!(recognized, registered);
	}
}
