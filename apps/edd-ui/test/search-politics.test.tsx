import { expect, test } from "bun:test";
import { formerPowers, powers, superpowers } from "../src/next/powers";
import { decodeSearch, encodeSearch, readDraft } from "../src/next/search-fields";
import { modes } from "../src/next/search-modes";
import { actionText, actionWords, caution, heading, kinds, reasons, side, task, type Opportunity } from "../src/next/search-opportunity";
import { advice, causes, meaning, politics } from "../src/next/search-politics";

const source = (path: string) => Bun.file(`${import.meta.dir}/../../../${path}`).text();
const snake = (name: string) => name.replace(/(?<!^)[A-Z]/g, letter => `_${letter}`).toLowerCase();

test("the names match those of the search", async () => {
	const [search, rules] = await Promise.all(["opportunity.rs", "opportunity/rules.rs"].map(name => source(`edd-galaxy-search/src/${name}`)));
	const variants = [...search.match(/enum OpportunityKind \{([\s\S]*?)\n\}/)![1].matchAll(/^\t([A-Z]\w+),/gm)].map(match => snake(match[1]));
	expect(Object.keys(kinds)).toEqual(variants);
	const codes = [...rules.matchAll(/const [A-Z_]+: &\[&str\] = &\[([\s\S]*?)\];/g)].flatMap(match => [...match[1].matchAll(/"([a-z_]+)"/g)].map(code => code[1]));
	expect(codes.length).toBeGreaterThan(20);
	expect(Object.keys(actionWords).sort()).toEqual([...new Set(codes)].sort());
	expect(search).toContain(`"the superpowers are ${superpowers.slice(0, 2).join(", ")} and ${superpowers[2]}"`);
});

test("a name is a power, a superpower or else a minor faction", () => {
	expect(causes(["Aisling Duval", "li yong-rui", "EMPIRE", "Empire of Tests", "Smith, Jones & Co"]))
		.toEqual({ powers: ["aisling_duval", "li_yong_rui"], superpowers: ["empire"], factions: ["Empire of Tests", "Smith, Jones & Co"] });
	for (const power of powers) expect(causes([power.replaceAll("_", " ")]).powers).toEqual([power]);
});

test("a name says what it was taken for, and only powers of today are offered", () => {
	expect(["Nakato Kaine", "federation", "Nakato Kaine Fan Club"].map(meaning)).toEqual(["power", "superpower", "faction"]);
	const field = politics.fields[0];
	const options = field.kind === "names" ? field.options! : [];
	expect(options).toContain("Jerome Archer");
	expect(options).not.toContain("Zachary Hudson");
	for (const [gone, after] of Object.entries(formerPowers)) expect(powers).toEqual(expect.arrayContaining([gone, after] as never));
	// Somebody can still type it, and learns why nothing is found.
	expect(advice({ support: "Zachary Hudson;", oppose: "" })).toStartWith("Zachary Hudson is no longer a power in the game and controls nothing. Jerome Archer came after.");
	expect(advice({ support: "Red;", oppose: "Jerome Archer" })).toStartWith("Powerplay merits");
});

test("a radius is told for each part only if they differ", () => {
	const parts = (powers_radius_ly: number | null, factions_radius_ly: number | null) => politics.parts!({ powers_radius_ly, factions_radius_ly });
	expect([parts(100, 100), parts(null, 40), parts(40, null), politics.parts!({})]).toEqual([undefined, undefined, undefined, undefined]);
	expect(parts(482.96, 41.3)).toBe("Powers were compared within 482 ly, minor factions within 41 ly.");
});

const requestOf = (search: Record<string, unknown>) => {
	const { mode, draft } = decodeSearch(modes, { mode: "politics", ...search });
	return mode.request(readDraft(mode, draft).values, [1, 2, 3]).body;
};

test("a link holds the names, and the request what they mean", () => {
	expect(requestOf({ support: "Aisling Duval; Smith, Jones & Co", oppose: "Federation;", kinds: "conflict,retreat", include_outdated: false, radius_ly: 80 })).toEqual({
		center: [1, 2, 3], radius_ly: 80, limit: 20, filter: {
			support: { powers: ["aisling_duval"], superpowers: [], factions: ["Smith, Jones & Co"] }, oppose: { powers: [], superpowers: ["federation"], factions: [] },
			kinds: ["conflict", "retreat"], include_outdated: false,
		},
	});
	expect(requestOf({ oppose: "Red" })).toMatchObject({ filter: { support: { factions: [] }, oppose: { factions: ["Red"] }, include_outdated: true } });
	const { draft } = decodeSearch(modes, { mode: "politics", support: "Red;Blue;red" });
	expect(draft.support).toBe("Red;Blue;");
	expect(encodeSearch(politics, { ...draft, support: "Red;Blu" })).toEqual({ mode: "politics", support: "Red;Blu;" });
});

test("one name is enough, on either side, and too many are refused", () => {
	const read = (draft: object) => readDraft(politics, { ...decodeSearch(modes, { mode: "politics" }).draft, ...draft });
	expect(read({})).toMatchObject({ missing: true, problems: { support: "Name somebody that you support or oppose." } });
	expect(read({ support: " ; " }).missing).toBe(true);
	expect(read({ oppose: "Red" })).toMatchObject({ missing: false, problems: {} });
	expect(read({ support: Array.from({ length: 21 }, (_, index) => `Faction ${index};`).join("") }).problems).toEqual({ support: "Enter at most 20 names." });
	expect(read({ support: "x".repeat(129) }).problems).toEqual({ support: "One of the names is too long." });
	expect(decodeSearch(modes, { mode: "politics", support: ["Red"] }).invalid).toEqual({ support: "Enter one value." });
});

const common = {
	id: 0, address: "1", name: "Somewhere", position_ly: [0, 0, 0] as const, distance_ly: 1, score: 50, certainty: "likely" as const, actions: [], reported_at: "2026-03-04T00:00:00Z", outdated: false,
	helps: [{ type: "faction" as const, name: "Red" }], hinders: [],
};
const words = (found: Opportunity) => [heading(found), task(found), side(found), ...reasons(found)];

test("a system of a power says what is missing", () => {
	const why = { power: "aisling_duval", state: "fortified", next_state: "exploited", progress_percent: -1, control_points: 6_500, is_below: true, reinforcement: 0, undermining: 9_000 };
	expect(words({ ...common, kind: "hold_system", why })).toEqual(["Hold a system", "Reinforce it for Aisling Duval.", "for Aisling Duval",
		"It is 6,500 control points below Fortified. If that stays so until the week ends, it drops to Exploited.", "This week it was undermined by 9,000 and reinforced by 0."]);
	// What nobody reported is no zero.
	expect(words({ ...common, kind: "undermine_system", why: { ...why, state: "exploited", next_state: "unoccupied", is_below: false, control_points: 1, reinforcement: null } }))
		.toEqual(["Undermine a system", "Undermine Aisling Duval here.", "against Aisling Duval", "It has 1 control point left before it no longer belongs to the power."]);
	expect(reasons({ ...common, kind: "hold_system", why: { ...why, is_below: false } })[0]).toBe("It has 6,500 control points left before it drops to Exploited. At the pace of this week it comes to that, or close to it, before the week ends.");
	expect(words({ ...common, kind: "raise_system", why: { ...why, next_state: "stronghold", control_points: 24_500 } }).at(-1)).toBe("24,500 control points more and it is Stronghold.");
	// Others can be the reason why one that lacks much more is listed.
	expect(reasons({ ...common, kind: "raise_system", why: { ...why, next_state: "stronghold", control_points: 60_000, reinforcement: 90_000 } }))
		.toEqual(["60,000 control points more and it is Stronghold.", "This week it was reinforced by 90,000."]);
});

test("an acquisition compares those who want the system", () => {
	const why = { power: "aisling_duval", progress_percent: 0, control_points: 120_000, is_contested: false, contenders: [], supported_from: null };
	expect(words({ ...common, kind: "acquire_system", why }).slice(3)).toEqual(["Aisling Duval has not started yet.", "Nobody else has started.", "120,000 control points more would win it.", "Nobody reported a system from which the power reaches it."]);
	const contenders = [{ power: "archon_delaine", progress_percent: 50, control_points: 60_000 }, { power: "aisling_duval", progress_percent: 35.04, control_points: 42_000 }];
	expect(words({ ...common, kind: "acquire_system", why: { ...why, progress_percent: 35.04, contenders, is_contested: true, supported_from: { address: "2", name: "Capital", state: "stronghold", distance_ly: 29 } } }).slice(3, 5))
		.toEqual(["Aisling Duval is 35% of the way.", "Archon Delaine leads with 50%."]);
});

test("a conflict names both sides, or the one that is known", () => {
	const [red, blue] = [{ faction: "Red", days_won: 1, stake: "Red Dock" }, { faction: "Blue", days_won: 0, stake: null }];
	const why = { conflict: "civil_war", status: "active", work_for: red, against: blue, is_about_control: true };
	expect(words({ ...common, kind: "conflict", why })).toEqual(["Civil war", "Fight for Red against Blue.", "for Red",
		"Red has won 1 day, Blue has won 0 days. The first to win 4 wins it.", "The faction that controls the system is in it.", "At stake: Red Dock."]);
	expect(words({ ...common, kind: "conflict", why: { conflict: "election", status: "pending", work_for: null, against: { ...blue, days_won: null }, is_about_control: false } }))
		.toEqual(["Election", "Campaign against Blue.", "for the other side", "It is about to start."]);
});

test("influence says how it changed, if anybody knows", () => {
	const why = { faction: "Red", influence_percent: 2.04, change_in_a_week: null, state: "pending" as const };
	expect(words({ ...common, kind: "retreat", why }).slice(1)).toEqual(["Raise the influence of Red so that it can stay.", "for Red", "It has 2%.", "Its retreat is about to start. It leaves if it has less than 2.5% on the last day."]);
	const against = { ...common, helps: [], hinders: common.helps };
	expect(words({ ...against, kind: "expansion", why: { ...why, influence_percent: 71, change_in_a_week: 3.5, state: null } }).slice(1))
		.toEqual(["Work for the others so that Red can’t expand.", "for the other factions", "It has 71%, 3.5 points more than a week ago.", "From 75% on it expands to another system."]);
	const standing = (faction: string, influence_percent: number, change_in_a_week: number | null) => ({ faction, influence_percent, change_in_a_week });
	expect(words({ ...common, kind: "control", why: { controller: standing("Green", 32, 0), challenger: standing("Red", 30, -2), work_for: "Red", against: "Green" } }).slice(1, 5))
		.toEqual(["Work for Red against Green.", "for Red", "Green controls it with 32%, the same as a week ago.", "Red has 30%, 2 points less than a week ago."]);
});

test("a faction gains from what is done with it, and a power from anywhere in the system", () => {
	const why = { faction: "Red", influence_percent: 2, change_in_a_week: null, state: null };
	expect(actionText({ ...common, kind: "retreat", why }, "exploration_data")).toBe("Sell exploration data at its ports");
	expect(actionText({ ...common, helps: [], kind: "retreat", why }, "missions")).toBe("Do missions for them");
	const level = { power: "aisling_duval", state: "exploited", next_state: "fortified", progress_percent: 93, control_points: 1, is_below: false, reinforcement: null, undermining: null };
	expect(actionText({ ...common, kind: "raise_system", why: level }, "exploration_data")).toBe("Sell exploration data from more than 20 ly away");
	const acquisition = { power: "aisling_duval", progress_percent: 0, control_points: 120_000, is_contested: false, contenders: [], supported_from: null };
	expect(actionText({ ...common, kind: "acquire_system", why: acquisition }, "power_commodities")).toBe("Deliver Powerplay commodities from a system from which the power reaches it");
	expect(caution({ ...common, kind: "undermine_system", why: { ...level, state: "stronghold" } })).toContain("Stronghold Carrier");
	expect(caution({ ...common, kind: "undermine_system", why: level })).toBeUndefined();
	expect(caution({ ...common, kind: "hold_system", why: level })).toBeUndefined();
	expect(actionText({ ...common, kind: "raise_system", why: level }, "some_new_action")).toBe("Some new action");
});

test("old reports come last, and two in one system stay apart", () => {
	const rows = politics.rows({ rows: [{ ...common, score: 90, outdated: true }, { ...common, score: 10 }] }, {});
	const urgency = politics.columns({})[0].value;
	expect(rows.map(row => urgency(row))).toEqual([-910, 10]);
	expect(rows.map(row => row.opportunity!.id)).toEqual([0, 1]);
});
