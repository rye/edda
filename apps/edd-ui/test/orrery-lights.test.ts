/** Which worlds have lights on their night side. */
import { describe, expect, test } from "bun:test";
import { lightsOf, mostTowns } from "../src/next/orrery/lights";
import type { SystemBody, SystemStation } from "../src/next/orrery/system";

const body = (rest: Partial<SystemBody> = {}): SystemBody => ({ body_id: 4, parent_id: 0, name: "Test 4", kind: "planet", class: "rocky", radius_km: 3_000, arrival_ls: 100, landable: true, ...rest });
const port = (id: number, type: string, name = `Port ${id}`) => ({ id: String(id), name, type } as unknown as SystemStation);
const earth = body({ class: "earth_like", landable: false });

describe("the lights of ports", () => {
	test("are only on worlds with recorded ports on the ground, where ships can land", () => {
		const ports = [port(1, "planetary_port"), port(2, "planetary_outpost")];
		expect(lightsOf(body(), ports)!.towns).toHaveLength(2);
		expect(lightsOf(body(), [])).toBeUndefined();
		// How many people live in the system says nothing about a world where nobody can live outside.
		expect(lightsOf(body(), [], 5e9)).toBeUndefined();
		expect(lightsOf(body({ landable: false }), ports)).toBeUndefined();
		expect(lightsOf(body({ landable: undefined }), ports)).toBeUndefined();
	});
	test("leave out what is in orbit, and ships", () => {
		expect(lightsOf(body(), [port(1, "orbis"), port(2, "planetary_outpost", "Test Carrier")])).toBeUndefined();
	});
	test("are small, larger for a larger port, and always at the same place", () => {
		const { towns } = lightsOf(body(), [port(1, "settlement"), port(2, "planetary_outpost"), port(3, "planetary_port")])!;
		const sizes = towns.map(town => town[3]);
		expect(sizes[0]).toBeGreaterThan(sizes[1]!);
		expect(sizes[1]).toBeGreaterThan(sizes[2]!);
		// Two to four pixels on a world with a radius of 400.
		for (const size of sizes) { expect(size * 800).toBeGreaterThan(2); expect(size * 800).toBeLessThan(4); }
		for (const [x, y, z] of towns) expect(Math.hypot(x, y, z)).toBeCloseTo(1);
		expect(lightsOf(body(), [port(3, "planetary_port")])!.towns[0]).toEqual(towns[0]!);
	});
	test("leave out the smallest if there are too many for the shaders", () => {
		const { towns } = lightsOf(body(), [...Array.from({ length: 20 }, (_, id) => port(id, "settlement")), port(99, "planetary_port")])!;
		expect(towns).toHaveLength(mostTowns);
		expect(towns[0]![3]).toBeGreaterThan(towns[1]![3]);
	});
});

describe("the lights of cities", () => {
	test("are only on worlds like Earth, in systems where people live", () => {
		expect(lightsOf(earth, [], 1e9)!.spread).toBeGreaterThan(0);
		for (const nobody of [0, null, undefined]) expect(lightsOf(earth, [], nobody)).toBeUndefined();
		for (const other of ["water_world", "ammonia_world", "gas_giant_class_1", "high_metal_content", "icy"]) expect(lightsOf(body({ class: other, landable: false }), [], 1e9)).toBeUndefined();
	});
	test("are more where more people live", () => {
		const spreads = [1e3, 1e6, 8e7, 1e9, 2e10].map(people => lightsOf(earth, [], people)!.spread);
		for (const [index, spread] of spreads.entries()) if (index) expect(spread).toBeGreaterThan(spreads[index - 1]!);
		expect(spreads[0]).toBeGreaterThan(0);
		expect(lightsOf(earth, [], 1e14)!.spread).toBe(1);
	});
});
