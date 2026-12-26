import { expect, test } from "bun:test";
import { commanderPaths, materialCount, type CommanderReads } from "../src/next/commander-api";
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

test("the empty commander is unknown throughout, not zero", () => {
	const { profile, powerplay, survey, context, unsold, ships } = emptyCommander;
	expect([profile.name, profile.credits, profile.loan, profile.totals, survey.current_system, context.confirmed_location,
		unsold.unsold.estimated_credits, ships.ships.last_listed]).toEqual(Array(8).fill(null));
	expect(powerplay.status).toBe("unknown");
	expect(sparseCommander.profile.credits).toBe(0);
	expect(sparseCommander.profile.loan).toBeNull();
	expect(sparseCommander.profile.coverage.credits_may_be_outdated).toBe(true);
});
