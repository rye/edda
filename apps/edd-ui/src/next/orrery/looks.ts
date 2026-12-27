/**
 * What a body looks like. The looks are made up: nobody reports colors, clouds or craters. They follow from what is
 * reported, which is the class, the temperature, the helium and the rotation of a giant, the kind, the pressure and the
 * temperature of the air of a world, its volcanism, and the class, the size and the mass of a ring. What is left is chance. Some bodies
 * of Sol are after their pictures.
 */
import { airOf, knownAirs } from "./airs";
import { freshOf, heatOf, knownGrounds, lavaField, type Fresh } from "./fires";
import { cloudsOf, color, known } from "./giants";
import { blend, giantStrip, shorten } from "./profiles";
import type { Ring, SystemBody } from "./system";
import { knownWorlds, worldOf, type World } from "./worlds";

export type Color = readonly [red: number, green: number, blue: number];
/** As the shaders number them. */
export const surface = { rock: 0, ice: 1, gas: 2, land: 3, water: 4, cloud: 5, star: 6, hole: 7 } as const;
export type Look = {
	readonly surface: number;
	/** Most of the body, its other parts, and small details. */
	readonly base: Color;
	readonly second: Color;
	readonly detail: Color;
	/** The haze at its edge. Black if it has none. */
	readonly air: Color;
	/** From 0 for an even surface to 1 for a rough one. For gas, how torn its bands are. */
	readonly rough: number;
	/** How many bands a gas giant has that turns as fast as Jupiter. */
	readonly bands: number;
	/** What it shines with on its own. */
	readonly glow: number;
	/** Makes two bodies of one class different. */
	readonly seed: number;
	/** Of a giant. */
	readonly clouds?: Clouds;
	/** Over ground of rock or ice. */
	readonly sky?: Air;
	/** What volcanoes bring up, on the same ground. */
	readonly fresh?: Fresh;
	/** The light of ground that is hot. */
	readonly heat?: { readonly color: Color; readonly much: number };
	/** From 0 for ground that is as old as most to 1 for ground without craters. */
	readonly young?: number;
	/** Of one with seas. */
	readonly world?: World;
};
export type Air = {
	/** Its clouds or its haze, and the darker parts of them. */
	readonly haze: Color;
	readonly other: Color;
	/** How much of the ground it hides, from 0 for nothing to 1 for all. */
	readonly cover: number;
	/** How far up it reaches, from 0 to 1. That of Earth is 0.6. */
	readonly dense: number;
	/** How much its clouds differ from an even haze. */
	readonly stir: number;
	/** At the edge of the world. */
	readonly rim: Color;
};
export type Clouds = {
	/** From south to north. Each starts at a latitude in degrees, has a color, and is torn from 0 to 1. */
	readonly bands: readonly (readonly [from: number, color: Color, torn: number])[];
	/** Over how many degrees one goes over into the next. */
	readonly soft: number;
	/** How much they vary within. */
	readonly streaks: number;
	readonly storms: readonly Storm[];
};
/** An oval at a place in degrees. Its size is in radii of the giant, from the middle to the edge. */
export type Storm = { readonly latitude: number; readonly longitude: number; readonly wide: number; readonly high: number; readonly color: Color; readonly edge: Color };

const black: Color = [0, 0, 0];
const look = (kind: keyof typeof surface, base: number, second: number, detail: number, rest: Partial<Look> = {}): Look =>
	({ surface: surface[kind], base: color(base), second: color(second), detail: color(detail), air: black, rough: 0.5, bands: 0, glow: 0, seed: 0, ...rest });

/** Its colors are those of its clouds. */
const giant = (bands: number, rough: number, glow = 0) => look("gas", 0, 0, 0, { bands, rough, glow });

/** Planet classes by their names in the galaxy tables. */
export const planets: Record<string, Look> = {
	metal_rich: look("rock", 0x6f6258, 0xb08a68, 0x2f2a28, { rough: 0.75 }),
	high_metal_content: look("rock", 0x8a5b3e, 0xc48a5a, 0x3d2a22, { rough: 0.7 }),
	rocky: look("rock", 0x8d8379, 0xb6aa9b, 0x4b443e, { rough: 0.9 }),
	rocky_ice: look("ice", 0x9d978f, 0xd6dce0, 0x5f5a55, { rough: 0.7 }),
	icy: look("ice", 0xb9cfdc, 0xf1f8fb, 0x6d93ab, { rough: 0.45 }),
	earth_like: look("land", 0x0b3160, 0x47663a, 0xa08a5e, { air: color(0x5fa8ff), rough: 0.6 }),
	water_world: look("water", 0x0a4a80, 0x1d86b0, 0xeaf6ff, { air: color(0x66b6ff), rough: 0.4 }),
	ammonia_world: look("cloud", 0xa9763f, 0xd8b27a, 0x6b4326, { air: color(0xe0a868), rough: 0.6 }),
	water_giant: giant(9, 0.55), water_giant_with_life: giant(9, 0.5), gas_giant_with_water_life: giant(12, 0.65), gas_giant_with_ammonia_life: giant(15, 0.6),
	gas_giant_class_1: giant(12, 0.65), gas_giant_class_2: giant(9, 0.5), gas_giant_class_3: giant(8, 0.15), gas_giant_class_4: giant(8, 0.55), gas_giant_class_5: giant(8, 0.6, 1),
	helium_rich_gas_giant: giant(11, 0.55), helium_gas_giant: giant(6, 0.12),
};
const unknownPlanet = look("rock", 0x5d6166, 0x7b8086, 0x3c4044, { rough: 0.2 });

/** The light of a star by the first letters of its class, and how bright it is drawn. */
const stars: readonly [RegExp, number, number][] = [
	[/^(neutron_star|N)$/, 0xa8e4ff, 1.5], [/^(supermassive_)?black_hole$/, 0xff9a4a, 0], [/^D[A-Z]*$/, 0xcfe6ff, 1.35],
	[/^W/, 0x9cc0ff, 1.45], [/^AeBe$/, 0xc8dcff, 1.2], [/^TTS$/, 0xffb070, 1], [/^O/, 0x8fb4ff, 1.45], [/^B/, 0xa8c8ff, 1.35],
	[/^A/, 0xd4e4ff, 1.25], [/^F/, 0xfff4e0, 1.15], [/^G/, 0xffdf9c, 1.1], [/^K/, 0xffb469, 1.05], [/^MS?/, 0xff7a45, 1],
	[/^S/, 0xff7038, 1], [/^C/, 0xff5a30, 1], [/^L/, 0xd8452c, 0.8], [/^T/, 0xa8325a, 0.6], [/^Y/, 0x7a2c5c, 0.45],
];

/** Planet classes by the names that the journal and other sources use, in the order to try them. */
const planetNames: readonly [RegExp, string][] = [
	[/earth_?like/, "earth_like"], [/water_giant.*life/, "water_giant_with_life"], [/water_giant/, "water_giant"],
	[/giant.*water.*life/, "gas_giant_with_water_life"], [/giant.*ammonia.*life/, "gas_giant_with_ammonia_life"],
	[/water_world/, "water_world"], [/ammonia_world/, "ammonia_world"], [/high_metal/, "high_metal_content"], [/metal_rich/, "metal_rich"],
	[/rocky_ice/, "rocky_ice"], [/^rocky/, "rocky"], [/^icy/, "icy"], [/helium_rich/, "helium_rich_gas_giant"], [/helium/, "helium_gas_giant"],
	[/class_(?:iii|3)/, "gas_giant_class_3"], [/class_(?:ii|2)/, "gas_giant_class_2"], [/class_(?:iv|4)/, "gas_giant_class_4"],
	[/class_(?:v|5)/, "gas_giant_class_5"], [/gas_giant/, "gas_giant_class_1"],
];
/**
 * The name of a class in the galaxy tables. It also takes the names that sources use,
 * such as `Earth-like world` or `White Dwarf (DA)`.
 */
export function classKey(name: string | null | undefined): string {
	if (!name || name in planets) return name ?? "";
	const dwarf = /\((d[a-z]*)\)/i.exec(name);
	if (dwarf) return dwarf[1]!.toUpperCase();
	const key = name.toLowerCase().replace(/[^a-z0-9]+/g, "_").replace(/^_|_$/g, "");
	return planetNames.find(([pattern]) => pattern.test(key))?.[1] ?? (/[ -]/.test(name) ? key : name);
}

export function starLook(name: string | null | undefined): Look {
	const key = classKey(name);
	const [, tint, glow] = stars.find(([pattern]) => pattern.test(key)) ?? [undefined, 0xffd9a0, 1];
	const hole = /black_hole$/.test(key);
	return { ...look(hole ? "hole" : "star", hole ? 0x000000 : tint, tint, 0xffffff), air: color(tint), glow };
}

/** A number from 0 to 1 that is always the same for a body. */
export function seedOf(body: Pick<SystemBody, "body_id" | "name">) {
	let hash = 2_166_136_261 ^ body.body_id;
	for (const letter of body.name ?? "") hash = Math.imul(hash ^ letter.charCodeAt(0), 16_777_619);
	hash = Math.imul(hash ^ hash >>> 15, 0x2c1b3c6d);
	return ((hash ^ hash >>> 12) >>> 0) / 4_294_967_296;
}

const basalt = color(0x2a2523);
/** The address of Sol, whose planets everybody knows. */
const sol = "10477373803";

/** `address` is that of the system. */
export function lookOf(body: SystemBody, address?: string): Look {
	const seed = seedOf(body);
	if (body.kind === "star") return { ...starLook(body.class), seed };
	const name = classKey(body.class), found = planets[name] ?? unknownPlanet;
	if (found.surface === surface.gas) {
		const clouds = address === sol ? known[body.body_id] : undefined, look = { ...found, seed, clouds: clouds ?? cloudsOf(body, name, { ...found, seed }) };
		// The hottest ones shine on their own.
		const glow = found.glow && 0.15 + 0.5 * Math.min(1, Math.max(0, ((body.temperature_k ?? 1_800) - 1_400) / 1_600));
		const [[...mean]] = shorten(giantStrip(look), 1) as [[number, number, number, number]], base = mean.slice(0, 3) as unknown as Color;
		// The haze at its edge has its color.
		return { ...look, glow, base, second: base, air: glow ? blend(base, [1, 0.5, 0.31], 0.5) : base };
	}
	if (found.surface === surface.land || found.surface === surface.water) {
		const look = { ...found, seed, ...worldOf(body, seed, found.surface === surface.water) };
		// Under a lot of air nobody sees the sea.
		const cover = Math.min(1, Math.max(0, Math.log10(body.pressure_atm || 1) - 1)), sky = cover ? airOf(body, seed) : undefined;
		if (sky) return { ...look, sky: { ...sky, cover }, air: sky.rim };
		return { ...look, ...address === sol ? knownWorlds[body.body_id]?.(look.world) : undefined };
	}
	// Worlds of clouds have an air of their own.
	const bare = found.surface === surface.rock || found.surface === surface.ice;
	const air = bare ? airOf(body, seed) : undefined, sky = air && address === sol && knownAirs[body.body_id] || air;
	// The same class in a slightly different shade.
	const shade = 0.88 + 0.24 * seed;
	const warm = 1 + (seed * 7 % 1 - 0.5) * 0.14;
	const tint = ([red, green, blue]: Color): Color => [red * shade * warm, green * shade, blue * shade / warm];
	const fresh = bare ? freshOf(body) : undefined, field = fresh?.kind === "lava" ? lavaField(fresh.much) : 1, dark = fresh?.kind === "lava" ? 0.45 * field + 0.35 * fresh.much : 0;
	return {
		// Lava turns into dark rock.
		...found, base: blend(tint(found.base), basalt, dark), second: blend(tint(found.second), basalt, dark * 0.8), air: sky?.rim ?? found.air, sky, seed,
		fresh, heat: bare ? heatOf(body.temperature_k) : undefined, young: fresh && (fresh.kind === "vents" ? 0.4 : 0.9) * field * (0.4 + 0.6 * fresh.much),
		...bare && address === sol ? knownGrounds[body.body_id] : undefined,
	};
}

/** The color of a body that is only a speck, which is bright enough to be found. */
export function speckOf({ base, second, sky, fresh, heat, world, surface: kind }: Pick<Look, "base" | "second"> & Partial<Look>): Color {
	const cold = world ? blend(blend(base, second, kind === surface.land ? 0.55 : 0.1), color(0xe6f0f6), Math.min(1, Math.max(0, 1 - world.ice)) * 0.8) : blend(base, second, 0.55), molten = fresh?.kind === "lava" ? blend(cold, color(0xff6a24), 0.3 * lavaField(fresh.much) + 0.3 * fresh.much) : cold;
	// Air hides the ground, but glows as much where it is hot.
	const hidden = sky ? blend(molten, sky.haze, sky.cover) : molten;
	const mixed = (heat ? blend(hidden, heat.color.map(part => part ** 0.45) as unknown as Color, heat.much) : hidden).map(part => part * 1.15);
	const by = Math.max(1, 0.75 / Math.max(0.05, ...mixed));
	return mixed.map(part => part * by) as unknown as Color;
}

/** The light that a star gives to what orbits it. */
export const lightOf = (body: SystemBody): Color => {
	const { air } = starLook(body.class);
	// Eyes take any star that is near for white.
	return air.map(part => 0.62 + 0.38 * part) as unknown as Color;
};

const ringLooks: Record<string, [Color, Color]> = {
	icy: [color(0xb0bbc3), color(0xe6ecf0)],
	rocky: [color(0xa0968a), color(0xd3cabd)],
	metal_rich: [color(0xa8947a), color(0xdcc9aa)],
	metallic: [color(0x9da1a6), color(0xd2d5d9)],
};
export const ringColors = (name: string | null | undefined) =>
	ringLooks[(name ?? "").toLowerCase().replace(/[^a-z]+/g, "_").replace("metalic", "metallic")] ?? ringLooks.rocky!;

const firstBelt = 101;
export const hasSize = ({ inner_radius_km: inner, outer_radius_km: outer }: Pick<Ring, "inner_radius_km" | "outer_radius_km">) => !!inner && !!outer && outer > inner;
/** A belt with a name of its own, such as Sol's Asteroid Belt, has the ordinal of a ring. */
export const isRing = (ring: Ring) => hasSize(ring) && ring.ordinal < firstBelt && !/\bbelt$/i.test(ring.name ?? "");

export type RingLook = {
	readonly base: Color;
	readonly second: Color;
	/** From 0 for none to 1 for one that hides what is behind it. */
	readonly dense: number;
	readonly seed: number;
	/** In kilometers from the middle of the planet. */
	readonly from: number;
	readonly to: number;
	/** What it is made of, if somebody has seen it: from where to where, how dense, and in which color if not its own. Later ones go over the ones before. */
	readonly parts?: readonly (readonly [from: number, to: number, dense: number, color?: Color])[];
};

/** How much an ordinary ring hides of what is behind it, from 0 for nothing to 1 for all. */
export const ringSolidity = 0.62;
/** Kilograms on a square meter of a ring, from which it is as solid as any, and at which hardly anything is left. Half of all have about 9,000. */
const solid = 9_000, thinnest = 1e-4;
/** How much of a ring there is to see. Without a reported mass it is like most. */
export function ringShare({ mass_mt: mass, inner_radius_km: inner, outer_radius_km: outer }: Pick<Ring, "mass_mt" | "inner_radius_km" | "outer_radius_km">) {
	const area = Math.PI * ((outer ?? 0) ** 2 - (inner ?? 0) ** 2) * 1e6;
	if (!(mass! > 0) || !(area > 0)) return 1;
	return Math.min(1, Math.max(0.07, 0.07 + 0.93 * Math.log(mass! * 1e9 / area / thinnest) / Math.log(solid / thinnest)));
}

const saturn = [color(0x948a7a), color(0xdccfb8), color(0xc4b8a2)] as const;
const uranus = [color(0x4c5054), color(0x858a90)] as const;
/** The rings of the giants of Sol, within what is reported of them. */
const knownRings: Record<number, RingLook["parts"]> = {
	7: [[0, 1e6, 0.035], [92_000, 122_500, 0.05], [122_500, 129_000, 0.16], [181_000, 1e6, 0.02]],
	13: [[0, 1e6, 0.03], [74_500, 92_000, 0.24, saturn[0]], [92_000, 99_000, 0.72, saturn[1]], [99_000, 117_580, 0.93, saturn[1]], [117_580, 122_170, 0.1, saturn[0]], [122_170, 136_775, 0.56, saturn[2]], [133_410, 133_740, 0.03], [139_800, 140_300, 0.25, saturn[1]]],
	// Wider than they are, because lines of a few kilometers would be lost.
	22: [[0, 1e6, 0.025], [41_400, 51_700, 0.2, uranus[0]], ...[41_840, 42_570, 44_720, 45_660, 47_180, 48_300].map(km => [km - 170, km + 170, 0.6, uranus[1]] as const), [50_700, 51_500, 0.85, uranus[1]], [66_100, 69_900, 0.07], [86_000, 103_000, 0.05]],
	28: [[0, 1e6, 0.02], [40_900, 42_900, 0.06], [53_150, 53_350, 0.3], [53_200, 57_200, 0.05]],
};

/** All that a picture of a planet needs. */
export type Picture = { readonly look: Look; readonly rings?: readonly RingLook[]; readonly radius?: number | null };
const pictures = new WeakMap<SystemBody, Map<string | undefined, Picture>>();
/** `address` is that of its system. Worked out once for a record of a body, so that pages can ask whenever they draw. */
export function pictureOf(body: SystemBody, address?: string): Picture {
	let known = pictures.get(body);
	if (!known) pictures.set(body, known = new Map());
	let picture = known.get(address);
	if (!picture) {
		const look = lookOf(body, address);
		known.set(address, picture = { look, radius: body.radius_km, rings: (body.rings ?? []).filter(isRing).map((ring, number) => ringLookOf(ring, number, look, body, address)) });
	}
	return picture;
}

/** `number` is its place among the rings of the body, and `look` that of the body. */
export function ringLookOf(ring: Ring, number: number, look: Look, body: SystemBody, address?: string): RingLook {
	const [base, second] = ringColors(ring.class);
	return {
		base, second, dense: ringSolidity * ringShare(ring), seed: (look.seed * 13.7 + number * 0.37) % 1,
		from: ring.inner_radius_km ?? 0, to: ring.outer_radius_km ?? 0, parts: address === sol ? knownRings[body.body_id] : undefined,
	};
}

export const css = ([red, green, blue]: Color, by = 1) =>
	`rgb(${[red, green, blue].map(part => Math.round(255 * Math.min(1, part * by))).join(" ")})`;
