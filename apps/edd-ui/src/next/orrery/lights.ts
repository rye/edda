/**
 * What shines on the night side of a world where people live. Ports and settlements are recorded, but not where on the
 * ground they are, so their places are made up. Nobody records how many people live on one body.
 */
import { onSurface } from "./facts";
import { classKey } from "./looks";
import type { SystemBody, SystemStation } from "./system";

/** Whether a world like Earth has lights if people live in its system. That is a guess, because only the system has a recorded population. */
export const guessedLights = false;

/** Where a town is, as a direction from the middle of the body, and how far it reaches, in radii of the body. */
export type Town = readonly [x: number, y: number, z: number, size: number];
export type Lights = {
	/** Of the recorded ports, the largest first. */
	readonly towns: readonly Town[];
	/** How much of the land that people can live on is lit, from 0 to 1. */
	readonly spread: number;
};
/** The shaders know this many towns. */
export const mostTowns = 8;

/** Much larger than they are, because a port of a few kilometers would be lost. */
const sizes: readonly (readonly [RegExp, number])[] = [[/_port$/, 0.085], [/outpost$/, 0.055], [/./, 0.032]];

/** A number from 0 to 1 that is always the same for a text. */
function chance(text: string) {
	let hash = 2_166_136_261;
	for (const letter of text) hash = Math.imul(hash ^ letter.charCodeAt(0), 16_777_619);
	hash = Math.imul(hash ^ hash >>> 15, 0x2c1b3c6d);
	hash = Math.imul(hash ^ hash >>> 12, 0x297a2d39);
	return ((hash ^ hash >>> 15) >>> 0) / 4_294_967_296;
}

/** `population` is that of the system. Undefined for a world without lights. */
export function lightsOf(body: SystemBody, stations: readonly SystemStation[], population?: number | null, guessed = guessedLights): Lights | undefined {
	if (body.kind === "star") return undefined;
	// Some ships are recorded as outposts on the ground, even on worlds where nobody can land.
	const ports = body.landable === true ? stations.filter(station => onSurface(station) && !/\bcarrier\b/i.test(station.name ?? "")) : [];
	const towns = ports.map(({ id, type }): Town => {
		// Hardly anybody builds near a pole.
		const height = 1.5 * chance(`${id} up`) - 0.75, turn = 2 * Math.PI * chance(id), flat = Math.sqrt(1 - height * height);
		return [flat * Math.cos(turn), flat * Math.sin(turn), height, sizes.find(([pattern]) => pattern.test(type ?? ""))![1] * (0.85 + 0.3 * chance(`${id} size`))];
	}).toSorted((one, other) => other[3] - one[3]).slice(0, mostTowns);
	// From some ten thousand people to thirty billion.
	const spread = guessed && classKey(body.class) === "earth_like" && population! > 0 ? 0.12 + 0.88 * Math.min(1, Math.max(0, (Math.log10(population!) - 4) / 6.5)) : 0;
	return towns.length || spread ? { towns, spread } : undefined;
}
