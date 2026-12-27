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
import { isLarge, ledger, pointsText, portCost } from "../src/next/colony/points";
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
		expect(unknown.map(text => text.match(/reserves|life|geological|rings/)?.[0])).toEqual(["rings", "reserves", "life", "geological"]);
		const water = settingOf({ name: "Ossa", bodies: [{ body_id: 4, kind: "planet", class: "water_world" }] });
		expect(forecasts(place("civilian_outpost@4"), water)[0]!.unknown.join()).toContain("can be terraformed");
	});
	test("life and geological sites need ground to land on, whatever a report or the player says", () => {
		const said = new Map([[1, { biological: true, geological: true }]]), signals = [{ name: "biological", count: 2, ring: null }, { name: "geological", count: 2, ring: null }];
		for (const body of ["earth_like", "water_world", "ammonia_world", "gas_giant_class_i"].map(name => planet(1, "Ossa 1", { class: name, landable: null as never, signals })).concat(planet(1, "Ossa 1", { landable: false, signals }))) {
			const where = setting([body], "common", said), ground = where.grounds.get(1)!;
			expect(ground, body.class!).toMatchObject({ landable: false, biological: false, geological: false });
			expect(bodyEconomies(ground).map(({ economy }) => economy)).not.toContain("terraforming");
			expect(forecasts(place("coriolis@1"), where)[0]!.unknown.join()).not.toMatch(/life|geological/);
		}
		expect(setting([planet(1, "Ossa 1", { signals: null })], "common", said).grounds.get(1)!).toMatchObject({ biological: true, geological: true });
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
	test("one far farm adds 0.05, two add 0.1, and rock and ice weaken a farm like ice", () => {
		const where = setting([planet(1, "Ossa 1", { class: "rocky_ice" }), planet(2, "Ossa 2")]);
		expect(strengths(["military_outpost@1", "farm_small@2"], where)).toEqual({ military: 1, agriculture: 0.05 });
		expect(strengths(["military_outpost@1", "farm_small@2", "farm_small@2"], where)).toEqual({ military: 1, agriculture: 0.1 });
		expect(strengths(["military_outpost@1", "space_farm@1"], where)).toEqual({ military: 1, agriculture: 0.1 });
	});
	test("the reasons add up to the strength where an economy would fall to nothing", () => {
		const [{ mix, parts }] = forecasts(place("military_outpost@1", "space_farm@1", "farm_small@2"), setting([planet(1, "Ossa 1", { class: "icy" }), planet(2, "Ossa 2")])) as [ReturnType<typeof forecasts>[number]];
		expect(mix.map(({ economy, strength }) => [economy, strength])).toEqual([["military", 1], ["agriculture", 0.15]]);
		for (const { economy, strength } of mix) expect(parts.filter(part => part.economy === economy).reduce((sum, { amount }) => sum + amount, 0)).toBeCloseTo(strength);
		expect(parts.map(({ why }) => why)).toContain("No economy falls below 0.1");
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
	test("what is built was paid for, wherever it is in the list", () => {
		const built = ["civilian_outpost", "coriolis", "satellite", "satellite", "satellite"], hubs = ["refinery_hub", "refinery_hub", "refinery_hub"];
		const of = (list: string[]) => ledger(place(...list.map(id => `${id}@1`)).map(step => ({ ...step, ...!hubs.includes(step.building.id) && { state: "built" as const } })));
		for (const list of [[...built, ...hubs], ["civilian_outpost", "satellite", "satellite", "satellite", "coriolis", ...hubs], ["civilian_outpost", ...hubs, "satellite", "coriolis", "satellite", "satellite"]]) {
			const { entries } = of(list), planned = entries.filter(({ id }) => hubs.includes(list[Number(id)]!));
			// Four points from the outpost and the satellites, and the Coriolis cost three.
			expect(planned.map(({ missing }) => missing?.two ?? 0)).toEqual([0, 1, 1]);
			expect(entries.filter(entry => !planned.includes(entry)).every(({ missing }) => !missing)).toBeTrue();
		}
		// More was spent than is known, so the rest came from elsewhere.
		expect(of(["civilian_outpost", "coriolis", ...hubs]).entries[2]!.missing).toEqual({ two: 1, three: 0 });
		// Something under construction gives its point only once it is finished.
		const [outpost, hub, second, farm] = place("civilian_outpost@1", "refinery_hub@1", "refinery_hub@1", "satellite@1");
		expect(ledger([{ ...outpost!, state: "built" }, hub!, second!, { ...farm!, state: "building" }]).stuck!.id).toBe("2");
		expect(ledger([{ ...outpost!, state: "built" }, { ...farm!, state: "building" }, hub!, second!]).stuck).toBeUndefined();
	});
	test("a port on the ground can't claim a system, so it isn't the free first one", () => {
		const { entries } = steps("civilian_surface_outpost", "civilian_outpost", "planetary_port");
		expect(entries.map(({ first, claimed }) => [first, claimed])).toEqual([[false, false], [true, false], [false, true]]);
		expect(steps("planetary_port").stuck!.missing).toEqual({ two: 0, three: 6 });
		const [ground, orbit] = place("civilian_surface_outpost@1", "satellite@1");
		expect(obstacles(orbit!.building, undefined, [ground!], [])).toEqual([{ kind: "later", text: "The first building in a system has to be a port in orbit." }]);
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
		expect(goods.filter(({ from }) => from.every(({ unsure }) => unsure)).map(({ id }) => id).toSorted()).toEqual(["basicmedicines", "battleweapons", "biowaste", "combatstabilisers", "computercomponents", "militarygradefabrics", "mutomimager"]);
		const metal = setting([planet(1, "Ossa 1", { class: "high_metal_content" })]), found = sells(forecasts(place("civilian_surface_outpost@1", "relay@1"), metal)[0]!);
		const of = (id: string) => found.find(({ good }) => good.id === id)?.likely;
		// Water is certain only from agriculture. Weapons and stabilizers depend on the government.
		expect([of("water"), of("combatstabilisers"), of("battleweapons"), of("robotics")]).toEqual([false, false, false, true]);
		expect(sold(["civilian_surface_outpost@1"])).not.toContain("militarygradefabrics");
	});
	test("some outposts open without a market", () => {
		const list = place("scientific_outpost@1", "satellite@1", "relay@2"), port = { port: list[0]! };
		expect(marketNeeds(port, list)).toContain("Space Bar");
		expect(marketNeeds(port, place("scientific_outpost@1", "relay@1"))).toBeUndefined();
		expect(marketNeeds({ port: place("civilian_outpost@1")[0]! }, [])).toBeUndefined();
		expect(marketNeeds({ port: place("scientific_surface_outpost@1")[0]! }, [])).toStartWith("One source says");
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
		expect(against("farm_small", 1, ["civilian_outpost@2", "mine_small@1"])).toEqual(["never: The only site on Ossa 1 is taken."]);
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
		const goal = goals.find(goal => goal.id === id)!, { steps, extra = [], warning } = suggest(goal, where);
		const placed = place(...steps.map(({ building, body }) => `${building}@${body}`));
		const all = [...placed, ...place(...extra.map(({ building, body }) => `${building}@${body}`))].map((step, index) => ({ ...step, id: String(index) }));
		return { goal, warning, placed, all, bodies: steps.map(({ body }) => body), result: progress(goal, forecasts(placed, where), totalEffects(placed.map(({ building }) => building)).technology, placed.filter(({ building }) => isLarge(building)).length) };
	};
	test("steel goes to the plainest rocky world and can be paid", () => {
		const { bodies, placed, result, warning } = planned("steel");
		expect([bodies, warning, result.reached, ledger(placed).stuck]).toEqual([[3, 3, 3], undefined, true, undefined]);
	});
	test("a farm goes to the earth-like world, with its settlements on the nearest ground", () => {
		const { bodies, placed, result } = planned("farm");
		expect([bodies, result.reached, ledger(placed).stuck]).toEqual([[5, 5, 1, 1], true, undefined]);
	});
	test("a single large port is enough for outfitting, and hubs only make it better", () => {
		const { goal, placed, all, result } = planned("outfitting");
		expect(placed.map(({ building }) => building.id)).toEqual(["coriolis"]);
		expect(all.map(({ building }) => building.id)).toEqual(["coriolis", "communications", "high_tech_hub", "satellite", "scientific_hub"]);
		expect([ledger(placed).stuck, ledger(all).stuck, result.reached]).toEqual([undefined, undefined, true]);
		expect(result.text).toContain("by itself");
		// The minimum is only promised to a system with one large port.
		const { technology } = totalEffects(place("coriolis@1", "coriolis@1").map(({ building }) => building));
		expect(technology).toBe(3.9);
		expect(progress(goal, [], technology, 2)).toMatchObject({ reached: false, text: expect.stringContaining("only promises that much to a system with a single large port") });
		expect(progress(goal, [], 41, 2).reached).toBeTrue();
		expect(progress(goal, [], 0, 0).reached).toBeFalse();
	});
	test("says so if nothing suits, and still gives the steps without a body", () => {
		const { steps, warning } = suggest(goals[0]!, setting([planet(1, "Ossa 1", { class: "icy", landable: false })]));
		expect([steps.map(({ body }) => body), warning]).toEqual([[null, null, null], goals[0]!.otherwise]);
	});
});

test("the first port counts more for the system, and later buildings less", () => {
	expect(totalEffects([buildingOf("coriolis")!, buildingOf("high_tech_hub")!])).toEqual({ security: -4.6, technology: 35, wealth: 6.5, living: 4.2, development: 4.2 });
	expect(totalEffects([buildingOf("civilian_outpost")!, buildingOf("high_tech_hub")!])).toEqual({ security: -3.2, technology: 7.5, wealth: 3.7, living: 2.8, development: 1.4 });
	// Another large port that the plan doesn't list takes the minimum away.
	expect(totalEffects([buildingOf("coriolis")!], 0, 1).technology).toBe(2.4);
});
