/** What the air of a world does to its look. */
import { describe, expect, test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";
import { airOf } from "../src/next/orrery/airs";
import { lookOf, pictureOf, speckOf } from "../src/next/orrery/looks";
import type { SystemBody } from "../src/next/orrery/system";
import { Planet } from "../src/next/ui/system-art";

const sol = "10477373803";
const world = (atmosphere: string | null, rest: Partial<SystemBody> = {}): SystemBody =>
	({ body_id: 4, parent_id: 0, name: "Test 4", kind: "planet", class: "rocky", radius_km: 3_000, rotation_days: 2, arrival_ls: 100, atmosphere, temperature_k: 250, ...rest });

describe("air", () => {
	test("is only there if it is reported", () => {
		for (const none of [null, "none", "None", "No atmosphere", "hot_no_atmosphere"]) expect(airOf(world(none), 0.5)).toBeUndefined();
		expect(airOf(world("thin_argon"), 0.5)).toBeDefined();
	});
	test("hides more of the ground the more it weighs", () => {
		const covers = [0.001, 0.1, 1, 10, 100].map(pressure_atm => airOf(world("carbon_dioxide", { pressure_atm }), 0.5)!.cover);
		for (const [index, cover] of covers.entries()) if (index) expect(cover).toBeGreaterThan(covers[index - 1]!);
		expect(covers[0]!).toBeLessThan(0.05);
		expect(covers.at(-1)!).toBeGreaterThan(0.9);
	});
	test("goes by its name if nobody reported a pressure", () => {
		const [thin, plain, thick] = ["thin_nitrogen", "nitrogen", "thick_nitrogen"].map(name => airOf(world(name), 0.5)!.dense);
		expect(plain!).toBeGreaterThan(thin!);
		expect(thick!).toBeGreaterThan(plain!);
	});
	test("never hides the ground where ships can land", () => {
		expect(airOf(world("thick_carbon_dioxide", { landable: true, pressure_atm: 50 }), 0.5)!.cover).toBeLessThanOrEqual(0.12);
	});
	test("has another color for another gas, and a neutral one for a gas that nobody has drawn", () => {
		const hazes = ["carbon_dioxide", "ammonia", "methane", "water", "argon", "made_up_gas"].map(name => airOf(world(name), 0.5)!.haze.join());
		expect(new Set(hazes).size).toBe(hazes.length);
	});
	test("is hot if its name says so, even without a temperature", () => {
		const of = (name: string, temperature_k: number | null) => airOf(world(name, { temperature_k }), 0.5)!;
		expect(of("hot_thick_carbon_dioxide", null).haze).not.toEqual(of("thick_carbon_dioxide", null).haze);
		// Not less than hot, whatever the temperature.
		expect(of("hot_thick_carbon_dioxide", 300).haze).not.toEqual(of("thick_carbon_dioxide", 300).haze);
		expect(of("hot_thick_carbon_dioxide", null).cover).toBeGreaterThan(of("thick_carbon_dioxide", null).cover);
	});
	test("of cold nitrogen is a brown haze, and a pale one where it is warmer", () => {
		const [cold, warm] = [90, 250].map(temperature_k => airOf(world("thick_nitrogen", { temperature_k }), 0.5)!.haze);
		expect(cold![0]).toBeGreaterThan(1.5 * cold![2]);
		expect(warm![0]).toBeLessThan(warm![2]);
	});
	test("has clouds of steam where other hot air is even", () => {
		const hot = { temperature_k: 1_600, pressure_atm: 900 };
		expect(airOf(world("hot_thick_water", hot), 0.5)!.stir).toBeGreaterThan(1.5 * airOf(world("hot_thick_carbon_dioxide", hot), 0.5)!.stir);
	});
	test("is not on a giant, which is all clouds", () => {
		expect(lookOf(world("thick_helium", { class: "gas_giant_class_1" })).sky).toBeUndefined();
	});
	test("of Venus, Titan and Pluto is drawn by hand, but only in Sol", () => {
		const titan = world("thick_nitrogen", { body_id: 19, class: "icy", pressure_atm: 1.5, temperature_k: 94 });
		expect(lookOf(titan, sol).sky).not.toEqual(lookOf(titan, "1").sky);
		expect(lookOf({ ...titan, atmosphere: null }, sol).sky).toBeUndefined();
	});
});

test("a small picture and a speck show the air, too", () => {
	const covered = world("thick_carbon_dioxide", { pressure_atm: 90 }), bare = world(null);
	const art = (body: SystemBody) => renderToStaticMarkup(<svg><Planet kind={body.class!} {...pictureOf(body, "1")} radius={body.radius_km!} r={20} /></svg>);
	expect(art(covered).length).toBeGreaterThan(art(bare).length);
	expect(speckOf(lookOf(covered))).not.toEqual(speckOf(lookOf(bare)));
});
