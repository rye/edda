/**
 * The bands of a giant from pole to pole, and the strands of a ring from its inner to its outer edge. Each is a strip
 * of colors that is worked out once for a body. The orrery, the shadow of a ring and the small pictures all read the
 * same one, so a planet looks the same everywhere.
 */
import type { Color, Look, RingLook } from "./looks";

/** How many colors a strip has in the orrery. */
export const stripLength = 512;

const mix = (one: number, other: number, by: number) => one + (other - one) * by;
export const blend = (one: Color, other: Color, by: number): Color => [mix(one[0], other[0], by), mix(one[1], other[1], by), mix(one[2], other[2], by)];
const smooth = (from: number, to: number, at: number) => {
	const part = Math.min(1, Math.max(0, (at - from) / (to - from)));
	return part * part * (3 - 2 * part);
};
/** Numbers from 0 to 1 that are always the same for a seed. */
export function dice(seed: number) {
	let state = seed * 4_294_967_296 | 0;
	return () => {
		state = state + 0x6d2b79f5 | 0;
		let value = Math.imul(state ^ state >>> 15, 1 | state);
		value = value + Math.imul(value ^ value >>> 7, 61 | value) ^ value;
		return ((value ^ value >>> 14) >>> 0) / 4_294_967_296;
	};
}
/** A smooth line through random slopes, from about -0.5 to 0.5. */
function ripple(at: number, seed: number) {
	const from = Math.floor(at), part = at - from, ease = part * part * part * (part * (part * 6 - 15) + 10);
	const slope = (cell: number) => {
		let hash = Math.imul(cell ^ seed * 1e6, 0x2c1b3c6d);
		hash = Math.imul(hash ^ hash >>> 15, 0x297a2d39);
		return ((hash ^ hash >>> 13) >>> 0) / 2_147_483_648 - 1;
	};
	return mix(slope(from) * part, slope(from + 1) * (part - 1), ease);
}

/** Red, green and blue, and a fourth number for each color, all from 0 to 1. For a giant it is how torn the clouds are, and for a ring how much of it there is. */
type Strip = Float32Array;
const strips = new WeakMap<object, Strip>();
const kept = (of: object, work: () => Strip) => {
	let strip = strips.get(of);
	if (!strip) strips.set(of, strip = work());
	return strip;
};

/** From the south pole to the north pole, in even steps along the axis. */
export const giantStrip = ({ clouds, seed }: Pick<Look, "clouds" | "seed">) => kept(clouds!, () => {
	const { bands, soft, streaks } = clouds!, strip = new Float32Array(stripLength * 4);
	for (let index = 0; index < stripLength; index++) {
		const latitude = Math.asin(2 * (index + 0.5) / stripLength - 1) * 180 / Math.PI;
		let [, color, torn] = bands[0]!;
		for (const [from, next, other] of bands.slice(1)) {
			const part = smooth(from - soft, from + soft, latitude);
			[color, torn] = [blend(color, next, part), mix(torn, other, part)];
		}
		const streak = streaks * (ripple(latitude * 0.31, seed) + 0.8 * ripple(latitude * 0.83, seed + 0.3) + 0.5 * ripple(latitude * 2.1, seed + 0.6));
		// What is darker is redder.
		strip.set([color[0] * (1 + 0.75 * streak), color[1] * (1 + streak), color[2] * (1 + 1.3 * streak), torn], index * 4);
	}
	return strip;
});

/** From the inner edge to the outer one. */
export const ringStrip = (look: RingLook) => kept(look, () => {
	const { base, second, dense, seed, parts, from, to } = look, strip = new Float32Array(stripLength * 4);
	const gap = 0.58 + 0.2 * (seed - 0.5), split = seed * 7 % 1 < 0.5;
	for (let index = 0; index < stripLength; index++) {
		const at = (index + 0.5) / stripLength;
		const wide = 1.4 * ripple(at * 7, seed), fine = 0.9 * ripple(at * 38, seed + 0.2) + 0.44 * ripple(at * 130, seed + 0.4);
		if (parts) {
			const km = mix(from, to, at), step = (to - from) / stripLength;
			// A strand that is thinner than a step still shows as what it is on average.
			let there = 0, color = base;
			for (const [inner, outer, much, tint] of parts) {
				const part = Math.max(0, Math.min(outer, km + step / 2) - Math.max(inner, km - step / 2)) / step;
				there = mix(there, much, part);
				if (part > 0 && tint) color = blend(color, tint, part);
			}
			const by = 1 + 0.35 * wide + 0.5 * fine;
			strip.set([...color.map(part => part * (0.94 + 0.12 * by)), Math.min(0.96, there * by)], index * 4);
			continue;
		}
		// What there is little of is an even veil.
		const relief = (0.5 * wide + 0.5 * fine) * Math.min(1, 0.3 + dense);
		// It gets thinner toward its edges, and some have a gap.
		const edge = mix(0.3, 1, smooth(0, 0.18, at) * smooth(0, 0.18, 1 - at)), hollow = split ? mix(0.12, 1, smooth(0.01, 0.022, Math.abs(at - gap))) : 1;
		strip.set([...blend(base, second, Math.min(1, Math.max(0, 0.6 + relief))), Math.min(0.94, dense * (1.08 + 0.7 * relief) * edge * hollow)], index * 4);
	}
	return strip;
});

/** As many colors as a small picture has room for, each the average of its part of a strip. */
export function shorten(strip: Strip, count: number): [red: number, green: number, blue: number, fourth: number][] {
	return Array.from({ length: count }, (_, part) => {
		const [from, to] = [Math.floor(part * stripLength / count), Math.floor((part + 1) * stripLength / count)];
		const sum: [number, number, number, number] = [0, 0, 0, 0];
		for (let index = from; index < to; index++) for (let one = 0; one < 4; one++) sum[one]! += strip[index * 4 + one]! / (to - from);
		return sum;
	});
}
