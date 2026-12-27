/** How much lava a world gets, and how its small picture shows it. */
import { describe, expect, test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";
import { freshOf, heatOf, lavaField, lavaOf } from "../src/next/orrery/fires";
import { lookOf, pictureOf, speckOf } from "../src/next/orrery/looks";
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
	test("is not made up for a kind that nobody knows", () => {
		for (const unknown of ["major_made_up_magma", "made_up_geysers", "magma"]) for (const kelvin of [130, 900]) expect(freshOf(world(unknown, kelvin))).toBeUndefined();
		const kinds = { rocky_magma: "lava", metallic_magma: "lava", silicate_vapor_magma: "lava", silicate_vapor_geysers: "vents" } as Record<string, string>;
		for (const ice of ["water", "carbon_dioxide", "ammonia", "methane", "nitrogen"]) Object.assign(kinds, { [`${ice}_magma`]: "flow", [`${ice}_geysers`]: "frost" });
		for (const [name, kind] of Object.entries(kinds)) for (const level of ["", "minor_", "major_"]) expect(freshOf(world(level + name, 130))!.kind).toBe(kind as "lava");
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

describe("heat", () => {
	const shine = (kelvin: number) => { const { color: [red, green, blue], much } = heatOf(kelvin) ?? { color: [0, 0, 0], much: 0 }; return { red, green, blue, much }; };
	test("shows from about 780 kelvin, and more and whiter the hotter it is", () => {
		for (const cold of [undefined, null, 0, 300, 780]) expect(heatOf(cold)).toBeUndefined();
		expect(shine(790).much).toBeLessThan(0.001);
		expect(shine(2_200).much).toBeCloseTo(1);
		for (let kelvin = 790; kelvin < 8_000; kelvin += 10) {
			const [one, next] = [shine(kelvin), shine(kelvin + 10)];
			for (const part of ["red", "green", "blue", "much"] as const) {
				expect(next[part]).toBeGreaterThanOrEqual(one[part]);
				expect(next[part] - one[part]).toBeLessThan(0.02);
			}
		}
		const { red, green, blue } = shine(1_100);
		expect(red).toBeGreaterThan(5 * green);
		expect(green).toBeGreaterThan(5 * blue);
	});
	test("is only on worlds of rock and ice, with or without volcanism", () => {
		expect(lookOf(world(null, 1_500)).heat).toEqual(heatOf(1_500)!);
		expect(lookOf({ ...world(null, 1_500), class: "gas_giant_class_5" }).heat).toBeUndefined();
	});
	const glow = (body: SystemBody) => [...art(body).matchAll(/<circle r="20" fill="(rgb[^"]+)" opacity="([^"]+)"/g)].map(([, color, much]) => [color, Number(much)] as const);
	test("lights the small picture, and thick air doesn't hide it", () => {
		expect(glow(world(null, 700))).toEqual([]);
		const [[, warm]] = glow(world(null, 1_200)) as [readonly [string, number]], [[color, hot]] = glow(world(null, 2_000)) as [readonly [string, number]];
		expect(warm).toBeGreaterThan(0.1);
		expect(hot).toBeGreaterThan(warm);
		for (const pressure_atm of [0.1, 5.5, 5.9, 90]) expect(glow({ ...world(null, 2_000), landable: false, atmosphere: "hot_thick_silicate_vapor", pressure_atm })).toEqual([[color, hot]]);
	});
	test("changes the color of a speck, also through air", () => {
		const red = (kelvin: number, more = {}) => { const [r, , b] = speckOf(lookOf({ ...world(null, kelvin), ...more })); return r / b; };
		expect(red(2_000)).toBeGreaterThan(1.3 * red(300));
		const thick = { landable: false, atmosphere: "thick_carbon_dioxide", pressure_atm: 90 };
		expect(red(2_000, thick)).toBeGreaterThan(1.3 * red(700, thick));
	});
});

describe("the small picture", () => {
	const strokes = (volcanism: string | null) => [...art({ ...world(volcanism, 130), class: "icy" }).matchAll(/<path transform="scale\(20\)" fill="none"[^>]*stroke-width="([^"]+)"/g)].map(([, wide]) => Number(wide));
	test("has dark vents with a light in them", () => {
		const vents = art(world("major_silicate_vapour_geysers", 130)).match(/fill="#1c1512"/g) ?? [];
		expect(vents.length).toBeGreaterThan(2);
		expect(art(world("major_rocky_magma", 130))).not.toContain("#1c1512");
	});
	test("has wide streaks of ice that flowed, and narrow ones of frost", () => {
		const [flow, frost] = [strokes("major_water_magma"), strokes("major_water_geysers")];
		expect([flow.length, frost.length, strokes(null).length]).toEqual([1, 1, 0]);
		expect(flow[0]!).toBeGreaterThan(1.5 * frost[0]!);
	});
});
