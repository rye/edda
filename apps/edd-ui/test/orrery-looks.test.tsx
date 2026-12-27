import { expect, test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";
import { classKey, lookOf, pictureOf, ringShare, ringSolidity, type Clouds } from "../src/next/orrery/looks";
import { giantStrip, ringStrip, shorten, stripLength } from "../src/next/orrery/profiles";
import { readSystem, type Ring, type SystemBody } from "../src/next/orrery/system";
import { Planet } from "../src/next/ui/system-art";
import { singleStar } from "./orrery-fixtures";

const sol = "10477373803", elsewhere = "36028797018963969";
const giant = (rest: Partial<SystemBody> = {}): SystemBody => ({ body_id: 7, name: "Example 7", kind: "planet", class: "gas_giant_class_1", radius_km: 60_000, temperature_k: 130, rotation_days: 0.6, gas_helium_pct: 27, ...rest });
const area = (inner: number, outer: number) => Math.PI * (outer ** 2 - inner ** 2) * 1e6;
/** A ring with so many kilograms on a square meter. */
const ring = (dense: number | null, rest: Partial<Ring> = {}): Ring => {
	const [inner, outer] = [rest.inner_radius_km ?? 90_000, rest.outer_radius_km ?? 120_000];
	return { ordinal: 1, name: "Example 7 A Ring", class: "icy", inner_radius_km: inner, outer_radius_km: outer, mass_mt: dense === null ? null : dense * area(inner, outer) / 1e9, ...rest };
};
const colorOf = (body: SystemBody, address = elsewhere) => shorten(giantStrip(lookOf(body, address)), 1)[0]!.slice(0, 3);
const apart = (one: readonly number[], other: readonly number[]) => Math.hypot(...one.map((part, index) => part - other[index]!));
/** How much there is of a ring on average, from 0 to 1. */
const seen = (one: Ring, address = elsewhere, body = giant()) => shorten(ringStrip(pictureOf({ ...body, rings: [one] }, address).rings![0]!), 1)[0]![3];

test("the more a ring weighs for its size, the more there is of it, and a light one is still there", () => {
	for (const mass of [9_000, 1e6, null, undefined, 0, NaN]) expect([mass, ringShare(ring(mass ?? null))]).toEqual([mass, 1]);
	const shares = [1e-8, 1e-4, 1e-3, 0.01, 1, 50, 300, 1_000, 5_000].map(mass => ringShare(ring(mass)));
	expect(shares).toEqual(shares.toSorted((one, other) => one - other));
	expect(shares[0]).toBe(0.07);
	expect(shares.at(-1)).toBeLessThan(1);
	expect(ringShare({ ...ring(1), inner_radius_km: null, outer_radius_km: null })).toBe(1);
	const [veil, light, most] = [1, 1_000, 9_000].map(mass => seen(ring(mass))) as [number, number, number];
	expect(veil).toBeLessThan(light - 0.02);
	expect(light).toBeLessThan(most - 0.02);
	// Stars and the planet show through an ordinary one.
	expect(most).toBeGreaterThan(0.35);
	expect(most).toBeLessThan(ringSolidity + 0.05);
	expect(seen(ring(1e-4))).toBeGreaterThan(0.02);
	expect(seen(ring(1e-4))).toBeLessThan(0.12);
});

test("each recorded ring is drawn with its own width, color and density, and belts are not rings", () => {
	const rings = [ring(9_000), ring(1e-3, { ordinal: 2, class: "Metal rich", inner_radius_km: 125_000, outer_radius_km: 128_000 }), ring(9_000, { ordinal: 3, inner_radius_km: 130_000, outer_radius_km: null }), ring(9_000, { ordinal: 4, name: "Example Belt" }), ring(9_000, { ordinal: 101 })];
	const picture = pictureOf(giant({ rings }), elsewhere);
	expect(picture.rings!.map(({ from, to }) => [from, to])).toEqual([[90_000, 120_000], [125_000, 128_000]]);
	const [icy, metal] = picture.rings!;
	expect(metal!.dense).toBeLessThan(icy!.dense / 2);
	expect(metal!.base).not.toEqual(icy!.base);
	const draw = (body: SystemBody) => renderToStaticMarkup(<svg><Planet {...pictureOf(body, elsewhere)} r={20} /></svg>);
	const html = draw(giant({ rings }));
	// Behind the planet and in front of it.
	const paths = [...html.matchAll(/fill="url\(#[^)]*ring(\d)\)" d="M-([\d.]+) 0A.*?H([\d.]+)A/g)].map(([, number, to, from]) => [+number!, +from!, +to!]);
	expect(paths.map(([number]) => number)).toEqual([0, 1, 0, 1]);
	const [[, from, to], [, next, last]] = paths as [number[], number[]] as [[number, number, number], [number, number, number]];
	expect((next - to) / (to - from)).toBeCloseTo(5 / 30, 5);
	expect((last - next) / (to - from)).toBeCloseTo(3 / 30, 5);
	const solidity = (number: number) => Math.max(...[...html.split(`ring${number}" gradientUnits`)[1]!.split("</radialGradient>")[0]!.matchAll(/stop-opacity="([\d.]+)"/g)].map(match => +match[1]!));
	expect(solidity(1)).toBeLessThan(solidity(0) * 0.7);
	expect(solidity(1)).toBeGreaterThan(0.1);
	for (const body of [giant(), giant({ rings, radius_km: null }), giant({ rings: null })]) expect(draw(body)).not.toMatch(/ring0|NaN|undefined/);
});

test("a ring reaches from its recorded inner to its outer edge, and is thinner there", () => {
	for (let body_id = 1; body_id < 12; body_id++) {
		const strip = ringStrip(pictureOf(giant({ body_id, rings: [ring(9_000)] }), elsewhere).rings![0]!), parts = shorten(strip, 16).map(part => part[3]);
		for (const edge of [parts[0]!, parts[15]!]) {
			expect(edge).toBeGreaterThan(0.1);
			expect(edge).toBeLessThan(0.75 * Math.max(...parts));
		}
		expect(strip.every(part => part >= 0 && part <= 1)).toBe(true);
	}
});

test("the orrery and the small pictures use the same looks", () => {
	const model = readSystem(singleStar);
	for (const { body, look, ringLooks, kind } of model.entries) {
		if (kind !== "planet") continue;
		expect(pictureOf(body, singleStar.address)).toEqual({ look, rings: [...ringLooks], radius: body.radius_km });
	}
	expect(model.entries.some(entry => entry.ringLooks.length)).toBe(true);
});

test("two giants of one class look different, and one always looks the same", () => {
	const looks = Array.from({ length: 24 }, (_, index) => giant({ body_id: index + 1, name: `Example ${index + 1}` })).map(body => lookOf(body, elsewhere));
	const drawn = looks.map(look => shorten(giantStrip(look), 16).flatMap(part => part.slice(0, 3)));
	for (const [index, one] of drawn.entries()) for (const other of drawn.slice(index + 1)) expect(apart(one, other)).toBeGreaterThan(0.1);
	expect(new Set(looks.map(({ clouds }) => clouds!.bands.length)).size).toBeGreaterThan(3);
	expect(looks.some(({ clouds }) => clouds!.storms.length)).toBe(true);
	expect(lookOf(giant(), elsewhere)).toEqual(lookOf(giant(), elsewhere));
	expect([...giantStrip(lookOf(giant(), elsewhere))]).toEqual([...giantStrip(lookOf(giant(), elsewhere))]);
});

test("rotation, temperature and helium change what a giant looks like", () => {
	const mean = (of: (clouds: Clouds, body: SystemBody) => number, rest: Partial<SystemBody>) => Array.from({ length: 40 }, (_, body_id) => giant({ body_id, ...rest })).reduce((sum, body) => sum + of(lookOf(body, elsewhere).clouds!, body), 0) / 40;
	const bands = (rest: Partial<SystemBody>) => mean(clouds => clouds.bands.length, rest);
	expect(bands({ rotation_days: 0.4 })).toBeGreaterThan(1.4 * bands({ rotation_days: 5 }));
	expect(bands({ rotation_days: -0.4 })).toBe(bands({ rotation_days: 0.4 }));
	const blue = (rest: Partial<SystemBody>) => mean((_, body) => { const [red, , blue] = colorOf(body); return blue! - red!; }, rest);
	expect(blue({ temperature_k: 50 })).toBeGreaterThan(0.1 + blue({ temperature_k: 130 }));
	const contrast = (rest: Partial<SystemBody>) => mean(clouds => { const light = clouds.bands.map(([, [red]]) => red); return Math.max(...light) - Math.min(...light); }, rest);
	expect(contrast({ gas_helium_pct: 60 })).toBeLessThan(0.7 * contrast({ gas_helium_pct: 26 }));
	const glow = (temperature_k: number) => lookOf(giant({ class: "gas_giant_class_5", temperature_k }), elsewhere).glow;
	expect(glow(2_800)).toBeGreaterThan(glow(1_500));
	expect(lookOf(giant({ temperature_k: 2_800 }), elsewhere).glow).toBe(0);
});

test("every giant has bands from pole to pole, and colors that can be shown", () => {
	for (const name of ["water_giant", "water_giant_with_life", "gas_giant_with_water_life", "gas_giant_with_ammonia_life", "gas_giant_class_1", "gas_giant_class_2", "gas_giant_class_3", "gas_giant_class_4", "gas_giant_class_5", "helium_rich_gas_giant", "helium_gas_giant"]) {
		for (const rest of [{}, { temperature_k: null, rotation_days: null, gas_helium_pct: null }, { rotation_days: 0 }, { rotation_days: 0.01, temperature_k: 20 }, { rotation_days: 4_000, gas_helium_pct: 100 }]) for (let body_id = 1; body_id < 12; body_id++) {
			const { clouds, seed } = lookOf(giant({ class: name, body_id, ...rest }), elsewhere), from = clouds!.bands.map(([latitude]) => latitude);
			expect(from[0]).toBe(-90);
			expect(from).toEqual(from.toSorted((one, other) => one - other));
			expect(from.at(-1)).toBeLessThan(90);
			expect(clouds!.storms.length).toBeLessThanOrEqual(4);
			const strip = giantStrip({ clouds, seed });
			expect(strip).toHaveLength(stripLength * 4);
			expect(strip.every(part => part >= 0 && part < 1.35)).toBe(true);
		}
	}
});

test("the giants of Sol look like themselves, and only there", () => {
	const at = (body_id: number, address: string) => pictureOf(giant({ body_id, name: "Whatever it is called", rings: [ring(1e-3, { inner_radius_km: 41_000, outer_radius_km: 140_000 })] }), address);
	const [jupiter, saturn, uranus, neptune] = [7, 13, 22, 28].map(id => at(id, sol)) as [ReturnType<typeof at>, ReturnType<typeof at>, ReturnType<typeof at>, ReturnType<typeof at>];
	const spot = jupiter.look.clouds!.storms[0]!;
	expect(spot.latitude).toBeCloseTo(-22, 0);
	const light = (latitude: number) => giantStrip(jupiter.look)[Math.floor((Math.sin(latitude * Math.PI / 180) + 1) / 2 * stripLength) * 4 + 2]!;
	// Both dark belts are darker than the zone between them.
	expect(Math.max(light(-14), light(11))).toBeLessThan(0.75 * light(0));
	const tone = (picture: typeof jupiter) => { const [red, , blue] = picture.look.base; return blue! - red!; };
	expect(tone(saturn)).toBeLessThan(-0.1);
	expect(tone(uranus)).toBeGreaterThan(0.05);
	expect(tone(neptune)).toBeGreaterThan(tone(uranus) + 0.1);
	const much = [saturn, uranus, jupiter].map(({ rings }) => Math.max(...shorten(ringStrip(rings![0]!), 128).map(part => part[3])));
	expect(much).toEqual(much.toSorted((one, other) => other - one));
	// The Cassini Division.
	const strip = ringStrip(saturn.rings![0]!), there = (km: number) => strip[Math.floor((km - 41_000) / 99_000 * stripLength) * 4 + 3]!;
	expect(there(119_800)).toBeLessThan(0.3 * Math.min(there(110_000), there(128_000)));
	for (const [id, known] of [[7, jupiter], [13, saturn], [22, uranus], [28, neptune]] as const) {
		expect(at(id, elsewhere).look.clouds).not.toEqual(known.look.clouds);
		expect(at(id, elsewhere).rings![0]!.parts).toBeUndefined();
	}
	expect(at(8, sol).rings![0]!.parts).toBeUndefined();
	// The number of a body says nothing about its class.
	expect(lookOf(giant({ body_id: 7, class: "rocky" }), sol).clouds).toBeUndefined();
	expect(classKey("a class nobody knows")).toBe("a_class_nobody_knows");
});
