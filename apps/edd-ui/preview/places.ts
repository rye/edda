// Made-up systems and stations. Every name, number and place in here is invented.
import { colonyDepot, colonySite } from "./colonies";
import type { Body, Change, Depot, Faction, History, Requirement, Site, StationRecord, SystemRecord } from "../src/next/places/api";
import { random } from "../test/explorer-fixtures";

const now = Date.now(), day = 86_400_000;
const ago = (days: number) => new Date(now - days * day).toISOString();

const name = "Velloran Reach", address = "7207301546731";
const planet = (body_id: number, parent_id: number, label: string, kind: string, arrival_ls: number, rest: Partial<Body> = {}): Body =>
	({ body_id, parent_id, name: `${name} ${label}`, kind: "planet", class: kind, arrival_ls, landable: false, terraforming: "none", scanned_at: ago(5), ...rest });
const landable = (gravity_g: number, temperature_k: number, radius_km: number, materials: Record<string, number> = { iron: 21.3, nickel: 16.1, sulphur: 18.7, carbon: 15.8, phosphorus: 10.2, manganese: 8.9, zinc: 5.8, arsenic: 1.6, tin: 1.6 }): Partial<Body> =>
	({ landable: true, gravity_g, temperature_k, radius_km, materials_percent: materials, atmosphere: "none", volcanism: "none", claims: { discovered: true, mapped: false, footfall: false, observed_at: ago(5) } });
const bodies: Body[] = [
	{ body_id: 0, name: "Barycenter", kind: "barycenter" },
	{ body_id: 1, parent_id: 0, name: `${name} A`, kind: "star", class: "K", luminosity: "V", arrival_ls: 0, temperature_k: 4640, radius_km: 531_000, scanned_at: ago(5),
		rings: [{ ordinal: 101, name: null, class: "rocky" }] },
	planet(3, 1, "A 1", "metal_rich", 14.2, { ...landable(.41, 1284, 2210, { iron: 34.6, nickel: 26.2, chromium: 15.6, manganese: 14.3, zirconium: 4.0, tin: 2.1, tungsten: 1.9, mercury: 1.5 }), volcanism: "minor_metallic_magma", signals: [{ name: "geological", count: 4 }] }),
	planet(4, 1, "A 2", "high_metal_content", 262, { gravity_g: 1.12, temperature_k: 388, radius_km: 6120, atmosphere: "thick_carbon_dioxide", terraforming: "terraformable" }),
	planet(5, 1, "A 3", "earth_like", 417, { gravity_g: .94, temperature_k: 289, radius_km: 6034, atmosphere: "earth_like" }),
	planet(6, 5, "A 3 a", "rocky", 418.6, landable(.14, 231, 1610)),
	planet(7, 1, "A 4", "gas_giant_class_1", 1296, { gravity_g: 2.3, temperature_k: 128, radius_km: 71_200, reserve: "major", rings: [{ ordinal: 1, name: `${name} A 4 A Ring`, class: "metallic" }, { ordinal: 2, name: `${name} A 4 B Ring`, class: "icy" }], signals: [{ name: "platinum", count: 2, ring: 1 }, { name: "tritium", count: 3, ring: 2 }] }),
	{ body_id: 8, parent_id: 7, name: null, kind: "barycenter" },
	planet(9, 8, "A 4 a", "icy", 1297.4, { ...landable(.09, 96, 1180), signals: [{ name: "geological", count: 2 }] }),
	planet(10, 8, "A 4 b", "rocky_ice", 1297.5, { ...landable(.17, 104, 1890), atmosphere: "thin_argon", signals: [{ name: "biological", count: 3 }, { name: "bacterium" }, { name: "fonticulua" }, { name: "stratum" }] }),
	planet(11, 7, "A 4 c", "water_world", 1301, { gravity_g: .61, temperature_k: 268, radius_km: 4210, atmosphere: "ammonia" }),
	{ body_id: 12, parent_id: 0, name: `${name} B`, kind: "star", class: "M", luminosity: "Va", arrival_ls: 24_810, temperature_k: 2890, radius_km: 310_400, scanned_at: ago(5) },
	planet(13, 12, "B 1", "rocky", 24_822, { ...landable(.22, 176, 2040), signals: [{ name: "human", count: 2 }] }),
	planet(14, 12, "B 2", "gas_giant_class_3", 25_130, { gravity_g: 3.1, temperature_k: 412, radius_km: 74_900 }),
	planet(15, 12, "B 3", "icy", 25_970, { ...landable(.31, 71, 3320), atmosphere: null, volcanism: null, claims: null }),
];

const factions: Faction[] = [
	{ name: "Velloran Cooperative", allegiance: "alliance", government: "cooperative", influence_percent: 34.86, state: "expansion", active_states: ["expansion", "boom"], pending_states: null, recovering_states: null },
	{ name: "Free Haulers of Osk", allegiance: "independent", government: "confederacy", influence_percent: 22.18, state: "war", active_states: ["war"], pending_states: null, recovering_states: null },
	{ name: "Praxis Logistics", allegiance: "federation", government: "corporate", influence_percent: 21.74, state: "war", active_states: ["war"], pending_states: null, recovering_states: null },
	{ name: "Hiluwa Assembly", allegiance: "alliance", government: "democracy", influence_percent: 11.02, state: "none", active_states: null, pending_states: ["election"], recovering_states: null },
	{ name: "Red Lanterns", allegiance: "independent", government: "anarchy", influence_percent: 6.9, state: "bust", active_states: ["bust"], pending_states: null, recovering_states: ["lockdown"] },
	{ name: "Order of the Quiet Star", allegiance: "empire", government: "theocracy", influence_percent: 3.3, state: "none", active_states: null, pending_states: null, recovering_states: null },
];

/** A walk that ends at the values above, in which most days have a report. One faction leaves on the way, and one never changes. */
function influence(days: number, stored: number): History {
	const roll = random(11), left = "Tarrin Mining Guild", leaves = 13;
	const walk = new Map([...factions.slice(0, 5).map(({ name, influence_percent }) => [name, influence_percent!] as const), [left, 0] as const]);
	const changes = new Map<string, Change[]>([...walk].map(([faction, value]) => [faction, faction === left ? [] : [{ at: ago(.4), influence_percent: value }]]));
	const drift = [.34, -.42, .22, -.16, .06];
	for (let back = 1.3; back < stored; back += .75 + roll() * 1.1) {
		[...walk.keys()].forEach((faction, index) => {
			if (faction === left) {
				if (back < leaves) return;
				const value = Math.round((2.6 + (back - leaves) * .19 + roll() * .9) * 100) / 100;
				const list = changes.get(left)!;
				if (!list.length) list.unshift({ at: ago(leaves - .2), influence_percent: 0 });
				list.unshift({ at: ago(back), influence_percent: Math.min(9, value) });
				return;
			}
			if (roll() < .22) return;
			const swing = index === 1 || index === 2 ? 2.1 : 1.3;
			const value = Math.max(1.2, Math.round((walk.get(faction)! - drift[index] + (roll() - .5) * swing) * 100) / 100);
			walk.set(faction, value);
			changes.get(faction)!.unshift({ at: ago(back), influence_percent: value });
		});
	}
	const first = ago(stored);
	for (const list of changes.values()) list[0].at = first;
	const from = ago(days);
	return { factions_at: ago(.4), influence_since: first, influence: [...changes].map(([faction, list]) => {
		const start = Math.max(0, list.findLastIndex(({ at }) => at < from));
		return { faction, changes: list.slice(start) };
	}) };
}

const full = ["market", "outfitting", "shipyard", "refuel", "repair", "restock", "cartographics", "missions", "contacts", "crew_lounge", "livery", "search_and_rescue", "technology_broker", "interstellar_factors", "vista_genomics", "bartender", "pioneer_supplies", "social_space", "apex_interstellar", "powerplay", "tuning", "dock", "station_menu"];
const market = [
	["Gold", "metals", 0, 47_210, 0, 1_830], ["Silver", "metals", 0, 37_904, 0, 2_215], ["Steel", "metals", 3_104, 2_790, 18_420, 0], ["Titanium", "metals", 4_377, 4_105, 9_260, 0], ["Aluminium", "metals", 1_562, 1_388, 26_730, 0],
	["Polymers", "industrial_materials", 811, 655, 7_318, 0], ["Ceramic Composites", "industrial_materials", 703, 540, 0, 0], ["Water Purifiers", "machinery", 0, 1_016, 0, 5_604], ["Power Generators", "machinery", 0, 2_934, 0, 3_377],
	["Fruit and Vegetables", "foods", 395, 288, 3_120, 0], ["Tea", "foods", 0, 2_241, 0, 912], ["Velloran Glass", "consumer_items", 12_660, 0, 14, 0], ["Medical Diagnostic Equipment", "technology", 0, 4_018, 0, 640],
] as const;
const system = { address, name };
const modules = [["Beam Laser", "hardpoint", [1, 2, 3], "CDE"], ["Multi-Cannon", "hardpoint", [1, 2, 3], "EF"], ["Rail Gun", "hardpoint", [1, 2], "BD"], ["Heat Sink Launcher", "utility", [0], "I"], ["Kill Warrant Scanner", "utility", [0], "ABCDE"],
	["Power Plant", "standard", [2, 3, 4, 5, 6], "ACE"], ["Thrusters", "standard", [2, 3, 4, 5], "ABCDE"], ["Frame Shift Drive", "standard", [2, 3, 4, 5], "ABC"], ["Shield Generator", "internal", [2, 3, 4, 5], "ACE"], ["Cargo Rack", "internal", [1, 2, 3, 4, 5, 6], "E"], ["Fuel Scoop", "internal", [1, 2, 3, 4], "ABCDE"]] as const;

const station = (id: string, name: string, type: string | null, rest: Partial<StationRecord>): StationRecord => ({ id, name, type, updated_at: ago(1), docked_at: null, market_at: null, modules_at: null, ships_at: null, services: null, system, ...rest });
const stations: StationRecord[] = [
	// The game never says which body a station in space is at.
	station("3700000001", "Calloway Dock", "orbis", {
		arrival_ls: 417.6, faction: "Velloran Cooperative", allegiance: "alliance", government: "cooperative", economy: "industrial", economies: ["industrial", "high_tech"], pads: { small: 17, medium: 18, large: 9 }, largest_pad: "large", services: full,
		updated_at: ago(.4), docked_at: ago(.4), market_at: ago(.4), modules_at: ago(3), ships_at: ago(19), prohibited: ["Imperial Slaves", "Narcotics"],
		market: market.map(([commodity, category, buy_price, sell_price, supply, demand]) => ({ commodity, category, buy_price, sell_price, supply, demand, rare: commodity === "Velloran Glass" })),
		modules: modules.flatMap(([name, category, sizes, ratings]) => sizes.flatMap(size => [...ratings].map(rating => ({ name, category, class: size, rating })))),
		ships: ["Adder", "Asp Explorer", "Cobra Mk III", "Diamondback Explorer", "Hauler", "Krait Phantom", "Sidewinder", "Type-6 Transporter", "Viper Mk III"],
	}),
	station("3700000002", "Merrin Hub", "outpost", { arrival_ls: 262.4, docked_at: ago(2), faction: "Free Haulers of Osk", government: "confederacy", economy: "refinery", pads: { small: 3, medium: 1, large: 0 }, largest_pad: "medium", services: ["market", "refuel", "repair", "restock", "missions", "black_market"], updated_at: ago(2), market_at: ago(2) }),
	station("3700000003", "Sable Terminal", "planetary_port", { arrival_ls: 418, body_id: 6, faction: "Velloran Cooperative", government: "cooperative", economy: "extraction", pads: { small: 4, medium: 4, large: 2 }, largest_pad: "large", services: ["market", "outfitting", "refuel", "repair", "restock", "cartographics", "vista_genomics", "missions", "material_trader"], updated_at: ago(6) }),
	station("3700000004", "Ostrava Gate", "coriolis", { arrival_ls: 24_826, docked_at: ago(4), faction: "Praxis Logistics", allegiance: "federation", government: "corporate", economy: "high_tech", state: "damaged", pads: { small: 8, medium: 12, large: 8 }, largest_pad: "large", services: ["refuel", "repair", "search_and_rescue"], updated_at: ago(41) }),
	station("3700000005", "Dunmore Orchard", "settlement", { arrival_ls: 418, body_id: 6, faction: "Hiluwa Assembly", economy: "agriculture", largest_pad: "small", services: ["missions"], updated_at: ago(9) }),
	station("3700000006", "Pike's Rest", "settlement", { arrival_ls: 24_822, body_id: 13, faction: "Red Lanterns", economy: "extraction", largest_pad: "medium", updated_at: ago(70) }),
	station("3700000007", "Orbital Construction Site: Tamsin Relay", "space_construction_depot", { arrival_ls: 1302, body_id: 11, faction: "Tamsin Builders", pads: { small: 0, medium: 0, large: 4 }, largest_pad: "large", services: ["dock", "construction"], updated_at: ago(.2) }),
	station("3700000008", "Planetary Construction Site: Corvane Flats", "planetary_construction_depot", { arrival_ls: 14, body_id: 3, largest_pad: "large", services: ["dock", "construction"], updated_at: ago(3) }),
	station("3700000009", "Lantern of Nemora K3X-72Z", "fleet_carrier", { arrival_ls: 1310, docking_access: "all", largest_pad: "large", services: ["market", "refuel", "repair", "restock", "carrier_management"], updated_at: ago(1.2) }),
	station("3700000010", "Nyx Anchorage H0W-41B", "fleet_carrier", { arrival_ls: 2, docking_access: "squadron_friends", largest_pad: "large", services: ["refuel"], updated_at: ago(26) }),
	// Only ships that came close named it.
	station("3700000014", "Harrow Point", null, { body_id: 10, latitude_deg: -12.4071, longitude_deg: 88.1203, updated_at: ago(12) }),
];
/** It has the type of a surface port, and only its services say that it is a construction site. */
const ship = station("3700000013", "Colony Ship Wren", "planetary_outpost", { arrival_ls: 96, largest_pad: "large", services: ["dock", "construction", "market"], updated_at: ago(33), docked_at: ago(33), system: { address: "7207301546803", name: "Ardent Hollow" } });
/** Nobody reported anything for almost two years. Since then one faction arrived, and another left and came back. */
const sparse: History = { factions_at: ago(1), influence_since: ago(700), influence: Object.entries({
	"Hollow Wardens": [[700, 58.2], [64, 49.6], [20, 41.3]], "Ardent Union": [[700, 29.4], [64, 33.1], [6, 38.9]], "Wren Settlers": [[20, 4.1], [6, 9.7]], "Free Haulers of Osk": [[700, 12.4], [48, 0], [20, 7.2], [6, 4.4]],
	"Red Lanterns": [[6, 5.7]],
}).map(([faction, changes]) => ({ faction, changes: changes.map(([days, influence_percent]) => ({ at: ago(days), influence_percent })) })) };
const listed = stations.map(({ market: _market, modules: _modules, ships: _ships, prohibited: _prohibited, system: _system, ...rest }) => rest);

const place = (index: number, name: string) => ({ address: String(7207301546800 + index), name, position_ly: [418.2, -31.4, 1911.6] as [number, number, number] });
const systems: Record<string, SystemRecord | "failed"> = {
	[address]: {
		address, name, position_ly: [412.5, -38.25, 1907.75], updated_at: ago(.2), factions_at: ago(.4), population: 1_840_000, allegiance: "alliance", government: "cooperative", economy: "industrial", second_economy: "extraction", security: "medium",
		controlling_faction: "Velloran Cooperative", power: "edmund_mahon", powers: ["edmund_mahon"], power_state: "fortified", star_class: "K", body_count: 17, bodies, stations: listed, factions,
		conflicts: [{ kind: "war", status: "active", first: { faction: "Free Haulers of Osk", stake: "Merrin Hub", days_won: 2 }, second: { faction: "Praxis Logistics", stake: null, days_won: 1 } }],
	},
	// Known only from a route.
	"7207301546800": { ...place(0, "Tau Serrat"), updated_at: null, star_class: "F" },
	// A few old and partial reports.
	"7207301546801": {
		...place(1, "Praxis 41"), updated_at: ago(214), factions_at: ago(214), population: 12_400, government: "corporate", controlling_faction: "Praxis Logistics", star_class: "DA", body_count: 9,
		bodies: [{ body_id: 0, name: "Praxis 41", kind: "star", class: "DA", arrival_ls: 0 }, { body_id: 4, parent_id: 2, name: "Praxis 41 2 a", kind: "planet", class: "icy", arrival_ls: 812, landable: null }],
		factions: [{ name: "Praxis Logistics", government: "corporate", influence_percent: 71.4 }, { name: "Red Lanterns", influence_percent: null }],
		stations: [{ id: "3700000011", name: "Holt's Landing", type: null, updated_at: ago(214) }],
	},
	"7207301546802": "failed",
	"7207301546803": {
		...place(3, "Ardent Hollow"), updated_at: ago(1), factions_at: ago(1), population: 3_900, government: "democracy", controlling_faction: "Hollow Wardens", star_class: "G",
		factions: sparse.influence!.map(({ faction, changes }) => ({ name: faction, influence_percent: changes.at(-1)!.influence_percent })), stations: [ship],
	},
};

const need = (display_name: string, required: number, provided: number, payment: number): Requirement => ({ name: display_name.toLowerCase().replaceAll(" ", ""), display_name, required, provided, remaining: Math.max(0, required - provided), payment });
const resources = [
	need("Steel", 7_240, 5_116, 4_402), need("Titanium", 5_310, 5_310, 5_238), need("Aluminium", 4_815, 1_207, 2_519), need("Liquid Oxygen", 1_944, 0, 1_126), need("Ceramic Composites", 826, 826, 1_244), need("Polymers", 588, 310, 1_037),
	need("CMM Composite", 4_633, 2_890, 6_716), need("Copper", 391, 391, 1_209), need("Insulating Membrane", 377, 120, 11_402), need("Computer Components", 68, 68, 1_318), need("Power Generators", 21, 0, 3_466), need("Water Purifiers", 41, 17, 947),
];
const sum = (part: "required" | "provided") => resources.reduce((total, row) => total + row[part], 0);
const share = sum("provided") / sum("required");
const identity = (name: string) => ({ station_name: name, system_name: "Velloran Reach", system_address: address });
export const sites: Site[] = [
	{ market_id: "3700000007", identity: identity("Orbital Construction Site: Tamsin Relay"), latest_observation: { observed_at: ago(1.1) }, construction_progress: share, construction_complete: false, construction_failed: false, total_remaining: sum("required") - sum("provided"), awaiting_report_after_contribution: true },
	{ market_id: "3700000012", identity: identity("Planetary Construction Site: Hollis Station"), latest_observation: { observed_at: ago(8) }, construction_progress: 1, construction_complete: true, construction_failed: false, total_remaining: 0 },
];
sites.push(colonySite);
const depots: Record<string, Depot> = {
	[colonySite.market_id]: colonyDepot,
	"3700000007": { status: "ok", site: sites[0], snapshot: { ...sites[0], evidence: { observed_at: ago(1.1) }, resources } },
	"3700000013": { status: "ok", site: { market_id: "3700000013" }, snapshot: { construction_progress: .07, construction_complete: false, construction_failed: false, total_remaining: null, evidence: { observed_at: ago(2) }, resources: [] } },
	"3700000012": { status: "ok", site: sites[1], snapshot: { ...sites[1], evidence: { observed_at: ago(8) }, resources: resources.map(row => ({ ...row, provided: row.required, remaining: 0 })) } },
};

/** The answers for the pages about one place. Undefined if the request is not about one. */
export function answerPlace(pathname: string, search: URLSearchParams, body: Record<string, unknown>): { status: number; body: unknown } | undefined {
	const ok = (body: unknown) => ({ status: 200, body });
	const asked = pathname.match(/^\/v1\/galaxy\/system\/(\d+)$/)?.[1];
	if (asked) {
		const record = systems[asked];
		return record === "failed" ? { status: 503, body: { error: "galaxy_unavailable" } } : record ? ok(record) : { status: 404, body: { error: "system_not_found" } };
	}
	if (pathname === "/v1/dashboard/search/galaxy/history") {
		if (body.system === "7207301546803") return ok({ history: sparse });
		if (body.system !== address) return ok({ history: { factions_at: ago(214), influence_since: null, influence: null } });
		return ok({ history: influence(Number(body.days), 64) });
	}
	if (pathname === "/v1/dashboard/search/galaxy/read-station") {
		const found = [...stations, ship].find(({ id }) => id === body.id);
		return body.id === "3700000099" ? { status: 503, body: { error: "galaxy_query_timeout" } } : ok({ station: found ?? null });
	}
	if (pathname === "/v1/dashboard/commander/construction") {
		if (search.get("view") === "sites") return ok({ status: "ok", sites });
		const id = search.get("market_id")!;
		if (search.get("view") !== "history") return ok(depots[id] ?? { status: "no_observed_depot" });
		const steps = id === "3700000013" ? [0, .02, .07] : id === "3700000012" ? [.12, .3, .52, .77, 1] : [0, .004, .09, .21, .24, .38, .47, share];
		return ok({ status: "ok", has_more: false, observations: depots[id] ? steps.map((construction_progress, index) => ({ construction_progress, construction_complete: construction_progress === 1, evidence: { observed_at: ago((id === "3700000012" ? 8 : id === "3700000013" ? 2 : 1.1) + (steps.length - 1 - index) * 2.3) } })).toReversed() : [] });
	}
}

export const placePages = [
	{ name: "system", path: `/system/${address}` },
	{ name: "system-month", path: `/system/${address}?days=30` },
	{ name: "system-bodies", path: `/system/${address}?tab=bodies` },
	{ name: "system-stations", path: `/system/${address}?tab=stations` },
	{ name: "system-stations-ground", path: `/system/${address}?tab=stations&where=ground` },
	{ name: "system-map", path: `/system/${address}?tab=map&view=map`, quiet: 2000 },
	{ name: "system-map-body", path: `/system/${address}?tab=map&view=map&body=5`, quiet: 2000 },
	{ name: "system-empty", path: "/system/7207301546800" },
	{ name: "system-old", path: "/system/7207301546801" },
	{ name: "system-sparse", path: "/system/7207301546803?days=all" },
	{ name: "system-failed", path: "/system/7207301546802" },
	{ name: "system-missing", path: "/system/7207301546899" },
	{ name: "station", path: "/station/3700000001" },
	{ name: "station-ground", path: "/station/3700000014" },
	{ name: "station-lost", path: "/station/3700000004" },
	{ name: "station-market", path: "/station/3700000001?tab=market" },
	{ name: "station-outfitting", path: "/station/3700000001?tab=outfitting" },
	{ name: "station-shipyard", path: "/station/3700000001?tab=shipyard" },
	{ name: "station-partial", path: "/station/3700000006" },
	{ name: "station-building", path: "/station/3700000007" },
	{ name: "station-ship", path: "/station/3700000013" },
	{ name: "station-unseen", path: "/station/3700000008" },
	{ name: "station-complete", path: "/station/3700000012" },
	{ name: "station-failed", path: "/station/3700000099" },
	{ name: "station-carrier", path: "/station/3700000009" },
];
