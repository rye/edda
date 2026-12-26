/**
 * The private reads about one commander, as the API answers them.
 *
 * `null` always means unknown, never zero. Most facts carry the journal event
 * that stated them. Read the `*_may_be_outdated` flags before showing a fact as
 * current. The fixtures in `test/commander-fixtures.ts` come from the server's
 * own view functions, so the type check compares these types with real answers.
 */
import type { Numeric } from "./feeds";
import type { Material, MaterialCategory } from "./names/materials";

const prefix = "/v1/dashboard/commander/";

/** Wrap a path in `forCommander` when the API has several commanders. */
export const commanderPaths = {
	profile: `${prefix}profile`,
	ranks: `${prefix}ranks`,
	ships: `${prefix}ships?view=ships`,
	fittedModules: `${prefix}ships?view=modules`,
	storedModules: `${prefix}ships?view=stored_modules`,
	openMissions: `${prefix}missions?view=open`,
	endedMissions: `${prefix}missions?view=ended`,
	communityGoals: `${prefix}community-goals`,
	powerplay: `${prefix}powerplay`,
	survey: `${prefix}system-survey`,
	context: `${prefix}context`,
	inventory: `${prefix}inventory`,
	opportunities: `${prefix}opportunities`,
	bodyContext: `${prefix}body-context`,
	unsold: `${prefix}unsold-data`,
} as const;

/** One answer for each path in `commanderPaths`. */
export interface CommanderReads {
	profile: CommanderProfile;
	ranks: CommanderRanks;
	ships: OwnedShips;
	fittedModules: FittedModules;
	storedModules: StoredModules;
	openMissions: OpenMissions;
	endedMissions: EndedMissions;
	communityGoals: CommunityGoals;
	powerplay: Powerplay;
	survey: SystemSurvey;
	context: CommanderContext;
	inventory: Inventory;
	opportunities: Opportunities;
	bodyContext: BodyContext;
	unsold: UnsoldTotals;
}

// Shared parts

/** The journal record behind a fact. */
export interface Evidence {
	/** A decimal string, because it can be larger than a safe integer. */
	sequence: string;
	/** The game's time. */
	observed_at: string | null;
}
export interface Source extends Evidence { event: string }
export interface Fact { value: Numeric; source: Source }

/** Records that a read could not use, since the last commander reset. */
interface Omitted { invalid_events: Numeric; unreadable_lines: Numeric }
interface Coverage {
	processed_through: string;
	received_through: string;
	/** Records may be missing. */
	transport_gap: boolean;
}
export interface Page<View extends string, Row> {
	view: View;
	offset: Numeric;
	total: Numeric;
	/** `null` on the last page. */
	next_offset: Numeric | null;
	rows: Row[];
}

// Profile

export interface CommanderProfile {
	schema_version: Numeric;
	name: string | null;
	name_source: Source | null;
	/** What the last game start stated. Not the current balance. */
	credits: Numeric | null;
	loan: Numeric | null;
	credits_source: Source | null;
	game_mode: string | null;
	game_mode_source: Source | null;
	/** Of that game start: `Loan` or `GameMode`, when it was there but unusable. */
	unreadable_fields: string[];
	totals: LifetimeTotals | null;
	totals_source: Source | null;
	/** Totals that were there but unusable, such as `trade.market_profits`. */
	unreadable_totals: string[];
	coverage: Coverage & {
		may_be_outdated: boolean;
		name_may_be_outdated: boolean;
		credits_may_be_outdated: boolean;
		totals_may_be_outdated: boolean;
		omitted: Omitted;
	};
	caveat: string;
}
type Totals<Name extends string> = Record<Name, Numeric | null>;
/** Counts, seconds, light-years or credits. Credits can have a fraction. */
export interface LifetimeTotals {
	wealth: Totals<"current_wealth" | "spent_on_ships" | "spent_on_outfitting" | "spent_on_insurance"
		| "insurance_claims" | "owned_ship_count">;
	exploration: Totals<"systems_visited" | "exploration_profits" | "planets_scanned_to_level_2"
		| "planets_scanned_to_level_3" | "efficient_scans" | "highest_payout" | "hyperspace_distance_ly"
		| "hyperspace_jumps" | "greatest_distance_from_start_ly" | "planet_footfalls" | "first_footfalls">;
	trade: Totals<"markets_traded_with" | "market_profits" | "resources_traded" | "average_profit"
		| "highest_single_transaction">;
	mining: Totals<"mining_profits" | "quantity_mined" | "materials_collected">;
	combat: Totals<"bounties_claimed" | "bounty_hunting_profit" | "combat_bonds" | "combat_bond_profits"
		| "assassinations" | "assassination_profits" | "highest_single_reward" | "skimmers_killed">;
	exobiology: Totals<"organic_genus_encountered" | "organic_species_encountered" | "organic_variant_encountered"
		| "organic_data" | "organic_data_profits" | "first_logged" | "first_logged_profits" | "organic_systems"
		| "organic_planets">;
	time: Totals<"played_seconds">;
}

// Ranks

export interface Rank {
	/** The game's field name, such as `Combat` or `Federation`. */
	kind: string;
	rank: Numeric | null;
	/** `null` for a kind or number that isn't documented. */
	name: string | null;
	rank_source: Source | null;
	/** The way to the next rank. */
	progress_percent: Numeric | null;
	progress_source: Source | null;
}
export interface CommanderRanks {
	schema_version: Numeric;
	ranks: Rank[];
	/** From -100 to +100. */
	reputation: { superpower: string; reputation: Numeric }[];
	statements: { rank: Source | null; progress: Source | null; reputation: Source | null };
	coverage: Coverage & {
		may_be_outdated: boolean;
		ranks_may_be_outdated: boolean;
		progress_may_be_outdated: boolean;
		reputation_may_be_outdated: boolean;
		omitted: Omitted;
	};
	limits: { fields: Numeric };
	caveat: string;
}

// Ships and modules

export interface ShipPlace {
	kind: "flown" | "stored" | "in_transit" | "unknown";
	star_system: string | null;
	station_name: string | null;
	market_id: string | null;
	/** To the station in `ships.last_listed`. */
	transfer_price: Numeric | null;
	transfer_time_seconds: Numeric | null;
	arrival_due_at: string | null;
	system_source: Source | null;
	source: Source;
}
/** Where and when the game wrote a full list. */
export interface ListVisit { star_system: string; station_name: string; market_id: string; source: Source }
export interface LoadoutSummary {
	cargo_capacity: Numeric | null;
	max_jump_range_ly: Numeric | null;
	fuel_capacity_main: Numeric | null;
	fuel_capacity_reserve: Numeric | null;
	unladen_mass: Numeric | null;
	/** From 0 to 1. */
	hull_health: Numeric | null;
	hull_value: Numeric | null;
	modules_value: Numeric | null;
	rebuy: Numeric | null;
	module_count: Numeric;
	changed_since: Source | null;
	may_be_outdated: boolean;
	source: Source;
}
export interface ShipRow {
	ship_id: string;
	active: boolean;
	/** The journal's symbol. `shipName` in `names/ships.ts` gives its name. */
	ship_type: string;
	ship_type_name: string | null;
	name: string | null;
	ident: string | null;
	name_source: Source | null;
	place: ShipPlace;
	possibly_lost: Source | null;
	last_listing: { value: Numeric | null; hot: boolean | null; source: Source } | null;
	/** `null` when no `Loadout` of this ship was captured. */
	loadout: LoadoutSummary | null;
}
export interface FittedModule {
	slot: string;
	item: string;
	on: boolean | null;
	priority: Numeric | null;
	/** From 0 to 1. */
	health: Numeric | null;
	ammo_in_clip: Numeric | null;
	ammo_in_hopper: Numeric | null;
	value: Numeric | null;
	/** `null` when the module is not engineered. */
	engineering: {
		blueprint_name: string;
		level: Numeric | null;
		quality: Numeric | null;
		experimental_effect: string | null;
		experimental_effect_name: string | null;
		engineer: string | null;
	} | null;
}
export interface StoredModule {
	item: string;
	item_name: string | null;
	storage_slot: Numeric | null;
	in_transit: boolean;
	star_system: string | null;
	station_name: string | null;
	market_id: string | null;
	transfer_cost: Numeric | null;
	transfer_time_seconds: Numeric | null;
	system_source: Source | null;
	buy_price: Numeric | null;
	hot: boolean | null;
	engineering: { blueprint_name: string; level: Numeric | null; quality: Numeric | null } | null;
}
interface ShipsRead<View extends string, Row> {
	schema_version: Numeric;
	ships: {
		total: Numeric;
		active_ship_id: string | null;
		active_source: Source | null;
		/** With `null`, a total of 0 is unknown rather than none. */
		last_listed: ListVisit | null;
		former_total: Numeric;
	};
	stored_modules: { total: Numeric; last_listed: ListVisit | null; changed_since: Source | null };
	page: Page<View, Row>;
	coverage: Coverage & {
		truncated: boolean;
		ships_may_be_outdated: boolean;
		stored_modules_may_be_outdated: boolean;
		omitted: Omitted & { ships: Numeric; former_ships: Numeric; market_names: Numeric };
	};
	limits: Record<"page_rows" | "ships" | "modules_per_ship" | "stored_modules" | "former_ships", Numeric>;
	caveat: string;
}
export type OwnedShips = ShipsRead<"ships", ShipRow>;
export type StoredModules = ShipsRead<"stored_modules", StoredModule>;
/** Of the active ship, or of the one in `&ship_id=`. */
export type FittedModules = ShipsRead<"modules", FittedModule> & { ship: ShipRow | null };

// Missions

export interface MissionDestination {
	star_systems: string[];
	station_name: string | null;
	settlement_name: string | null;
}
export interface Mission {
	mission_id: string;
	kind: string | null;
	title: string | null;
	/** With `null`, every other `null` detail is unknown, not absent. */
	accepted: Source | null;
	faction: string | null;
	wing: boolean | null;
	passenger_mission: boolean | null;
	expires_at: string | null;
	reward: Numeric | null;
	donation: Numeric | null;
	influence: string | null;
	reputation: string | null;
	destination: MissionDestination | null;
	redirected: { from: MissionDestination; source: Source } | null;
	cargo: { commodity: string; commodity_name: string | null; count: Numeric | null } | null;
	cargo_progress: {
		commodity: string | null;
		commodity_name: string | null;
		update_type: string | null;
		items_collected: Numeric | null;
		items_delivered: Numeric;
		items_total: Numeric;
		items_remaining: Numeric | null;
		source: Source;
	} | null;
	target: { name: string | null; type: string | null; faction: string | null; kill_count: Numeric | null } | null;
	passengers: { count: Numeric | null; type: string | null; vips: boolean | null; wanted: boolean | null } | null;
	listed_as: "active" | "complete" | null;
	unreadable_fields: string[];
}
export interface OpenMission extends Mission {
	/** `null` when the expiry is unknown. */
	expired: boolean | null;
	may_be_outdated: boolean;
}
export interface EndedMission extends Mission {
	outcome: "completed" | "failed" | "abandoned" | "expired" | "not_listed";
	ended: Source;
	reward_paid: Numeric | null;
	donated: Numeric | null;
	fine: Numeric | null;
}
interface MissionsRead<View extends string, Row> {
	schema_version: Numeric;
	missions: {
		/** The server's clock, which `expired` was compared with. */
		as_of: string;
		open: Numeric;
		expired: Numeric;
		offered_reward: { credits: Numeric | null; missions_without_stated_reward: Numeric };
		ended: Numeric;
		last_listed: Source | null;
	};
	page: Page<View, Row>;
	coverage: Coverage & {
		truncated: boolean;
		missions_may_be_outdated: boolean;
		omitted: Omitted & { open_missions: Numeric; older_ended_missions: Numeric };
	};
	limits: Record<"page_rows" | "open_missions" | "ended_missions", Numeric>;
	caveat: string;
}
export type OpenMissions = MissionsRead<"open", OpenMission>;
export type EndedMissions = MissionsRead<"ended", EndedMission>;

// Community goals

export interface CommunityGoal {
	cgid: string;
	status: "joined" | "discarded" | "rewarded" | "not_listed";
	title: string | null;
	system: string | null;
	market: string | null;
	expiry: string | null;
	is_complete: boolean | null;
	current_total: Numeric | null;
	player_contribution: Numeric | null;
	contributors: Numeric | null;
	percentile_band: Numeric | null;
	top_rank_size: Numeric | null;
	player_in_top_rank: boolean | null;
	tier_reached: string | null;
	bonus: Numeric | null;
	top_tier: { name: string | null; bonus: string | null } | null;
	/** The list that gave the numbers. */
	listed: Source | null;
	joined: Source | null;
	ended: Source | null;
	reward: Numeric | null;
	unreadable_fields: string[];
	/** `null` when the deadline is unknown. */
	past_deadline: boolean | null;
	end_may_be_missed: boolean;
}
export interface CommunityGoals {
	schema_version: Numeric;
	/** The server's clock, which `past_deadline` was compared with. */
	as_of: string;
	joined: CommunityGoal[];
	ended: CommunityGoal[];
	last_list: Source | null;
	coverage: Coverage & { may_be_outdated: boolean; omitted: Omitted & { ended_dropped: Numeric } };
	limits: Record<"joined_goals" | "ended_goals" | "text_bytes", Numeric>;
	caveat: string;
}

// Powerplay

export interface MeritCheck {
	power: string;
	statement: Source;
	stated: Numeric;
	previous: Fact | null;
	gains: Numeric;
	merits_gained: Numeric | null;
	expected: Numeric | null;
	difference: Numeric | null;
}
export interface Powerplay {
	schema_version: Numeric;
	status: "unknown" | "pledged" | "not_pledged";
	pledge: {
		power: string;
		power_source: Source;
		began: Source | null;
		rank: Fact | null;
		merits: Fact | null;
		time_pledged_seconds: Fact | null;
		unreadable_fields: string[];
	} | null;
	departure: { power: string; source: Source } | null;
	settled_by: Source | null;
	/** Newest first. */
	gains: {
		power: string;
		merits_gained: Numeric | null;
		total_merits: Numeric | null;
		difference: Numeric | null;
		system: { name: string | null; system_address: string | null; source: Source } | null;
		source: Source;
		unreadable_fields: string[];
	}[];
	last_check: MeritCheck | null;
	discrepancies: MeritCheck[];
	coverage: Coverage & {
		may_be_outdated: boolean;
		pledge_may_be_outdated: boolean;
		rank_may_be_outdated: boolean;
		merits_may_be_outdated: boolean;
		time_pledged_may_be_outdated: boolean;
		omitted: Omitted & { gains_dropped: Numeric; discrepancies_dropped: Numeric };
	};
	limits: Record<"gains" | "discrepancies" | "text_bytes", Numeric>;
	caveat: string;
}

// The survey of the current system

interface StatedCount extends Evidence { count: Numeric | null }
export interface SystemSurvey {
	schema_version: Numeric;
	/** `null` when no arrival was captured. */
	current_system: {
		system_address: string;
		name: string | null;
		arrived: Source;
		survey: {
			body_count: Numeric | null;
			non_body_count: Numeric | null;
			discovery_scan: Evidence | null;
			all_bodies_found: StatedCount | null;
			nav_beacon: StatedCount | null;
			complete: boolean | null;
			complete_by: "all_bodies_found" | "count" | null;
			bodies_found: Numeric;
			bodies_not_found: Numeric | null;
			found_by: Record<"detailed_scan" | "auto_scan" | "nav_beacon" | "other_scan", Numeric>;
			stars: Numeric;
			planets: Numeric;
			planets_mapped: Numeric;
			rings_mapped: Numeric;
			belt_clusters: Numeric;
			unclassified: Numeric;
			may_be_outdated: boolean;
			mapped_may_be_outdated: boolean;
		} | null;
	} | null;
	coverage: Coverage & {
		current_system_may_be_outdated: boolean;
		index_truncated: boolean;
		indexed_systems: Numeric;
		indexed_body_keys: Numeric;
		omitted: Omitted & { unscoped_scans: Numeric };
	};
	limits: Record<"systems" | "body_keys", Numeric>;
	caveat: string;
}

// The older reads. Their ages count from the read, and some numbers are not strings.

type AgeStatus = "known" | "unknown" | "future_timestamp" | "out_of_range";
export interface Ages {
	source_age_seconds: Numeric | null;
	source_age_status: AgeStatus;
	receipt_age_seconds: Numeric | null;
	receipt_age_status: AgeStatus;
	/** `null` without a policy. */
	stale: boolean | null;
}
type SourceTimeStatus = "reported" | "unknown" | "invalid";
export interface Observation extends Ages {
	version: Numeric;
	source: "private_journal";
	sequence: string | null;
	event_kind: string | null;
	observed_at: string | null;
	source_time_status: SourceTimeStatus;
	received_at_unix: Numeric | null;
}
export interface FreshnessPolicy { version: Numeric; basis: string; max_age_seconds: Numeric }
interface Freshness { freshness_policy: FreshnessPolicy | null; stale: boolean | null }

export interface CommanderContext extends Freshness {
	schema_version: Numeric;
	confirmed_location: {
		system_name: string | null;
		system_address: string | null;
		star_pos_ly: Numeric[];
		observed_at: string | null;
		received_at_unix: Numeric;
		sequence: Numeric;
		source_time_status: SourceTimeStatus;
		observation: Observation;
	} | null;
	received_through: Numeric;
	processed_through: Numeric;
	transport_gap: boolean;
	parser_version: Numeric;
	unknown_events: Numeric;
	malformed_events: Numeric;
	warnings: string[];
	location_confidence: "unknown" | "incomplete_prefix" | "last_confirmed_observation";
}

export interface CategoryStatus extends Ages {
	/** `true` when a full list was read and nothing was lost since. */
	complete: boolean | null;
	confidence: "incomplete" | "complete_applied_prefix" | "unknown";
	evidence: {
		version: Numeric;
		source: "private_journal";
		event_kind: string;
		sequence: string;
		observed_at: string | null;
		received_at_unix: Numeric;
	} | null;
}
export interface Inventory extends Freshness {
	schema_version: Numeric;
	/** Counts by category and symbol. Read one with `materialCount`. */
	materials: Partial<Record<MaterialCategory, Record<string, Numeric>>>;
	category_complete: Partial<Record<MaterialCategory, boolean>>;
	category_status: Record<MaterialCategory, CategoryStatus>;
	observed_at: string | null;
	observed_at_scope: string;
	processed_through: string;
	received_through: string;
	transport_gap: boolean;
	warnings: string[];
	interpretation: string;
}

/**
 * How many of a material the commander holds. A material that the inventory
 * leaves out is 0 only where the category's list is complete, and otherwise
 * `null`: unknown.
 */
export function materialCount(inventory: Pick<Inventory, "materials" | "category_status">, material: Material) {
	const held = inventory.materials[material.category];
	if (held && Object.hasOwn(held, material.symbol)) return Number(held[material.symbol]);
	return inventory.category_status[material.category].confidence === "complete_applied_prefix" ? 0 : null;
}

export interface Opportunity {
	id: string;
	evidence_key: string;
	rule_version: Numeric;
	system_address: string;
	body_id: Numeric;
	body_name: string;
	biological_signals: Numeric;
	was_mapped: boolean | null;
	footfall_status: string;
	reason_codes: string[];
	observed_at: string | null;
	source_sequence: Numeric;
	evidence_change_sequence: Numeric;
	evidence_change_observed_at: string | null;
	landable_observed_at: string | null;
	biology_observed_at: string | null;
	footfall_observed_at: string | null;
	explanation: string;
	speech_text: string;
}
export interface Opportunities {
	system_address: string | null;
	opportunities: Opportunity[];
	rule_version: Numeric;
	processed_through: Numeric;
	transport_gap: boolean;
	speech_enabled: boolean;
	speech_delivery: string;
	caveat: string;
}

interface BodyEvidence {
	source: string;
	event_kind: string;
	sequence: Numeric;
	observed_at: string | null;
	source_time_status: SourceTimeStatus;
	observation: Observation;
}
interface BodyIdentity { version: Numeric; system_address: string; body_id: string }
export interface BodyScan {
	evidence: BodyEvidence;
	planet_class: string | null;
	star_type: string | null;
	landable: boolean | null;
	atmosphere_type: string | null;
	temperature_k: Numeric | null;
	distance_from_arrival_ls: Numeric | null;
	was_discovered: boolean | null;
	was_mapped: boolean | null;
	was_footfalled: boolean | null;
}
export interface BodyReference {
	body_id: Numeric;
	identity: BodyIdentity | null;
	body_name: string | null;
	basis: string;
	evidence: BodyEvidence;
	dossier: {
		body_id: Numeric;
		identity: BodyIdentity | null;
		body_name: string | null;
		name_evidence: BodyEvidence | null;
		scan: BodyScan | null;
		signal_reports: {
			evidence: BodyEvidence;
			signals: {
				canonical_type: string | null;
				display_name: string | null;
				category: string;
				count: Numeric | null;
			}[] | null;
			truncated: boolean;
		}[];
	} | null;
}
export interface BodyContext extends Freshness {
	schema_version: Numeric;
	system: { system_address: string; system_name: string | null; evidence: BodyEvidence } | null;
	current_body: BodyReference | null;
	last_scanned_body: BodyReference | null;
	selected_target: { status: string; reason: string };
	journal_coverage: {
		scope: string;
		bodies_retained: Numeric;
		max_bodies: Numeric;
		truncated: boolean;
		complete: boolean;
	};
	public_catalog: { status: string; reason: string };
	caveats: string[];
	processed_through: Numeric;
	received_through: Numeric;
	transport_gap: boolean;
	identity_encoding: string;
	receipt_evidence: string;
}

// Unsold data, without its page of rows

type Unvalued = "belt_or_ring" | "missing_class" | "unrecognized_class" | "missing_mass" | "mapped_without_scan"
	| "species_never_sold";
export interface UnsoldTotals {
	schema_version: Numeric;
	unsold: {
		/** `null` when nothing held has a known value. */
		estimated_credits: Numeric | null;
		last_death: {
			evidence: Evidence;
			vehicle: "ship" | "srv" | "on_foot" | "unknown";
			rule: "everything_lost" | "exploration_possibly_lost";
		} | null;
		oldest: Evidence | null;
		exploration: {
			systems: Numeric;
			bodies: Numeric;
			mapped_bodies: Numeric;
			estimated_credits: Numeric | null;
			body_credits: Numeric | null;
			discovery_scan_credits: Numeric | null;
			minimum_credit_bodies: Numeric;
			unvalued_bodies: Partial<Record<Unvalued, Numeric>>;
			bonus_flags_unknown: Numeric;
			uncertain_credits: Numeric | null;
			possibly_sold_systems: Numeric;
			possibly_lost_systems: Numeric;
			oldest: Evidence | null;
		};
		exobiology: {
			organisms: Numeric;
			estimated_credits: Numeric | null;
			possible_first_logged_bonus: Numeric | null;
			unvalued_organisms: Partial<Record<Unvalued, Numeric>>;
			logged_flag_unknown: Numeric;
			oldest: Evidence | null;
		};
		discovery_scan_only_systems: Numeric;
	};
	coverage: Coverage & {
		truncated: boolean;
		holdings_may_be_overstated: boolean;
		omitted: Omitted & Record<"unsold_bodies" | "unsold_organisms" | "discovery_scans" | "system_names"
			| "species_values" | "sales" | "losses" | "invalid_sales", Numeric>;
	};
	limits: Record<"unsold_bodies" | "unsold_organisms" | "sales" | "losses", Numeric>;
	estimate_excludes: string[];
	caveat: string;
}
