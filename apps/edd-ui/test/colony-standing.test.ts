// Plans for a system where ports or construction sites are known already.
import { describe, expect, test } from "bun:test";
import { buildingOf } from "../src/next/colony/buildings";
import { totalEffects } from "../src/next/colony/effects";
import { goals, suggest } from "../src/next/colony/goals";
import { materials } from "../src/next/colony/materials";
import { overviewOf } from "../src/next/colony/overview";
import { newPlan, newStep, type Plan } from "../src/next/colony/plan";
import { ledger } from "../src/next/colony/points";
import { inLikelyOrder, missingFrom, standingIn, standingStep } from "../src/next/colony/standing";
import type { Site, Station } from "../src/next/places/api";
import { place, planet, setting } from "./colony-fixtures";

describe("a system where something stands already", () => {
	const where = setting([planet(1, "Ossa 1", { class: "icy" }), planet(3, "Ossa 3"), planet(5, "Ossa 5", { class: "earth_like", landable: false })], "pristine");
	const system = { address: "7207301546810", name: "Ossa" };
	const station = (id: string, name: string, type: string, more: Partial<Station> = {}): Station => ({ id, name, type, services: ["dock"], ...more } as Station);
	const site = (id: string, station_name: string, more: Partial<Site> = {}): Site => ({ market_id: id, identity: { station_name, system_name: "Ossa" }, construction_progress: .5, construction_complete: false, construction_failed: false, ...more } as Site);
	const there = (...list: string[]) => place(...list).map(({ name, building, body }) => ({ name, building, body }));
	const suggested = (id: string, ...list: string[]) => {
		const standing = there(...list), { steps, extra, ...rest } = suggest(goals.find(goal => goal.id === id)!, where, standing);
		const all = [...standing.map(({ building }, index) => ({ id: `there ${index}`, building, state: "built" as const })), ...[...steps, ...extra ?? []].map(({ building }, index) => ({ id: String(index), building: buildingOf(building)! }))];
		const names = (steps: { building: string; body: number | null }[]) => steps.map(({ building, body }) => `${building}@${body}`);
		return { ...rest, steps: names(steps), ...extra && { extra: names(extra) }, stuck: ledger(all).stuck };
	};
	const plan = (...steps: Plan["steps"]): Plan => ({ ...newPlan(system), steps });
	const record = { name: "Ossa", bodies: [planet(1, "Ossa 1"), planet(3, "Ossa 3")] };
	const known = standingIn(system, [station("21", "Calder Reach", "outpost", { body_id: 3 })], []);

	test("a goal suggests only what is missing", () => {
		expect(suggested("steel")).toMatchObject({ steps: ["civilian_outpost@3", "civilian_surface_outpost@3", "refinery_hub@3"], stuck: undefined });
		expect(suggested("steel", "civilian_outpost@1")).toEqual({ steps: ["civilian_surface_outpost@3", "refinery_hub@3"], stuck: undefined });
		expect(suggested("steel", "civilian_outpost@1", "civilian_surface_outpost@3")).toEqual({ uses: "Civilian Planetary Outpost 1", steps: ["refinery_hub@3"], stuck: undefined });
		// A port on an icy world will never sell steel.
		expect(suggested("steel", "civilian_surface_outpost@1").steps).toEqual(["civilian_surface_outpost@3", "refinery_hub@3"]);
		expect(suggested("farm", "civilian_outpost@5")).toEqual({ uses: "Civilian Outpost 0", steps: ["space_farm@5", "farm_medium@1", "farm_large@1"], stuck: undefined });
	});
	test("a large port that isn't the first is paid for by what comes before it", () => {
		const { steps, extra, stuck } = suggested("outfitting", "civilian_outpost@3");
		expect([steps, extra!.includes("high_tech_hub@1"), stuck]).toEqual([["satellite@5", "satellite@5", "coriolis@5"], true, undefined]);
		expect(suggested("outfitting", "coriolis@3")).toMatchObject({ uses: "Coriolis Starport 0", steps: [], stuck: undefined });
	});
	test("a site and the station that it became are one, and carriers are left out", () => {
		const found = standingIn(system, [station("21", "Calder Reach", "outpost", { body_id: 3 }), station("22", "Nyx", "fleet_carrier"), station("23", "Orbital Construction Site: Fenn Hold", "space_construction_depot", { body_id: 1 })],
			[site("31", "Orbital Construction Site: Calder Reach", { construction_complete: true }), site("23", "Orbital Construction Site: Fenn Hold"), site("33", "Planetary Construction Site: Dunmore Works", { construction_failed: true })]);
		expect(found).toEqual([
			{ ids: ["21", "31"], name: "Calder Reach", body: 3, state: "built", own: true, place: "orbit", guess: { id: "civilian_outpost", sure: false } },
			{ ids: ["23"], name: "Fenn Hold", body: 1, state: "building", own: true, place: "orbit" },
		]);
		// A plan that followed the site has the station, too.
		expect(missingFrom(plan(newStep("civilian_outpost", 3, { market: "31" })), found).map(({ name }) => name)).toEqual(["Fenn Hold"]);
	});
	test("the standing port is the first, wherever it is in the list, and planned ones ask for no claim", () => {
		const { steps } = overviewOf(plan(newStep("commercial_outpost", 3), standingStep(known[0]!, "civilian_outpost")), record, new Map(), known);
		expect(steps.map(({ entry }) => entry.first)).toEqual([false, true]);
		expect(steps[0]!.needs).toEqual(materials("commercial_outpost"));
		expect(steps[0]!.obstacles).toEqual([]);
	});
	test("a linked construction site is the first port, and only it asks for the claim", () => {
		const { steps } = overviewOf(plan(newStep("civilian_outpost", 3, { market: "31", state: "building" }), newStep("coriolis", 3)), record);
		expect(steps.map(({ entry }) => [entry.first, entry.cost.two])).toEqual([[true, 0], [false, 3]]);
		expect([steps[0]!.needs, steps[1]!.needs]).toEqual([materials("civilian_outpost", true), materials("coriolis")]);
	});
	test("of several standing ports a small one in orbit counts as the first, and none is unpaid", () => {
		const order = inLikelyOrder([newStep("civilian_surface_outpost", 3, { state: "built" }), newStep("civilian_outpost", 3, { state: "building" }), newStep("orbis", 3, { state: "built" }), newStep("coriolis", 1, { state: "built" })]);
		expect(order.map(({ building }) => building)).toEqual(["coriolis", "orbis", "civilian_surface_outpost", "civilian_outpost"]);
		const { steps, ledger: { stuck } } = overviewOf(plan(...order, newStep("coriolis", 3)), record);
		expect([steps.filter(({ entry }) => entry.first).map(({ building }) => building.id), stuck?.id]).toEqual([["coriolis"], steps[4]!.step.id]);
		// The Orbis came before it.
		expect(steps[4]!.entry.cost).toEqual({ two: 3, three: 0 });
	});
	test("a port that the plan leaves out still claims the system", () => {
		const of = (...steps: Plan["steps"]) => overviewOf(plan(...steps), record, new Map(), known);
		const { steps, outside } = of(newStep("civilian_surface_outpost", 3), newStep("coriolis", 3));
		expect(outside.map(({ name }) => name)).toEqual(["Calder Reach"]);
		expect(steps.map(({ entry }) => [entry.first, entry.cost.two])).toEqual([[false, 0], [false, 3]]);
		expect(steps[0]!.needs).toEqual(materials("civilian_surface_outpost"));
		// It was built, so a port on the ground can come next.
		expect(steps[0]!.obstacles).toEqual([]);
		expect(of(newStep("civilian_outpost", 3)).effects).toEqual(totalEffects([buildingOf("civilian_outpost")!], -1));
	});
	test("what the plan leaves out takes up sites", () => {
		const one = { ...plan(newStep("satellite", 3)), bodies: [{ id: 3, orbit: 1 }] };
		expect(overviewOf(one, record).steps[0]!.obstacles.map(({ kind }) => kind)).toEqual(["later"]);
		expect(overviewOf(one, record, new Map(), known).steps[0]!.obstacles).toEqual([{ kind: "never", text: "The only site in orbit of Ossa 3 is taken." }]);
	});
	test("a construction that failed has to be started again", () => {
		const [step] = overviewOf(plan(newStep("civilian_outpost", 3, { market: "31", state: "building" })), record, new Map([["31", { state: "planned" }]])).steps;
		expect(step).toMatchObject({ state: "planned", failed: true, obstacles: [{ kind: "later", text: "Its construction failed, so it has to be started again." }] });
	});
	test("large ports outside raise the price, but one of them may be the first", () => {
		const cost = (...outside: string[]) => ledger(place("coriolis@1"), undefined, outside.map(id => buildingOf(id))).entries[0]!.cost.two;
		expect([cost("orbis"), cost("orbis", "coriolis", "coriolis"), cost("civilian_outpost", "orbis", "coriolis"), cost("unknown")]).toEqual([3, 5, 5, 3]);
	});
});
