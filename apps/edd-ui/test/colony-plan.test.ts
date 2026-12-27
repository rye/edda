// The format in which a plan is stored.
import { expect, test } from "bun:test";
import { clean, corrected, corrections, limits, moved, newPlan, newStep, readPlan, type Plan } from "../src/next/colony/plan";

const plan = (change: Partial<Plan> = {}): Plan => ({ ...newPlan({ address: "18446744073709551615", name: "Ossa" }, "steel"), steps: [newStep("civilian_outpost", 3, { market: "3700000007" }), newStep("satellite", null)], ...change });

test("a plan survives storing, with the largest address there can be", () => {
	const one = corrected(plan({ notes: "Bring steel first." }), 3, { orbit: 2, surface: 0, locked: false });
	expect(readPlan(JSON.parse(JSON.stringify(one)))).toEqual(one);
});
test("anything else is refused", () => {
	const good = plan(), [first] = good.steps as [Plan["steps"][number]];
	const bad: [string, unknown][] = [
		["no object", "plan"], ["another version", { ...good, version: 2 }], ["an unknown field", { ...good, admin: true }],
		["an address as a number", { ...good, system: { address: 72073015, name: "Ossa" } }], ["an address that is too large", { ...good, system: { address: "18446744073709551616", name: "Ossa" } }], ["an address with a zero in front", { ...good, system: { address: "072", name: "Ossa" } }],
		["an unknown goal", { ...good, goal: "conquest" }], ["long notes", { ...good, notes: "x".repeat(limits.notes + 1) }], ["negative points", { ...good, points: { two: -1, three: 0 } }],
		["an unknown building", { ...good, steps: [{ ...first, building: "death_star" }] }], ["two steps with one ID", { ...good, steps: [first, first] }], ["a station twice", { ...good, steps: [first, { ...first, id: "other" }] }],
		["a body that isn't whole", { ...good, steps: [{ ...first, body: 1.5 }] }], ["too many steps", { ...good, steps: Array.from({ length: limits.steps + 1 }, () => newStep("satellite", 1)) }],
		["too many sites", { ...good, bodies: [{ id: 1, orbit: 99 }] }], ["a body twice", { ...good, bodies: [{ id: 1, orbit: 1 }, { id: 1, orbit: 2 }] }], ["no time", { ...good, updated_at: "yesterday" }], ["a time that is only a number", { ...good, created_at: "1" }],
		["a NUL in the notes", { ...good, notes: "a\0b" }], ["half a character", { ...good, notes: "\ud83d" }], ["half a character in a name", { ...good, steps: [{ ...first, name: "\udc00" }] }], ["lines in a name", { ...good, steps: [{ ...first, name: "a\nb" }] }],
		["an ID that leads elsewhere", { ...good, id: "../x" }], ["such an ID of a step", { ...good, steps: [{ ...first, id: "a b" }] }], ["address 0", { ...good, system: { address: "0", name: "Ossa" } }], ["station 0", { ...good, steps: [{ ...first, market: "0" }] }],
		["a system without a name", { ...good, system: { address: "1", name: " " } }], ["a layout of another building", { ...good, steps: [{ ...first, layout: "Quad Truss" }] }], ["a body without a remark", { ...good, bodies: [{ id: 1 }] }],
	];
	for (const [what, value] of bad) expect(readPlan(value), what).toBeUndefined();
});
test("a plan that is as full as the limits allow still fits", () => {
	const steps = Array.from({ length: limits.steps }, (_, index) => ({ ...newStep("scientific_surface_outpost", 65_535, { name: "界".repeat(limits.name), layout: "Providentia", state: "building", market: String(18446744073709551615n - BigInt(index)) }), id: String(index).padStart(40, "a") }));
	const bodies = Array.from({ length: limits.bodies }, (_, index) => ({ id: 65_535 - index, orbit: 50, surface: 50, biological: false, geological: false, locked: false }));
	const full = plan({ id: "a".repeat(40), system: { address: "18446744073709551615", name: "界".repeat(limits.name) }, goal: "outfitting", reserve: "depleted", points: { two: 1000, three: 1000 }, notes: "界".repeat(limits.notes), steps, bodies });
	expect(readPlan(full)).toBeDefined();
	expect(readPlan({ ...full, notes: "\n".repeat(limits.notes) })).toBeDefined();
	expect(new TextEncoder().encode(JSON.stringify(full)).length).toBeGreaterThan(limits.bytes * .8);
});
test("text is made to fit before it is kept", () => {
	expect(clean("  a\0b\tc\ud83d  ", 80)).toBe("a b c\ufffd");
	// The cut goes through the second one.
	expect(clean("🚀🚀", 3)).toBe("🚀");
	expect(clean("one\r\ntwo\u0007", 80, true)).toBe("one\ntwo ");
	const one = newPlan({ address: "1", name: `${"x".repeat(limits.name - 1)}🚀` });
	expect([one.system.name.length, readPlan(one)]).toEqual([limits.name - 1, one]);
	expect(newPlan({ address: "1", name: " " }).system.name).toBe("System 1");
});
test("steps move without disturbing the others", () => {
	expect([moved(["a", "b", "c"], 0, 2), moved(["a", "b", "c"], 2, 0), moved(["a", "b", "c"], 1, 9), moved(["a"], 5, 0)]).toEqual([["b", "c", "a"], ["c", "a", "b"], ["a", "c", "b"], ["a"]]);
});
test("a remark about a body can be taken back", () => {
	const noted = corrected(corrected(plan(), 4, { orbit: 3 }), 4, { biological: true });
	expect(corrections(noted).get(4)).toEqual({ orbit: 3, biological: true });
	expect(corrected(corrected(noted, 4, { orbit: undefined }), 4, { biological: undefined }).bodies).toEqual([]);
});
