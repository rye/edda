/**
 * Everything about one picture of a system that doesn't need a graphics card: where
 * its bodies are on the screen, how large, and which of them to show.
 */
import type { Viewport } from "../explorer/camera";
import { add, cross, dot, fitDistance, length, lens, minus, none, projectTo, times, type Lens, type OrreryCamera, type Triple } from "./camera";
import { blankLayout, compressedLayout, mixLayouts, trueLayout, type Layout } from "./layout";
import { offsetAt } from "./orbits";
import { hostOf, kmPerAu, type SystemModel } from "./system";

/** Pixels that a body has at least, however far away it is. */
const leastRadius = { star: 5, planet: 2.6, moon: 1.7 };
/** The size of an orbit on the screen, in pixels, at which it and its body appear, and at which they are all there. */
export const orbitAppears = [16, 38] as const;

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
	/** The same in pixels. */
	readonly pixels: Float64Array;
	/** From 0 for a moon that is too close to its planet to tell apart, to 1. */
	readonly visible: Float64Array;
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

	constructor(readonly model: SystemModel) {
		const { nodes } = model.orrery;
		this.count = nodes.length;
		this.real = trueLayout(model);
		this.compressed = compressedLayout(model, this.real);
		this.layout = this.compressed;
		this.mixed = blankLayout(this.count);
		this.places = new Float64Array(this.count * 3);
		this.shown = {
			place: new Float64Array(this.count * 3), screen: new Float64Array(this.count * 3),
			size: new Float64Array(this.count), pixels: new Float64Array(this.count), visible: new Float64Array(this.count),
		};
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

	/** From 0 at true scale to 1 for compressed. */
	compress(share: number) {
		this.layout = mixLayouts(this.real, this.compressed, share, this.mixed);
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
				offsetAt(node, time, places, at);
				const parent = node.parent * 3;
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
	 * have, which are dots among others on the galaxy map.
	 */
	view(camera: OrreryCamera, viewport: Viewport, center?: { x: number; y: number }, grown = 1): Lens {
		const view = lens(camera, viewport, center);
		const middle = this.middle(camera);
		const { nodes } = this.model.orrery;
		const { places, layout, shown: { place, screen, size, pixels, visible } } = this;
		for (let index = 0; index < this.count; index++) {
			const at = index * 3;
			const entry = this.model.entries[index]!;
			for (let axis = 0; axis < 3; axis++) place[at + axis] = places[at + axis]! - middle[axis]!;
			const seen = projectTo(view, place[at]!, place[at + 1]!, place[at + 2]!, screen, at);
			const depth = screen[at + 2]!;
			const known = Number.isFinite(depth) && entry.kind !== "barycenter";
			const real = known && depth > 0 ? layout.radius[index]! * view.focal / depth : 0;
			const least = entry.kind === "star" ? leastRadius.star * grown : entry.moon ? leastRadius.moon : leastRadius.planet;
			// Smoothly from the least size to the real one.
			pixels[index] = known && seen ? Math.hypot(real, least * Math.exp(-real / least)) : 0;
			size[index] = seen ? pixels[index]! * depth / view.focal : 0;
			// What orbits something hidden is hidden too. A barycenter has nothing to hide.
			const { parent } = nodes[index]!;
			visible[index] = Math.min(this.appears(index, view, real), parent < 0 ? 1 : visible[parent]!);
		}
		return view;
	}

	/**
	 * Moves what `view` put on the screen toward the places on the flat map. The new
	 * lens shows everything where it now is, for the same direction of view.
	 */
	flatten(view: Lens, { at: spots }: Spots, share: number, longest = mapLens): Lens {
		const by = longest ** share;
		const flat = { ...view, distance: view.distance * by, focal: view.focal * by };
		const { place, screen, size, pixels, visible } = this.shown;
		for (let index = 0; index < this.count; index++) {
			const at = index * 3;
			const [x, y, radius] = [spots[at]!, spots[at + 1]!, spots[at + 2]!];
			const placed = pixels[index]! > 0;
			if (!(radius > 0)) {
				visible[index] = visible[index]! * (1 - share);
				if (!placed) continue;
			} else if (placed) {
				screen[at] = screen[at]! + (x - screen[at]!) * share;
				screen[at + 1] = screen[at + 1]! + (y - screen[at + 1]!) * share;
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
		}
		return flat;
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

	/** How much of a body shows that has this size on the screen. */
	private appears(index: number, view: Lens, pixels: number) {
		const { nodes } = this.model.orrery;
		const { parent, partner } = nodes[index]!;
		const { kind } = this.model.entries[index]!;
		if (parent < 0 || kind === "star" || kind === "barycenter") return 1;
		// From afar, the larger one of a pair stands for both.
		if (partner >= 0 && this.layout.radius[index]! >= this.layout.radius[partner]!) return this.orbitShows(parent, view) || +(nodes[parent]!.parent < 0);
		return Math.max(this.orbitShows(index, view), smooth(2.5, 4.5, pixels));
	}

	/** How much of an orbit shows, even if nobody knows where on it the body is. */
	orbitShows(index: number, view: Lens) {
		const { screen } = this.shown;
		const node = this.model.orrery.nodes[index]!;
		if (node.parent < 0 || node.orbit === "unknown" || Number.isNaN(screen[node.parent * 3 + 2]!)) return 0;
		const depth = Math.max(screen[node.parent * 3 + 2]!, view.distance * 0.05);
		const across = node.semiMajorAxis * this.layout.orbit[index]! * view.focal / depth;
		return smooth(orbitAppears[0], orbitAppears[1], across);
	}

	/** How far the rings of a body reach, in radii of it. */
	ringed(index: number) {
		return Math.max(1, ...this.model.entries[index]!.rings.map(ring => 1 + (ring.outer_radius_km! / kmPerAu / this.real.radius[index]! - 1) * this.layout.ring[index]!));
	}

	/** The distance of the whole system, or of one body with its rings. `near` leaves out its moons. */
	fit(index: number, viewport: Viewport, near = false) {
		const { orrery } = this.model;
		if (index === Math.max(0, orrery.root) && !near) return fitDistance(this.extent, viewport);
		const body = this.layout.radius[index]! * this.ringed(index) * 1.7;
		return fitDistance(near ? body : Math.max(body, this.reach(index)), viewport, 0.16);
	}

	/** The distance from which all orbits just fit into the view when seen in this direction. */
	tight(direction: Pick<OrreryCamera, "yaw" | "pitch">, { width, height }: Viewport) {
		const { nodes, root } = this.model.orrery;
		const view = lens({ ...direction, distance: 1 }, { width, height });
		const [wide, high] = [width / 2 / view.focal * 0.95, height / 2 / view.focal * 0.97];
		let distance = 0;
		// From the middle of the system to where a body can get, and room for what orbits it.
		const reach = (at: Triple, more: number) => {
			const depth = dot(at, view.forward) - more;
			distance = Math.max(distance, (Math.abs(dot(at, view.right)) + more) / wide - depth, (Math.abs(dot(at, view.up)) + more) / high - depth);
		};
		// A star alone is small, as it is among its planets.
		reach(none, this.layout.radius[Math.max(0, root)]! * (this.count > 1 ? 2 : 14));
		for (let index = 0; index < this.count; index++) {
			const { parent, orbit, axes, eccentricity } = nodes[index]!;
			const { moon, kind } = this.model.entries[index]!;
			const middle = parent >= 0 ? this.placeOf(parent) : undefined;
			if (moon || orbit === "unknown" || !middle) continue;
			const by = this.layout.orbit[index]!;
			// The orbits around a star are here themselves.
			const more = kind === "planet" ? this.layout.extent[index]! * 0.35 : this.layout.radius[index]!;
			for (let step = 0; step < 16; step++) {
				const [along, across] = [Math.cos(step * Math.PI / 8) - eccentricity, Math.sin(step * Math.PI / 8)];
				reach([0, 1, 2].map(axis => middle[axis]! + by * (axes[axis]! * along + axes[axis + 3]! * across)) as unknown as Triple, more);
			}
		}
		return distance;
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
