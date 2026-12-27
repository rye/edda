// Made-up estimates and gaps, in the form that the API gives them. No cube in here is from real records.
import { edgeOf, type SizeClass } from "../src/next/explorer/potential";

type Corner = [number, number, number];
export interface AskedBounds { low_ly: Corner; high_ly: Corner }
export interface Synthetic {
	state?: "estimated" | "insufficient" | "unavailable";
	/** Known numbers of the cube. */
	numbers?: readonly number[];
	/** Systems above the highest known number. */
	beyond?: number;
	confidence?: "supported" | "low";
}

const origin = [-49_985, -40_985, -24_105] as const;
const gapsOf = (numbers: readonly number[]) => numbers.length ? Math.max(...numbers) + 1 - numbers.length : 0;

/** The cubes in the bounds, from low to high x, then y, then z, as in edd-galaxy-search. */
function cubesIn({ low_ly, high_ly }: AskedBounds, size: SizeClass) {
	const edge = edgeOf(size);
	const [xs, ys, zs] = low_ly.map((low, axis) => {
		const first = Math.floor((low - origin[axis]) / edge), last = Math.ceil((high_ly[axis] - origin[axis]) / edge) - 1;
		return Array.from({ length: last - first + 1 }, (_, i) => origin[axis] + (first + i) * edge);
	});
	return xs.flatMap(x => ys.flatMap(y => zs.map((z): AskedBounds => ({ low_ly: [x, y, z], high_ly: [x + edge, y + edge, z + edge] }))));
}
const level = (size: SizeClass) => "abcdefgh".indexOf(size);
/** A stand-in for a real address: different for every cube and number, and larger than a JavaScript number is exact for. */
const addressOf = ({ low_ly }: AskedBounds, size: SizeClass, number: number) =>
	low_ly.reduce((sum, at, axis) => sum * 100_000n + BigInt(at - origin[axis]), BigInt(number + 1)).toString() + level(size);

/** The answer to `boxel-estimates`, with what `at` says about the cube around a middle. */
export function estimatesAnswer(body: Record<string, unknown>, at: (middle: Corner, size: SizeClass) => Synthetic) {
	const { bounds, size_class } = body as { bounds: AskedBounds; size_class: SizeClass };
	const totals = { estimated: 0, insufficient: 0, unavailable: 0 };
	const evidence = { neighbors: 146, used_neighbors: 120, complete_neighbors: 61.5, numbers: 840, reported_share: 0.42, systems_per_boxel: 9.1 };
	const boxels = cubesIn(bounds, size_class).map(cube => {
		const middle = cube.low_ly.map((low, axis) => (low + cube.high_ly[axis]) / 2) as Corner;
		const { state = "estimated", numbers = [], beyond = 0, confidence = "supported" } = at(middle, size_class);
		totals[state]++;
		const gaps = gapsOf(numbers), base = { first_address: addressOf(cube, size_class, 0), size_class, bounds: cube, state };
		if (state === "unavailable") return { ...base, known_systems: null, highest_number: null, numbered_gaps: null };
		const facts = { ...base, known_systems: numbers.length, highest_number: numbers.length ? Math.max(...numbers) : null, numbered_gaps: gaps };
		if (state === "insufficient") return { ...facts, reason: "unknown_reporting", evidence: { ...evidence, numbers: 3, reported_share: null } };
		const range = (more: number) => ({ expected: beyond + more, low: Math.floor(beyond * 0.6) + more, high: Math.ceil(beyond * 1.5) + more });
		return { ...facts, beyond_numbers: range(0), additional: range(gaps), confidence, evidence };
	});
	const isRead = totals.estimated + totals.insufficient > 0;
	return { boxels, totals, model: 1, read_at: isRead ? "2026-12-26T12:00:00Z" : null, newest_report_at: isRead ? "2026-12-26T11:30:00Z" : null, note: "" };
}

/** The answer to `boxel-gaps` for the same cubes. A page has as many candidates as asked for. */
export function gapsAnswer(body: Record<string, unknown>, at: (middle: Corner, size: SizeClass) => Synthetic) {
	const { bounds, size_classes: [size], limit, continue_at } = body as { bounds: AskedBounds; size_classes: SizeClass[]; limit: number; continue_at?: string };
	const all = cubesIn(bounds, size).flatMap(cube => {
		const { numbers = [] } = at(cube.low_ly.map((low, axis) => (low + cube.high_ly[axis]) / 2) as Corner, size);
		return Array.from({ length: numbers.length ? Math.max(...numbers) : 0 }, (_, number) => number).filter(number => !numbers.includes(number))
			.map(number => ({ cube, number, address: addressOf(cube, size, number) }));
	});
	const start = continue_at ? all.findIndex(({ address }) => address === continue_at) : 0;
	const page = all.slice(start, start + limit), next = all[start + limit];
	const boxels = [...Map.groupBy(page, ({ cube }) => cube)].map(([cube, found]) => ({
		name: `Synthuea AB-C ${size}4-`, size_class: size, bounds: cube,
		candidates: found.map(({ number, address }) => ({ number, address, proposed_names: [`Synthuea AB-C ${size}4-${number}`], reason: "" })),
	}));
	return { boxels, unread: [], limited_size_classes: [], search_complete: !next, stopped_by: next ? "limit" : null, continue_at: next?.address ?? null, note: "" };
}

/**
 * A synthetic neighborhood: many systems without reports at high X, a thin and well reported
 * part at low X, a strip of little evidence between them, and nobody anywhere at high Z.
 */
export function neighborhood([x, , z]: Corner): Synthetic {
	if (z > 500) return { state: "insufficient" };
	const some = Math.abs(Math.floor(x / 40) * 3 + Math.floor(z / 40) * 7) % 5;
	if (x < -40) return { numbers: [0, 1], beyond: 0.2 + some / 10 };
	if (x < 180) return { numbers: [0, 2, 3], beyond: 3 + some, confidence: some < 2 ? "low" : "supported" };
	return some === 4 ? { numbers: [], beyond: 15 } : { numbers: [0, 1, 3, 5], beyond: 11 + some * 3 };
}
