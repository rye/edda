/** The clouds of giants: bands and storms that follow from what is reported, and by hand those of the four in Sol. */
import type { Clouds, Color, Look, Storm } from "./looks";
import type { SystemBody } from "./system";
import { blend, dice } from "./profiles";

export const color = (hex: number): Color => [(hex >> 16 & 255) / 255, (hex >> 8 & 255) / 255, (hex & 255) / 255];

/** Bright zones, darker belts, the darkest ones, and the poles. */
type Paint = readonly [zone: number, belt: number, deep: number, pole: number];
const ammonia: readonly Paint[] = [
	[0xe8dcc6, 0xb27a4c, 0x8a4f2e, 0x8f897f], [0xeedcb2, 0xcfae7a, 0xa88657, 0xb3a07c], [0xdcc3a4, 0xa4603f, 0x6f3725, 0x7b6a60],
	[0xe9e5d9, 0xb5a78f, 0x81735f, 0x96928a], [0xe2d6a6, 0xb49a5c, 0x7d6a3c, 0x98906c], [0xf0dfcb, 0xc4977c, 0x93604c, 0xa39086],
];
const vapor: readonly Paint[] = [[0xcf9468, 0x9c5a36, 0x6a361c, 0x85513a], [0xf0e9de, 0xc9a583, 0x8d5f40, 0xc2b3a4], [0x86353a, 0x5e1c26, 0x3a1018, 0x4c1a22], [0xe0b48c, 0xb47850, 0x7c4628, 0x9a6c50]];
/** A few for every class, because giants of one class don't all look alike. */
const paints: Record<string, readonly Paint[]> = {
	water_giant: vapor,
	water_giant_with_life: [...vapor.slice(0, 2), [0xc8cfa4, 0x8f9660, 0x5a5f34, 0x7d8460]],
	gas_giant_with_water_life: [[0xdaa66c, 0xaa6c3c, 0x744321, 0x8f6644], [0xe6c596, 0xb8824e, 0x80502c, 0xa07c58], [0xcf9a74, 0x98583c, 0x643420, 0x80543e]],
	gas_giant_with_ammonia_life: [[0xddd6aa, 0xb3a86e, 0x7d6638, 0x9c956a], [0xe4dcba, 0xc0b286, 0x8a744c, 0xa89f7c], [0xcdd0a0, 0x9ca068, 0x6c6a3c, 0x8a8c62]],
	gas_giant_class_1: ammonia,
	gas_giant_class_2: [[0xf6f4ee, 0xd6d2c6, 0xa5b0b6, 0xc7cdd0], [0xf4efe2, 0xd8c9ae, 0xb29d84, 0xc9c0b0], [0xeef3f5, 0xc3d0d8, 0x8ba0b0, 0xaebcc6]],
	gas_giant_class_3: [[0x6c74d0, 0x464ca8, 0x2e3280, 0x3c4296], [0x7d79d2, 0x5450b0, 0x363282, 0x48449a], [0x668cd6, 0x3f60b4, 0x283f84, 0x365298]],
	gas_giant_class_4: [[0x85777a, 0x524a54, 0x29262f, 0x3c3840], [0x92765f, 0x5e4838, 0x2f231d, 0x453830], [0x707a80, 0x444c56, 0x22272e, 0x343a42]],
	gas_giant_class_5: [[0xb08c6c, 0x6a5046, 0x30242a, 0x4a3a38], [0xb8a292, 0x7a665e, 0x3c3034, 0x574a48], [0x9a7a78, 0x5c4448, 0x2a1e26, 0x43343a]],
	helium_rich_gas_giant: ammonia,
	helium_gas_giant: [[0xf0f0e4, 0xc8cabe, 0x9a9c90, 0xb8bab0], [0xf2ebe0, 0xd2c6b4, 0xa6988a, 0xc2b8aa]],
};
/** Methane, which makes the clouds of cold giants pale blue. */
const methane: Paint = [0xb4d6dc, 0x86b6c8, 0x5c90ac, 0x93bccb];

const between = (from: number, to: number, at: number) => Math.min(1, Math.max(0, (at - from) / (to - from)));

/**
 * Nobody reports what the clouds look like. Their colors come from the class, and from the temperature where that is
 * low. The faster a giant turns, the more bands it has, and helium is a haze over them. The rest is chance, but
 * always the same one for a body.
 */
export function cloudsOf(body: SystemBody, name: string, look: Look): Clouds {
	const roll = dice(look.seed), some = (from: number, to: number) => from + (to - from) * roll();
	const painted = paints[name] ?? ammonia;
	const cold = name === "gas_giant_class_1" || /helium/.test(name) ? 0.9 * between(95, 50, body.temperature_k ?? 120) * some(0.55, 1) : 0;
	const [zone, belt, deep, pole] = painted[Math.floor(roll() * painted.length)]!.map((one, index) => blend(color(one), color(methane[index]!), cold)) as [Color, Color, Color, Color];
	const days = Math.abs(body.rotation_days || 1);
	const count = Math.min(20, Math.max(3, look.bands * 1.25 * (0.41 / days) ** 0.38 * some(0.8, 1.25)));
	const haze = Math.min(0.85, 0.75 * between(26, 60, body.gas_helium_pct ?? 26) + 0.5 * cold + (1 - look.rough) * 0.45);
	const mean = blend(zone, belt, 0.5), torn = look.rough * (1 - 0.6 * haze);
	const veiled = (one: Color, by = 1) => blend(one, mean, 1 - (1 - haze) * by);

	// From the equator to both poles, each side on its own.
	const wide = 140 / count, middle = wide * some(0.35, 0.8), top = some(52, 68);
	const bright = roll() < 0.8;
	const storms: Storm[] = [], north: [number, Color, number][] = [], south: [number, Color, number][] = [];
	for (const [side, list] of [[1, north], [-1, south]] as const) {
		let from = middle * some(0.8, 1.2), dark = bright;
		while (from < top) {
			const to = from + wide * some(0.35, 1.3) * (dark ? 0.9 : 1.1), strength = some(0.3, 1) * (1 - 0.45 * from / 70);
			const tint = dark ? blend(belt, deep, roll() ** 2 * 0.9) : blend(zone, belt, roll() ** 2 * 0.5);
			list.push([from * side, veiled(tint, strength), torn * (dark ? some(0.55, 1) : some(0.15, 0.45))]);
			// A dark line between two bands, as wide as a few storms.
			if (roll() < 0.3 && to < top) list.push([(to - Math.min(1.6, wide * 0.2)) * side, veiled(blend(deep, belt, roll() * 0.6), strength), torn * 0.5]);
			if (from > 12 && from < 48 && storms.length < 4 && roll() < torn * 0.55) {
				const size = storms.length ? some(0.025, 0.06) : some(0.04, 0.16) * Math.min(1, wide / 9), pale = roll() < 0.45;
				storms.push({ latitude: from * side, longitude: some(-180, 180), wide: size, high: size * some(0.5, 0.75), color: veiled(pale ? blend(zone, [1, 1, 1], 0.5) : blend(deep, belt, 0.35), 1.5), edge: veiled(pale ? belt : zone, 1.1) });
			}
			[from, dark] = [to, !dark];
		}
		list.push([Math.min(from, 74) * side, veiled(pole, 0.8), torn * 0.6]);
	}
	// A band starts at its southern edge. South of the equator that is where the next one out starts.
	const under = south.map(([, tint, stir], index): [number, Color, number] => [south[index + 1]?.[0] ?? -90, tint, stir]).reverse();
	return { bands: [...under, [south[0]![0], veiled(bright ? zone : belt), torn * (bright ? 0.35 : 0.8)], ...north], soft: Math.min(4, 0.8 + 3.5 * haze), streaks: 0.16 * (1 - 0.7 * haze), storms };
}

const bands = (list: readonly (readonly [from: number, tint: number, torn: number])[]): Clouds["bands"] => list.map(([from, tint, torn]) => [from, color(tint), torn]);

/** The four of Sol after their pictures, by the numbers of their bodies there. */
export const known: Record<number, Clouds> = {
	7: {
		bands: bands([
			[-90, 0x87908f, 0.4], [-66, 0x8a7a6b, 0.6], [-49, 0xaaa298, 0.5], [-41, 0x9b8c7c, 0.6], [-33, 0xc3beb3, 0.35], [-25, 0xe2ddd2, 0.2],
			[-20, 0x8f5f42, 0.8], [-14.5, 0xb3906f, 0.9], [-11, 0x9d6f50, 0.85], [-7, 0xe8e2d6, 0.45], [-1.5, 0xe2dbcd, 0.4], [4, 0xc2c0bc, 0.8], [6.6, 0x99603a, 1], [16, 0xae7f58, 0.85],
			[19, 0xe0dacd, 0.25], [23, 0xb98157, 0.4], [25, 0xd9d6ce, 0.3], [31, 0xb09c86, 0.6], [42, 0x958675, 0.7], [64, 0x858a87, 0.4],
		]), soft: 0.7, streaks: 0.13,
		storms: [
			{ latitude: -22, longitude: 20, wide: 0.145, high: 0.088, color: color(0xa85a3c), edge: color(0xe0c8ac) }, { latitude: -33, longitude: 52, wide: 0.036, high: 0.026, color: color(0xf0ece4), edge: color(0x9b8c7c) },
			{ latitude: -33, longitude: 74, wide: 0.032, high: 0.024, color: color(0xf0ece4), edge: color(0x9b8c7c) }, { latitude: 14, longitude: -35, wide: 0.04, high: 0.016, color: color(0x6b4028), edge: color(0x99603a) },
		],
	},
	13: {
		bands: bands([
			[-90, 0xa89a78, 0.1], [-70, 0xbfa97c, 0.15], [-52, 0xcdb688, 0.2], [-38, 0xd2b885, 0.2], [-26, 0xdcc698, 0.25], [-12, 0xecdcb4, 0.15],
			[9, 0xe2cd9e, 0.25], [18, 0xd3ba86, 0.25], [30, 0xdac394, 0.2], [42, 0xc9b183, 0.2], [56, 0xb8a67c, 0.15], [70, 0xa39a78, 0.1], [78, 0x8f9078, 0.1],
		]), soft: 3, streaks: 0.045, storms: [],
	},
	22: { bands: bands([[-90, 0x98cbd4, 0], [-45, 0x8fc5d0, 0], [-10, 0x95cad3, 0], [35, 0xa5d3da, 0.03], [55, 0xb6dde1, 0]]), soft: 9, streaks: 0.006, storms: [] },
	28: {
		bands: bands([[-90, 0x4a7cc2, 0.1], [-65, 0x3a68b4, 0.15], [-45, 0x4577c4, 0.2], [-15, 0x4f86d0, 0.2], [15, 0x4274c2, 0.2], [40, 0x3a66b0, 0.15], [68, 0x4a78bc, 0.1]]), soft: 7, streaks: 0.05,
		storms: [
			{ latitude: -20, longitude: 25, wide: 0.13, high: 0.065, color: color(0x27498c), edge: color(0x4577c4) }, { latitude: -27.5, longitude: 27, wide: 0.1, high: 0.012, color: color(0xdce8f6), edge: color(0x7aa4dc) },
			{ latitude: 24, longitude: -30, wide: 0.12, high: 0.01, color: color(0xc4d8f0), edge: color(0x5c8cd0) },
		],
	},
};
