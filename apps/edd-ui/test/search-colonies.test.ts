import { expect, test } from "bun:test";
import { guestModes } from "../src/next/public-modes";
import { mustHaves, powers } from "../src/next/search-colonies";
import { aspects, best, checks, knownFacts, reasonText, scanText, type Colony } from "../src/next/search-colony";
import { movedSearch } from "../src/next/search-moved";
import { colonyPresets } from "../src/next/search-presets";

const source = (path: string) => Bun.file(`${import.meta.dir}/../../../${path}`).text();
const snake = (name: string) => name.replace(/(?<!^)[A-Z]/g, letter => `_${letter}`).toLowerCase();
const variants = (code: string, name: string) =>
	[...code.match(new RegExp(`enum ${name} \\{([\\s\\S]*?)\\n\\}`))![1].matchAll(/^\t([A-Z]\w+),/gm)].map(match => snake(match[1]));

test("the names match those of the search", async () => {
	const [search, points, lists] = await Promise.all(["edd-galaxy-search/src/colony.rs", "edd-galaxy-search/src/colony/points.rs", "edd-galaxy-model/src/vocabulary/lists.rs"].map(source));
	expect(Object.keys(mustHaves).sort()).toEqual(variants(search, "MustHave").sort());
	expect([...knownFacts].sort()).toEqual(variants(points, "Fact").sort());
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
	expect(reasonText(colony, { fact: "home", distance_ly: 12, points: 35 })).toBe("12 ly from home");
	expect(reasonText({ ...colony, distance_ly: 12 }, { fact: "home", distance_ly: 12, points: 35 })).toBe("12 ly from the start");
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
	expect(checks(colony).at(-1)).toBe("A station within 15 ly has a colonization contact. None is known.");
	expect(checks({ ...colony, details_missing: true }).join()).not.toContain("None is known");
});

test("only links that ask for a colony move, and presets of weights leave the rest alone", () => {
	const plain = { mode: "systems", survey: "footfall", colonizable: false, acquisition_power: "yuri_grom" };
	expect(movedSearch(plain)).toBe(plain);
	expect(movedSearch({ mode: "stations", rocky: true })).toEqual({ mode: "stations", rocky: true });
	expect(movedSearch({ mode: "systems", colonizable: true, q: "Aster", acquisition_power: "A. Unknown" })).toEqual({ mode: "colonies", acquisition_power: "a_unknown" });
	for (const { fields } of colonyPresets.slice(0, 4)) expect(Object.keys(fields)).toEqual([...aspects]);
});

test("visitors get no tab for a search that no server offers them", () => {
	expect(guestModes.map(({ id }) => id)).toEqual(["commodities", "stations", "systems", "exploration", "farming"]);
});
