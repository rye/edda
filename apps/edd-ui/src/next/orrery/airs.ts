/** What the air of a world of rock or ice looks like, from what is reported of it. */
import type { Air, Color } from "./looks";
import type { SystemBody } from "./system";
import { color } from "./giants";
import { blend } from "./profiles";

/** The rim of a thin one, the clouds or the haze of a thick one with their other color, and those of a hot one. How murky it is counts like as many powers of ten more pressure. */
type Gas = readonly [rim: number, haze: number, other: number, hot: number, hotOther: number, murky: number];
const gases: readonly (readonly [RegExp, Gas])[] = [
	[/silicate/, [0xd08a5c, 0x9a7a62, 0x5e4a40, 0xc08a5e, 0x7a4e38, 1]],
	[/metallic/, [0xb8b0a4, 0x98938c, 0x615e5c, 0xb29c86, 0x6e5f54, 1]],
	[/carbon_?dioxide/, [0xd9b48e, 0xd6c7ae, 0xa8957c, 0xead6a6, 0xc49a5c, 0]],
	[/sul(f|ph)ur_?dioxide/, [0xe0cf86, 0xd9c270, 0xa8873e, 0xd9a54e, 0x9c6426, 0.3]],
	[/earth_?like|suitable/, [0x5fa8ff, 0xdfe8f0, 0x8fb4d6, 0xe6e2d6, 0xb4a890, 0]],
	[/ammonia/, [0xd8c89a, 0xe2d3a4, 0xb08f58, 0xdcb988, 0x9a6f42, 0.3]],
	[/methane/, [0x7fa8dc, 0xd4924a, 0xa8662c, 0xb87a48, 0x7c4a2a, 0.6]],
	[/nitrogen/, [0x7fa6e4, 0xc2cedb, 0x8ea2b8, 0xd6cdbf, 0xa39684, -0.3]],
	[/water/, [0x8fc0f0, 0xe4eaee, 0xaebecb, 0xe2dccf, 0xb5a591, 0.4]],
	[/oxygen/, [0x7ab2f6, 0xc6dcee, 0x90b4d4, 0xd6dade, 0xa0aab4, -0.4]],
	[/argon/, [0xa09ae0, 0xbdbad2, 0x8782a8, 0xcabfc4, 0x938790, -0.3]],
	[/neon/, [0xe09a88, 0xdcb8ac, 0xa87e76, 0xe0b8a0, 0xa87c68, -0.3]],
	[/helium/, [0xc4d2dc, 0xe0dccc, 0xb4ae9e, 0xe4d8c0, 0xb4a48a, -0.4]],
];
/** Nitrogen in the cold makes a brown haze, as methane does. */
const coldNitrogen: Gas = [0x7fa6e4, 0xd6a468, 0xa8743e, 0xd6a468, 0xa8743e, 0.4];
/** For one that nobody has drawn yet. */
const other: Gas = [0x9fb4c4, 0xb4bcc2, 0x828c94, 0xc2b8aa, 0x8c8072, 0];

const part = (from: number, to: number, at: number) => Math.min(1, Math.max(0, (at - from) / (to - from)));
const ease = (at: number) => at * at * (3 - 2 * at);

/** Nothing for a world without air. */
export function airOf(body: SystemBody, seed: number): Air | undefined {
	const name = body.atmosphere?.toLowerCase().replace(/[^a-z0-9]+/g, "_");
	if (!name || /^(none|no_atmosphere)$/.test(name)) return undefined;
	const kelvin = body.temperature_k ?? (/hot/.test(name) ? 700 : 200);
	const found = gases.find(([pattern]) => pattern.test(name))?.[1] ?? other;
	const [rim, haze, second, hot, hotSecond, murky] = found[0] === coldNitrogen[0] && /nitrogen/.test(name) && kelvin < 150 ? coldNitrogen : found;
	// Without a pressure, a typical one for the word. Thin ones have less than a tenth of Earth's.
	const pressure = body.pressure_atm! > 0 ? body.pressure_atm! : /thick/.test(name) ? /hot/.test(name) ? 100 : 20 : /thin/.test(name) ? 0.02 : 0.1;
	const power = Math.log10(pressure);
	const dense = part(-3, 2, power);
	// Nobody could land on a world without seeing its ground.
	const cover = Math.min(body.landable ? 0.12 : 1, ease(part(-1.3, 1.9, power + murky)));
	const heat = Math.max(/hot/.test(name) ? 0.6 : 0, part(350, 750, kelvin)), rich = /rich/.test(name) ? 0.18 : 0;
	// The same air in a slightly different shade.
	const shade = 0.93 + 0.14 * (seed * 5.3 % 1);
	const [thick, dark] = [blend(color(haze), color(hot), heat), blend(color(second), color(hotSecond), heat)];
	return {
		haze: blend(thick, dark, rich).map(one => one * shade) as unknown as Color, other: dark, cover, dense,
		// Steam makes clouds where other hot air is only a haze.
		stir: (0.35 + 0.5 * (seed * 11.9 % 1)) * (/methane|helium|neon/.test(name) ? 0.4 : /water/.test(name) ? 1 + 0.9 * heat : 1),
		rim: blend(color(rim), thick, ease(part(-1, 1.5, power + murky))),
	};
}

/** Venus, Titan and Pluto after their pictures, by the numbers of their bodies in Sol. Each has the air that is reported there. */
export const knownAirs: Record<number, Air> = {
	2: { haze: color(0xe6d3aa), other: color(0xa87d48), cover: 1, dense: 0.98, stir: 0.62, rim: color(0xf3e4c0) },
	19: { haze: color(0xc99a57), other: color(0xa87a43), cover: 1, dense: 0.85, stir: 0.06, rim: color(0xa58cc0) },
	32: { haze: color(0xb8cbe0), other: color(0x9cb4d0), cover: 0.05, dense: 0.3, stir: 0.1, rim: color(0x6fa4ea) },
};
