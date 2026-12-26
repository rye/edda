/**
 * How large orbits and bodies are drawn, in astronomical units of the scene.
 *
 * At true scale every orbit and body has its size, so planets are specks that only
 * show when the camera is close. Compressed keeps the order, shape and direction of
 * all orbits, but gives each just the room that its moons need, so everything is
 * visible at once. Both fill the same space, so one can turn into the other without
 * moving the camera.
 */
import { kmPerAu, type Entry, type SystemModel } from "./system";

export type Layout = {
	/** What to multiply the place relative to the parent by. */
	readonly orbit: Float64Array;
	/** The size of the body. */
	readonly radius: Float64Array;
	/** How far everything that belongs to a body reaches from it. */
	readonly extent: Float64Array;
	/** What to multiply distances of rings from their body by, so that they fit its drawn size. */
	readonly ring: Float64Array;
	/** What to multiply the size of a belt around a star by, by entry and then by belt. */
	readonly belt: readonly (readonly number[])[];
};

const solarRadius = 695_700;
const earthRadius = 6_371;
/** What to assume for the radius in km if nobody reported it. It only sets how large the body is drawn. */
const usualRadius = { star: 450_000, planet: 3_000, unknown: 3_000, barycenter: 0 } as const;
const clamp = (value: number, low: number, high: number) => Math.min(high, Math.max(low, value));

export const radiusKm = (entry: Entry) => entry.body.radius_km && entry.body.radius_km > 0 ? entry.body.radius_km : usualRadius[entry.kind];

/** The compressed size of a body, in steps where a star like the Sun is 1.5. */
export function compressedRadius(entry: Entry) {
	const km = radiusKm(entry);
	if (!km) return 0;
	return entry.kind === "star" ? clamp(1.5 * (km / solarRadius) ** 0.3, 0.55, 3.2) : clamp(0.42 * (km / earthRadius) ** 0.5, 0.13, 1.25);
}

/** The largest ring of the drawn body, in radii of it. Wide ones are drawn closer than they are. */
const widestRing = 3;
export const ringReach = (entry: Entry) => Math.max(1, ...entry.rings.map(ring => ring.outer_radius_km! / radiusKm(entry)));
const ringScale = (entry: Entry) => Math.min(1, (widestRing - 1) / Math.max(1e-9, ringReach(entry) - 1));

export function trueLayout({ orrery: { nodes }, entries }: SystemModel): Layout {
	const count = nodes.length;
	const radius = Float64Array.from(entries, entry => radiusKm(entry) / kmPerAu);
	const extent = Float64Array.from(radius);
	for (const { index, rings, belts } of entries) for (const ring of [...rings, ...belts]) extent[index] = Math.max(extent[index]!, ring.outer_radius_km! / kmPerAu);
	// Parents come before their children.
	for (let index = count - 1; index > 0; index--) {
		const { parent, semiMajorAxis, eccentricity } = nodes[index]!;
		if (parent < 0 || !(semiMajorAxis > 0)) continue;
		extent[parent] = Math.max(extent[parent]!, semiMajorAxis * (1 + eccentricity) + extent[index]!);
	}
	return { orbit: new Float64Array(count).fill(1), radius, extent, ring: new Float64Array(count).fill(1), belt: entries.map(({ belts }) => belts.map(() => 1)) };
}

/** How much further apart orbits are if they really are: nothing for equal ones, twice the gap for one that is 2.7 times as large. */
const spread = (axis: number, previous: number) => 1 + clamp(Math.log(axis / previous), 0, 3) * 0.8;

export function compressedLayout(model: SystemModel, real = trueLayout(model)): Layout {
	const { orrery: { nodes, root }, entries } = model;
	const count = nodes.length;
	const orbit = new Float64Array(count).fill(1);
	const radius = Float64Array.from(entries, compressedRadius);
	const extent = Float64Array.from(radius);
	const ring = Float64Array.from(entries, ringScale);
	const belt = entries.map(({ belts }) => belts.map(() => 1));
	for (let at = count - 1; at >= 0; at--) {
		const { children, belts, rings, kind } = entries[at]!;
		let edge = radius[at]! * (rings.length ? 1 + (ringReach(entries[at]!) - 1) * ring[at]! : 1);
		// Moons are closer to their planet than planets are to their star.
		const gap = kind === "barycenter" ? 0.5 : 0.12 + 0.42 * radius[at]!;
		let previous = NaN;
		const place = (axis: number, reach: number) => {
			const next = edge + gap * (Number.isNaN(previous) ? 1 : spread(axis, previous)) + reach;
			previous = axis;
			edge = next + reach;
			return next / axis;
		};
		type Item = { axis: number; put: () => void };
		const items: Item[] = belts.map((one, index) => {
			const axis = (one.inner_radius_km! + one.outer_radius_km!) / 2 / kmPerAu;
			const half = Math.min(0.5, (one.outer_radius_km! - one.inner_radius_km!) / 2 / kmPerAu / axis);
			return { axis, put: () => { belt[at]![index] = place(axis, 0.4 + half); } };
		});
		for (const child of children) {
			const { semiMajorAxis: axis, partner, eccentricity } = nodes[child]!;
			if (!(axis > 0)) continue;
			if (partner < 0) {
				items.push({ axis, put: () => { orbit[child] = place(axis, extent[child]!); } });
				continue;
			}
			// The two of a pair stay opposite each other, so they share one scale.
			if (partner < child) continue;
			const other = nodes[partner]!.semiMajorAxis;
			items.push({
				axis: Math.max(axis, other),
				put: () => {
					const apart = (extent[child]! + extent[partner]!) * 1.25 + gap;
					const nearest = 1 - Math.min(eccentricity, 0.6);
					// The barycenter of a pair is nothing to stay clear of, but what else is around it is.
					const scale = Math.max(apart / nearest / (axis + other), Number.isNaN(previous) ? 0 : (edge + gap) / Math.max(axis, other));
					orbit[child] = orbit[partner] = scale;
					previous = Math.max(axis, other);
					edge = Math.max(edge, scale * axis * (1 + eccentricity) + extent[child]!, scale * other * (1 + eccentricity) + extent[partner]!);
				},
			});
		}
		for (const { put } of items.sort((a, b) => a.axis - b.axis)) put();
		extent[at] = Math.max(edge, ...children.filter(child => nodes[child]!.semiMajorAxis > 0)
			.map(child => orbit[child]! * nodes[child]!.semiMajorAxis * (1 + nodes[child]!.eccentricity) + extent[child]!));
	}
	// Fill the space that the system really takes.
	const unit = root >= 0 && extent[root]! > 0 && real.extent[root]! > 0 ? real.extent[root]! / extent[root]! : 1;
	for (const values of [orbit, radius, extent]) for (let index = 0; index < count; index++) values[index]! *= unit;
	return { orbit, radius, extent, ring, belt: belt.map(scales => scales.map(scale => scale * unit)) };
}

/** A layout on the way from one to another, with sizes that change by the same factor in the same time. */
export function mixLayouts(from: Layout, to: Layout, share: number, out: Layout): Layout {
	if (share <= 0 || share >= 1) return share <= 0 ? from : to;
	const mix = (a: number, b: number) => a > 0 && b > 0 ? a ** (1 - share) * b ** share : b;
	for (const key of ["orbit", "radius", "extent", "ring"] as const) {
		for (let index = 0; index < out[key].length; index++) out[key][index] = mix(from[key][index]!, to[key][index]!);
	}
	return { ...out, belt: from.belt.map((scales, at) => scales.map((scale, index) => mix(scale, to.belt[at]![index]!))) };
}

export const blankLayout = (count: number): Layout => ({
	orbit: new Float64Array(count), radius: new Float64Array(count), extent: new Float64Array(count), ring: new Float64Array(count), belt: [],
});
