/**
 * Which planet a station in space circles. The game doesn't say: it only tells how far a station is from the arrival star
 * when somebody docks. So this compares that distance with those of all bodies at the same time.
 *
 * docs/design/STATION-HOSTS.md has the evidence for the tolerances, and how often the answer is right.
 */
import { positionsAt, type OrbitBody, type Orrery } from "./orbits";
import { canMove, whereIs, type Placed } from "../places/whereabouts";

const lightSecondsPerAu = 499.004_784;
const kmPerLightSecond = 299_792.458;

/** How far a station and its body may be apart, in light-seconds and in radii of the body, and how far any other has to be. */
const computed = { near: 0.5, radii: 2, far: 2 };
/** The same for a body whose place at that time nobody knows. Then all there is is its distance at some other time. */
const reported = { near: 2, radii: 2, far: 20 };

type HostBody = OrbitBody & { arrival_ls?: number | null; radius_km?: number | null };
type HostStation = Placed & { arrival_ls?: number | null; docked_at?: string | null };
/** `only` says that it is this body. Otherwise it is this planet or one of its moons. */
export type Host = { readonly index: number; readonly only: boolean };

/** Undefined without a report that fits exactly one planet and its moons. A wrong planet would be worse than none. */
export function hostFinder<B extends HostBody>(orrery: Orrery<B>): (station: HostStation) => Host | undefined {
	const { nodes } = orrery;
	const star = nodes.findIndex(({ body }) => body.main_star);
	const isWorld = (index: number) => nodes[index]!.body.kind !== "star" && nodes[index]!.body.kind !== "barycenter";
	/** The planet of a system of moons. A star is on its own. */
	const tops = nodes.map((_, index) => {
		let top = index;
		for (let at = index; at >= 0; at = nodes[at]!.parent) if (isWorld(at)) top = at;
		return top;
	});
	const places = new Float64Array(nodes.length * 3);
	return station => {
		const time = Date.parse(station.docked_at ?? ""), away = station.arrival_ls;
		if (whereIs(station) !== "space" || canMove(station) || away == null || !Number.isFinite(time)) return undefined;
		positionsAt(orrery, time, places);
		const apart = nodes.flatMap(({ body }, index) => {
			if (body.kind === "barycenter") return [];
			const [x, y, z] = [0, 1, 2].map(axis => places[index * 3 + axis]! - places[star * 3 + axis]!) as [number, number, number];
			const there = Math.hypot(x, y, z) * lightSecondsPerAu, known = Number.isFinite(there);
			const by = Math.abs((known ? there : body.arrival_ls ?? NaN) - away), { near, radii, far } = known ? computed : reported;
			return Number.isFinite(by) ? [{ index, top: tops[index]!, by, fits: by <= near + radii * (body.radius_km ?? 0) / kmPerLightSecond, far: by > far }] : [];
		});
		const [best, ...others] = apart.filter(({ fits }) => fits).sort((a, b) => a.by - b.by);
		if (!best || !isWorld(best.top) || apart.some(({ top, far }) => top !== best.top && !far)) return undefined;
		const only = !others.length && apart.every(one => one === best || one.top !== best.top || one.far && one.by > 3 * best.by);
		return only ? { index: best.index, only } : { index: best.top, only };
	};
}

/** How a station got its body, if nobody reported it: it is at this body, or at this planet or one of its moons. */
export type Guess = "at" | "near";
export type WithHost<S> = S & { readonly guess?: Guess };
/** The stations of a system, each at the body that fits if nobody reported one. */
export function withHosts<S extends HostStation & { body_id?: number | null }>(stations: readonly S[], orrery: Orrery<HostBody>): WithHost<S>[] {
	const find = hostFinder(orrery);
	return stations.map(station => {
		const host = station.body_id == null ? find(station) : undefined;
		return host ? { ...station, body_id: orrery.nodes[host.index]!.body.body_id, guess: host.only ? "at" : "near" } : station;
	});
}
