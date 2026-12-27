/**
 * What a body looks like, from its reported class. The looks are made up: nobody
 * reports colors, clouds or craters, so they say what kind of body it is and no more.
 */
import type { SystemBody } from "./system";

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
	/** How many bands a gas giant has. */
	readonly bands: number;
	/** What it shines with on its own. */
	readonly glow: number;
	/** Makes two bodies of one class different. */
	readonly seed: number;
};

const color = (hex: number): Color => [(hex >> 16 & 255) / 255, (hex >> 8 & 255) / 255, (hex & 255) / 255];
const black: Color = [0, 0, 0];
const look = (kind: keyof typeof surface, base: number, second: number, detail: number, rest: Partial<Look> = {}): Look =>
	({ surface: surface[kind], base: color(base), second: color(second), detail: color(detail), air: black, rough: 0.5, bands: 0, glow: 0, seed: 0, ...rest });

/** Planet classes by their names in the galaxy tables. */
const planets: Record<string, Look> = {
	metal_rich: look("rock", 0x6f6258, 0xb08a68, 0x2f2a28, { rough: 0.75 }),
	high_metal_content: look("rock", 0x8a5b3e, 0xc48a5a, 0x3d2a22, { rough: 0.7 }),
	rocky: look("rock", 0x8d8379, 0xb6aa9b, 0x4b443e, { rough: 0.9 }),
	rocky_ice: look("ice", 0x9d978f, 0xd6dce0, 0x5f5a55, { rough: 0.7 }),
	icy: look("ice", 0xb9cfdc, 0xf1f8fb, 0x6d93ab, { rough: 0.45 }),
	earth_like: look("land", 0x0b3160, 0x47663a, 0xa08a5e, { air: color(0x5fa8ff), rough: 0.6 }),
	water_world: look("water", 0x0a4a80, 0x1d86b0, 0xeaf6ff, { air: color(0x66b6ff), rough: 0.4 }),
	ammonia_world: look("cloud", 0xa9763f, 0xd8b27a, 0x6b4326, { air: color(0xe0a868), rough: 0.6 }),
	water_giant: look("gas", 0x2f7f93, 0x8fd0d4, 0x1c5568, { air: color(0x7fd6e6), bands: 5, rough: 0.25 }),
	water_giant_with_life: look("gas", 0x2a8a86, 0xa2e0c2, 0x1c5a5e, { air: color(0x8ff0dc), bands: 6, rough: 0.35 }),
	gas_giant_with_water_life: look("gas", 0x4d86b8, 0xd4e6ee, 0x3d6a58, { air: color(0x9cc8f0), bands: 9, rough: 0.6 }),
	gas_giant_with_ammonia_life: look("gas", 0xc18a4c, 0xf0d9a8, 0x8a4a2a, { air: color(0xf0c890), bands: 11, rough: 0.7 }),
	gas_giant_class_1: look("gas", 0xc9a57a, 0xefe0c4, 0x9a6238, { air: color(0xf0d0a0), bands: 12, rough: 0.65 }),
	gas_giant_class_2: look("gas", 0xd8d2c0, 0xf8f6ee, 0x9fb0b8, { air: color(0xdfeaf0), bands: 9, rough: 0.5 }),
	gas_giant_class_3: look("gas", 0x2f5fa8, 0x6fa6dc, 0x1d3c74, { air: color(0x6fb0ff), bands: 6, rough: 0.2 }),
	gas_giant_class_4: look("gas", 0x4b4652, 0x7d7078, 0x24222c, { air: color(0x9a8aa8), bands: 8, rough: 0.55 }),
	gas_giant_class_5: look("gas", 0x5c4a44, 0xa88468, 0x2a2226, { air: color(0xff8050), bands: 8, rough: 0.6, glow: 0.35 }),
	helium_rich_gas_giant: look("gas", 0xb8b49a, 0xe6e2cc, 0x86806a, { air: color(0xe8e4c8), bands: 7, rough: 0.25 }),
	helium_gas_giant: look("gas", 0xc8cabe, 0xf0f0e4, 0x9a9c90, { air: color(0xf0f0e0), bands: 4, rough: 0.12 }),
};
const unknownPlanet = look("rock", 0x5d6166, 0x7b8086, 0x3c4044, { rough: 0.2 });

/** The light of a star by the first letters of its class, and how bright it is drawn. */
const stars: readonly [RegExp, number, number][] = [
	[/^(neutron_star|N)$/, 0xa8e4ff, 1.5], [/^(supermassive_)?black_hole$/, 0xff9a4a, 0], [/^D[A-Z]*$/, 0xcfe6ff, 1.35],
	[/^W/, 0x9cc0ff, 1.45], [/^AeBe$/, 0xc8dcff, 1.2], [/^TTS$/, 0xffb070, 1], [/^O/, 0x8fb4ff, 1.45], [/^B/, 0xa8c8ff, 1.35],
	[/^A/, 0xd4e4ff, 1.25], [/^F/, 0xfff4e0, 1.15], [/^G/, 0xffdf9c, 1.1], [/^K/, 0xffb469, 1.05], [/^MS?/, 0xff7a45, 1],
	[/^S/, 0xff7038, 1], [/^C/, 0xff5a30, 1], [/^L/, 0xd8452c, 0.8], [/^T/, 0xa8325a, 0.6], [/^Y/, 0x7a2c5c, 0.45],
];

/**
 * The name of a class in the galaxy tables. It also takes the names that sources use,
 * such as `Earth-like world` or `White Dwarf (DA)`.
 */
export function classKey(name: string | null | undefined): string {
	if (!name || !/[ -]/.test(name)) return name ?? "";
	const key = name.toLowerCase().replace(/[^a-z0-9]+/g, "_").replace(/_(world|body)$/, "").replace(/^_|_$/g, "");
	const dwarf = /\((d[a-z]*)\)/i.exec(name);
	if (dwarf) return dwarf[1]!.toUpperCase();
	const giant = /class_(i{1,3}|iv|v)_gas_giant/.exec(key);
	if (giant) return `gas_giant_class_${["i", "ii", "iii", "iv", "v"].indexOf(giant[1]!) + 1}`;
	return ({ earthlike: "earth_like", water: "water_world", ammonia: "ammonia_world" } as Record<string, string>)[key] ?? key;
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

export function lookOf(body: SystemBody): Look {
	const seed = seedOf(body);
	if (body.kind === "star") return { ...starLook(body.class), seed };
	const found = planets[classKey(body.class)] ?? unknownPlanet;
	const airless = !body.atmosphere || body.atmosphere === "none";
	// A reported atmosphere shows as a thin haze, whatever the ground is.
	const air = found.air !== black || airless ? found.air : color(0x9fb4c4).map(part => part * 0.6) as unknown as Color;
	// The same class in a slightly different shade.
	const shade = 0.88 + 0.24 * seed;
	const warm = 1 + (seed * 7 % 1 - 0.5) * 0.14;
	const tint = ([red, green, blue]: Color): Color => [red * shade * warm, green * shade, blue * shade / warm];
	return { ...found, base: tint(found.base), second: tint(found.second), air, seed };
}

/** The color of a body that is only a speck, which is bright enough to be found. */
export function speckOf({ base, second }: Pick<Look, "base" | "second">): Color {
	const mixed = base.map((part, index) => (part + (second[index]! - part) * 0.55) * 1.15);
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
	icy: [color(0xb8ccd8), color(0xeff6fa)],
	rocky: [color(0x8e7f6d), color(0xc9b79d)],
	metal_rich: [color(0x9c7a50), color(0xdcb27c)],
	metallic: [color(0x7f8790), color(0xc2c8cf)],
};
export const ringLook = (name: string | null | undefined) =>
	ringLooks[(name ?? "").toLowerCase().replace(/[^a-z]+/g, "_").replace("metalic", "metallic")] ?? ringLooks.rocky!;

export const css = ([red, green, blue]: Color, by = 1) =>
	`rgb(${[red, green, blue].map(part => Math.round(255 * Math.min(1, part * by))).join(" ")})`;
