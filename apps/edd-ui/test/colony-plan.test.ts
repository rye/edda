// The format in which a plan is stored.
import { expect, test } from "bun:test";
import { corrected, corrections, limits, moved, newPlan, newStep, readPlan, type Plan } from "../src/next/colony/plan";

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
		["too many sites", { ...good, bodies: [{ id: 1, orbit: 99 }] }], ["a body twice", { ...good, bodies: [{ id: 1 }, { id: 1 }] }], ["no time", { ...good, updated_at: "yesterday" }],
		["too many bytes", { ...good, notes: "界".repeat(limits.notes), steps: Array.from({ length: limits.steps }, () => newStep("satellite", 1, { name: "界".repeat(limits.name) })) }],
	];
	for (const [what, value] of bad) expect(readPlan(value), what).toBeUndefined();
});
test("steps move without disturbing the others", () => {
	expect([moved(["a", "b", "c"], 0, 2), moved(["a", "b", "c"], 2, 0), moved(["a", "b", "c"], 1, 9), moved(["a"], 5, 0)]).toEqual([["b", "c", "a"], ["c", "a", "b"], ["a", "c", "b"], ["a"]]);
});
test("a remark about a body can be taken back", () => {
	const noted = corrected(corrected(plan(), 4, { orbit: 3 }), 4, { biological: true });
	expect(corrections(noted).get(4)).toEqual({ orbit: 3, biological: true });
	expect(corrected(corrected(noted, 4, { orbit: undefined }), 4, { biological: undefined }).bodies).toEqual([]);
});
