/**
 * Made-up commanders in the states that look different. They start from the test fixtures, which come from
 * the server's own code, and get times near today. No name, number or place in here is from a real journal.
 */
import { commanderPaths, type CommanderReads, type FittedModule, type ShipRow, type Source } from "../src/next/commander-api";
import { gradeCaps, materials } from "../src/next/names/materials";
import { emptyCommander, richCommander } from "../test/commander-fixtures";
import { random } from "../test/explorer-fixtures";

/** `failing` has some reads that fail, and `down` has only those. `long` has only names without a place to break them. */
export type State = "full" | "empty" | "old" | "failing" | "down" | "long";

const day = 86_400_000, hour = 1 / 24;
export const place = { address: "7207301546731", name: "Velloran Reach" };
const cities = [["Velloran Reach", "Calloway Dock"], ["Osk Tarrin", "Merrin Hub"], ["Nemora", "Ostrava Gate"], ["Tau Serrat", "Pike's Rest"]] as const;

/** Reads of a busy commander, `late` days after they stopped playing. */
function full(late: number): CommanderReads {
	const now = Date.now() - late * day;
	const ago = (days: number) => new Date(now - days * day).toISOString();
	let last = 400;
	const said = (days: number, event = "Loadout"): Source => ({ event, observed_at: ago(days), sequence: String(++last) });
	// Everything that the fixtures say happened on one morning.
	const reads = structuredClone(richCommander);
	const move = (value: unknown): void => {
		if (value === null || typeof value !== "object") return;
		for (const [key, child] of Object.entries(value)) {
			if ((key === "observed_at" || key === "written_at") && typeof child === "string") Object.assign(value, { [key]: ago(.09) });
			else move(child);
		}
	};
	move(reads);
	// Both plots stay as far apart as they are.
	const later = now - hour * 2 * day - Date.parse("2026-01-02T08:53:00Z");
	const shift = (value: unknown): void => {
		if (value === null || typeof value !== "object") return;
		for (const [key, child] of Object.entries(value)) {
			if (/_at(_earlier_check)?$/.test(key) && typeof child === "string") Object.assign(value, { [key]: new Date(Date.parse(child) + later).toISOString() });
			else shift(child);
		}
	};
	shift([reads.routes.routes, reads.routeCheck]);
	const roll = random(11);

	const { profile } = reads;
	Object.assign(profile, { name: "Vesper Lane", credits: 512_730_418 });
	Object.assign(profile.totals!.exploration, { systems_visited: 6340, hyperspace_distance_ly: 214_600, planets_scanned_to_level_3: 940, first_footfalls: 37, settlements_visited: 58 });
	Object.assign(profile.totals!.combat, { bounties_claimed: 318, conflict_zone_wins: 12, conflict_zones: 19 });
	Object.assign(profile.totals!.trade, { resources_traded: 171_350, market_profits: 1_720_000_000 });
	Object.assign(profile.totals!.time, { played_seconds: 1_150 * 3600 });
	let credits = 96_000_000, owned = 610_000_000;
	reads.wealth.page.rows = Array.from({ length: 34 }, (_, index) => {
		credits += (roll() - .32) * 52_000_000;
		if (index === 15) { credits -= 88_000_000; }
		owned += roll() * 44_000_000;
		return { credits: Math.round(Math.max(6_000_000, credits)), loan: 0, credits_source: said((34 - index) * 3.1 - 2.9, "LoadGame"), current_wealth: Math.round(owned), wealth_source: said((34 - index) * 3.1 - 2.9, "Statistics") };
	}).reverse();
	reads.wealth.page.total = 34;
	reads.wealth.page.rows[0].credits = profile.credits;

	const rank = (kind: string, value: number, name: string, progress: number | null) => ({ kind, rank: value, name, rank_source: said(.1, "Rank"), progress_percent: progress, progress_source: progress === null ? null : said(.1, "Progress") });
	reads.ranks.ranks = [rank("Combat", 4, "Expert", 71), rank("Trade", 6, "Entrepreneur", 41), rank("Explore", 8, "Elite", 88), rank("Soldier", 1, "Mostly Defenceless", 54), rank("Exobiologist", 5, "Taxonomist", null),
		rank("CQC", 1, "Mostly Helpless", 9), rank("Empire", 7, "Baron", 33), rank("Federation", 3, "Midshipman", 62)];
	reads.ranks.reputation = [{ superpower: "Alliance", reputation: 58.5, standing: "friendly" }, { superpower: "Empire", reputation: 83, standing: "friendly" }, { superpower: "Federation", reputation: -21, standing: "neutral" }, { superpower: "Independent", reputation: 7, standing: "neutral" }];
	reads.factions.page.rows = ["Velloran Dockers' Union", "Osk Tarrin Survey Corps", "Nemora Free Traders", "Silver Hand Brokers", "League of Tau Serrat", "Praxis 41 Cooperative", "Order of the Quiet Star", "Hiluwa Miners", "Red Lantern Syndicate", "Calloway Mutual"].map((faction, index) => {
		const reputation = [94, 61.5, 38, 12, 0, -8, 77, 24, -52, -93][index];
		return { faction, reputation, standing: reputation > 90 ? "allied" : reputation > 35 ? "friendly" : reputation > 4 ? "cordial" : reputation > -35 ? "neutral" : reputation > -90 ? "unfriendly" : "hostile", star_system: cities[index % 4][0], changed: said(index * 2.3 + .2, "Location"), reported: said(.2, "Location") };
	});
	reads.factions.page.total = 10;
	const engineer = (name: string, progress: string, grade: number | null, next: number | null) => ({ name, engineer_id: ++last, progress, grade, next_grade_percent: next, source: said(.1, "EngineerProgress"), unreadable_fields: [] });
	reads.engineers.engineers = [engineer("Ada Quillon", "Unlocked", 5, null), engineer("Bram Ostler", "Unlocked", 3, 64), engineer("Chidi Marrow", "Unlocked", 1, 12), engineer("Dela Finch", "Invited", null, null), engineer("Esko Varga", "Known", null, null), engineer("Farah Lund", "Acquainted", null, null)];

	const base = reads.ships.page.rows;
	const ship = (id: number, ship_type: string, name: string | null, value: number, where: number, more: Partial<ShipRow> = {}): ShipRow => ({
		...structuredClone(base[1]), ship_id: String(id), ship_type, ship_type_name: null, name, name_source: name ? said(3) : null, last_listing: { value, hot: false, source: said(1.2, "StoredShips") },
		place: { ...base[1].place, star_system: cities[where][0], station_name: cities[where][1], source: said(1.2, "StoredShips"), transfer_price: where ? 90_000 * where : null, transfer_time_seconds: where ? 1500 * where : null }, ...more,
	});
	const loadout = { ...base[0].loadout!, cargo_capacity: 64, max_jump_range_ly: 61.34, fuel_capacity_main: 32, fuel_capacity_reserve: .77, hull_health: .92, hull_value: 41_300_000, modules_value: 68_900_000, rebuy: 5_510_000, unladen_mass: 402.6, module_count: 24, source: said(.09) };
	reads.ships.page.rows = [
		ship(21, "mandalay", "Lantern Moth", 0, 0, { active: true, ident: "VL-21M", last_listing: null, loadout, place: { ...base[0].place, star_system: place.name, source: said(.09, "FSDJump") } }),
		ship(4, "python", "Heavy Weather", 138_200_000, 0, { ident: "VL-04P", loadout: { ...loadout, cargo_capacity: 256, max_jump_range_ly: 27.9, hull_health: 1, hull_value: 55_600_000, modules_value: 82_600_000, rebuy: 6_910_000, source: said(2) } }),
		ship(9, "krait_next", "Second Opinion", 121_700_000, 1, { loadout: { ...loadout, cargo_capacity: 82, max_jump_range_ly: 31.2, hull_health: 1, source: said(9) } }), ship(12, "panthermkii", "Slow Tuesday", 264_900_000, 2, { loadout: { ...loadout, cargo_capacity: 936, max_jump_range_ly: 24.6, fuel_capacity_main: 128, hull_health: 1, source: said(4) } }),
		ship(15, "cobramkv", "Paper Kite", 33_400_000, 1), ship(17, "dolphin", null, 8_150_000, 3, { place: { ...base[1].place, kind: "in_transit", star_system: cities[0][0], station_name: cities[0][1], arrival_due_at: ago(-.02), source: said(.02, "ShipyardTransfer") } }),
		ship(18, "vulture", "Kettle", 26_800_000, 3, { last_listing: { value: 26_800_000, hot: true, source: said(1.2, "StoredShips") }, loadout: { ...loadout, cargo_capacity: 4, max_jump_range_ly: 17.2, fuel_capacity_main: 8, hull_health: 1, source: said(6) } }), ship(2, "sidewinder", null, 41_200, 0),
	];
	Object.assign(reads.ships.ships, { total: 8, active_ship_id: "21", last_listed: { star_system: cities[0][0], station_name: cities[0][1], market_id: "5001", source: said(1.2, "StoredShips") } });
	reads.ships.page.total = 8;
	reads.fittedModules = { ...reads.fittedModules, ship: reads.ships.page.rows[0], page: { ...reads.fittedModules.page, rows: loadouts[21], total: loadouts[21].length } };
	reads.storedModules.page.rows = [["int_hyperdrive_overcharge_size5_class5", "Frame Shift Drive (SCO)", 5, "A", "FSD_LongRange", 5], ["int_shieldgenerator_size6_class3_fast", "Bi-Weave Shield Generator", 6, "C", "ShieldGenerator_Reinforced", 3], ["hpt_multicannon_gimbal_large", "Multi-Cannon", 3, "C", null, 0],
		["int_fuelscoop_size6_class5", "Fuel Scoop", 6, "A", null, 0], ["int_cargorack_size5_class1", "Cargo Rack", 5, "E", null, 0]].map(([item, name, size, rating, blueprint, level], index) => ({
		...reads.storedModules.page.rows[1], item: String(item), item_name: String(name), module: { name: String(name), category: "internal", class: Number(size), rating: String(rating), mount: null }, storage_slot: index + 3,
		star_system: cities[index % 4][0], station_name: cities[index % 4][1], buy_price: 7_300_000 >> index, engineering: blueprint ? { blueprint_name: String(blueprint), level: Number(level), quality: .8 } : null,
	}));
	reads.storedModules.page.total = 5;
	reads.storedModules.stored_modules.total = 5;
	reads.ships.stored_modules.total = 5;

	const [first] = reads.openMissions.page.rows;
	const mission = (id: number, title: string, kind: string, hours: number, reward: number, where: number, more: object = {}) => ({ ...structuredClone(first), mission_id: String(id), title, kind, expires_at: ago(-hours * hour), reward, faction: reads.factions.page.rows[id % 5].faction,
		accepted: said(.2, "MissionAccepted"), cargo: null, cargo_progress: null, expired: false, destination: { star_systems: [cities[where][0]], station_name: cities[where][1], settlement_name: null }, ...more });
	reads.openMissions.page.rows = [
		mission(71, "Deliver 128 units of Water Purifiers", "Mission_Delivery", 7, 2_350_000, 1, { cargo: { commodity: "waterpurifiers", commodity_name: "Water Purifiers", count: 128 }, cargo_progress: { commodity: "waterpurifiers", commodity_name: "Water Purifiers", update_type: "Deliver", items_collected: 128, items_delivered: 48, items_total: 128, items_remaining: 80, source: said(.1, "CargoDepot") } }),
		mission(72, "Scan the data link at Harrow Point", "Mission_Scan", 31, 980_000, 2, { destination: { star_systems: [cities[2][0]], station_name: null, settlement_name: "Harrow Point" } }),
		mission(73, "Take 6 guests to the Osk Tarrin rings", "Mission_Sightseeing", 90, 4_100_000, 1, { passenger_mission: true, passengers: { count: 6, type: "Tourist", vips: true, wanted: false } }),
		mission(74, "Bring in 9 pirates of Red Lantern Syndicate", "Mission_Massacre", 118, 6_720_000, 3, { wing: true, target: { name: null, type: "Pirates", faction: "Red Lantern Syndicate", kill_count: 9 } }),
	];
	Object.assign(reads.openMissions.missions, { as_of: ago(0), open: 4, expired: 0, offered_reward: { credits: 14_150_000, missions_without_stated_reward: 0 } });
	reads.openMissions.page.total = 4;
	if (late) {
		reads.openMissions.page.rows.forEach(row => { row.expired = true; });
		reads.openMissions.missions.expired = 4;
	}
	reads.endedMissions.page.rows.forEach((row, index) => Object.assign(row, { title: ["Rescue the crew of a stranded hauler", "Show six visitors the Nemora nebula"][index], faction: "Nemora Free Traders", ended: said(1.4 + index * 2, row.ended.event) }));
	Object.assign(reads.communityGoals.joined[0], { title: "Medicine for Tau Serrat", system: "Tau Serrat", market: "Pike's Rest", expiry: ago(-5.4), player_contribution: 1284, percentile_band: 25, current_total: 3_410_000, contributors: 1932 });
	Object.assign(reads.communityGoals.ended[0], { title: "Beacons for the Nemora run", system: "Nemora" });
	reads.communityGoals.as_of = ago(0);
	const pledge = reads.powerplay.pledge!;
	Object.assign(pledge, { power: "Isolde Kerrigan", rank: { value: 6, source: said(.1, "Powerplay") }, merits: { value: 17_415, source: said(.1, "PowerplayMerits") }, time_pledged_seconds: { value: 47 * 86_400, source: said(.1, "Powerplay") } });
	reads.powerplay.gains = [340, 85, 510].map((merits, index) => ({ ...reads.powerplay.gains[0], power: "Isolde Kerrigan", merits_gained: merits, total_merits: 17_415 - index * 340, source: said(.12 + index * .9, "PowerplayMerits"), system: { name: cities[index][0], system_address: "1", source: said(.2, "Location") } }));

	const system = reads.survey.current_system!;
	Object.assign(system, { system_address: place.address, name: place.name, arrived: said(.11, "FSDJump") });
	Object.assign(system.survey!, { body_count: 22, bodies_found: 17, bodies_not_found: 5, planets: 15, planets_mapped: 3, stars: 2, non_body_count: 6 });
	Object.assign(reads.context.confirmed_location!, { system_name: place.name, system_address: place.address, star_pos_ly: [412.5, -38.25, 1907.75] });
	const target = reads.opportunities.opportunities[0];
	reads.opportunities.system_address = place.address;
	reads.opportunities.opportunities = [{ ...target, id: "a", body_name: `${place.name} 4 a`, body_id: 14, biological_signals: 5, was_mapped: false }, { ...target, id: "b", body_name: `${place.name} 6`, body_id: 9, biological_signals: 2, was_mapped: false, footfall_status: "unknown" }];
	const body = reads.bodyContext;
	Object.assign(body.system!, { system_address: place.address, system_name: place.name });
	for (const one of [body.current_body!, body.last_scanned_body!]) {
		one.body_name = `${place.name} 4`;
		one.dossier!.body_name = one.body_name;
	}
	Object.assign(reads.unsold.unsold, { estimated_credits: 43_870_000, oldest: { sequence: "401", observed_at: ago(9.2) } });
	Object.assign(reads.unsold.unsold.exploration, { systems: 36, bodies: 247, mapped_bodies: 21, estimated_credits: 17_230_000, body_credits: 15_900_000, discovery_scan_credits: 1_330_000, oldest: { sequence: "401", observed_at: ago(9.2) } });
	Object.assign(reads.unsold.unsold.exobiology, { organisms: 8, estimated_credits: 26_640_000, possible_first_logged_bonus: 106_560_000, unvalued_organisms: {}, oldest: { sequence: "409", observed_at: ago(4.3) } });

	reads.inventory.materials = { Raw: {}, Manufactured: {}, Encoded: {} };
	for (const { symbol, category, grade, group } of materials) {
		const share = roll();
		if (grade === null || group === "Thargoid" && share < .7 || share < .08) continue;
		reads.inventory.materials[category]![symbol] = Math.round(gradeCaps[grade] * Math.min(1, share * 1.04));
	}
	for (const status of Object.values(reads.inventory.category_status)) Object.assign(status, { confidence: "complete_applied_prefix", complete: true });
	reads.cargo.items = [["Water Purifiers", "Machinery", 80, "71", 0], ["Limpets", "Non marketable", 24, null, 0], ["Palladium", "Metals", 14, null, 0], ["Biowaste", "Waste", 3, null, 3]].map(([name, category, count, mission_id, stolen]) => ({ symbol: String(name).toLowerCase(), name: String(name), category: String(category), count: Number(count), mission_id: mission_id as string | null, stolen: Number(stolen) }));
	reads.cargo.total_count = 121;
	Object.assign(reads.shipLocker.categories, {
		items: [["Power Regulator", 7], ["Health Monitor", 3], ["Suit Schematic", 5]].map(([name, count]) => ({ symbol: String(name), name: String(name), count: Number(count), mission_id: null })),
		components: [["Graphene", 42], ["Epoxy Adhesive", 31], ["Circuit Board", 19], ["Carbon Fibre Plating", 23]].map(([name, count]) => ({ symbol: String(name), name: String(name), count: Number(count), mission_id: null })),
		data: [["Manufacturing Instructions", 6], ["Settlement Defence Plans", 2]].map(([name, count]) => ({ symbol: String(name), name: String(name), count: Number(count), mission_id: null })),
	});
	return reads;
}

type Tuned = [blueprint: string, level: number, effect?: string];
type Fit = [slot: string, item: string, name: string, size: number, rating: string, more?: Partial<FittedModule> & { tuned?: Tuned }];
/** A `Loadout` as the API tells it. The mount of a weapon is in its symbol. */
const fit = (...modules: Fit[]): FittedModule[] => modules.map(([slot, item, name, size, rating, { tuned, ...more } = {}]) => {
	const hardpoint = /^(Tiny|Small|Medium|Large|Huge)(?:Mining)?Hardpoint/.exec(slot)?.[1], written = /_Size(\d)$/.exec(slot)?.[1];
	const slot_kind = hardpoint ? hardpoint === "Tiny" ? "utility" : "hardpoint" : slot.startsWith("Military") ? "military" : /^(?:Slot|Cargo|Passenger)\d/.test(slot) ? "optional" : ["PlanetaryApproachSuite", "PaintJob", "CargoHatch"].includes(slot) ? "other" : "core";
	return {
		slot, slot_kind, slot_size: hardpoint ? ["Tiny", "Small", "Medium", "Large", "Huge"].indexOf(hardpoint) : written ? Number(written) : null,
		item, module: { name, category: null, class: size, rating, mount: item.includes("_gimbal_") ? "gimballed" : slot_kind === "hardpoint" ? "fixed" : null }, on: true, priority: 1, health: 1, ammo_in_clip: null, ammo_in_hopper: null, value: 350_000 * (size + 1) ** 2,
		engineering: tuned ? { blueprint_name: tuned[0], level: tuned[1], quality: 1, experimental_effect: null, experimental_effect_name: tuned[2] ?? null, engineer: "Ada Quillon" } : null, ...more,
	};
});
const core = (ship: string, [plant, thrusters, drive, support, power, sensors, tank]: number[], rating = "A"): Fit[] => [
	["Armour", `${ship}_armour_grade1`, "Lightweight Alloy", 1, "C"], ["PowerPlant", "int_powerplant", "Power Plant", plant, rating], ["MainEngines", "int_engine", "Thrusters", thrusters, rating], ["FrameShiftDrive", "int_hyperdrive_overcharge", "Frame Shift Drive (SCO)", drive, "A"],
	["LifeSupport", "int_lifesupport", "Life Support", support, "D"], ["PowerDistributor", "int_powerdistributor", "Power Distributor", power, rating], ["Radar", "int_sensors", "Sensors", sensors, "D"], ["FuelTank", "int_fueltank", "Fuel Tank", tank, "C"],
	["PlanetaryApproachSuite", "int_planetapproachsuite_advanced", "Advanced Planetary Approach Suite", 1, "I"], ["CargoHatch", "modularcargobaydoor", "Cargo Hatch", 1, "H"],
];

/** What is fitted to the ships that have a `Loadout`, by their IDs. */
const loadouts: Readonly<Record<string, FittedModule[]>> = {
	// A long-range explorer.
	21: fit(["MediumHardpoint1", "hpt_beamlaser_gimbal_medium", "Beam Laser", 2, "D", { tuned: ["Weapon_LongRange", 3, "Thermal Vent"] }], ["MediumHardpoint2", "hpt_multicannon_gimbal_medium", "Multi-Cannon", 2, "F", { ammo_in_clip: 90, ammo_in_hopper: 2100 }], ["SmallHardpoint1", "hpt_mininglaser_fixed_small", "Mining Laser", 1, "D", { on: false }],
		["TinyHardpoint1", "hpt_heatsinklauncher_turret_tiny", "Heat Sink Launcher", 0, "I", { ammo_in_clip: 1, ammo_in_hopper: 2 }], ["TinyHardpoint2", "hpt_heatsinklauncher_turret_tiny", "Heat Sink Launcher", 0, "I", { ammo_in_clip: 1, ammo_in_hopper: 3 }], ["TinyHardpoint3", "hpt_shieldbooster_size0_class5", "Shield Booster", 0, "A", { tuned: ["ShieldBooster_Resistive", 4] }],
		...core("mandalay", [4, 5, 5, 4, 4, 4, 5]).map(([slot, item, name, size, rating]): Fit => [slot, item, name, size, rating, slot === "FrameShiftDrive" ? { tuned: ["FSD_LongRange", 5, "Mass Manager"] } : slot === "MainEngines" ? { tuned: ["Engine_Dirty", 5, "Stripped Down"] } : slot === "PowerPlant" ? { tuned: ["PowerPlant_Boosted", 2, "Thermal Spread"] } : slot === "PowerDistributor" ? { health: .81 } : {}]),
		["Slot01_Size6", "int_fuelscoop_size6_class5", "Fuel Scoop", 6, "A"], ["Slot02_Size5", "int_guardianfsdbooster_size5", "Guardian Frame Shift Drive Booster", 5, "H"], ["Slot03_Size4", "int_cargorack_size4_class1", "Cargo Rack", 4, "E"], ["Slot04_Size4", "int_shieldgenerator_size4_class2", "Shield Generator", 4, "D", { tuned: ["ShieldGenerator_Optimised", 3] }],
		["Slot05_Size3", "int_buggybay_size2_class2", "Planetary Vehicle Hangar", 2, "G"], ["Slot07_Size2", "int_repairer_size2_class5", "Auto Field-Maintenance Unit", 2, "A"], ["Slot08_Size1", "int_detailedsurfacescanner_tiny", "Detailed Surface Scanner", 1, "I", { tuned: ["Sensor_Expanded", 5] }], ["PaintJob", "paintjob_mandalay_synthetic", "Synthetic Paint", 1, "I"]),
	// A small fighter with a military slot.
	18: fit(["LargeHardpoint1", "hpt_pulselaserburst_gimbal_large", "Burst Laser", 3, "E", { tuned: ["Weapon_Efficient", 5, "Scramble Spectrum"] }], ["LargeHardpoint2", "hpt_multicannon_gimbal_medium", "Multi-Cannon", 2, "F", { ammo_in_clip: 90, ammo_in_hopper: 1480 }],
		["TinyHardpoint1", "hpt_shieldbooster_size0_class5", "Shield Booster", 0, "A"], ["TinyHardpoint3", "hpt_chafflauncher_tiny", "Chaff Launcher", 0, "I", { ammo_in_clip: 1, ammo_in_hopper: 10 }], ...core("vulture", [4, 5, 4, 3, 5, 4, 3]),
		["Slot01_Size5", "int_shieldgenerator_size5_class3_fast", "Bi-Weave Shield Generator", 5, "C"], ["Military01", "int_hullreinforcement_size4_class2", "Hull Reinforcement Package", 4, "D"], ["Slot03_Size2", "int_cargorack_size2_class1", "Cargo Rack", 2, "E"], ["Slot05_Size1", "int_dronecontrol_collection_size1_class4", "Collector Limpet Controller", 1, "B"]),
	// A large freighter with slots for cargo alone.
	12: fit(["LargeHardpoint1", "hpt_beamlaser_gimbal_large", "Beam Laser", 3, "C"], ["MediumHardpoint2", "hpt_multicannon_gimbal_medium", "Multi-Cannon", 2, "F", { ammo_in_clip: 90, ammo_in_hopper: 2100 }], ["TinyHardpoint1", "hpt_shieldbooster_size0_class5", "Shield Booster", 0, "A"], ["TinyHardpoint2", "hpt_plasmapointdefence_turret_tiny", "Point Defence", 0, "I", { ammo_in_clip: 12, ammo_in_hopper: 10_000 }],
		...core("panthermkii", [7, 8, 7, 5, 7, 5, 7]), ["Cargo01", "int_largecargorack_size8_class1", "Mk II Cargo Rack", 8, "D"], ["Slot01_Size8", "int_cargorack_size8_class1", "Cargo Rack", 8, "E"], ["Slot02_Size7", "int_cargorack_size7_class1", "Cargo Rack", 7, "E"], ["Slot03_Size6", "int_shieldgenerator_size6_class5", "Shield Generator", 6, "A"],
		["Slot04_Size6", "int_cargorack_size6_class1", "Cargo Rack", 6, "E"], ["Slot05_Size6", "int_cargorack_size5_class1", "Cargo Rack", 5, "E"], ["Slot06_Size5", "int_cargorack_size5_class1", "Cargo Rack", 5, "E"], ["Slot09_Size2", "int_dockingcomputer_advanced", "Advanced Docking Computer", 1, "E"]),
	// A medium trader, and a hardpoint that nobody knows.
	4: fit(["LargeHardpoint1", "hpt_beamlaser_gimbal_large", "Beam Laser", 3, "C"], ["LargeHardpoint4", "hpt_beamlaser_gimbal_large", "Beam Laser", 3, "C"], ["TinyHardpoint1", "hpt_shieldbooster_size0_class5", "Shield Booster", 0, "A"], ...core("python", [7, 6, 5, 4, 7, 6, 5]),
		["Slot01_Size6", "int_cargorack_size6_class1", "Cargo Rack", 6, "E"], ["Slot02_Size6", "int_cargorack_size6_class1", "Cargo Rack", 6, "E"], ["Slot03_Size6", "int_shieldgenerator_size6_class3_fast", "Bi-Weave Shield Generator", 6, "C"], ["Slot04_Size5", "int_cargorack_size5_class1", "Cargo Rack", 5, "E"]),
	// One of a type that nobody knows.
	9: fit(["LargeHardpoint1", "hpt_beamlaser_gimbal_large", "Beam Laser", 3, "C"], ...core("krait_next", [7, 6, 5, 4, 7, 6, 5]), ["Slot01_Size6", "int_cargorack_size6_class1", "Cargo Rack", 6, "E"]),
};

/** The fields that hold a name that the game or a player made up. */
const named = new Set(["name", "title", "faction", "station_name", "settlement_name", "star_system", "system_name", "body_name", "power", "superpower", "market", "system", "commodity_name", "item_name", "ship_type_name", "ident", "experimental_effect_name"]);
/** Gives everything a name of 51 letters. */
function stretch(value: unknown): void {
	if (value === null || typeof value !== "object") return;
	for (const [key, child] of Object.entries(value)) {
		if (typeof child === "string" && named.has(key)) Object.assign(value, { [key]: (child.replace(/[^A-Za-z]/g, "") + "wandererofthefarthestandquietestreachesbeyondeverymap").slice(0, 51) });
		else stretch(child);
	}
}

const paths = new Map(Object.entries(commanderPaths).map(([name, path]) => [path.replace(/&?\blimit=\d+/, "").replace(/\?$/, ""), name as keyof CommanderReads]));
const made = new Map<State, CommanderReads>();

/** The answer to a private read, or a failure. */
export function commanderAnswer(url: URL, state: State): { body: unknown; status?: number } | undefined {
	const view = url.searchParams.get("view");
	const name = paths.get(url.pathname + (view ? `?view=${view}` : ""));
	if (!name) return undefined;
	if (state === "down" || state === "failing" && (name === "ships" || name === "fittedModules" || name === "storedModules" || name === "inventory")) return { body: { error: "unavailable" }, status: 503 };
	if (!made.has(state)) {
		const reads = state === "empty" ? emptyCommander : full(state === "old" ? 41 : 0);
		if (state === "old") for (const read of [reads.profile, reads.ranks, reads.ships, reads.openMissions]) read.coverage.transport_gap = true;
		if (state === "long") stretch(reads);
		made.set(state, reads);
	}
	const reads = made.get(state)!;
	const id = url.searchParams.get("ship_id");
	if (name === "fittedModules" && id !== null) {
		const ship = reads.ships.page.rows.find(({ ship_id }) => ship_id === id) ?? null;
		const rows = state === "full" ? loadouts[id] : reads.fittedModules.page.rows;
		return { body: ship?.loadout ? { ...reads.fittedModules, ship, page: { ...reads.fittedModules.page, rows, total: rows.length } } : { ...reads.fittedModules, ship, page: { ...reads.fittedModules.page, rows: [], total: 0 } } };
	}
	return { body: reads[name] };
}
