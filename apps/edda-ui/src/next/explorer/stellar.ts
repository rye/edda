// Illustrative tints and radius multipliers, not measured flux. Unknown
// classes (and non-luminous objects) keep the ordinary system marker.
import { validAddress } from "./url-state";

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
	pixel: number;
	radius: number;
	observed?: string;
}

export function stellarLight(label: string): StellarLight | undefined {
	const code = /^([A-Za-z]+)(?:\d(?:\.\d+)?)?(?:\s+[IV]+[ab]?)?$/.exec(label)?.[1];
	if (!code) return;
	const family = /^(DA[BOVZ]?|DB[VZ]?|DO[V]?|DQ|DCV?|DX)$/.test(code) ? "D"
		: /^(WN[C]?|WC|WO)$/.test(code) ? "W" : /^(CS|CN|CJ|CHd?)$/.test(code) ? "C" : code;
	const style = Object.hasOwn(spectrum, family) ? spectrum[family as keyof typeof spectrum]
		: Object.hasOwn(extra, family) ? extra[family] : undefined;
	if (!style) return;
	const [hex, radius] = style;
	const rgb = parseInt(hex.slice(1), 16);
	return { label, radius, pixel: (0xff000000 | (rgb & 255) << 16 | (rgb & 65280) | rgb >> 16) >>> 0 };
}

export function stellarResults(payload: unknown) {
	const lights = new Map<bigint, StellarLight>();
	const rows = (payload as { results?: unknown } | null)?.results;
	if (!Array.isArray(rows)) return lights;
	for (const row of rows) {
		if (typeof row?.system_address !== "string" || !validAddress(row.system_address) || typeof row.main_star_class !== "string") continue;
		const light = stellarLight(row.main_star_class);
		if (light) lights.set(BigInt(row.system_address), { ...light, observed: typeof row.observed_at === "string" ? row.observed_at : undefined });
	}
	return lights;
}
