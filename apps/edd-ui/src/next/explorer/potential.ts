// "Exploration potential": which cubes of the galaxy to ask the API about, what it
// answers, and how the map shows that. DOM-free. What the numbers mean is in
// docs/EXPLORATION-POTENTIAL.md.
import type { SearchRequest } from "../search-api";
import { project, unproject, type Camera, type Projection, type ScreenPoint, type Vec3 } from "./camera";
import { ageStops, unknownColor } from "./splat";
import type { Box } from "./stale";

export const estimatesPath = "/v1/dashboard/search/galaxy/boxel-estimates";
export const gapsPath = "/v1/dashboard/search/galaxy/boxel-gaps";

/** The lowest corner of the grid of cubes, as in edd-galaxy-model/src/address.rs. */
const origin = [-49_985, -40_985, -24_105] as const;
const sectors = [128, 64, 128] as const;
/** The limits of one request, as in edd-galaxy-search/src/boxel_estimate.rs. */
export const mostCubes = 512;
const mostColumns = 16_384, columnLy = 32;
/** How far a search for names reaches along each edge, as in edd-galaxy-search/src/boxel.rs. */
export const longestGapEdge = 1280;

export const sizeClasses = ["a", "b", "c", "d", "e", "f", "g", "h"] as const;
export type SizeClass = typeof sizeClasses[number];
export const edgeOf = (size: SizeClass) => 10 * 2 ** sizeClasses.indexOf(size);
/** Without a choice: the only class that the estimates were tested with, and the next one for wide views. */
const automatic: readonly SizeClass[] = ["d", "e"];

export type Corner = readonly [x: number, y: number, z: number];
export interface Cube { low: Corner; high: Corner }

/** The cubes of one size class to ask about. All are at the same height, so no two lie over each other on the map. */
export interface Plan extends Cube {
	size: SizeClass;
	edgeLy: number;
	cubes: number;
	/** The region has more cubes than one request may ask for, so these are the ones around its middle. */
	clipped: boolean;
}

/** Neighbors that the API reads around each cube, along x and z. */
const reachOf = (level: number) => level <= 5 ? 3 : level === 6 ? 2 : 1;

/** Columns of the map that the API reads for these cubes along one axis. */
function columns(low: number, high: number, level: number, most: number) {
	const reach = reachOf(level), odd = level < 7 ? 1 : 0;
	const first = Math.max(0, low - reach) & ~odd, last = Math.min(most - 1, high + reach | odd);
	return (last - first + 1) * 10 * 2 ** level / columnLy + 1;
}

/**
 * The whole cubes that a region of the map has space in, at one height. A region that is
 * too large for one request is cut down around `center`, never thinned out.
 */
export function planCubes(box: Box, height: number, center: Pick<Vec3, "x" | "z">, choice?: SizeClass): Plan | undefined {
	let plan: Plan | undefined;
	for (const size of choice ? [choice] : automatic) {
		plan = planOf(size, box, height, center);
		if (!plan?.clipped) break;
	}
	return plan;
}

function planOf(size: SizeClass, box: Box, height: number, center: Pick<Vec3, "x" | "z">): Plan | undefined {
	const level = sizeClasses.indexOf(size), edge = edgeOf(size);
	const most = sectors.map(count => count * 2 ** (7 - level));
	const at = (axis: number, value: number) => (value - origin[axis]) / edge;
	const y = Math.floor(at(1, height));
	if (!(y >= 0 && y < most[1])) return;
	let clipped = false;
	const range = (axis: 0 | 2, from: number, to: number, middle: number) => {
		const low = Math.max(0, Math.floor(at(axis, from)));
		const high = Math.min(most[axis] - 1, Math.max(Math.floor(at(axis, from)), Math.ceil(at(axis, to)) - 1));
		if (!(low <= high)) return;
		return { axis, low, high, middle: Math.max(low, Math.min(high, Math.floor(at(axis, middle)))) };
	};
	const x = range(0, box.minX, box.maxX, center.x), z = range(2, box.minZ, box.maxZ, center.z);
	if (!x || !z) return;
	for (const side of [x, z]) {
		// More than this along one axis can never fit, and would only take long to take away one by one.
		const low = Math.max(side.low, side.middle - mostCubes), high = Math.min(side.high, side.middle + mostCubes);
		clipped ||= low !== side.low || high !== side.high;
		Object.assign(side, { low, high });
	}
	const length = ({ low, high }: { low: number; high: number }) => high - low + 1;
	while (length(x) * length(z) > mostCubes || columns(x.low, x.high, level, most[0]) * columns(z.low, z.high, level, most[2]) > mostColumns) {
		const side = length(x) >= length(z) ? x : z;
		if (side.high - side.middle >= side.middle - side.low) side.high--;
		else side.low++;
		clipped = true;
	}
	const corner = (axis: number, position: number) => origin[axis] + position * edge;
	return {
		size, edgeLy: edge, cubes: length(x) * length(z), clipped,
		low: [corner(0, x.low), corner(1, y), corner(2, z.low)],
		high: [corner(0, x.high + 1), corner(1, y + 1), corner(2, z.high + 1)],
	};
}

const bounds = ({ low, high }: Cube) => ({ low_ly: low, high_ly: high });
export const estimateRequest = (plan: Plan): SearchRequest => ({ path: estimatesPath, body: { bounds: bounds(plan), size_class: plan.size } });

/** Names asked for at once. */
export const nameLimit = 20;
/** Only the size class of the estimates, so that the names belong to the gaps that are counted beside them. */
export const gapRequest = (where: Cube, size: SizeClass, continueAt?: string): SearchRequest => ({
	path: gapsPath, body: { bounds: bounds(where), size_classes: [size], limit: nameLimit, ...continueAt !== undefined && { continue_at: continueAt } },
});

/** A mean and the range that should have the truth in it four times out of five. */
export interface Range { expected: number; low: number; high: number }
export type State = "estimated" | "insufficient" | "unavailable";
export interface Potential extends Cube {
	/** Address of number zero, as a decimal string. It names the cube and its size class. */
	id: string;
	state: State;
	/** Undefined if the records were not read. Zero means that they have no system. */
	known?: number;
	highest?: number;
	gaps?: number;
	/** Every system that is not known, so with the gaps. */
	additional?: Range;
	/** Those with a number above the highest known one, so without the gaps. */
	beyond?: Range;
	supported?: boolean;
	reason?: string;
	/** How many completely reported neighbors the estimate goes by, and which share of their systems is reported. */
	neighbors?: number;
	reportedShare?: number;
}
export interface Estimates { cubes: Potential[]; readAt?: string; newestReportAt?: string; model?: number }

type Raw = Readonly<Record<string, unknown>>;
const record = (value: unknown): Raw => typeof value === "object" && value !== null && !Array.isArray(value) ? value as Raw : {};
const finite = (value: unknown) => typeof value === "number" && Number.isFinite(value) && value >= 0 ? value : undefined;
const text = (value: unknown) => typeof value === "string" && value ? value : undefined;
const list = (value: unknown): unknown[] => Array.isArray(value) ? value : [];
const cube = (value: unknown): Cube | undefined => {
	const [low, high] = [record(value).low_ly, record(value).high_ly].map(corner => list(corner).filter((at): at is number => typeof at === "number" && Number.isFinite(at)));
	return low.length === 3 && high.length === 3 ? { low: low as unknown as Corner, high: high as unknown as Corner } : undefined;
};
const range = (value: unknown): Range | undefined => {
	const [expected, low, high] = [record(value).expected, record(value).low, record(value).high].map(finite);
	return expected !== undefined && low !== undefined && high !== undefined ? { expected, low, high } : undefined;
};

/** Reads an answer. A cube without numbers that fit its state counts as not read, never as empty. */
export function parseEstimates(payload: unknown): Estimates {
	const answer = record(payload);
	return {
		readAt: text(answer.read_at), newestReportAt: text(answer.newest_report_at), model: finite(answer.model),
		cubes: list(answer.boxels).flatMap((item): Potential[] => {
			const row = record(item), where = cube(row.bounds), id = text(row.first_address), evidence = record(row.evidence);
			if (!where || !id) return [];
			const known = finite(row.known_systems), gaps = finite(row.numbered_gaps);
			const additional = range(row.additional), beyond = range(row.beyond_numbers);
			if (known === undefined || gaps === undefined || row.state === "estimated" && !(additional && beyond) || row.state !== "estimated" && row.state !== "insufficient") {
				return [{ ...where, id, state: "unavailable" }];
			}
			return [{
				...where, id, known, gaps, highest: finite(row.highest_number),
				neighbors: finite(evidence.complete_neighbors), reportedShare: finite(evidence.reported_share),
				...row.state === "estimated" ? { state: "estimated", additional, beyond, supported: row.confidence === "supported" }
					: { state: "insufficient", reason: text(row.reason) },
			}];
		}),
	};
}

export interface Summary {
	estimated: number;
	/** Of the estimated cubes, those with little evidence. */
	unsure: number;
	insufficient: number;
	unavailable: number;
	known: number;
	/** Expected systems in the cubes with an estimate, with the gaps in their numbers. */
	additional: number;
	beyond: number;
	/** Gaps that are part of `additional`. */
	gaps: number;
	/** Gaps in cubes without an estimate. No sum has them. */
	otherGaps: number;
}

/**
 * Sums over cubes of one size class. A gap is part of the estimate of its cube, so it is
 * never added to it. The ranges of the cubes cannot be added, and there is no sum of them.
 */
export function summarize(cubes: readonly Potential[]): Summary {
	const sum: Summary = { estimated: 0, unsure: 0, insufficient: 0, unavailable: 0, known: 0, additional: 0, beyond: 0, gaps: 0, otherGaps: 0 };
	for (const { state, supported, known = 0, gaps = 0, additional, beyond } of cubes) {
		sum[state]++;
		sum.known += known;
		if (state !== "estimated") sum.otherGaps += gaps;
		else {
			if (!supported) sum.unsure++;
			sum.gaps += gaps;
			sum.additional += additional!.expected;
			sum.beyond += beyond!.expected;
		}
	}
	return sum;
}

export type Band = "high" | "some" | "low";
/** Estimated additional systems per cube where the two upper bands begin. */
export const bandFrom = { high: 10, some: 2 } as const;
/** The same yellow, orange, purple and gray as for ages, at fixed numbers instead of a ramp. */
export const bandColors: Readonly<Record<Band | "insufficient", string>> = { high: ageStops[0], some: "#f08a3c", low: "#8f6fe0", insufficient: unknownColor };
export const bandOf = ({ state, additional }: Potential): Band | undefined =>
	state !== "estimated" ? undefined : additional!.expected >= bandFrom.high ? "high" : additional!.expected >= bandFrom.some ? "some" : "low";

/** Highest estimates first. Those with little evidence follow the supported ones, whatever their number. */
export const ranked = (cubes: readonly Potential[]) => cubes.filter(({ state }) => state === "estimated")
	.sort((a, b) => Number(b.supported) - Number(a.supported) || b.additional!.expected - a.additional!.expected || (a.id < b.id ? -1 : 1));

/** What the game may call the missing systems of one cube. */
export interface Names {
	cubes: { where: Cube; candidates: { address: string; number: number; names: string[] }[] }[];
	complete: boolean;
	/** Where the next page starts. */
	continueAt?: string;
	/** Parts of the region that took too long to read. */
	unread: number;
	/** The class is so large that only its lowest numbers were looked at. */
	limited: boolean;
}

export function parseNames(payload: unknown): Names {
	const answer = record(payload);
	return {
		cubes: list(answer.boxels).flatMap(item => {
			const row = record(item), where = cube(row.bounds);
			const candidates = list(row.candidates).flatMap(found => {
				const { address, number, proposed_names } = record(found), at = finite(number);
				return typeof address === "string" && at !== undefined ? [{ address, number: at, names: list(proposed_names).filter((name): name is string => typeof name === "string") }] : [];
			});
			return where && candidates.length ? [{ where, candidates }] : [];
		}),
		complete: answer.search_complete === true, continueAt: text(answer.continue_at),
		unread: list(answer.unread).length, limited: list(answer.limited_size_classes).length > 0,
	};
}

// On the map.

const inside = ({ low, high }: Cube, { x, z }: Vec3) => x >= low[0] && x < high[0] && z >= low[2] && z < high[2];
/** The height at which the cubes are drawn. */
const middleOf = ({ low, high }: Cube) => (low[1] + high[1]) / 2;

/** The cube at a point of the screen. All cubes are at one height, so there is only one. */
export function pickCube(cubes: readonly Potential[], p: Projection, pixel: ScreenPoint) {
	const point = cubes.length ? unproject(p, pixel, middleOf(cubes[0])) : undefined;
	return point && cubes.find(cube => inside(cube, point));
}

export interface PotentialDrawing {
	cubes: readonly Potential[];
	/** Where the cubes are or will be. */
	plan?: Plan;
	selected?: Potential;
	/** The cubes are of an earlier view, and new ones are on the way. */
	waiting: boolean;
}

/**
 * Draws the cubes under the names and marks: filled for an estimate, hollow for one with
 * little evidence, gray with a stroke through it where there is too little for any, and
 * only a broken outline where the records were not read. So no state is told by color alone.
 */
export function drawPotential(ctx: CanvasRenderingContext2D, p: Projection, mode: Camera["mode"], { cubes, plan, selected, waiting }: PotentialDrawing) {
	/** Part of a cube's edge between it and the next one. */
	const gap = 0.04;
	const face = ({ low, high }: Cube, y: number, inset = 0) => {
		const by = (high[0] - low[0]) * inset;
		const corners = [[low[0] + by, low[2] + by], [high[0] - by, low[2] + by], [high[0] - by, high[2] - by], [low[0] + by, high[2] - by]]
			.map(([x, z]) => project(p, { x, y, z }));
		return corners.every(corner => corner && Math.abs(corner.x) < 50_000 && Math.abs(corner.y) < 50_000) ? corners as ScreenPoint[] : undefined;
	};
	const trace = (corners: readonly ScreenPoint[]) => {
		corners.forEach(({ x, y }, i) => i ? ctx.lineTo(x, y) : ctx.moveTo(x, y));
		ctx.closePath();
	};
	const paths = new Map<string, { color: string; hollow: boolean; state: State; faces: ScreenPoint[][] }>();
	for (const cube of cubes) {
		const corners = face(cube, middleOf(cube), gap);
		if (!corners) continue;
		const color = bandColors[bandOf(cube) ?? "insufficient"], hollow = cube.state !== "estimated" || !cube.supported;
		const key = `${color} ${hollow} ${cube.state}`;
		if (!paths.has(key)) paths.set(key, { color, hollow, state: cube.state, faces: [] });
		paths.get(key)!.faces.push(corners);
	}
	for (const { color, hollow, state, faces } of paths.values()) {
		ctx.beginPath();
		faces.forEach(trace);
		ctx.fillStyle = ctx.strokeStyle = color;
		ctx.lineWidth = 1.5;
		if (state !== "unavailable") {
			ctx.globalAlpha = (hollow ? 0.1 : 0.5) * (waiting ? 0.5 : 1);
			ctx.fill();
		}
		if (state === "insufficient") for (const [a, , c] of faces) {
			ctx.moveTo(a.x, a.y);
			ctx.lineTo(c.x, c.y);
		}
		ctx.globalAlpha = (state === "estimated" ? 0.9 : 0.6) * (waiting ? 0.5 : 1);
		ctx.setLineDash(state === "unavailable" ? [3, 4] : []);
		ctx.stroke();
	}
	ctx.globalAlpha = 1;
	/** The edges of a box: in 2D one face, in 3D all of it, so that its height shows. */
	const outline = (box: Cube, color: string, width: number, dash: number[]) => {
		const [bottom, top] = [face(box, box.low[1]), face(box, box.high[1])];
		if (!bottom || !top) return;
		ctx.beginPath();
		trace(top);
		if (mode === "3d") {
			trace(bottom);
			top.forEach((corner, i) => {
				ctx.moveTo(corner.x, corner.y);
				ctx.lineTo(bottom[i].x, bottom[i].y);
			});
		}
		ctx.strokeStyle = color;
		ctx.lineWidth = width;
		ctx.setLineDash(dash);
		ctx.stroke();
	};
	if (plan) outline(plan, unknownColor, 1, cubes.length ? [] : [3, 4]);
	if (selected) outline(selected, "#ffffff", 2, []);
	ctx.setLineDash([]);
}
