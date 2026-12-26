/**
 * Where the bodies of a star system are. Pure math, without any drawing.
 *
 * docs/design/GALAXY-ORBITS.md says what the angles and signs mean, how that was
 * checked, and what nobody knows. In short:
 *
 * - An orbit is about the parent, in a frame that the parent's own orbit and axial
 *   tilt have turned. So a moon's inclination is not about the plane of the system.
 * - Node, inclination and periapsis turn clockwise, and bodies move counterclockwise.
 * - Two bodies around a barycenter share one orbit with opposite periapsides. The
 *   other bodies around it have their orbits in the plane of that pair.
 *
 * Positions are in astronomical units from the root of the system, which is a star
 * or the outermost barycenter. x and y are in its plane of reference and z is up.
 */

/** What the orrery needs of an entry of `bodies` in `/v1/galaxy/system/{address}`. Nobody reported what is missing. */
export type OrbitBody = {
	body_id: number;
	/** The body or barycenter that it orbits. */
	parent_id?: number | null;
	kind?: string | null;
	/** Ships arrive at this star. */
	main_star?: boolean | null;
	/** Negative if the body moves backwards. */
	orbital_period_days?: number | null;
	semi_major_axis_au?: number | null;
	eccentricity?: number | null;
	inclination_deg?: number | null;
	ascending_node_deg?: number | null;
	periapsis_deg?: number | null;
	mean_anomaly_deg?: number | null;
	/** The instant of the mean anomaly. */
	mean_anomaly_at?: string | null;
	/** The mean anomaly is from this instant or some time before. */
	mean_anomaly_by?: string | null;
	axial_tilt_deg?: number | null;
};

/**
 * How much of something is reported.
 * - `known`: all of it.
 * - `approximate`: something had to be assumed. Say so where it is shown.
 * - `unknown`: too little to show it at all.
 */
export type Certainty = "known" | "approximate" | "unknown";

export type OrbitNode<B extends OrbitBody = OrbitBody> = {
	readonly body: B;
	/** The place of the parent in `nodes`, always before this one. -1 for the root and for a body whose parent is not in the list. */
	readonly parent: number;
	/** How many orbits it is away from the root. */
	readonly depth: number;
	/** Size, shape and direction of the orbit about the parent. `unknown` for the root, which has none. */
	readonly orbit: Certainty;
	/**
	 * Where the body was in the system at the time of the scans. If unknown, its position
	 * is NaN, but the orbit can still be drawn. For any other time use `placeAt`.
	 */
	readonly place: Certainty;
	/** The first and last epoch of this node and all that it orbits. Infinity and -Infinity if the place needs none. */
	readonly earliest: number;
	readonly latest: number;
	/** The place of the other one of a pair in `nodes`, or -1. */
	readonly partner: number;
	readonly semiMajorAxis: number;
	readonly eccentricity: number;
	/** From the center of the ellipse to periapsis, and from there a quarter of an ellipse on: x, y and z of each. */
	readonly axes: Float64Array;
	/** Days, or NaN if the time of the body on its orbit is unknown. */
	readonly period: number;
	/** The part of an orbit since periapsis at `epoch`, or NaN. */
	readonly phase: number;
	/** Milliseconds, like `Date.now()`, or NaN. */
	readonly epoch: number;
};

export type Orrery<B extends OrbitBody = OrbitBody> = {
	/** Parents come before their children. */
	readonly nodes: readonly OrbitNode<B>[];
	/** The place in `nodes` by body ID. */
	readonly indexOf: ReadonlyMap<number, number>;
	/** The star or barycenter in the middle, or -1 if there is none. Then no body has a place. */
	readonly root: number;
};

const DAY = 86_400_000;

/**
 * For how many days from a scan `placeAt` calls a place known.
 *
 * Scans of the same bodies are up to 48 days apart in the records that were compared,
 * and the period leads from one to the other. Nobody has compared longer times.
 */
export const KNOWN_DAYS = 45;
const TURN = 2 * Math.PI;

/**
 * The eccentric anomaly for a mean anomaly, both in radians, for an eccentricity
 * from 0 to below 1.
 *
 * Newton's method from the far side of the root, where the function is convex. So it
 * comes nearer in every step and never jumps, even on the longest ellipses.
 */
export function eccentricAnomaly(meanAnomaly: number, eccentricity: number): number {
	const mean = meanAnomaly - TURN * Math.round(meanAnomaly / TURN);
	const target = Math.abs(mean);
	let at = Math.min(Math.PI, target + eccentricity);
	for (let step = 0; step < 32; step++) {
		const change = (at - eccentricity * Math.sin(at) - target) / (1 - eccentricity * Math.cos(at));
		at -= change;
		if (Math.abs(change) < 1e-14) break;
	}
	return mean < 0 ? -at : at;
}

/** A rotation, as three rows. */
type Frame = readonly number[];
const LEVEL: Frame = [1, 0, 0, 0, 1, 0, 0, 0, 1];

/** `frame` turned about its own z, then x, then z axis. Angles are in degrees, clockwise. */
function turned(frame: Frame, node: number, inclination: number, periapsis: number): Frame {
	const [cn, sn, ci, si, cp, sp] = [node, inclination, periapsis].flatMap(degrees => {
		const angle = -degrees * Math.PI / 180;
		return [Math.cos(angle), Math.sin(angle)];
	}) as [number, number, number, number, number, number];
	const by = [
		cn * cp - sn * ci * sp, -cn * sp - sn * ci * cp, sn * si,
		sn * cp + cn * ci * sp, -sn * sp + cn * ci * cp, -cn * si,
		si * sp, si * cp, ci,
	];
	const result = new Array<number>(9);
	for (let row = 0; row < 9; row += 3) {
		for (let column = 0; column < 3; column++) {
			result[row + column] = frame[row]! * by[column]! + frame[row + 1]! * by[column + 3]! + frame[row + 2]! * by[column + 6]!;
		}
	}
	return result;
}

const isNumber = (value: number | null | undefined): value is number => typeof value === "number" && Number.isFinite(value);
const orZero = (value: number | null | undefined) => isNumber(value) ? value : 0;
const worst = (...all: Certainty[]): Certainty =>
	all.includes("unknown") ? "unknown" : all.includes("approximate") ? "approximate" : "known";
/** The smallest angle between two directions, in degrees. */
const between = (a: number, b: number) => Math.abs(((a - b) % 360 + 540) % 360 - 180);

const hasEllipse = (body: OrbitBody) => isNumber(body.semi_major_axis_au) && body.semi_major_axis_au > 0
	&& !(isNumber(body.eccentricity) && (body.eccentricity < 0 || body.eccentricity >= 1));

/** Whether two bodies around a barycenter are its pair: one orbit in opposite directions, at any size. */
function isPair(a: OrbitBody, b: OrbitBody): boolean {
	const same = (one: number | null | undefined, other: number | null | undefined, tolerance: number) =>
		isNumber(one) && isNumber(other) && Math.abs(one - other) <= tolerance;
	const directions = [[a.inclination_deg, b.inclination_deg, 0], [a.ascending_node_deg, b.ascending_node_deg, 0], [a.periapsis_deg, b.periapsis_deg, 180]] as const;
	return hasEllipse(a) && hasEllipse(b)
		&& same(a.orbital_period_days, b.orbital_period_days, 1e-5 * Math.abs(orZero(a.orbital_period_days)))
		&& same(a.eccentricity, b.eccentricity, 1e-3)
		&& directions.every(([one, other, apart]) => isNumber(one) && isNumber(other) && between(one, other + apart) <= 0.01);
}

type Phase = { phase: number; epoch: number; period: number; certainty: Certainty };
const NO_PHASE: Phase = { phase: NaN, epoch: NaN, period: NaN, certainty: "unknown" };

function phaseOf(body: OrbitBody): Phase {
	const at = body.mean_anomaly_at ?? body.mean_anomaly_by;
	const epoch = at ? Date.parse(at) : NaN;
	const period = orZero(body.orbital_period_days);
	if (!isNumber(body.mean_anomaly_deg) || !isNumber(epoch) || !period) return NO_PHASE;
	return { phase: body.mean_anomaly_deg / 360, epoch, period, certainty: body.mean_anomaly_at ? "known" : "approximate" };
}

/** The better one of what is known about a pair. Both always have the same mean anomaly, so they stay opposite. */
function sharedPhase(a: OrbitBody, b: OrbitBody): Phase {
	const [one, other] = [phaseOf(a), phaseOf(b)];
	if (one.certainty !== other.certainty) return worst(one.certainty, other.certainty) === one.certainty ? other : one;
	return other.epoch > one.epoch ? other : one;
}

/**
 * Puts bodies in the order of their orbits and works out all that doesn't change
 * with time. Call it once per system. Any list gives an answer: of a parent that is
 * missing, or that orbits its own moon, the children have no known place.
 */
export function buildOrrery<B extends OrbitBody>(bodies: readonly B[]): Orrery<B> {
	const byId = new Map(bodies.map(body => [body.body_id, body]));
	const children = new Map<number, B[]>();
	const parentless: B[] = [];
	for (const body of [...byId.values()].sort((a, b) => a.body_id - b.body_id)) {
		const parent = body.parent_id;
		if (!isNumber(parent) || !byId.has(parent) || parent === body.body_id) {
			parentless.push(body);
			continue;
		}
		const siblings = children.get(parent);
		if (siblings) siblings.push(body);
		else children.set(parent, [body]);
	}

	const nodes: OrbitNode<B>[] = [];
	const indexOf = new Map<number, number>();

	/** Adds a body without a parent in the list and all that orbits it. */
	function add(top: B, isRoot: boolean) {
		const first = nodes.length;
		const frames: { frame: Frame; certainty: Certainty }[] = [];
		indexOf.set(top.body_id, first);
		nodes.push({
			body: top, parent: -1, depth: 0, orbit: "unknown", place: isRoot ? "known" : "unknown",
			earliest: Infinity, latest: -Infinity, partner: -1,
			semiMajorAxis: NaN, eccentricity: NaN, axes: new Float64Array(6), period: NaN, phase: NaN, epoch: NaN,
		});
		// Turning the whole system by the tilt of the body in the middle would change nothing
		// that is known. Other tops have a frame that nobody knows.
		frames.push({ frame: LEVEL, certainty: isRoot ? "known" : "approximate" });
		for (let at = first; at < nodes.length; at++) {
			const parent = nodes[at]!;
			const around = (children.get(parent.body.body_id) ?? []).filter(body => !indexOf.has(body.body_id));
			const base = frames[at - first]!;
			const isBarycenter = parent.body.kind === "barycenter";
			const pair = isBarycenter ? findPair(around) : undefined;
			// The first one sets the plane for the others. In all systems that were checked it is
			// also the heavier one, so nobody knows which of the two counts.
			const outside = pair && turned(base.frame, pair[0].ascending_node_deg!, pair[0].inclination_deg!, pair[0].periapsis_deg!);
			for (const body of around) {
				const member = pair?.includes(body) ?? false;
				const other = member ? pair!.find(one => one !== body)! : undefined;
				const frame = member || !outside ? base.frame : outside;
				// Without a pair nobody knows whether the body is one of it.
				const frameCertainty = isBarycenter && !pair ? worst(base.certainty, "approximate") : base.certainty;
				const reported = [body.eccentricity, body.inclination_deg, body.ascending_node_deg, body.periapsis_deg].every(isNumber);
				const orbit = !hasEllipse(body) ? "unknown" : worst(frameCertainty, reported ? "known" : "approximate");
				const own = turned(frame, orZero(body.ascending_node_deg), orZero(body.inclination_deg), orZero(body.periapsis_deg));
				const phase = other ? sharedPhase(body, other) : phaseOf(body);
				const semiMajorAxis = orbit === "unknown" ? NaN : body.semi_major_axis_au!;
				const eccentricity = orbit === "unknown" ? NaN : orZero(body.eccentricity);
				const semiMinorAxis = semiMajorAxis * Math.sqrt(1 - eccentricity * eccentricity);
				indexOf.set(body.body_id, nodes.length);
				nodes.push({
					body, parent: at, depth: parent.depth + 1, orbit,
					place: worst(parent.place, orbit, phase.certainty),
					earliest: Math.min(parent.earliest, phase.epoch), latest: Math.max(parent.latest, phase.epoch),
					partner: -1, semiMajorAxis, eccentricity,
					axes: Float64Array.of(
						own[0]! * semiMajorAxis, own[3]! * semiMajorAxis, own[6]! * semiMajorAxis,
						own[1]! * semiMinorAxis, own[4]! * semiMinorAxis, own[7]! * semiMinorAxis,
					),
					period: phase.period, phase: phase.phase, epoch: phase.epoch,
				});
				// A barycenter has no axis to tilt.
				const tilted = body.kind === "barycenter" || isNumber(body.axial_tilt_deg);
				frames.push({
					frame: turned(own, 0, orZero(body.axial_tilt_deg), 0),
					certainty: orbit === "known" && tilted ? "known" : "approximate",
				});
			}
			if (pair) {
				const [one, other] = pair.map(body => indexOf.get(body.body_id)!) as [number, number];
				nodes[one] = { ...nodes[one]!, partner: other };
				nodes[other] = { ...nodes[other]!, partner: one };
			}
		}
	}

	const root = middle(parentless, children);
	if (root) add(root, true);
	for (const body of parentless) if (body !== root) add(body, false);
	// What is left goes around in circles.
	for (const body of byId.values()) if (!indexOf.has(body.body_id)) add(body, false);
	return { nodes, indexOf, root: root ? 0 : -1 };
}

/** The first two that are a pair. Others can share an orbit too, such as planets in the Lagrange points of two stars. */
function findPair<B extends OrbitBody>(around: readonly B[]): [B, B] | undefined {
	for (const [index, one] of around.entries()) {
		const other = around.slice(index + 1).find(body => isPair(one, body));
		if (other) return [one, other];
	}
	return undefined;
}

/**
 * The star or barycenter that the main star is or orbits. Without a main star it is the
 * one with the most bodies around it, or the first one of these. A planet is never in
 * the middle: it orbits something that nobody reported.
 */
function middle<B extends OrbitBody>(tops: readonly B[], children: ReadonlyMap<number, readonly B[]>): B | undefined {
	let best: B | undefined;
	let most = -1;
	for (const top of tops) {
		if (top.kind !== "star" && top.kind !== "barycenter") continue;
		const all: B[] = [top];
		// Nothing that hangs on a body without a parent can go around in circles.
		for (let at = 0; at < all.length; at++) all.push(...children.get(all[at]!.body_id) ?? []);
		const count = all.some(body => body.main_star) ? Infinity : all.length;
		if (count > most) [best, most] = [top, count];
	}
	return best;
}

/**
 * How many days a time is from the scans that the place depends on, before or after.
 * It takes the furthest scan of the body and all that it orbits. 0 for the root, and
 * NaN if the place is unknown.
 */
export function ageAt(node: OrbitNode, time: number): number {
	return node.place === "unknown" ? NaN : Math.max(0, time - node.earliest, node.latest - time) / DAY;
}

/** How much is known of where a body is at a time. More than `KNOWN_DAYS` from a scan, a place is only approximate. */
export function placeAt(node: OrbitNode, time: number): Certainty {
	return node.place === "known" && !(ageAt(node, time) <= KNOWN_DAYS) ? "approximate" : node.place;
}

/**
 * Writes the position relative to the parent at a time into `out`, as x, y and z. It
 * is NaN if the time of the body on its own orbit is unknown.
 */
export function offsetAt(node: OrbitNode, time: number, out: Float64Array, start = 0) {
	const { axes, eccentricity } = node;
	const turns = (time - node.epoch) / DAY / node.period;
	// Whole turns go first, because they cost digits.
	const anomaly = eccentricAnomaly((node.phase + turns - Math.trunc(turns)) * TURN, eccentricity);
	const along = Math.cos(anomaly) - eccentricity;
	const across = Math.sin(anomaly);
	for (let axis = 0; axis < 3; axis++) out[start + axis] = axes[axis]! * along + axes[axis + 3]! * across;
}

/**
 * Writes x, y and z of every node at a time in milliseconds, like `Date.now()`, into
 * `out`, which needs three places per node. Those of a node with an unknown place are
 * NaN. It allocates nothing, so it can run for every frame.
 */
export function positionsAt(orrery: Orrery, time: number, out: Float64Array) {
	const { nodes } = orrery;
	for (let index = 0; index < nodes.length; index++) {
		const node = nodes[index]!;
		const at = index * 3;
		if (node.place === "unknown") {
			out[at] = out[at + 1] = out[at + 2] = NaN;
		} else if (node.parent < 0) {
			out[at] = out[at + 1] = out[at + 2] = 0;
		} else {
			offsetAt(node, time, out, at);
			const parent = node.parent * 3;
			out[at] = out[at]! + out[parent]!;
			out[at + 1] = out[at + 1]! + out[parent + 1]!;
			out[at + 2] = out[at + 2]! + out[parent + 2]!;
		}
	}
}

/**
 * The orbit as a closed line of points relative to the parent, x, y and z of each. It
 * doesn't change with time. The first point is periapsis, and they go the way in
 * which a body with a positive period moves. NaN if the orbit is unknown.
 */
export function orbitPath(node: OrbitNode, points: number): Float64Array {
	const path = new Float64Array(points * 3);
	for (let point = 0; point < points; point++) {
		const anomaly = TURN * point / points;
		const along = Math.cos(anomaly) - node.eccentricity;
		const across = Math.sin(anomaly);
		for (let axis = 0; axis < 3; axis++) path[point * 3 + axis] = node.axes[axis]! * along + node.axes[axis + 3]! * across;
	}
	return path;
}
