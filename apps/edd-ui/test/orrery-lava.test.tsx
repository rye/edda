/** How much lava a world gets, and how its small picture shows it. */
import { describe, expect, test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";
import { freshOf, lavaField, lavaOf } from "../src/next/orrery/fires";
import { lookOf, pictureOf } from "../src/next/orrery/looks";
import type { SystemBody } from "../src/next/orrery/system";
import { Planet } from "../src/next/ui/system-art";

const sol = "10477373803";
const levels = ["minor", "plain", "major"] as const;
const world = (volcanism: string | null, kelvin?: number | null): SystemBody =>
	({ body_id: 4, parent_id: 0, name: "Test 4", kind: "planet", class: "rocky", radius_km: 3_000, rotation_days: 2, arrival_ls: 100, landable: true, volcanism, temperature_k: kelvin });
const art = (body: SystemBody, address = "1") => renderToStaticMarkup(<svg><Planet kind={body.class!} {...pictureOf(body, address)} radius={body.radius_km!} r={20} /></svg>);
/** How long all lines of a picture are that have the light of lava. */
const lines = (html: string) => [...html.matchAll(/<path d="([^"]+)" stroke-width/g)].reduce((sum, [, d]) => sum + d!.length, 0);

describe("lava", () => {
	test("covers more of a world the more volcanism is reported and the hotter it is", () => {
		for (const kelvin of [undefined, 130, 400, 550, 700, 1_500]) {
			const [minor, plain, major] = levels.map(level => lavaOf(level, kelvin));
			expect(minor!).toBeGreaterThan(0);
			expect(plain!).toBeGreaterThan(minor!);
			expect(major!).toBeGreaterThan(plain!);
		}
		// Only a few cracks where it is cold, whole fields where it is hot, and nothing between them that jumps.
		for (const level of levels) {
			expect(lavaOf(level, 350)).toBeLessThan(0.2);
			expect(lavaOf(level, 720)).toBeGreaterThan(0.3);
			for (let kelvin = 100; kelvin < 1_500; kelvin++) {
				const step = lavaOf(level, kelvin + 1) - lavaOf(level, kelvin);
				expect(step).toBeGreaterThanOrEqual(0);
				expect(step).toBeLessThan(0.01);
			}
		}
	});
	test("counts a world without a reported temperature as cold", () => {
		expect(freshOf(world("major_rocky_magma"))).toEqual(freshOf(world("major_rocky_magma", 100))!);
		expect(freshOf(world("major_rocky_magma", null))!.much).toBeLessThan(0.2);
	});
	test("leaves the color and the craters of cold ground", () => {
		const bare = lookOf(world(null, 130)), cold = lookOf(world("minor_metallic_magma", 130)), hot = lookOf(world("major_metallic_magma", 800));
		const light = (look: typeof bare) => look.base.reduce((sum, part) => sum + part);
		expect(light(cold)).toBeGreaterThan(0.95 * light(bare));
		expect(light(hot)).toBeLessThan(0.5 * light(bare));
		expect(cold.young ?? 0).toBeLessThan(0.05);
		expect(hot.young!).toBeGreaterThan(0.8);
	});
	test("doesn't change what geysers and ice do", () => {
		for (const volcanism of ["major_silicate_vapour_geysers", "major_water_magma", "major_water_geysers"]) expect(freshOf(world(volcanism, 130))!.much).toBe(1);
		expect(freshOf(world("no_volcanism", 900))).toBeUndefined();
	});
	test("has short cracks in the small picture of a cold world and a web in that of a hot one", () => {
		const [minor, major, hot] = [["minor_rocky_magma", 130], ["major_rocky_magma", 130], ["major_rocky_magma", 800]].map(([volcanism, kelvin]) => lines(art(world(volcanism as string, kelvin as number))));
		expect(minor!).toBeGreaterThan(0);
		expect(major!).toBeGreaterThan(minor!);
		expect(hot!).toBeGreaterThan(3 * major!);
		expect(lavaField(lavaOf("major", 130))).toBeLessThan(0.5);
	});
	test("leaves Io and Europa as they are drawn by hand", () => {
		const io = { ...world("major_rocky_magma", 110), body_id: 9 }, europa = { ...world(null, 100), body_id: 10, class: "icy" };
		expect(lookOf(io, sol).fresh).toMatchObject({ kind: "vents", much: 1 });
		// The brown lines of Europa, which another icy world doesn't have.
		const plain = art(europa).match(/<path/g)?.length ?? 0;
		expect(art(europa, sol).match(/<path/g)!.length).toBe(plain + 1);
	});
});
