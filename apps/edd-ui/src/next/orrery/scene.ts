/**
 * Everything about one picture of a system that doesn't need a graphics card: where
 * its bodies are on the screen, how large, and which of them to show.
 */
import type { Viewport } from "../explorer/camera";
import { add, cross, dot, fitDistance, length, lens, minus, none, projectTo, times, type Lens, type OrreryCamera, type Triple } from "./camera";
import { blankLayout, compressedLayout, mixLayouts, trueLayout, type Layout } from "./layout";
import { eccentricAnomaly, offsetAt } from "./orbits";
import { clearOf, drawnPart, drawnSize, enlarged, firstFrame, grownAt, pixelScale, sizesOf, starRings, whole, type Frame, type Sizes } from "./sizes";
import { sharesOf, tooFast, type Shares } from "./settings";
import { hasStar, hostOf, kmPerAu, type SystemModel } from "./system";

/** Pixels that a body has at least, however far away it is. */
const leastRadius = { star: 5, planet: 2.6, moon: 1.7 };
/** The radius in pixels of the point that marks a body at true scale as long as its real disc is smaller. */
export const markerRadius = { star: 3, planet: 2.5, moon: 1.8 } as const;
/** The size of an orbit on the screen, in pixels, at which it and its body appear, and at which they are all there. Points need less room. */
const orbitAppears = { larger: [7, 22], exact: [5, 12] } as const;

const smooth = (from: number, to: number, value: number) => {
	const share = Math.min(1, Math.max(0, (value - from) / (to - from)));
	return share * share * (3 - 2 * share);
};

export type Shown = {
	/** From the middle of the view, in units of the scene. NaN if the place is unknown. */
	readonly place: Float64Array;
	/** Across the screen, down it, and the distance along the view. */
	readonly screen: Float64Array;
	/** How large the body is drawn, in units of the scene: never less than a few pixels. */
	readonly size: Float64Array;
	/** The radius that its rings go with. A point that marks a body is larger than that. */
	readonly disc: Float64Array;
	/** The same in pixels. */
	readonly pixels: Float64Array;
	/** From 0 for a moon that is too close to its planet to tell apart, to 1. */
	readonly visible: Float64Array;
	/** From 0 for a body and orbit inside of what is drawn of the body it goes around, to 1. */
	readonly clear: Float64Array;
};

/** Where the flat map has the bodies: across the screen, down it, and their radius in pixels, or NaN if it has none. */
export type Spots = {
	readonly at: Float64Array;
	/** The star that lights each body, or -1. */
	readonly star: Int32Array;
	/** Whether the lines of the stars run down the screen. */
	readonly down: boolean;
};
/** How much longer the lens of the flat map is, so that nothing at its edges is seen from the side. */
const mapLens = 24;

/** What a body on the screen stands for besides itself: whatever is too close to it to show, in the order of the entries. */
export function hiddenAt({ entries, orrery: { nodes } }: SystemModel, visible: ArrayLike<number>, index: number): number[] {
	const { parent, partner } = nodes[index]!;
	const shows = (at: number): boolean => entries[at]!.kind === "barycenter" ? entries[at]!.children.some(shows) : visible[at]! >= 0.9;
	// Of a pair that shows, one stands for the other.
	const inside = (at: number): number[] => entries[at]!.kind !== "barycenter" ? [at] : shows(at) ? [] : entries[at]!.children.flatMap(inside);
	const near = [...entries[index]!.children];
	if (partner >= 0 && !shows(partner)) {
		near.push(partner, ...entries[parent]!.children);
		if (entries[index]!.kind === "star") near.push(...entries[partner]!.children);
	}
	return [...new Set(near.flatMap(inside))].filter(at => at !== index && !shows(at) && nodes[at]!.place !== "unknown").sort((a, b) => a - b);
}

export class Scene {
	readonly count: number;
	readonly real: Layout;
	readonly compressed: Layout;
	layout: Layout;
	readonly shown: Shown;
	/** The axis of each body, which its rings are around. */
	readonly poles: readonly Triple[];
	/** The places of the stars. */
	readonly stars: readonly number[];
	private readonly mixed: Layout;
	private readonly places: Float64Array;
	private readonly sizes: Sizes;
	private shares: Shares = sharesOf("true");
	/** How many simulated seconds pass in a second, and whether somebody asked for less motion. */
	private pace = { rate: 0, still: false };
	/** 1 for a pair whose two circle each other too fast to follow. One point on their barycenter stands for both. */
	private readonly merged: Uint8Array;
	/** 1 for the two of such a pair, and for all that orbits one of them. */
	private readonly inside: Uint8Array;
	/** 1 for whatever else moves too fast to follow. Its orbit still shows. */
	private readonly quick: Uint8Array;
	/** 1 for what doesn't show in this picture because it moves too fast, or because something that it orbits does. */
	readonly away: Uint8Array;
	/** Whether a planet or moon is among them that one could see if it moved more slowly. */
	leavesOut = false;

	constructor(readonly model: SystemModel) {
		const { nodes } = model.orrery;
		this.count = nodes.length;
		this.real = trueLayout(model);
		this.compressed = compressedLayout(model, this.real);
		this.layout = this.real;
		this.sizes = sizesOf(model);
		this.mixed = blankLayout(this.count);
		this.places = new Float64Array(this.count * 3);
		this.shown = {
			place: new Float64Array(this.count * 3), screen: new Float64Array(this.count * 3),
			size: new Float64Array(this.count), disc: new Float64Array(this.count), pixels: new Float64Array(this.count), visible: new Float64Array(this.count), clear: new Float64Array(this.count),
		};
		[this.merged, this.inside, this.quick, this.away] = [new Uint8Array(this.count), new Uint8Array(this.count), new Uint8Array(this.count), new Uint8Array(this.count)];
		this.stars = model.entries.filter(({ kind }) => kind === "star").map(({ index }) => index);
		this.poles = nodes.map(({ axes, body, orbit }) => {
			if (orbit === "unknown") return [0, 0, 1];
			const along: Triple = [axes[0]!, axes[1]!, axes[2]!], across: Triple = [axes[3]!, axes[4]!, axes[5]!];
			const normal = cross(along, across);
			const tilt = (body.axial_tilt_deg ?? 0) * Math.PI / 180;
			const pole = add(times(normal, Math.cos(tilt) / length(normal)), times(across, Math.sin(tilt) / length(across)));
			return pole;
		});
	}

	/** How far the system reaches in this layout. */
	get extent() {
		return Math.max(this.reach(Math.max(0, this.model.orrery.root)), 1e-9);
	}

	reach(index: number) {
		return this.layout.extent[index] ?? 0;
	}

	/** Chooses the scale, or something on the way between two of them. */
	rescale(shares: Shares) {
		this.layout = mixLayouts(this.real, this.compressed, shares.compressed, this.mixed);
		this.shares = shares;
	}

	/** How much of what is drawn is true to scale. */
	private get exact() {
		return Math.max(0, 1 - this.shares.larger - this.shares.compressed);
	}

	/** Says how fast the time passes: 0 while it stands still. It takes effect with the next `move`. */
	setPace(rate: number, still = false) {
		if (rate === this.pace.rate && still === this.pace.still) return;
		this.pace = { rate, still };
		const { entries, orrery: { nodes } } = this.model;
		const { merged, inside, quick } = this;
		for (let index = 0; index < this.count; index++) {
			const { parent, period } = nodes[index]!, { pair } = entries[index]!;
			const member = parent >= 0 && !!entries[parent]!.pair?.includes(index);
			inside[index] = +(parent >= 0 && (inside[parent]! > 0 || merged[parent]! > 0 && member));
			merged[index] = +(!!pair && (inside[index]! > 0 || pair.some(one => tooFast(nodes[one]!.period, rate, still))));
			quick[index] = +(!member && tooFast(period, rate, still, hasStar(this.model, index) ? "star" : "other"));
		}
	}

	/** The one of a pair that stands for both. */
	private leader(pair: readonly [number, number]) {
		return pair.find(one => this.sizes.leads[one]) ?? pair[0];
	}

	/** Works out what doesn't show because it moves too fast. What the camera goes along with stands still in the view, so that stays. */
	private leaveOut(focus: number) {
		const { entries, orrery: { nodes } } = this.model;
		const { merged, inside, quick, away } = this;
		const kept = new Set<number>();
		for (let at = focus; at >= 0; at = nodes[at]!.parent) kept.add(at);
		for (let index = 0; index < this.count; index++) {
			const { parent } = nodes[index]!, pair = parent < 0 ? undefined : entries[parent]!.pair;
			away[index] = +(parent >= 0 && (away[parent]! > 0 || quick[index]! > 0 && !kept.has(index)
				|| inside[index]! > 0 && !(merged[parent]! > 0 && !!pair?.includes(index) && this.leader(pair) === index)));
		}
	}

	/** Whether a body is one of two that are drawn as one point on their barycenter. */
	private isMerged(index: number) {
		const { parent } = this.model.orrery.nodes[index]!;
		return parent >= 0 && this.merged[parent]! > 0 && !!this.model.entries[parent]!.pair?.includes(index);
	}

	/** Works out where all bodies are at a time. */
	move(time: number) {
		const { nodes } = this.model.orrery;
		const { places, layout } = this;
		for (let index = 0; index < nodes.length; index++) {
			const node = nodes[index]!;
			const at = index * 3;
			if (node.place === "unknown") places[at] = places[at + 1] = places[at + 2] = NaN;
			else if (node.parent < 0) places[at] = places[at + 1] = places[at + 2] = 0;
			else {
				const parent = node.parent * 3;
				if (this.isMerged(index)) {
					for (let axis = 0; axis < 3; axis++) places[at + axis] = places[parent + axis]!;
					continue;
				}
				offsetAt(node, time, places, at);
				const by = layout.orbit[index]!;
				for (let axis = 0; axis < 3; axis++) places[at + axis] = places[at + axis]! * by + places[parent + axis]!;
			}
		}
	}

	/** The place of a body from the middle of the system, or undefined if nobody knows it. */
	placeOf(index: number): Triple | undefined {
		const at = index * 3;
		const { places } = this;
		return Number.isFinite(places[at]) ? [places[at]!, places[at + 1]!, places[at + 2]!] : undefined;
	}

	/** The nearest body on the way to the root that has a place: itself, usually. */
	anchorOf(index: number): number {
		let at = index;
		while (at > 0 && !this.placeOf(at)) at = this.model.orrery.nodes[at]!.parent;
		return Math.max(0, at);
	}

	/** The middle of the view of a camera, from the middle of the system. */
	middle({ focus, offset }: OrreryCamera): Triple {
		return add(this.placeOf(focus) ?? none, offset);
	}

	/**
	 * Puts the bodies in front of a camera. Their places are relative to the middle of the
	 * view, so nothing loses digits. `grown` is the part of their least size that stars
	 * have, which are dots among others on the galaxy map, `most` the pixels that an enlarged one has,
	 * and `full` the distance from which enlarged bodies have all of their size.
	 */
	view(camera: OrreryCamera, viewport: Viewport, center?: { x: number; y: number }, grown = 1, most = Infinity, full = Infinity): Lens {
		const view = lens(camera, viewport, center);
		const middle = this.middle(camera);
		const { nodes } = this.model.orrery;
		const { places, layout, sizes, shares: { larger }, shown: { place, screen, size, disc, pixels, visible, clear } } = this;
		const { exact } = this;
		const scale = view.focal / view.distance, by = pixelScale(viewport);
		this.leaveOut(camera.focus);
		for (let index = 0; index < this.count; index++) {
			const at = index * 3;
			const entry = this.model.entries[index]!;
			for (let axis = 0; axis < 3; axis++) place[at + axis] = places[at + axis]! - middle[axis]!;
			const seen = projectTo(view, place[at]!, place[at + 1]!, place[at + 2]!, screen, at);
			const depth = screen[at + 2]!;
			const known = Number.isFinite(depth) && entry.kind !== "barycenter";
			const kind = entry.kind === "star" ? "star" : "planet";
			const part = drawnPart(kind, viewport), wish = by * grownAt(kind, view.distance, full);
			// A star next to a close planet is small already, so only the size that it wants gets smaller, and not its room.
			const large = larger * (!larger ? 0 : kind === "star" ? enlarged(this.model, sizes, index, scale, wish * part, most) : enlarged(this.model, sizes, index, scale, wish) * part);
			// What is in front would be enlarged twice, by this and by being near.
			const near = depth > 0 && depth < view.distance ? Math.sqrt(Math.max(0.2, depth / view.distance)) : 1;
			const drawn = drawnSize(layout.radius[index]!, large * near);
			const sort = entry.kind === "star" ? "star" : entry.moon ? "moon" : "planet", dot = sort === "star" ? grown : 1;
			const pixel = depth / view.focal, real = layout.radius[index]!;
			// At true scale it is the real disc or, while that is too small to see, a point.
			const mixed = (free: number, just: number) => exact >= 1 ? just : exact <= 0 ? free : free ** (1 - exact) * just ** exact;
			const free = drawnSize(drawn / pixel, leastRadius[sort] * dot);
			pixels[index] = known && seen ? mixed(free, Math.max(real / pixel, markerRadius[sort] * dot)) : 0;
			size[index] = seen ? pixels[index]! * pixel : 0;
			const tight = sizes.ringRoom[index]! < Infinity ? starRings(sizes, index, free * pixel, real) ** larger : 1;
			disc[index] = known && seen ? mixed(free * pixel * tight, real) : 0;
		}
		this.leavesOut = false;
		for (let index = 0; index < this.count; index++) {
			const { parent } = nodes[index]!;
			clear[index] = this.clears(index);
			// What orbits something hidden is hidden too. A barycenter has nothing to hide.
			visible[index] = Math.min(whole(Math.min(this.appears(index, view), clear[index]!)), parent < 0 ? 1 : visible[parent]!);
			const { kind } = this.model.entries[index]!;
			if (this.away[index] && visible[index]! >= 0.9 && kind !== "star" && kind !== "barycenter") this.leavesOut = true;
		}
		for (let index = 0; index < this.count; index++) if (this.away[index]) visible[index] = 0;
		return view;
	}

	/**
	 * Moves what `view` put on the screen toward the places on the flat map. The new
	 * lens shows everything where it now is, for the same direction of view.
	 */
	flatten(view: Lens, { at: spots }: Spots, share: number, longest = mapLens): Lens {
		const by = longest ** share;
		const flat = { ...view, distance: view.distance * by, focal: view.focal * by };
		const { place, screen, size, disc, pixels, visible } = this.shown;
		for (let index = 0; index < this.count; index++) {
			const at = index * 3;
			const [x, y, radius] = [spots[at]!, spots[at + 1]!, spots[at + 2]!];
			const placed = pixels[index]! > 0;
			let part = placed ? disc[index]! / size[index]! : 1;
			if (!(radius > 0)) {
				visible[index] = visible[index]! * (1 - share);
				if (!placed) continue;
			} else if (placed) {
				screen[at] = screen[at]! + (x - screen[at]!) * share;
				screen[at + 1] = screen[at + 1]! + (y - screen[at + 1]!) * share;
				part **= 1 - share;
				pixels[index] = pixels[index]! ** (1 - share) * radius ** share;
				visible[index] = visible[index]! + (1 - visible[index]!) * share;
			} else {
				// Nobody knows where it is, but the map has a place for it.
				[screen[at], screen[at + 1], screen[at + 2]] = [x, y, view.distance];
				pixels[index] = radius;
				visible[index] = share;
			}
			const depth = flat.distance + (screen[at + 2]! - view.distance) * (1 - share);
			const [across, high] = [(screen[at]! - flat.cx) * depth / flat.focal, (flat.cy - screen[at + 1]!) * depth / flat.focal];
			for (let axis = 0; axis < 3; axis++) place[at + axis] = flat.right[axis]! * across + flat.up[axis]! * high + flat.forward[axis]! * (depth - flat.distance);
			screen[at + 2] = depth;
			size[index] = pixels[index]! * depth / flat.focal;
			disc[index] = size[index]! * part;
		}
		return flat;
	}

	/** Whether two stars show as two, with their barycenter in between. */
	resolved(index: number): boolean {
		const { pair } = this.model.entries[index]!;
		if (!pair) return false;
		const shows = (at: number): boolean => this.model.entries[at]!.kind === "barycenter" ? this.model.entries[at]!.children.some(shows) : this.shown.visible[at]! >= 0.9;
		return pair.every(shows);
	}

	/** What a star on the screen is: itself, or the pair that it stands for as long as the other one can't be told apart from it. */
	meant(index: number): number {
		const { entries, orrery: { nodes } } = this.model;
		let at = index;
		for (;;) {
			const { parent } = nodes[at]!;
			const pair = parent < 0 ? undefined : entries[parent]!.pair;
			if (!pair?.includes(at) || !pair.every(one => this.placeOf(one)) || this.resolved(parent)) return at;
			at = parent;
		}
	}

	/** Tells `add` about all orbits and belts that show, as short lines on the screen. */
	trace(view: Lens, add: (x0: number, y0: number, x1: number, y1: number) => void) {
		const { entries, orrery: { nodes } } = this.model;
		const { place, screen } = this.shown;
		const steps = 72;
		const point = [0, 0, 0];
		const ellipse = (center: number, one: ArrayLike<number>, two: ArrayLike<number>, from: number, by: number, shift: number) => {
			const at = center * 3;
			let [x, y, before] = [0, 0, false];
			for (let step = 0; step <= steps; step++) {
				const [along, across] = [(Math.cos(step / steps * 2 * Math.PI) - shift) * by, Math.sin(step / steps * 2 * Math.PI) * by];
				const seen = projectTo(view, place[at]! + one[0]! * along + two[from]! * across, place[at + 1]! + one[1]! * along + two[from + 1]! * across, place[at + 2]! + one[2]! * along + two[from + 2]! * across, point);
				if (seen && before) add(x, y, point[0]!, point[1]!);
				[x, y, before] = [point[0]!, point[1]!, seen];
			}
		};
		for (let index = 0; index < this.count; index++) {
			const { axes, eccentricity, parent } = nodes[index]!;
			if (parent >= 0 && this.orbitShows(index, view) > 0.3) ellipse(parent, axes, axes, 3, this.layout.orbit[index]!, eccentricity);
			if (Number.isNaN(screen[index * 3 + 2]!)) continue;
			entries[index]!.belts.forEach((belt, number) => {
				const pole = this.poles[index]!;
				const flat = cross(pole, Math.abs(pole[0]) < 0.9 ? [1, 0, 0] : [0, 1, 0]);
				const one = times(flat, 1 / length(flat));
				const scale = this.layout.belt[index]![number]! / kmPerAu;
				for (const part of [0, 0.5, 1]) ellipse(index, one, cross(pole, one), 0, (belt.inner_radius_km! + (belt.outer_radius_km! - belt.inner_radius_km!) * part) * scale, 0);
			});
		}
	}

	/** How much of a body and its orbit is outside of what is drawn of the bodies that it goes around. */
	private clears(index: number) {
		const { entries, orrery: { nodes } } = this.model;
		const { layout, sizes, shown: { size } } = this;
		const { parent, partner, semiMajorAxis } = nodes[index]!;
		if (parent < 0 || Number.isNaN(sizes.nearest[index]!)) return 1;
		if (sizes.leads[index]) return 1;
		const by = layout.orbit[index]!;
		let away = sizes.nearest[index]! * by;
		// Real rings cover nothing that is not inside of them. Enlarged ones would be drawn over it.
		let covered = size[parent]! + (this.drawnReach(parent) - size[parent]!) * (1 - this.exact), real = layout.radius[parent]! * this.ringed(parent);
		if (partner >= 0) {
			away += sizes.nearest[partner]! * layout.orbit[partner]!;
			[covered, real] = [size[partner]!, layout.radius[partner]!];
		} else if (entries[parent]!.kind === "barycenter") {
			for (const child of entries[parent]!.children) {
				if (nodes[child]!.partner < 0) continue;
				const out = sizes.farthest[child]! * layout.orbit[child]!;
				[covered, real] = [Math.max(covered, out + size[child]!), Math.max(real, out + layout.radius[child]!)];
			}
		}
		// Next to a body of its real size, everything is where it is, even inside of its rings.
		const enlarged = Math.max(real > 0 ? covered / real : 1, layout.radius[parent]! > 0 ? size[parent]! / layout.radius[parent]! : 1);
		return Math.max(clearOf(away, covered + size[index]!), Math.min(1, Math.max(0, (1.25 - enlarged) / 0.2)));
	}

	/** How much of a body shows, by the size of its orbit on the screen or its own. */
	private appears(index: number, view: Lens) {
		const { nodes } = this.model.orrery;
		const { parent } = nodes[index]!;
		const { kind } = this.model.entries[index]!;
		if (parent < 0 || kind === "star" || kind === "barycenter") return 1;
		// From afar, the larger one of a pair stands for both.
		if (this.sizes.leads[index]) return this.orbitWould(parent, view) || +(nodes[parent]!.parent < 0);
		const depth = this.shown.screen[index * 3 + 2]!;
		return Math.max(this.orbitWould(index, view), smooth(2.5, 4.5, depth > 0 ? this.layout.radius[index]! * view.focal / depth : 0));
	}

	/**
	 * Where the line of an orbit starts, from the middle of the view, and the eccentric anomaly there. That is where the
	 * body is, which its trail ends at, or else periapsis. Then `trail` is 0, and the line is as bright all around.
	 */
	orbitLine(index: number, time: number): { start: Triple; anomaly: number; trail: -1 | 0 | 1 } {
		const { place } = this.shown, node = this.model.orrery.nodes[index]!, { axes, eccentricity, parent } = node;
		const from = (at: number): Triple => [place[at * 3]!, place[at * 3 + 1]!, place[at * 3 + 2]!];
		// One that moves too fast to show, or stands for two on their barycenter, is nowhere on its orbit.
		if (node.place === "unknown" || this.away[index] || this.isMerged(index)) {
			const by = this.layout.orbit[index]! * (1 - eccentricity);
			return { start: add(from(parent), [axes[0]! * by, axes[1]! * by, axes[2]! * by]), anomaly: 0, trail: 0 };
		}
		const turns = (time - node.epoch) / 86_400_000 / node.period;
		return { start: from(index), anomaly: eccentricAnomaly((node.phase + turns - Math.trunc(turns)) * 2 * Math.PI, eccentricity), trail: node.period < 0 ? -1 : 1 };
	}

	/** How much of an orbit shows, even if nobody knows where on it the body is. */
	orbitShows(index: number, view: Lens) {
		const { parent } = this.model.orrery.nodes[index]!;
		return parent >= 0 && (this.away[parent] || this.inside[parent]) ? 0 : this.orbitWould(index, view);
	}

	/** The same if nothing were left out for being too fast. */
	private orbitWould(index: number, view: Lens) {
		const { screen } = this.shown;
		const node = this.model.orrery.nodes[index]!;
		if (node.parent < 0 || node.orbit === "unknown" || Number.isNaN(screen[node.parent * 3 + 2]!)) return 0;
		const depth = Math.max(screen[node.parent * 3 + 2]!, view.distance * 0.05);
		// The orbits of two stars belong together, so the small one of the heavier star shows with the other one.
		const { nodes } = this.model.orrery, both = this.model.entries[node.parent]!.pair?.includes(index) && node.partner >= 0;
		const axis = node.semiMajorAxis * this.layout.orbit[index]! + (both ? nodes[node.partner]!.semiMajorAxis * this.layout.orbit[node.partner]! : 0);
		const across = axis * view.focal / depth;
		const [from, to] = orbitAppears.larger.map((pixels, end) => pixels + (orbitAppears.exact[end]! - pixels) * this.exact);
		return smooth(from!, to!, across) * this.shown.clear[index]! * (both ? this.shown.clear[node.partner]! : 1);
	}

	/** How far the rings of a body reach, in radii of it. */
	ringed(index: number) {
		return Math.max(1, ...this.model.entries[index]!.rings.map(ring => 1 + (ring.outer_radius_km! / kmPerAu / this.real.radius[index]! - 1) * this.layout.ring[index]!));
	}

	/** How far from its middle a body is drawn with its rings, in units of the scene. */
	drawnReach(index: number) {
		return Math.max(this.shown.size[index]!, this.shown.disc[index]! * this.ringed(index));
	}

	/** The first view of the system, or of a planet with its moons: all of it, or most if that would be tiny. */
	frame(within: number, { width, height }: Viewport): Frame {
		if (this.shares.compressed >= 1) return { focus: within, limit: Infinity };
		// How far from the middle an orbit at the usual slant can reach.
		return firstFrame(this.model, this.sizes, within, Math.min(width * 0.45, height * 0.68), pixelScale({ width, height }));
	}

	/** The distance of the whole system, or of one body with its rings. `near` leaves out its moons. */
	fit(index: number, viewport: Viewport, near = false) {
		if (index === Math.max(0, this.model.orrery.root) && !near) return fitDistance(this.extent, viewport);
		const body = this.layout.radius[index]! * this.ringed(index) * 1.7;
		return fitDistance(near ? body : Math.max(body, Math.min(this.reach(index), this.frame(index, viewport).limit)), viewport, 0.16);
	}

	/** What the orbits of both of a pair take, or undefined if nobody knows them. */
	pairFrame(index: number): Frame | undefined {
		const limit = Math.max(...this.model.entries[index]!.pair?.map(one => this.sizes.farthest[one]!) ?? [NaN]);
		return limit > 0 ? { focus: index, limit } : undefined;
	}

	/** How much of the mark on a barycenter shows: none unless there is room for it between the two stars. */
	markShows(index: number, view: Lens) {
		const depth = this.shown.screen[index * 3 + 2]!;
		if (!(depth > 0) || !this.resolved(index)) return 0;
		const { layout, model: { entries, orrery: { nodes } } } = this;
		return smooth(12, 22, entries[index]!.pair!.reduce((sum, one) => sum + nodes[one]!.semiMajorAxis * layout.orbit[one]!, 0) * view.focal / depth);
	}

	/** The star that stands for a pair as long as the two can't be told apart. */
	standIn(index: number): number {
		const { pair } = this.model.entries[index]!;
		return pair ? this.standIn(this.leader(pair)) : index;
	}

	/** How far each body gets from one that it orbits, directly or not. NaN if it doesn't. */
	private reaches(focus: number) {
		const { nodes } = this.model.orrery;
		const reach = new Float64Array(this.count).fill(NaN);
		reach[focus] = 0;
		for (let index = 0; index < this.count; index++) {
			const { parent } = nodes[index]!;
			if (index !== focus && parent >= 0) reach[index] = reach[parent]! + this.sizes.farthest[index]!;
		}
		return reach;
	}

	/** The distance from which all orbits in a frame just fit into the view when seen in this direction. */
	tight(direction: Pick<OrreryCamera, "yaw" | "pitch">, { width, height }: Viewport, { focus, limit }: Frame) {
		const { nodes } = this.model.orrery;
		const view = lens({ ...direction, distance: 1 }, { width, height });
		const [wide, high] = [width / 2 / view.focal * 0.95, height / 2 / view.focal * 0.94];
		let distance = 0;
		// From the middle of the frame to where a body can get, and room for what orbits it.
		const reach = (at: Triple, more: number) => {
			const depth = dot(at, view.forward) - more;
			distance = Math.max(distance, (Math.abs(dot(at, view.right)) + more) / wide - depth, (Math.abs(dot(at, view.up)) + more) / high - depth);
		};
		// A star alone is small, as it is among its planets.
		reach(none, this.layout.radius[focus]! * (this.count > 1 ? 2 : 14));
		const center = this.placeOf(focus) ?? none;
		const reaches = limit < Infinity ? this.reaches(focus) : undefined;
		for (let index = 0; index < this.count; index++) {
			const { parent, orbit, axes, eccentricity } = nodes[index]!;
			const { moon, kind } = this.model.entries[index]!;
			const middle = parent >= 0 ? this.placeOf(parent) : undefined;
			if (moon || orbit === "unknown" || !middle || reaches && (index === focus || !(reaches[index]! <= limit * (1 + 1e-9)))) continue;
			const by = this.layout.orbit[index]!;
			// The orbits around a star are here themselves.
			const more = kind === "planet" ? this.layout.extent[index]! * 0.35 : this.layout.radius[index]!;
			for (let step = 0; step < 16; step++) {
				const [along, across] = [Math.cos(step * Math.PI / 8) - eccentricity, Math.sin(step * Math.PI / 8)];
				reach([0, 1, 2].map(axis => middle[axis]! - center[axis]! + by * (axes[axis]! * along + axes[axis + 3]! * across)) as unknown as Triple, more);
			}
		}
		if (distance > 0) return distance;
		// Around a barycenter without any known orbit there is nothing to fit. From no distance at all, not even the flat map would show a body.
		reach(none, Math.max(...this.layout.radius, this.extent) * 2);
		return distance;
	}

	/** How many stars and planets with a known place are outside of a part of the screen. */
	outside({ left, top, right, bottom }: { left: number; top: number; right: number; bottom: number }) {
		const { screen } = this.shown;
		return this.model.order.filter(index => {
			const [x, y, depth] = [screen[index * 3]!, screen[index * 3 + 1]!, screen[index * 3 + 2]!];
			return !this.model.entries[index]!.moon && !Number.isNaN(depth) && !(depth > 0 && x >= left && x <= right && y >= top && y <= bottom);
		}).length;
	}

	/** The pixels of the enlarged main star in a view where one astronomical unit has `scale` pixels. */
	starPixels(scale: number, viewport: Viewport) {
		const { main } = this.model;
		return main < 0 ? 0 : enlarged(this.model, this.sizes, main, scale, pixelScale(viewport) * drawnPart("star", viewport)) * scale;
	}

	/** How much larger than it is a body is drawn. */
	enlargement(index: number): number {
		const real = this.layout.radius[index]!;
		return real > 0 ? this.shown.size[index]! / real : 1;
	}

	/** Whether everything that shows on the screen has its real size. */
	lifelike({ width, height }: Viewport) {
		const { screen, pixels, visible } = this.shown;
		return this.model.order.every(index => {
			const [x, y, reach] = [screen[index * 3]!, screen[index * 3 + 1]!, pixels[index]!];
			return !(reach > 0) || visible[index]! < 0.05 || x < -reach || x > width + reach || y < -reach || y > height + reach || this.enlargement(index) < 1.02;
		});
	}

	/** How close the camera may come to a body. */
	nearest(index: number) {
		const radius = this.layout.radius[index]!;
		return radius > 0 ? radius * 2.4 : this.extent * 1e-7;
	}

	/** A body at the edge of whose moons or whose own system a view of this distance ends. */
	parentView(index: number) {
		const host = hostOf(this.model, index);
		return host !== index ? host : Math.max(0, this.model.orrery.root);
	}

	/** The star that lights a body: the one from which the most light comes. */
	lightFor(index: number): number {
		const here = this.placeOf(index);
		let best = -1;
		let most = 0;
		if (!here) return best;
		for (const star of this.stars) {
			const there = this.placeOf(star);
			if (star === index || !there) continue;
			const light = this.real.radius[star]! ** 2 / Math.max(1e-12, length(minus(there, here)) ** 2);
			if (light > most) [best, most] = [star, light];
		}
		return best;
	}
}
