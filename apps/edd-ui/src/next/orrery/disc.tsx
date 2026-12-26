/** Small pictures of bodies for lists, and for the map of a browser that can't draw the others. */
import { Planet, Star, starColors, type PlanetKind, type StarClass } from "../ui/art";
import { compressedRadius } from "./layout";
import { classKey } from "./looks";
import type { Entry } from "./system";

/** The picture of each class. The others have the one of their own name. */
const kinds: Record<string, PlanetKind> = {
	metal_rich: "metal_rich_body", high_metal_content: "high_metal_content_world", rocky: "rocky_body", rocky_ice: "rocky_ice_world", icy: "icy_body",
	earth_like: "earthlike_world", water_world: "water_world", ammonia_world: "ammonia_world", water_giant: "water_giant", water_giant_with_life: "water_giant",
	gas_giant_with_water_life: "class_iii_gas_giant", gas_giant_with_ammonia_life: "gas_giant",
	gas_giant_class_1: "gas_giant", gas_giant_class_2: "class_ii_gas_giant", gas_giant_class_3: "class_iii_gas_giant",
	gas_giant_class_4: "class_iv_gas_giant", gas_giant_class_5: "class_v_gas_giant", helium_rich_gas_giant: "helium_rich_gas_giant", helium_gas_giant: "class_ii_gas_giant",
};
const starKind = (key: string): StarClass => key === "neutron_star" ? "N" : key === "TTS" || key.startsWith("S") || key.startsWith("C") ? "M" : key.startsWith("W") ? "O"
	: key[0]! in starColors ? key[0] as StarClass : "G";

/** A body at a place in a drawing. */
export function BodyArt({ entry, x = 0, y = 0, r, glow }: { entry: Entry; x?: number; y?: number; r: number; glow?: number }) {
	const key = classKey(entry.body.class);
	if (/black_hole$/.test(key)) return <circle cx={x} cy={y} r={r * 0.9} fill="#000" stroke="var(--accent-strong, #ffb95f)" strokeWidth={r * 0.14} />;
	if (entry.kind === "star") return <Star type={starKind(key || "G")} x={x} y={y} r={r} glow={glow} />;
	return <Planet kind={kinds[key] ?? "unknown"} x={x} y={y} r={r} ring={entry.rings.length > 0} />;
}

/** How large the picture of a body is, in units of the font size of the list. */
export const discSize = (entry: Entry) => entry.kind === "star" ? 1.5 + 0.35 * Math.min(2, compressedRadius(entry))
	: entry.moon ? 0.55 + 0.42 * compressedRadius(entry) : 0.7 + 0.72 * compressedRadius(entry);

export function Disc({ entry, size = discSize(entry) }: { entry: Entry; size?: number }) {
	const side = `${size.toFixed(2)}em`;
	return <svg className="orr-disc" data-ringed={entry.rings.length > 0 || undefined} style={{ width: side, height: side }} viewBox="-20 -20 40 40" aria-hidden="true"><BodyArt entry={entry} r={20} glow={1.9} /></svg>;
}
