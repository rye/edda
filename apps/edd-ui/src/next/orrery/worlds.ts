/** The seas, the land, the ice and the clouds of worlds with oceans, from their reported temperature and pressure. */
import type { Color, Look } from "./looks";
import type { SystemBody } from "./system";
import { color } from "./giants";
import { blend } from "./profiles";

export type World = {
	/** How high the sea is. Most worlds are half under water at 0, and all at 0.5. */
	readonly sea: number;
	/** How much lower the ground is toward the north. */
	readonly lean: number;
	/** The sine of the latitude from which there is ice. All is frozen below 0, and nothing above 1.1. */
	readonly ice: number;
	/** From 0 for land that is green all over to 1 for a desert. */
	readonly dry: number;
	/** How much is under clouds, from 0 to 1. */
	readonly cloud: number;
	/** How far up its air reaches, as that of other worlds. */
	readonly dense: number;
	/** Its coasts are those of Earth. */
	readonly earth?: boolean;
};

const part = (from: number, to: number, at: number) => Math.min(1, Math.max(0, (at - from) / (to - from)));
/** Goes evenly from one pair to the next. */
const along = (pairs: readonly (readonly [number, number])[], at: number) => {
	const next = pairs.findIndex(([from]) => from > at);
	if (next < 1) return pairs[next && pairs.length - 1]![1];
	const [[from, one], [to, other]] = [pairs[next - 1]!, pairs[next]!];
	return one + (other - one) * part(from, to, at);
};
/** By the mean temperature in kelvin. Earth has 288. */
const iceFrom = [[170, -0.3], [200, 0.1], [230, 0.34], [258, 0.52], [270, 0.67], [288, 0.86], [300, 0.97], [308, 1.2]] as const;
/** By the powers of ten of the pressure. Earth has 0. */
const cloudy = [[-2, 0.05], [-0.5, 0.32], [0, 0.5], [0.4, 0.6], [0.8, 0.75], [2, 0.97]] as const;

/** What grows on a world is nowhere reported. */
const plants = [0x3f5f30, 0x4f6a34, 0x2f5a42, 0x6a6a34, 0x5c4c36].map(one => color(one));
const deserts = [0xa88d66, 0x97775a, 0xb09a7a, 0x8a6b58].map(one => color(one));
/** Of the ground where it is cold, bare and with what still grows. */
const [pale, tundra] = [color(0xaaa498), color(0x737a63)];
const seas = [[180, color(0x35566c)], [250, color(0x123c60)], [290, color(0x0a3a6c)], [330, color(0x0b5a74)], [420, color(0x3c6c68)]] as const;
const seaOf = (kelvin: number): Color => {
	const next = seas.findIndex(([at]) => at > kelvin);
	if (next < 1) return seas[next && seas.length - 1]![1];
	return blend(seas[next - 1]![1], seas[next]![1], part(seas[next - 1]![0], seas[next]![0], kelvin));
};

/** `water` is one with hardly any land. */
export function worldOf(body: SystemBody, seed: number, water: boolean): Partial<Look> & { world: World } {
	const roll = (by: number) => seed * by % 1;
	const kelvin = body.temperature_k ?? 288, airless = body.pressure_atm === 0 || body.pressure_atm == null && /^(none|no_atmosphere)$/i.test(body.atmosphere ?? "");
	const power = airless ? -9 : Math.log10(body.pressure_atm || 1);
	const heat = part(284, 326, kelvin), chill = part(283, 255, kelvin) * 0.7;
	return {
		base: seaOf(kelvin), second: blend(plants[Math.floor(roll(17.3) * plants.length)]!, tundra, chill), detail: blend(deserts[Math.floor(roll(29.9) * deserts.length)]!, pale, chill),
		...airless && { air: [0, 0, 0] as const },
		world: {
			// From a third of it under water to almost all.
			sea: water ? 0.33 + 0.2 * roll(7.1) : -0.07 + 0.22 * roll(7.1), lean: 0.24 * (roll(11.7) - 0.5),
			ice: along(iceFrom, kelvin),
			dry: Math.min(1, 0.7 * heat + 0.12 * part(0.3, -0.4, power) + 0.3 * roll(23.1)),
			cloud: airless ? 0 : along(cloudy, power), dense: airless ? 0 : part(-3, 2, power),
		},
	};
}

/** Earth and Mars by the numbers of their bodies in Sol. Mars is as it is reported there, with seas and air to breathe. */
export const knownWorlds: Record<number, (found: World) => Partial<Look>> = {
	3: world => ({ base: color(0x0a3568), second: color(0x44632f), detail: color(0xb09468), world: { ...world, dry: 0.12, ice: 0.9, earth: true } }),
	5: world => ({ base: color(0x1c4a66), second: color(0x66683a), detail: color(0x8c5a44), world: { ...world, sea: -0.1, lean: 0.36, ice: 0.84, dry: 0.5, cloud: 0.4 } }),
};
