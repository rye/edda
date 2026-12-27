import { expect, test } from "bun:test";
import { guestModes } from "../src/next/public-modes";
import { powers } from "../src/next/powers";
import { mustHaves } from "../src/next/search-colonies";
import { aspects, best, checks, knownFacts, knownWarnings, reasonText, scanText, totalText, warningText, type Colony } from "../src/next/search-colony";
import { modes } from "../src/next/search-modes";
import { movedSearch } from "../src/next/search-moved";
import { colonyPresets } from "../src/next/search-presets";

const source = (path: string) => Bun.file(`${import.meta.dir}/../../../${path}`).text();
const snake = (name: string) => name.replace(/(?<!^)[A-Z]/g, letter => `_${letter}`).toLowerCase();
const variants = (code: string, name: string) =>
	[...code.match(new RegExp(`enum ${name} \\{([\\s\\S]*?)\\n\\}`))![1].matchAll(/^\t([A-Z]\w+),/gm)].map(match => snake(match[1]));

test("the names match those of the search", async () => {
	const [search, points, lists, details] = await Promise.all(["edd-galaxy-search/src/colony.rs", "edd-galaxy-search/src/colony/points.rs", "edd-galaxy-model/src/vocabulary/lists.rs", "edd-galaxy-search/src/colony/details.rs"].map(source));
	expect(Object.keys(mustHaves).sort()).toEqual(variants(search, "MustHave").sort());
	expect([...knownFacts].sort()).toEqual(variants(points, "Fact").sort());
	for (const kind of knownWarnings) expect(details.split("#[cfg(test)]")[0]).toMatch(new RegExp(`['"]${kind}['"]`));
	expect(variants(search, "Aspect")).toEqual([...aspects]);
	const known = lists.match(/POWER: Vocabulary =([^;]*);/)![1];
	expect([...known.matchAll(/\(\d+, "([a-z_]+)"/g)].map(match => match[1]).sort()).toEqual([...powers].sort());
});

const nobody = { score: 0, reasons: [] };
const colony: Colony = {
	address: "1", distance_ly: 30, home_distance_ly: 12, total: 0, scores: { supplies: nobody, room: nobody, special: nobody, location: nobody },
	inhabited_within_15_ly: 0, nearest_inhabited: null, supply_hub: null, power_support: null,
};

test("reasons are in words, and the best come first", () => {
	expect(reasonText(colony, { fact: "earth_like", count: 1, points: 40 })).toBe("1 Earth-like world");
	expect(reasonText(colony, { fact: "planets", count: 1_200, points: 20 })).toBe("1,200 planets and moons");
	expect(reasonText(colony, { fact: "home", distance_ly: 12, points: 35 }, true)).toBe("12 ly from home");
	// Also if both distances are the same, or are not.
	expect(reasonText(colony, { fact: "home", distance_ly: 12, points: 35 })).toBe("12 ly from the start");
	expect(reasonText(colony, { fact: "supply_hub", distance_ly: 3.14, points: 25 })).toBe("3.1 ly from supplies in a large system");
	expect(reasonText(colony, { fact: "some_new_fact", points: 1 })).toBe("Some new fact");
	expect(best([{ fact: "a", points: 1 }, { fact: "b", points: 3 }, { fact: "c", points: 2 }]).map(({ fact }) => fact)).toEqual(["b", "c"]);
});

test("a system says how completely it was scanned", () => {
	const scan = (state: "complete" | "partial" | "unknown_total" | "none", reported_total: number | null, scanned: number) =>
		scanText({ ...colony, scan: { state, reported_total, scanned, known: scanned } })?.label;
	expect([scan("complete", 9, 9), scan("partial", 9, 1), scan("unknown_total", null, 1), scan("none", 9, 0)])
		.toEqual(["Fully scanned", "1 of 9 bodies scanned", "1 body scanned", "Not scanned"]);
	expect(scanText(colony)).toBeUndefined();
});

test("a contact that nobody knows is something to check, and one that was not read is not", () => {
	expect(checks(colony).at(-1)).toBe("A port within 15 ly has a colonization contact. None is known.");
	expect(checks({ ...colony, details_missing: true }).join()).not.toContain("None is known");
});

test("only links that ask for a colony move, and say what they lose", () => {
	const moved = (search: Record<string, unknown>) => movedSearch(modes, search);
	for (const search of [
		{ mode: "stations", colonizable: true }, { mode: "systems", survey: "footfall", colonizable: false, acquisition_power: "yuri_grom" },
		{ mode: "systems", claim_faction: "Synthetic Company" }, { mode: "systems", departure_power: "yuri_grom" }, { mode: "systems", survey: "overview", rocky: true, metal: true },
	]) expect(moved(search)).toEqual({ search });
	expect(moved({ mode: "systems", colonizable: true, max_population: 0, acquisition_power: "A. Unknown" })).toEqual({ search: { mode: "colonies", acquisition_power: "a_unknown" }, left: [] });
	expect(moved({ mode: "systems", colonizable: true, q: "Aster", survey: "footfall", min_leads: 3, rocky: true, metal: true, max_population: 9, radius_ly: 75 })).toEqual({
		search: { mode: "colonies", radius_ly: 75, must_have: "landable_rocky" },
		left: ["Name starts with: Aster", "Exploration: First-footfall pockets", "Minimum leads per system: 3", "Maximum population: 9", "Require a high metal content world"],
	});
});

test("presets of weights leave the rest alone", () => {
	for (const { fields } of colonyPresets.slice(0, 4)) expect(Object.keys(fields)).toEqual([...aspects]);
});

test("a warning has words, and the total follows from what is shown", () => {
	expect(warningText({ kind: "unknown_station", name: "Somewhere", seen_at: null })).toBe("Somewhere was reported here, and nobody said what it is. If it is a port, the system is taken.");
	expect(warningText({ kind: "something_new", name: null, seen_at: null })).toBe("Something new.");
	const scores = { supplies: { score: 100, reasons: [] }, room: { score: 66, reasons: [] }, special: { score: 58, reasons: [] }, location: { score: 78.6, reasons: [] } };
	expect(totalText({ ...colony, total: 83, scores }, { supplies: 10, room: 5, special: 1, location: 3 })).toBe("(100 × 10 + 66 × 5 + 58 × 1 + 78.6 × 3) ÷ 19 = 83");
});

test("visitors get no tab for a search that no server offers them", () => {
	expect(guestModes.map(({ id }) => id)).toEqual(["commodities", "stations", "systems", "exploration", "farming"]);
});
