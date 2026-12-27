import { expect, test } from "bun:test";
import { nothing, type Find } from "../src/next/find/categories";
import { carry, described, fullSearch, panelFields } from "../src/next/find/filters";
import { isNear, matches, plainText, rank, typo } from "../src/next/find/match";
import { shortcuts, sized, type Shortcut, type Sources } from "../src/next/find/shortcuts";
import { planetClasses } from "../src/next/places/names";
import { decodeSearch, encodeSearch, readDraft } from "../src/next/search-fields";
import { modes } from "../src/next/search-modes";

const [commodities, stations, , , systems, exploration, farming] = modes;
const sources: Sources = { terms: { commodity: ["Gold", "Selenium", "Low Temperature Diamonds"], module: ["Fuel Scoop", "Fuel Tank", "Power Plant"], ship: ["Type-9 Heavy", "Python", "Python Mk II"] } };
const labels = (found: readonly Shortcut[]) => found.map(({ label }) => label);
const forms = (found: readonly Shortcut[]) => found.map(({ form, page }) => form ? { mode: form.mode, ...form.fields } : page!.search);

test("names match as written before anything is taken for a typo", () => {
	expect(plainText("  Jaques' STATIÓN—2 ")).toBe("jaques station 2");
	expect(["fuel scoop", "fuel", "scoop", "cools", "fule scoop", "gold"].map(query => rank(query, "Fuel Scoop"))).toEqual([0, 1, 2, undefined, typo, undefined]);
	expect(rank("fuelscoop", "Fuel Scoop")).toBe(3);
	expect(rank("type 9", "Type-9 Heavy")).toBe(1);
	// One wrong letter from four letters on, two from eight, and none in a number.
	expect([["gild", "Gold"], ["gol", "Gold"], ["gxxd", "Gold"], ["seleniun", "Selenium"], ["type 8", "Type-9 Heavy"]].map(([query, name]) => rank(query, name)))
		.toEqual([typo, 1, undefined, typo, undefined]);
	expect([isNear("ab", "ba", 1), isNear("abc", "ac", 1), isNear("abcd", "badc", 1), isNear("", "abc", 2)]).toEqual([true, true, false, false]);
	const names = ["Silver", "Sliver", "Gold", "Golden Idol", "Fool's Gold"];
	const found = (query: string) => matches(query, names, name => name).map(({ item }) => item);
	expect(found("gold")).toEqual(["Gold", "Golden Idol", "Fool's Gold"]);
	expect(found("silver")).toEqual(["Silver"]);
	expect(found("slver")).toEqual(["Silver", "Sliver"]);
	expect(matches("slver", [...names].reverse(), name => name).map(({ item }) => item)).toEqual(["Silver", "Sliver"]);
	expect(rank("a".repeat(10_000), "Gold")).toBeUndefined();
});

test("a material leads to the inventory only for its commander, to farming and to its trader", () => {
	expect(forms(shortcuts("Selenium", "materials", sources))).toEqual([{ mode: "farming", material: "selenium" }, { mode: "stations", material_trader: "raw" }]);
	expect(labels(shortcuts("Selenium", "materials", { ...sources, held: () => 7 }))).toEqual(["Selenium in your inventory", "Farm Selenium", "Trade for Selenium"]);
	expect(shortcuts("Selenium", "materials", { ...sources, held: () => 7 })[0]).toMatchObject({ detail: "7 of 150 in your journal", page: { to: "/commander", search: { tab: "inventory" } } });
	expect(shortcuts("Selenium", "materials", { ...sources, held: () => null })[0]!.detail).toBe("The journal does not say how many");
	expect(labels(shortcuts("selenuim", "materials", sources))).toEqual(["Farm Selenium", "Trade for Selenium"]);
	// The game and the API spell it differently.
	for (const name of ["sulphur", "sulfur"]) expect(forms(shortcuts(name, "materials", sources))[0]).toEqual({ mode: "farming", material: "sulfur" });
	expect(forms(shortcuts("phosphorus", "materials", sources))[0]).toEqual({ mode: "farming", material: "phosphorus" });
});

test("modules with a size, services, planets, life, ships and goods fill the form that finds them", () => {
	expect([sized("6A fuel scoop"), sized("fuel scoop 6a"), sized("Type 9")]).toEqual([
		{ name: "fuel scoop", fields: { module_class: "6", module_rating: "A" } }, { name: "fuel scoop", fields: { module_class: "6", module_rating: "A" } }, { name: "Type 9", fields: {} },
	]);
	expect(forms(shortcuts("6A fuel scoop", "modules", sources))).toEqual([{ mode: "stations", module: "Fuel Scoop", module_class: "6", module_rating: "A" }]);
	expect(labels(shortcuts("6A fuel scoop", "modules", sources))).toEqual(["Fuel Scoop, 6A"]);
	expect(forms(shortcuts("repair", "services", sources))).toEqual([{ mode: "stations", services: "Repair" }, { mode: "stations", services: "Refuel,Repair" }]);
	expect(forms(shortcuts("Earth-like", "bodies", sources))).toEqual([{ mode: "exploration", kind: "class", body_class: "earth_like" }]);
	expect(forms(shortcuts("stratum", "bodies", sources))).toEqual([{ mode: "exploration", kind: "biology", genus: "Stratum" }]);
	expect(forms(shortcuts("python", "ships", sources))).toEqual([{ mode: "stations", ship: "Python" }, { mode: "stations", ship: "Python Mk II" }]);
	expect(forms(shortcuts("gold", "commodities", sources))).toEqual([{ mode: "commodities", commodity: "Gold", side: "buy" }, { mode: "commodities", commodity: "Gold", side: "sell" }]);
	expect(labels(shortcuts("sample", "engineers", { ...sources, engineers: ["Sample Engineer", "Distant Expert"] }))).toEqual(["Sample Engineer"]);
	// Without its list a category has nothing, and one letter says too little.
	for (const category of ["commodities", "modules", "ships", "engineers"] as const) expect(shortcuts("python gold sample", category, { terms: {} })).toEqual([]);
	expect(shortcuts("g", "commodities", sources)).toEqual([]);
	const many = { terms: { commodity: Array.from({ length: 500 }, (_, at) => `Good ${at}`) } };
	expect([shortcuts("good", "commodities", many).length, shortcuts("good", "commodities", many, 5).length]).toEqual([20, 5]);
});

test("every shortcut fills in values that its form can send", () => {
	const texts = ["gold", "selenium", "type 9", "fuel", "a", "re", "ma", "world", "class", "st", "ba"];
	const all = texts.flatMap(text => (["commodities", "materials", "modules", "ships", "services", "bodies"] as const).flatMap(category => shortcuts(text, category, sources)));
	expect(all.length).toBeGreaterThan(40);
	for (const { form } of all) {
		const mode = modes.find(({ id }) => id === form!.mode)!, { search, left } = carry(mode, {}, form!.fields);
		const read = decodeSearch(modes, search);
		expect([read.mode.id, read.invalid, readDraft(read.mode, read.draft).problems, left]).toEqual([mode.id, {}, {}, []]);
	}
});

test("compatible filters and the center go along, and the others are named", () => {
	const filters = { services: "Repair", radius_ly: "30", min_pad: "large", max_gravity_g: "1.5", system: "42" };
	expect(carry(stations, filters, { module: "Fuel Scoop", module_class: "6" })).toEqual({
		search: { mode: "stations", services: "Repair", module: "Fuel Scoop", module_class: 6, radius_ly: 30, min_pad: "large", system: "42" }, left: ["max_gravity_g"],
	});
	// Services add up. Anything else that a shortcut asks for wins, and the choice it replaces is named.
	expect(carry(stations, filters, { services: "Refuel" }).search).toMatchObject({ services: "Refuel,Repair" });
	expect(carry(exploration, { body_class: "water_world" }, { kind: "class", body_class: "earth_like" })).toEqual({
		search: encodeSearch(exploration, { ...carryBase(exploration), kind: "class" }), left: ["body_class"],
	});
	expect(carry(commodities, filters, { commodity: "Gold", side: "buy" })).toEqual({
		search: { mode: "commodities", commodity: "Gold", radius_ly: 30, min_pad: "large", system: "42" }, left: ["services", "max_gravity_g"],
	});
	// A field that the search hides, and a value that is none, would be lost as well.
	expect(carry(stations, { module_class: "6", radius_ly: "wide" }).left).toEqual(["module_class", "radius_ly"]);
	expect([described("services", "Refuel,Repair"), described("radius_ly", "30"), described("landable_only", "true")]).toEqual(["Services: Refuel, Repair", "Radius (ly): 30", "Landable only"]);
});
const carryBase = (mode: typeof stations) => Object.fromEntries(mode.fields.map(({ key, initial }) => [key, initial]).concat([["system", ""]]));

test("the full search takes the text where it has a place for it", () => {
	const full = (find: Partial<Find>) => fullSearch({ ...nothing, ...find }, sources);
	expect(full({ text: "gold" })).toBeUndefined();
	expect(full({ category: "engineers", text: "sample" })).toBeUndefined();
	for (const [category, text, search] of [
		["systems", " Aster ", { mode: "systems", q: "Aster" }],
		["stations", "Port", { mode: "stations", name: "Port" }],
		["commodities", "gold", { mode: "commodities", commodity: "Gold" }],
		["ships", "type 9 heavy", { mode: "stations", ship: "Type-9 Heavy" }],
		["modules", "6A fuel scoop", { mode: "stations", module: "Fuel Scoop", module_class: 6, module_rating: "A" }],
		["materials", "sulphur", { mode: "farming", material: "sulfur" }],
		["services", "repair", { mode: "stations", services: "Repair" }],
		["bodies", "earth like world", { mode: "exploration", kind: "class" }],
	] as const) expect([category, full({ category, text })]).toEqual([category, { search, left: [], text: true }]);
	expect(full({ category: "bodies", text: "Aster 3 a" })).toMatchObject({ text: false });
	expect(full({ category: "services", text: "nonsense" })).toMatchObject({ text: false });
	expect(full({ category: "systems", filters: { services: "Repair", radius_ly: "50" } })).toEqual({ search: { mode: "systems", radius_ly: 50 }, left: ["services"], text: true });
});

test("the filters of a category are fields of its search", async () => {
	for (const category of ["systems", "stations", "bodies", "commodities", "materials", "modules", "ships", "services"] as const) {
		const fields = panelFields({ ...nothing, category });
		expect(fields.length).toBeGreaterThan(1);
		expect(fields.every(({ field, problem }) => field !== undefined && !problem)).toBe(true);
	}
	expect(panelFields(nothing)).toEqual([]);
	expect(panelFields({ ...nothing, category: "bodies", filters: { kind: "biology" } }).map(({ field }) => field.key)).toContain("genus");
	expect(farming!.id + systems!.id).toBe("farmingsystems");
	const lists = await Bun.file(`${import.meta.dir}/../../../edd-galaxy-model/src/vocabulary/lists.rs`).text();
	const known = new Set([...lists.match(/BODY_CLASS: Vocabulary =([^;]*);/)![1]!.matchAll(/\(\s*\d+,\s*"([^"]+)"/g)].map(match => match[1]));
	expect(Object.keys(planetClasses).filter(name => !known.has(name))).toEqual([]);
});
