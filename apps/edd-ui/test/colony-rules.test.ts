// The rules of colonies against examples: those that Frontier published, and readings from the game that players published.
import { describe, expect, test } from "bun:test";
import { bodyEconomies, settingOf } from "../src/next/colony/bodies";
import { bestPad, buildingOf, buildings, isPort, needs } from "../src/next/colony/buildings";
import { obstacles } from "../src/next/colony/check";
import { forecasts } from "../src/next/colony/economy";
import { totalEffects } from "../src/next/colony/effects";
import { goals, progress, suggest } from "../src/next/colony/goals";
import { marketNeeds, sells } from "../src/next/colony/goods";
import { linksOf } from "../src/next/colony/links";
import { goodOf, goods, materials, tonnes, trips } from "../src/next/colony/materials";
import { ledger, pointsText, portCost } from "../src/next/colony/points";
import { place, planet, setting, star } from "./colony-fixtures";

const strengths = (list: string[], where: Parameters<typeof forecasts>[1], port = 0) =>
	Object.fromEntries(forecasts(place(...list), where).find(one => one.port.id === String(port))!.mix.map(({ economy, strength }) => [economy, strength]));
const ids = (list: readonly { id: string }[]) => list.map(({ id }) => Number(id));

describe("links, by the three examples of Trailblazers Update 3", () => {
	test("facilities at one body reach the ports around two others by weak links", () => {
		const links = linksOf(place("mine_small@1", "refinery_hub@1", "coriolis@2", "civilian_outpost@3"));
		expect([...links.keys()]).toEqual(["2", "3"]);
		for (const port of ["2", "3"]) expect([links.get(port)!.strong, ids(links.get(port)!.weak)]).toEqual([[], [0, 1]]);
	});
	test("a port on the ground takes what is on the ground, and passes it on to the one in orbit", () => {
		const links = linksOf(place("coriolis@1", "civilian_surface_outpost@1", "mine_small@1", "refinery_hub@1", "satellite@1"));
		expect(ids(links.get("1")!.strong.map(({ from }) => from))).toEqual([2, 3]);
		expect(links.get("0")!.strong.map(({ from, over }) => [from.id, over?.id])).toEqual([["4", undefined], ["1", undefined], ["2", "1"], ["3", "1"]]);
	});
	test("a port takes strong links from its own body and weak ones from all others", () => {
		const { strong, weak } = linksOf(place("coriolis@3", "farm_small@1", "satellite@2", "mine_small@3", "relay@3", "refinery_hub@5")).get("0")!;
		expect([ids(strong.map(({ from }) => from)), ids(weak)]).toEqual([[3, 4], [1, 2, 5]]);
	});
	test("the highest tier takes the links, then the port that was built first", () => {
		expect([...linksOf(place("civilian_outpost@1", "coriolis@1", "asteroid_base@1")).keys()]).toEqual(["1"]);
		expect(ids(linksOf(place("civilian_outpost@1", "coriolis@1", "asteroid_base@1")).get("1")!.strong.map(({ from }) => from))).toEqual([0, 2]);
	});
	test("without a port at their body, facilities on the ground reach one in orbit directly", () => {
		expect(linksOf(place("coriolis@1", "mine_small@1")).get("0")!.strong).toEqual([{ from: place("coriolis@1", "mine_small@1")[1]! }]);
		expect(ids(linksOf(place("civilian_surface_outpost@1", "satellite@1")).get("0")!.strong.map(({ from }) => from))).toEqual([1]);
	});
});

describe("economies that a body gives", () => {
	const given = (body: Parameters<typeof planet>[2]) => bodyEconomies(setting([planet(1, "Ossa 1", body)]).grounds.get(1)!).map(({ economy }) => economy);
	test("by its class", () => {
		expect(given({ class: "earth_like" })).toEqual(["agriculture", "high_tech", "military", "tourism"]);
		expect(given({ class: "water_world" })).toEqual(["agriculture", "tourism"]);
		expect(given({ class: "ammonia_world" })).toEqual(["high_tech", "tourism"]);
		expect(given({ class: "gas_giant_class_iii" })).toEqual(["high_tech", "industrial"]);
		expect(given({ class: "metal_rich" })).toEqual(["extraction"]);
		expect(given({ class: "rocky_ice" })).toEqual(["industrial", "refinery"]);
		expect(given({ class: "rocky" })).toEqual(["refinery"]);
		expect(given({ class: "icy" })).toEqual(["industrial"]);
	});
	test("what is on and around it stacks, as in the example of a metal world with life", () => {
		expect(given({ class: "high_metal_content", signals: [{ name: "biological", count: 2, ring: null }] })).toEqual(["extraction", "agriculture", "terraforming"]);
		expect(given({ class: "metal_rich", signals: [{ name: "geological", count: 2, ring: null }], rings: [{ ordinal: 1 }] as never })).toEqual(["extraction", "industrial"]);
	});
	test("stars are military, those with belts also mine, and remnants bring visitors", () => {
		const at = (body: Parameters<typeof star>[0]) => bodyEconomies(setting([star(body)]).grounds.get(0)!).map(({ economy }) => economy);
		expect(at({})).toEqual(["military"]);
		expect(at({ class: "L", rings: [{ ordinal: 101 }] as never })).toEqual(["military", "extraction"]);
		for (const name of ["black_hole", "neutron_star", "DA"]) expect(at({ class: name })).toEqual(["high_tech", "tourism"]);
	});
	test("nothing is taken for granted that nobody reported", () => {
		const ground = settingOf({ name: "Ossa", bodies: [{ body_id: 4, kind: "planet", class: "rocky" }] }).grounds.get(4)!;
		expect(ground).toMatchObject({ landable: null, biological: null, geological: null, locked: null, rings: null, volcanic: null, sites: { orbit: null, surface: null } });
		const { unknown } = forecasts(place("civilian_outpost@4"), settingOf({ name: "Ossa", bodies: [{ body_id: 4, kind: "planet", class: "rocky" }] }))[0]!;
		expect(unknown).toHaveLength(3);
	});
	test("a moon is locked to its star only if its planet is, too, and what the player says counts more", () => {
		const locked = (planetLocked: boolean | null, own?: boolean) => setting([planet(1, "Ossa 1", { tidally_locked: planetLocked }), planet(2, "Ossa 1 a", { parent_id: 1, tidally_locked: true })], null, new Map([[2, { locked: own }]])).grounds.get(2)!.locked;
		expect([locked(true), locked(false), locked(null), locked(false, true)]).toEqual([true, false, null, true]);
	});
});

describe("strength of economies, by readings from the game", () => {
	const plain = setting([planet(1, "Ossa 1", { class: "high_metal_content" })], "common"), rich = setting([planet(1, "Ossa 1", { rings: [{ ordinal: 1 }] as never })], "pristine");
	test("ports with an economy of their own", () => {
		expect(strengths(["military_outpost@1"], plain)).toEqual({ military: 1 });
		expect(strengths(["scientific_outpost@1"], plain)).toEqual({ high_tech: 1 });
		expect(strengths(["asteroid_base@1"], rich)).toEqual({ extraction: 1.4 });
		expect(strengths(["industrial_outpost@1"], setting([planet(1, "Ossa 1")], "major"))).toEqual({ industrial: 1.4 });
		expect(strengths(["industrial_surface_outpost@1"], plain)).toEqual({ industrial: 0.5 });
	});
	test("a large port at a gas giant with pristine reserves", () => {
		expect(strengths(["dodec@1"], setting([planet(1, "Ossa 1", { class: "gas_giant_class_i" })], "pristine"))).toEqual({ industrial: 1.4, high_tech: 1 });
	});
	test("a Refinery Hub on a rocky world with pristine reserves adds 1.2", () => {
		const rocky = setting([planet(1, "Ossa 1")], "pristine");
		expect(strengths(["civilian_surface_outpost@1"], rocky)).toEqual({ refinery: 1.4 });
		expect(strengths(["civilian_surface_outpost@1", "refinery_hub@1"], rocky)).toEqual({ refinery: 2.6 });
	});
	test("a Space Farm counts twice as much at a terraformable world, and far farms add 0.05 each", () => {
		const farms = ["military_outpost@1", "space_farm@1", "farm_small@2", "farm_small@2"];
		const at = (terraforming: string) => strengths(farms, setting([planet(1, "Ossa 1", { class: "high_metal_content", terraforming }), planet(2, "Ossa 2")]));
		expect([at("terraformable").agriculture, at("none").agriculture]).toEqual([0.9, 0.5]);
	});
	test("low reserves and icy ground take away, but never everything", () => {
		expect(strengths(["industrial_surface_outpost@1"], setting([planet(1, "Ossa 1")], "low"))).toEqual({ industrial: 0.1 });
		expect(strengths(["military_outpost@1", "space_farm@1"], setting([planet(1, "Ossa 1", { class: "icy" })]))).toEqual({ military: 1, agriculture: 0.1 });
	});
	test("visitors come for every black hole, neutron star and white dwarf", () => {
		const where = setting([star({ class: "neutron_star" }), star({ body_id: 5, class: "DB" }), planet(1, "Ossa 1", { class: "water_world" })]);
		expect(strengths(["coriolis@1"], where)).toEqual({ tourism: 2.2, agriculture: 1.4 });
	});
	test("a better port beside it leaves a port without links, but with its own economy", () => {
		const [small, large] = forecasts(place("scientific_outpost@1", "coriolis@1", "relay@1"), plain);
		expect([small!.linked, small!.mix.length, large!.linked]).toEqual([false, 1, true]);
		expect(large!.mix.map(({ economy, strength }) => [economy, strength])).toEqual([["extraction", 1], ["high_tech", 0.8]]);
	});
	test("the shares add up, the reasons explain the strength, and unknown reserves are named", () => {
		const [{ mix, parts, unknown }] = forecasts(place("civilian_surface_outpost@1", "refinery_hub@1", "mine_small@1"), setting([planet(1, "Ossa 1")], null)) as [ReturnType<typeof forecasts>[number]];
		expect(mix.reduce((sum, { share }) => sum + share, 0)).toBeCloseTo(1);
		for (const { economy, strength } of mix) expect(parts.filter(part => part.economy === economy).reduce((sum, { amount }) => sum + amount, 0)).toBeCloseTo(strength);
		expect(unknown.join()).toContain("reserves");
	});
});

describe("construction points", () => {
	const steps = (...list: string[]) => ledger(place(...list.map(id => `${id}@1`)));
	test("further ports cost more, counted across both tiers", () => {
		expect([0, 1, 2, 3, 4, 5].map(before => portCost(2, before).two)).toEqual([3, 3, 5, 7, 9, 12]);
		expect([0, 1, 2, 3, 4].map(before => portCost(3, before).three)).toEqual([6, 6, 12, 18, 24]);
		// A reading from the game: with a first Coriolis, a second and an Orbis, the next cost 5 and 12.
		const { entries } = steps("coriolis", "coriolis", "orbis", "coriolis", "dodec");
		expect(entries.map(({ cost }) => cost)).toEqual([{ two: 0, three: 0 }, { two: 3, three: 0 }, { two: 0, three: 6 }, { two: 5, three: 0 }, { two: 0, three: 18 }]);
		expect(steps("coriolis", "coriolis", "orbis", "dodec").entries[3]!.cost.three).toBe(12);
	});
	test("the first port is free and pays like any other", () => {
		expect(steps("coriolis", "relay").entries.map(({ first, left }) => [first, left])).toEqual([[true, { two: 0, three: 1 }], [false, { two: 1, three: 1 }]]);
	});
	test("names the first step that can't be paid and what is missing", () => {
		const { stuck, entries } = steps("civilian_outpost", "refinery_hub", "coriolis", "satellite", "refinery_hub");
		expect([stuck!.id, stuck!.missing]).toEqual(["2", { two: 3, three: 0 }]);
		expect(entries.map(({ missing }) => Boolean(missing))).toEqual([false, false, true, false, false]);
		expect(ledger(place("refinery_hub@1"), { two: 1, three: 0 }).stuck).toBeUndefined();
		expect([pointsText({ two: 1, three: 2 }), pointsText({ two: 0, three: 0 })]).toEqual(["1 tier 2 point and 2 tier 3 points", undefined]);
	});
	test("large settlements give two points", () => {
		expect(steps("civilian_outpost", "farm_large").left).toEqual({ two: 0, three: 2 });
	});
});

describe("materials", () => {
	test("add up to the published totals within two percent", () => {
		const totals: [string, boolean, number][] = [["civilian_outpost", false, 18473], ["civilian_outpost", true, 21835], ["coriolis", false, 53723], ["asteroid_base", true, 70533], ["orbis", true, 242742], ["dodec", false, 236304], ["scientific_surface_outpost", false, 36829],
			["planetary_port", false, 216030], ["satellite", false, 6721], ["security_station", false, 10082], ["refinery_hub", false, 9919], ["farm_small", false, 2839], ["mine_medium", false, 5690], ["resort_large", false, 8538]];
		for (const [id, first, total] of totals) expect(Math.abs(tonnes(materials(id, first)) / total - 1), id).toBeLessThan(0.02);
	});
	test("every building asks for something, and only for goods with a name", () => {
		for (const { id } of buildings) {
			const list = materials(id);
			expect(list.length, id).toBeGreaterThan(10);
			for (const { id: good, tonnes } of list) expect(goodOf(good) !== undefined && tonnes > 0, `${id} ${good}`).toBeTrue();
		}
	});
	test("trips are rounded up and unknown without a ship", () => {
		expect([trips(1000, 720), trips(720, 720), trips(5, 0), trips(5, null)]).toEqual([2, 1, undefined, undefined]);
	});
});

describe("goods of a market", () => {
	const rocky = setting([planet(1, "Ossa 1"), planet(2, "Ossa 2")], "pristine");
	const sold = (list: string[], port = 0) => sells(forecasts(place(...list), rocky)[port]!).filter(({ likely }) => likely).map(({ good }) => good.id);
	test("only refineries on the ground sell CMM composites, and only those in orbit sell insulating membranes", () => {
		expect(sold(["civilian_surface_outpost@1"])).toContain("cmmcomposite");
		expect(sold(["civilian_surface_outpost@1"])).not.toContain("insulatingmembrane");
		expect(sold(["civilian_outpost@1"])).toContain("insulatingmembrane");
		expect(sold(["civilian_outpost@1"])).not.toContain("cmmcomposite");
	});
	test("a third economy may lose its goods, and a weak link is not enough", () => {
		const forecast = forecasts(place("civilian_surface_outpost@1", "refinery_hub@1", "mine_large@1", "farm_small@1", "relay@2"), rocky)[0]!;
		const list = sells(forecast);
		expect(list.find(({ good }) => good.id === "grain")).toMatchObject({ likely: false, from: "agriculture" });
		expect(list.find(({ good }) => good.id === "robotics")).toBeUndefined();
	});
	test("goods that sources disagree about are never likely", () => {
		expect(goods.filter(({ unsure }) => unsure).map(({ id }) => id).toSorted()).toEqual(["basicmedicines", "biowaste", "computercomponents", "militarygradefabrics", "mutomimager"]);
		expect(sold(["civilian_surface_outpost@1"])).not.toContain("militarygradefabrics");
	});
	test("some outposts open without a market", () => {
		const list = place("scientific_outpost@1", "satellite@1", "relay@2"), port = { port: list[0]! };
		expect(marketNeeds(port, list)).toContain("Space Bar");
		expect(marketNeeds(port, place("scientific_outpost@1", "relay@1"))).toBeUndefined();
		expect(marketNeeds({ port: place("civilian_outpost@1")[0]! }, [])).toBeUndefined();
	});
});

describe("the list of buildings", () => {
	test("is complete and consistent", () => {
		expect(new Set(buildings.map(({ id }) => id)).size).toBe(buildings.length);
		expect(buildings).toHaveLength(55);
		for (const { id, tier, gives, cost, needs: need } of buildings) {
			expect([id, tier === 1 ? gives.two : gives.two === 0]).toEqual([id, tier === 1 ? 1 : true]);
			expect([id, tier === 1 ? cost.two + cost.three : 1]).toEqual([id, tier === 1 ? 0 : 1]);
			if (need) for (const one of needs[need].any) expect(buildingOf(one), one).toBeDefined();
		}
	});
	test("knows the largest pads", () => {
		expect(["civilian_outpost", "coriolis", "civilian_surface_outpost", "farm_medium", "base_small", "satellite"].map(id => bestPad(buildingOf(id)!))).toEqual(["medium", "large", "large", "large", "medium", undefined]);
		expect(buildings.filter(isPort)).toHaveLength(15);
	});
});

describe("what speaks against a building", () => {
	const where = setting([planet(1, "Ossa 1"), planet(2, "Ossa 2", { class: "gas_giant_class_i", landable: false }), planet(3, "Ossa 3", { landable: null })], null, new Map([[1, { surface: 1 }]]));
	const against = (id: string, body: number, before: string[] = ["civilian_outpost@2"]) => obstacles(buildingOf(id)!, where.grounds.get(body), place(...before), place(...before)).map(({ kind, text }) => `${kind}: ${text}`);
	test("never where the game has no room for it", () => {
		expect(against("refinery_hub", 2)).toEqual(["never: It stands on the ground, and ships can't land on Ossa 2."]);
		expect(against("asteroid_base", 2)[0]).toStartWith("never: It is built into a rock");
		expect(against("farm_small", 1, ["civilian_outpost@2", "mine_small@1"])).toEqual(["never: All 1 sites on Ossa 1 are taken."]);
		expect(against("satellite", 1)).toEqual([]);
	});
	test("later if something has to come first, and a remark if nobody knows", () => {
		expect(against("satellite", 2, [])).toEqual(["later: The first building in a system has to be a port in orbit."]);
		expect(against("resort_small", 1)).toEqual(["later: It needs a Satellite in the system first."]);
		expect(against("resort_small", 1, ["civilian_outpost@2", "satellite@2"])).toEqual([]);
		expect(against("farm_small", 3)[0]).toStartWith("note: Nobody reported whether ships can land");
		expect(obstacles(buildingOf("coriolis")!, undefined, place("civilian_outpost@2"), [], { missing: { two: 2, three: 0 } })).toEqual([{ kind: "later", text: "You lack 2 tier 2 points at this step." }]);
	});
});

describe("goals", () => {
	const where = setting([planet(1, "Ossa 1", { class: "icy" }), planet(2, "Ossa 2", { signals: [{ name: "geological", count: 3, ring: null }] }), planet(3, "Ossa 3"), planet(4, "Ossa 4", { class: "gas_giant_class_i", landable: false }), planet(5, "Ossa 5", { class: "earth_like", landable: false })], "pristine");
	const planned = (id: string) => {
		const goal = goals.find(goal => goal.id === id)!, { steps, warning } = suggest(goal, where);
		const placed = place(...steps.map(({ building, body }) => `${building}@${body}`));
		return { goal, warning, placed, bodies: steps.map(({ body }) => body), result: progress(goal, forecasts(placed, where), totalEffects(placed.map(({ building }) => building)).technology) };
	};
	test("steel goes to the plainest rocky world and can be paid", () => {
		const { bodies, placed, result, warning } = planned("steel");
		expect([bodies, warning, result.reached, ledger(placed).stuck]).toEqual([[3, 3, 3], undefined, true, undefined]);
	});
	test("a farm goes to the earth-like world, with its settlements on the nearest ground", () => {
		const { bodies, placed, result } = planned("farm");
		expect([bodies, result.reached, ledger(placed).stuck]).toEqual([[5, 5, 1, 1], true, undefined]);
	});
	test("an outfitting hub can be paid, and says how far its technology is", () => {
		const { placed, result } = planned("outfitting");
		expect([ledger(placed).stuck, result.reached, result.text]).toEqual([undefined, false, "Technology reaches 19.7. From 35 on, a large port usually gets a shipyard and outfitting. More hubs raise it."]);
	});
	test("says so if nothing suits, and still gives the steps without a body", () => {
		const { steps, warning } = suggest(goals[0]!, setting([planet(1, "Ossa 1", { class: "icy", landable: false })]));
		expect([steps.map(({ body }) => body), warning]).toEqual([[null, null, null], goals[0]!.otherwise]);
	});
});

test("the first port counts more for the system, and later buildings less", () => {
	expect(totalEffects([buildingOf("coriolis")!, buildingOf("high_tech_hub")!])).toEqual({ security: -4, technology: 9.9, wealth: 6.5, living: 4.2, development: 4.2 });
});
