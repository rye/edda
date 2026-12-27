/** Lava, heat and fresh ice on the ground of a world, from its reported volcanism and temperature. */
import type { Color, Look } from "./looks";
import type { SystemBody } from "./system";
import { color } from "./giants";
import { blend } from "./profiles";

/** What comes out of the ground: lava in cracks, lava at single vents, ice that flows or ice that falls as frost. Or only the lines where ice broke. */
export type Fresh = { readonly kind: "lava" | "vents" | "flow" | "frost" | "scars"; readonly color: Color; /** From 0 to 1. */ readonly much: number };

const part = (from: number, to: number, at: number) => Math.min(1, Math.max(0, (at - from) / (to - from)));
/** How something glows that is this hot, by kelvin. */
const glows: readonly (readonly [number, Color])[] = [[800, [0.75, 0.03, 0.005]], [1_100, [0.95, 0.09, 0.01]], [1_500, [1, 0.2, 0.025]], [2_200, [1, 0.38, 0.09]], [3_500, [1, 0.74, 0.42]], [6_000, [1, 0.93, 0.84]]];

/** The light that ground gives off on its own. It is too dark to see below 800 kelvin or so. */
export function heatOf(kelvin: number | null | undefined): { color: Color; much: number } | undefined {
	if (!(kelvin! > 780)) return undefined;
	const above = glows.findIndex(([at]) => at > kelvin!), next = above < 0 ? glows.length - 1 : Math.max(1, above), [from, to] = [glows[next - 1]!, glows[next]!];
	return { color: blend(from[1], to[1], part(from[0], to[0], kelvin!)), much: part(780, 2_200, kelvin!) ** 2 };
}

const ices: readonly (readonly [RegExp, Color])[] = [[/ammonia/, color(0xf4ead0)], [/methane/, color(0xf0dcd2)], [/nitrogen/, color(0xf6e4e6)], [/water|carbon_?dioxide/, color(0xf4fbff)]];

/**
 * How much of a world is under lava, from 0 to 1, by how much volcanism is reported and how hot it is. Cold ground has a
 * few small cracks, and hot ground has whole fields. Without a reported temperature it counts as cold.
 */
export function lavaOf(level: "minor" | "plain" | "major", kelvin: number | null | undefined) {
	const [cold, hot] = ({ minor: [0.01, 0.35], plain: [0.08, 0.65], major: [0.16, 1] } as const)[level], warm = part(350, 720, kelvin ?? 0);
	return cold + (hot - cold) * warm * warm * (3 - 2 * warm);
}
/** From 0 for lava that is only in a few cracks to 1 for lava that makes the ground. */
export const lavaField = (much: number) => part(0.02, 0.35, much);

export function freshOf({ volcanism, temperature_k: kelvin }: SystemBody): Fresh | undefined {
	const name = volcanism?.toLowerCase().replace(/[^a-z]+/g, "_") ?? "";
	if (!/magma|geyser/.test(name)) return undefined;
	const level = /minor/.test(name) ? "minor" : /major/.test(name) ? "major" : "plain", much = { minor: 0.35, plain: 0.65, major: 1 }[level], magma = /magma/.test(name);
	if (/rocky|metallic|silicate/.test(name)) return { kind: magma ? "lava" : "vents", much: magma ? lavaOf(level, kelvin) : much, color: /metallic/.test(name) ? [1, 0.4, 0.1] : [1, 0.24, 0.035] };
	// Nobody knows what another kind would look like.
	const ice = ices.find(([pattern]) => pattern.test(name));
	return ice && { kind: magma ? "flow" : "frost", much, color: ice[1] };
}

/** Io and Europa after their pictures, by the numbers of their bodies in Sol. */
export const knownGrounds: Record<number, Partial<Look>> = {
	9: { base: color(0xab8748), second: color(0xd2c39a), detail: color(0x9a4f22), rough: 0.2, young: 1, fresh: { kind: "vents", much: 1, color: [1, 0.24, 0.035] } },
	10: { base: color(0xdcd3c0), second: color(0xf4f1e8), detail: color(0x8a5434), rough: 0.2, young: 1, fresh: { kind: "scars", much: 1, color: color(0x8a5434) } },
};
