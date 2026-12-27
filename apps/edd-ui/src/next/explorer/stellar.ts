// Illustrative tints and radius multipliers, not measured flux. Unknown
// classes (and non-luminous objects) keep the ordinary system marker.
import { words } from "../words";
import { validAddress } from "./url-state";

// The stars of BODY_CLASS in edd-galaxy-model/src/vocabulary/lists.rs; a test compares them.
export const starClasses = [
	"O", "B", "A", "F", "G", "K", "M", "L", "T", "Y",
	"B_supergiant", "A_supergiant", "F_supergiant", "G_supergiant", "K_giant", "M_giant", "M_supergiant",
	"TTS", "AeBe", "W", "WN", "WNC", "WC", "WO", "C", "CN", "CJ", "CH", "CHd", "CS", "MS", "S",
	"D", "DA", "DAB", "DAO", "DAZ", "DAV", "DB", "DBZ", "DBV", "DO", "DOV", "DQ", "DC", "DCV", "DX",
	"neutron_star", "black_hole", "supermassive_black_hole", "exotic",
] as const;

export const spectrum = {
	O: ["#86afff", 1.65], B: ["#a2c6ff", 1.45], A: ["#d2e2ff", 1.27],
	F: ["#fff9ef", 1.12], G: ["#ffe3a8", 1], K: ["#ffac70", 0.92], M: ["#ff7857", 0.8],
} as const;
const extra: Record<string, [string, number]> = {
	L: ["#e46649", 0.74], T: ["#ca6152", 0.7], Y: ["#af5352", 0.68],
	D: ["#c3eaff", 0.8], N: ["#93f5ff", 0.9], W: ["#93baff", 1.6], C: ["#ff6241", 1.15],
};

export interface StellarLight {
	label: string;
	starClass: string;
	pixel: number;
	radius: number;
	observed?: string;
}

/** The light of a star by its class in the typed galaxy tables, for example `K` or `M_giant`. */
export function stellarLight(name: string): StellarLight | undefined {
	const code = name === "neutron_star" ? "N" : name.replace(/_(?:super)?giant$/, "");
	const family = /^(DA[BOVZ]?|DB[VZ]?|DO[V]?|DQ|DCV?|DX)$/.test(code) ? "D"
		: /^(WN[C]?|WC|WO)$/.test(code) ? "W" : /^(CS|CN|CJ|CHd?)$/.test(code) ? "C" : code;
	const style = Object.hasOwn(spectrum, family) ? spectrum[family as keyof typeof spectrum]
		: Object.hasOwn(extra, family) ? extra[family] : undefined;
	if (!style) return;
	const [hex, radius] = style;
	const rgb = parseInt(hex.slice(1), 16);
	return { label: words(name), starClass: name, radius, pixel: (0xff000000 | (rgb & 255) << 16 | (rgb & 65280) | rgb >> 16) >>> 0 };
}

export function stellarResults(payload: unknown) {
	const lights = new Map<bigint, StellarLight>();
	const rows = (payload as { rows?: unknown } | null)?.rows;
	if (!Array.isArray(rows)) return lights;
	for (const row of rows) {
		if (typeof row?.address !== "string" || !validAddress(row.address) || typeof row.star_class !== "string") continue;
		const light = stellarLight(row.star_class);
		if (light) lights.set(BigInt(row.address), { ...light, observed: typeof row.updated_at === "string" ? row.updated_at : undefined });
	}
	return lights;
}
