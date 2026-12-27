/**
 * How much larger than they are bodies are drawn with "Larger bodies", where only the
 * distances are to scale. A planet at its real size would be far smaller than a pixel
 * beside its orbit, which is what "To scale" marks with a point.
 *
 * Only the size changes: the middle of a body stays on its real place. From afar, each
 * has a size on the screen that goes with its real one, as far as there is room: it
 * stays clear of the orbits next to its own and of what it orbits. As the camera comes
 * closer, the real size catches up, and from there on it is what is drawn. What would
 * still be inside a drawn body, such as a moon in its planet, waits until it is clear.
 */
import type { Viewport } from "../explorer/camera";
import { radiusKm, ringReach } from "./layout";
import { hasStar, inPair, kmPerAu, type SystemModel } from "./system";

const clamp = (value: number, low: number, high: number) => Math.min(high, Math.max(low, value));
const smooth = (from: number, to: number, value: number) => {
	const share = clamp((value - from) / (to - from), 0, 1);
	return share * share * (3 - 2 * share);
};

/** The radius in pixels that a body is drawn with if there is room. Larger ones are larger, but by much less than they are. */
export function wishedPixels(kind: "star" | "planet" | "moon", km: number) {
	if (kind === "star") return clamp(27 * (km / 695_700) ** 0.14, 22, 34);
	const size = clamp(22 * (km / 70_000) ** 0.4, 5.5, 24);
	return kind === "moon" ? size * 0.66 : size;
}
/** A star makes room for its innermost planet down to this many pixels. Planets that would need it smaller wait until the camera is closer. */
const leastStar = 5.5;
/** The part of the gap to the next orbit that a body may fill, and the same with its rings. */
const ofGap = 0.42, ofGapRinged = 0.85;
/** The parts of the gap between a star and its innermost planet that each of them may fill. */
const ofInnermost = { star: 0.42, planet: 0.28 };
/** The part of the least distance between two stars that each of them may fill, so that both of their orbits are in view. */
const ofPair = 0.2;

export type Sizes = {
	/** In pixels. 0 for what is not a body. */
	readonly wished: Float64Array;
	/** The most there is room for, in astronomical units. */
	readonly room: Float64Array;
	/** The nearest that a body comes to what it orbits. NaN if nobody knows its orbit. */
	readonly nearest: Float64Array;
	/** How far out it gets. */
	readonly farthest: Float64Array;
	/** How far the rings reach, in radii of the body. */
	readonly ringed: Float64Array;
	/** How far the rings of a star may reach, in astronomical units: a part of the way to the first planet outside of them. */
	readonly ringRoom: Float64Array;
	/** 1 for the one of a pair that stands for both from afar: the one with the main star, or else the larger one. */
	readonly leads: Uint8Array;
};
/** What goes around a star or, if it is one of a pair, around both of them. */
function aroundStar({ orrery: { nodes }, entries }: SystemModel, index: number) {
	const { parent, partner } = nodes[index]!;
	return { own: entries[index]!.children, both: partner >= 0 ? entries[parent]!.children.filter(child => child !== index && child !== partner) : [] };
}

export function sizesOf(model: SystemModel): Sizes {
	const { orrery: { nodes }, entries } = model;
	const count = nodes.length;
	const wished = Float64Array.from(entries, entry => entry.kind === "barycenter" ? 0 : wishedPixels(entry.kind === "star" ? "star" : entry.moon ? "moon" : "planet", radiusKm(entry)));
	const nearest = Float64Array.from(nodes, ({ parent, semiMajorAxis, eccentricity }) => parent >= 0 && semiMajorAxis > 0 ? semiMajorAxis * (1 - eccentricity) : NaN);
	const farthest = Float64Array.from(nodes, ({ parent, semiMajorAxis, eccentricity }) => parent >= 0 && semiMajorAxis > 0 ? semiMajorAxis * (1 + eccentricity) : NaN);
	const ringed = Float64Array.from(entries, ringReach);
	const radius = Float64Array.from(entries, radiusKm), leads = new Uint8Array(count);
	const mains = new Set<number>();
	for (let at = model.order[0] ?? -1; at >= 0; at = nodes[at]!.parent) mains.add(at);
	for (let index = count - 1; index >= 0; index--) for (const child of entries[index]!.kind === "barycenter" ? entries[index]!.children : []) radius[index] = Math.max(radius[index]!, radius[child]!);
	nodes.forEach(({ partner }, index) => {
		if (partner >= 0) leads[index] = +(mains.has(index) || !mains.has(partner) && (radius[index]! > radius[partner]! || radius[index] === radius[partner] && index < partner));
	});
	const room = new Float64Array(count).fill(Infinity);
	for (let index = 0; index < count; index++) {
		const { parent, partner, semiMajorAxis } = nodes[index]!;
		if (parent < 0) continue;
		// The larger one of a pair stands for both from afar, so it has the room of both.
		let most = partner >= 0 ? room[parent]! : Infinity;
		if (!Number.isNaN(nearest[index]!)) {
			for (const other of entries[parent]!.children) {
				if (other === index || other === partner || Number.isNaN(nearest[other]!)) continue;
				const between = Math.max(nearest[index]! - farthest[other]!, nearest[other]! - farthest[index]!);
				// Orbits that cross have no gap. How far apart they are on average has to do.
				const gap = between > 0 ? between : Math.abs(semiMajorAxis - nodes[other]!.semiMajorAxis);
				most = Math.min(most, gap * Math.min(ofGap, ofGapRinged / ringed[index]!));
			}
			if (partner < 0) most = Math.min(most, nearest[index]! * ofInnermost.planet);
		}
		room[index] = most;
	}
	const ringRoom = new Float64Array(count).fill(Infinity);
	for (const { index, kind, rings } of entries) {
		if (kind !== "star" || !rings.length) continue;
		const { own, both } = aroundStar(model, index), reach = radiusKm(entries[index]!) / kmPerAu * ringed[index]!;
		const away = [...own.map(child => nearest[child]!), ...both.map(child => nearest[child]! - farthest[index]!)].filter(away => away > reach);
		ringRoom[index] = Math.max(reach, Math.min(...away) * ofInnermost.star);
	}
	return { wished, room, nearest, farthest, ringed, ringRoom, leads };
}

/** Drawings are smaller where there is less space for them. */
export const pixelScale = ({ width, height }: Viewport) => clamp(Math.min(width / 900, height / 620), 0.78, 1.15);

/**
 * How much of its size a body is drawn with. The full sizes still choose the first view,
 * but a moon waits less long to be clear of its planet, because that is drawn smaller.
 * Small windows keep a bit more, because there the full sizes are smaller already.
 */
export function drawnPart(kind: "star" | "planet", { width }: Viewport) {
	const small = clamp((1200 - width) / 500, 0, 1);
	return kind === "star" ? 0.72 + 0.08 * small : 0.6 + 0.18 * small;
}

/**
 * How far bodies have grown on the way in: all of it from `full` on, where the whole
 * system is in view. Until then they grow more slowly than the orbits open, so that
 * they start close to points. A star starts larger, being what somebody flies to.
 */
export const grownAt = (kind: "star" | "planet", distance: number, full: number) =>
	distance > full ? (full / distance) ** (kind === "star" ? 0.2 : 0.6) : 1;

/**
 * The enlarged size of a body in astronomical units, where `scale` is the pixels of
 * one in the middle of the view, and `most` the pixels that it may have.
 */
export function enlarged(model: SystemModel, { wished, room, nearest, farthest }: Sizes, index: number, scale: number, by = 1, most = Infinity): number {
	const wish = Math.min(wished[index]! * by, most);
	if (!wish) return 0;
	const entry = model.entries[index]!;
	let pixels = Math.min(wish, room[index]! * scale);
	if (entry.kind === "star") {
		pixels = wish;
		const { own, both } = aroundStar(model, index);
		const least = Math.min(leastStar * by, wish);
		// One that has no room anyway takes none from the star, which gives way over a good part of the zoom.
		const leave = (away: number, part: number) => {
			if (away > 0) pixels = Math.min(pixels, wish * (clamp(away * part, least, wish) / wish) ** smooth(Math.log(0.5 * least), Math.log(2 * least), Math.log(away)));
		};
		for (const child of own) leave(nearest[child]! * scale, ofInnermost.star);
		for (const child of both) leave((nearest[child]! - farthest[index]!) * scale, ofInnermost.star);
		const { partner } = model.orrery.nodes[index]!;
		if (partner >= 0) leave((nearest[index]! + nearest[partner]!) * scale, ofPair);
	}
	return pixels / scale;
}

/** The widest enlarged rings of a star, in drawn radii of it. */
const widestRings = 3;
/**
 * What part of the size of an enlarged star its rings go with. They are no wider than
 * there is room for the planets outside of them, and never narrower than they are.
 */
export function starRings({ ringed, ringRoom }: Sizes, index: number, drawn: number, real: number) {
	const reach = Math.min(ringRoom[index]!, Math.max(drawn * widestRings, real * ringed[index]!));
	return Math.min(1, reach / ringed[index]! / drawn);
}

/** The drawn size from the real and the enlarged one: soon the real one once that is larger. */
export const drawnSize = (real: number, large: number) => (real ** 4 + large ** 4) ** 0.25;

/** How clear something is of what it goes around, from 0 while it is inside that: all in the same unit. */
export const clearOf = (away: number, sizes: number) => sizes > 0 ? smooth(0.9, 1.3, away / sizes) : 1;
/** Orbits fade in, but a body is there or not: half of one looks like a mistake. */
export const whole = (share: number) => smooth(0.46, 0.54, share);

export type Frame = {
	/** The body in the middle. */
	readonly focus: number;
	/** Orbits that reach farther than this from it are not in the frame. */
	readonly limit: number;
};

/** How many pixels are between the two stars of a first view at least, where they come closest. */
const leastApart = 17;
/**
 * What to look at first: usually everything, but if one far orbit would make all others
 * tiny, only most of them. If the main star is one of a pair, that is always the pair, with
 * as much of what orbits both as leaves the two apart. `pixels` is how much of the screen
 * there is around the middle.
 */
export function firstFrame(model: SystemModel, sizes: Sizes, within: number, pixels: number, by = 1): Frame {
	const { orrery: { nodes }, entries } = model;
	const { leads } = sizes;
	const deep = entries[within]!.kind === "planet";
	// Two planets around each other are no first view of a system, however little room there is.
	const pairs: number[] = [];
	for (let at = deep ? -1 : model.order[0] ?? -1; at >= 0; at = nodes[at]!.parent) if (entries[at]!.pair?.every(one => sizes.nearest[one]! > 0)) pairs.push(at);
	const middles = deep ? [within] : pairs.length ? pairs : entries.filter(({ index, kind, children }) => kind !== "planet" && children.length && hasStar(model, index)).map(({ index }) => index);
	let best: Frame = { focus: within, limit: Infinity }, most = -Infinity;
	for (const focus of middles.length ? middles : [within]) {
		const reach = new Float64Array(nodes.length).fill(NaN);
		const members: number[] = [];
		reach[focus] = 0;
		for (let index = 0; index < nodes.length; index++) {
			const { parent } = nodes[index]!;
			if (index === focus || parent < 0 || Number.isNaN(reach[parent]!) || Number.isNaN(sizes.nearest[index]!) || entries[index]!.moon && !deep) continue;
			reach[index] = reach[parent]! + sizes.farthest[index]!;
			if (entries[index]!.kind !== "barycenter") members.push(index);
		}
		const { pair } = entries[focus]!;
		const least = pair && pairs.length ? Math.max(...pair.map(one => sizes.farthest[one]!)) : 0;
		for (const limit of new Set([...least ? [least] : [], ...members.map(index => reach[index]!)])) {
			const scale = pixels / limit;
			const inside = members.filter(index => reach[index]! <= limit);
			if (least ? limit < least || limit > least && pair!.reduce((sum, one) => sum + sizes.nearest[one]!, 0) * scale < leastApart : inside.length < members.length * 0.6) continue;
			let worth = entries[focus]!.kind === "star" ? 1 : 0;
			for (const index of members) {
				const { parent, partner, semiMajorAxis } = nodes[index]!;
				// What orbits one of a pair is no reason to leave out what orbits both.
				if (least && entries[index]!.kind !== "star" && inPair(model, focus, index)) continue;
				if (reach[index]! > limit) worth -= 0.12;
				else if (leads[index] && parent === focus) worth++;
				else {
					const center = leads[index] ? parent : index;
					const away = (partner >= 0 && center === index ? semiMajorAxis + nodes[partner]!.semiMajorAxis : sizes.nearest[center]!) * scale;
					const drawn = entries[nodes[center]!.parent]!.kind === "planet" ? sizes.wished[nodes[center]!.parent]! * 0.6 : leastStar;
					// What matters is whether one can tell what it is.
					worth += away < 2 * drawn * by ? -0.75 : smooth(2.5, 8, Math.min(sizes.wished[index]!, sizes.room[index]! * scale / by));
				}
			}
			// The same from farther away is better.
			if (worth > most + 1e-9 || worth > most - 0.1 && limit > best.limit) [best, most] = [{ focus, limit }, Math.max(most, worth)];
		}
	}
	return best;
}
