import { expect, test } from "bun:test";
import { commanderPaths, materialCount, shipValue, type CommanderReads } from "../src/next/commander-api";
import { findMaterial } from "../src/next/names/materials";
import { shipSymbols } from "../src/next/names/ships";
import { emptyCommander, richCommander, sparseCommander } from "./commander-fixtures";

const commanders: Record<string, CommanderReads> = { richCommander, sparseCommander, emptyCommander };

test("every path has an answer in every fixture, and none names the player ID", () => {
	const reads = Object.keys(commanderPaths).toSorted();
	for (const [name, commander] of Object.entries(commanders)) {
		expect(Object.keys(commander).toSorted(), name).toEqual(reads);
		expect(JSON.stringify(commander)).not.toMatch(/"FID"|F0000000/);
	}
	expect(Object.values(commanderPaths).every(path => path.startsWith("/v1/dashboard/commander/"))).toBe(true);
});

test("the rich commander has something in every read, and no event was refused", () => {
	const { profile, ranks, ships, fittedModules, storedModules, openMissions, endedMissions } = richCommander;
	expect([profile, ranks, ships, openMissions, richCommander.communityGoals, richCommander.powerplay, richCommander.survey, richCommander.unsold]
		.map(read => read.coverage.omitted.invalid_events)).toEqual([0, 0, 0, 0, 0, 0, 0, 0]);
	expect(richCommander.context).toMatchObject({ unknown_events: 0, malformed_events: 0 });
	expect(profile.unreadable_totals).toEqual([]);
	const rows = [ranks.ranks, ranks.reputation, ships.page.rows, fittedModules.page.rows, storedModules.page.rows, openMissions.page.rows,
		endedMissions.page.rows, richCommander.communityGoals.joined, richCommander.communityGoals.ended, richCommander.powerplay.gains,
		richCommander.opportunities.opportunities];
	expect(rows.map(list => list.length > 0)).toEqual(rows.map(() => true));
	const { wealth, factions, engineers, cargo, shipLocker } = richCommander;
	expect([wealth, factions, engineers].map(read => read.coverage.omitted.invalid_events)).toEqual([0, 0, 0]);
	expect([wealth.page.rows, factions.page.rows, engineers.engineers, cargo.items, shipLocker.categories.components]
		.map(list => list?.length)).toEqual([2, 3, 3, 2, 1]);
	expect(shipLocker.categories.data).toEqual([]);
	expect(fittedModules.page.rows.map(row => [row.slot_kind, row.slot_size, row.module?.name])).toEqual([
		["core", null, "Lightweight Alloy"], ["optional", 6, "Cargo Rack"], ["utility", 0, undefined],
		["core", null, "Power Plant"], ["core", null, "Thrusters"], ["hardpoint", 2, "Beam Laser"],
	]);
	expect(richCommander.powerplay.status).toBe("pledged");
	expect(richCommander.survey.current_system?.survey?.bodies_found).toBe(4);
	expect(richCommander.bodyContext.current_body?.dossier?.scan?.landable).toBe(true);
	expect(richCommander.unsold.unsold.exobiology.organisms).toBe(2);
	for (const { ship_type } of ships.page.rows) expect(shipSymbols).toContain(ship_type);
});

test("a material that a list leaves out is zero only when the list is complete", () => {
	const count = (commander: CommanderReads, symbol: string) => materialCount(commander.inventory, findMaterial(symbol)!);
	expect(count(richCommander, "FedCoreComposites")).toBe(100);
	expect(count(richCommander, "zinc")).toBe(0);
	expect(count(richCommander, "nickel")).toBe(0);
	expect(count(sparseCommander, "iron")).toBe(3);
	expect(count(sparseCommander, "nickel")).toBeNull();
	expect(count(sparseCommander, "fedcorecomposites")).toBeNull();
	expect(count(emptyCommander, "iron")).toBeNull();
});

test("a ship is worth what the latest event with a value says", () => {
	const [active, stored] = richCommander.ships.page.rows;
	expect(shipValue(active!)).toMatchObject({ value: 125_000_000, source: { event: "Loadout" } });
	expect(shipValue(stored!)).toMatchObject({ value: 24_000_000, source: { event: "StoredShips" } });
	const source = (sequence: string) => ({ event: "Synthetic", sequence, observed_at: null });
	const loadout = { ...active!.loadout!, source: source("9") };
	const last_listing = { value: 5, hot: null, source: source("10") };
	expect(shipValue({ loadout, last_listing })?.value).toBe(5);
	expect(shipValue({ loadout, last_listing: { ...last_listing, value: null } })?.value).toBe(125_000_000);
	expect(shipValue({ loadout: { ...loadout, modules_value: null }, last_listing: null })).toBeNull();
	expect(shipValue(sparseCommander.ships.page.rows[0]!)).toBeNull();
});

test("the empty commander is unknown throughout, not zero", () => {
	const { profile, powerplay, survey, context, unsold, ships } = emptyCommander;
	expect([profile.name, profile.credits, profile.loan, profile.totals, survey.current_system, context.confirmed_location,
		unsold.unsold.estimated_credits, ships.ships.last_listed]).toEqual(Array(8).fill(null));
	const { cargo, shipLocker, engineers, wealth } = emptyCommander;
	expect([cargo.items, cargo.total_count, engineers.last_listed]).toEqual([null, null, null]);
	expect(Object.values(shipLocker.categories)).toEqual([null, null, null, null]);
	expect(cargo.file.status).toBe("not_captured");
	expect(wealth.page.rows).toEqual([]);
	expect(sparseCommander.wealth.page.rows).toMatchObject([{ credits: 0, loan: null, current_wealth: null }]);
	expect(powerplay.status).toBe("unknown");
	expect(sparseCommander.profile.credits).toBe(0);
	expect(sparseCommander.profile.loan).toBeNull();
	expect(sparseCommander.profile.coverage.credits_may_be_outdated).toBe(true);
});
