import type { Entry } from "../../orrery/system";
import type { Parameter } from "./mix";

// Low and high pipe ranks, waveform, sustained intervals and gain.
export type Notes = [number, number][];
type Voice = [[number, number], ("silk" | "reed" | "hollow" | "bronze")?, Notes?, number?];
export const stars: Record<string, Voice> = {
	M: [[0.81, 0.16], "hollow", [[0, 0.7], [5, 1], [12, 0.7], [21, 0.56], [29, 0.28]], 0.036],
	K: [[0.79, 0.39], "reed", [[9, 0.87], [16, 1], [21, 0.78], [28, 0.55], [36, 0.25]], 0.032],
	G: [[0.85, 0.56], "silk", [[12, 0.71], [16, 1], [23, 0.56], [26, 0.72], [35, 0.38]], 0.035],
	F: [[1, 1]],
	A: [[0.68, 0.53], "silk", [[14, 0.65], [17, 1], [24, 0.7], [31, 0.7], [41, 0.51]], 0.033],
	B: [[0.59, 0.77], "reed", [[19, 0.67], [21, 0.8], [28, 0.88], [33, 0.71], [40, 0.52]], 0.03],
	O: [[0.72, 0.92], "bronze", [[-5, 0.61], [7, 0.66], [14, 0.74], [26, 0.81], [38, 0.69]], 0.032],
	DA: [[0.11, 0.18]],
	N: [[0.07, 0.1]],
	L: [[0.43, 0.12], "hollow", [[0, 1], [7, 0.8], [15, 0.62], [24, 0.48]], 0.034],
	T: [[0.36, 0.08], "silk", [[-5, 0.76], [7, 1], [17, 0.72], [26, 0.4]], 0.036],
	Y: [[0.3, 0.05], "hollow", [[0, 0.74], [12, 1], [15, 0.54], [31, 0.26]], 0.033],
	TTS: [[0.64, 0.52], "reed", [[5, 0.7], [14, 0.65], [19, 1], [29, 0.56]], 0.032],
};
type Preset = Partial<Record<Parameter, number>>;
const presets: Record<string, Preset> = {
	"Solar brass": { drone: 38, focus: 68, chords: 48, color: 33, pad: 14, bow: 5, rumble: 4, sub: 3, glass: 0, haze: 0, cloud: 23 },
	Stone: { drone: 42, focus: 44, chords: 27, color: 10, bow: 14, pad: 2, rumble: 56, sub: 13, glass: 0, haze: 0, cloud: 34, width: 39 },
	Frost: { drone: 34, focus: 56, chords: 37, color: 26, rumble: 31, bow: 8, pad: 9, glass: 14, sub: 10 },
	"Ice glass": { drone: 24, focus: 54, chords: 52, color: 39, glass: 20, pad: 11, sub: 4, rumble: 2, width: 74 },
	Alloy: { drone: 36, focus: 40, chords: 37, bow: 32, pad: 4, rumble: 29, sub: 9, glass: 6, cloud: 28 },
	"Iron mist": { drone: 38, focus: 51, chords: 39, bow: 23, pad: 7, rumble: 21, sub: 10, cloud: 33 },
	"Deep winds": { drone: 43, focus: 34, chords: 34, bow: 20, pad: 12, rumble: 23, sub: 16, width: 77, cloud: 44 },
	"Tidal reeds": { drone: 31, focus: 62, chords: 47, color: 30, pad: 22, bow: 9, glass: 7, rumble: 3, sub: 6, width: 69 },
};
// The organ stops brighten the underlying Parallax instruments too.
const fullStops: Preset = { focus: 53, chords: 79, color: 63, pad: 39, bow: 18, width: 95, cloud: 8 };
const glassBase: Preset = {
	drone: 21,
	focus: 49,
	chords: 26,
	color: 18,
	pad: 3,
	bow: 0,
	rumble: 2,
	sub: 2,
	glass: 0,
	haze: 0,
	cloud: 11,
	width: 62,
};
const glassOpen: Preset = { focus: 42, chords: 39, color: 30, pad: 8, width: 88, cloud: 4 };

export type Levels = Record<string, number>;
export const orbit: Levels = { core: 1, halo: 0.53 };
const stone = { stone: 1, depth: 0.68 };
const bodies: Record<string, [string, Levels]> = {
	rocky: ["Stone", stone],
	rocky_ice: ["Frost", { stone: 0.56, frost: 0.65 }],
	icy: ["Ice glass", { frost: 1, halo: 0.37 }],
	metal_rich: ["Alloy", { iron: 1, sun: 0.23 }],
	high_metal_content: ["Iron mist", { iron: 0.53 }],
	water_world: ["Tidal reeds", { green: 1, halo: 0.66 }],
	earth_like: ["Tidal reeds", { green: 1, halo: 0.66 }],
};
/** The voice of a star's class: all white dwarfs share one, and giants have that of their letter. */
export const starKey = (name: string) => /^D[A-Z]*$/.test(name) ? "DA" : name === "neutron_star" ? "N" : name.replace(/_(super)?giant$/, "");
const genera = ["bacterium", "frutexa", "tubus", "tussock"];
export function voice(entry: Entry) {
	const { body } = entry,
		cl = body.class ?? "";
	const key = starKey(cl);
	const star = entry.kind === "star" && Object.hasOwn(stars, key) ? stars[key] : undefined;
	const compact = !!star && (key === "DA" || key === "N");
	const levels: Levels = {};
	let preset: Preset = {};
	if (star) {
		preset = compact ? glassBase : presets["Solar brass"];
		levels.principal = star[0][0];
		levels.mixture = star[0][1];
		if (key !== "F") levels["class" + key] = 1;
		if (compact) {
			levels["rim" + key] = 1;
			levels.core = 0.14;
			levels.halo = 0.26;
		} else if (key === "F") {
			Object.assign(levels, { sun: 0.75, core: 0.72, halo: 0.65 });
		} else {
			Object.assign(levels, { sun: key === "O" ? 0.52 : 0.19, core: 0.48, halo: star[0][1] * 0.42 });
		}
	} else if (entry.kind === "planet") {
		const [name, parts] = cl.includes("giant") ? (["Deep winds", { depth: 1, iron: 0.19 }] as const) : (Object.hasOwn(bodies, cl) ? bodies[cl] : ["Stone", stone]);
		preset = presets[name];
		Object.assign(levels, { core: 0.38 }, parts);
		const size = Math.min(1, Math.max(0, Math.log10((body.radius_km || 2000) / 400) / 2.6));
		levels.halo = (levels.halo ?? 0) + 0.18 * (1 - size);
		if (entry.rings.length) levels.frost = 0.35;

		// Life-bearing classes and actual surface reports are separate evidence.
		const ammonia = cl === "gas_giant_with_ammonia_life";
		const water = cl === "gas_giant_with_water_life" || cl === "water_giant_with_life";
		const earth = cl === "earth_like";
		const signals = body.signals ?? [];
		const found = genera.map((g) => signals.some((s) => s.name === g && s.ring == null && s.count !== 0));
		const count =
			signals.find((s) => s.name === "biological" && s.ring == null)?.count ||
			found.filter(Boolean).length ||
			(ammonia || water || earth ? 3 : 0);
		if (count > 0) {
			const richness = 0.46 + 0.54 * Math.min(1, count / 6);
			levels.tall = ammonia ? 0.08 : richness;
			levels.low = ammonia ? 1 : 0.43;
			const colors = ammonia ? [0.91, 0.08, 0.44, 0.11] : earth ? [0.19, 0.91, 0.06, 0.52] : [0.56, 0.9, 0.8, 0.7];
			["root", "leaf", "stem", "bloom"].forEach((name, i) => {
				levels[name] = colors[i] * (found[i] ? 1 : richness);
			});
			if (parts === stone) {
				levels.stone *= 0.48;
				levels.depth *= 0.4;
				levels.halo += 0.32;
			}
		}
	} else Object.assign(levels, orbit);
	return { levels, preset, stops: star ? (compact ? glassOpen : fullStops) : {}, compact, stellar: !!star };
}
