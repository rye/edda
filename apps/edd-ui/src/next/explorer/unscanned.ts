// Systems whose place is known and of which nobody shared a scan. What counts as one is in
// docs/EXPLORATION-POTENTIAL.md. DOM-free.
import { SearchFailure, type SearchRequest } from "../search-api";
import type { Vec3 } from "./camera";
import { noFinds, parseLead, type Lead } from "./expedition/leads";
import { checkRequest } from "./expedition/read";
import { searchTiles, type Finder, type TileSearch } from "./stale";
import type { Corner, Plan } from "./potential";
import { bands, quadrantOfCell, unknownBucket, unknownDay, type AggregateTile, type LeafTile, type Manifest } from "./tile-format";

/**
 * Whether a record of a leaf has no scan on file. Before format 3 a tile only knows the
 * systems that nobody ever dated, because they are known from plotted routes alone.
 */
export const withoutScan = (tile: LeafTile, i: number) => tile.format >= 3 ? (tile.systemFlags[i] & 4) !== 0 : tile.seenDays[i] === unknownDay;

/** Whether these tiles know every system without a scan, and not only those from plotted routes. */
export const knowsScans = (manifest?: Manifest) => manifest?.unscanned !== undefined;

function byQuadrant({ cells, count, ages, unscanned }: AggregateTile) {
	const totals = [0, 0, 0, 0];
	for (let i = 0; i < count; i++) {
		const quadrant = quadrantOfCell(cells[i]);
		if (unscanned) for (let b = bands * i; b < bands * (i + 1); b++) totals[quadrant] += unscanned[b];
		else totals[quadrant] += ages[unknownBucket * count + i];
	}
	return totals;
}
export const unscannedFinder: Finder = { quadrants: byQuadrant, matches: withoutScan };

export interface Unscanned extends Lead { distanceLy: number }
export interface Nearest {
	/** Nearest first. */
	stars: Unscanned[];
	/** The search ended before it had enough of them, and nothing nearer than this is missing. */
	onlyWithinLy?: number;
	/** Names, classes and later scans could not be read. */
	unread: boolean;
}

/** Systems in the list. A few more are looked up, because some have been scanned since the map was built. */
export const listed = 10;
const lookedUp = 25;

/**
 * The systems nearest to a place that had no scan when the map was built, without those
 * that have one by now. The map gives the places, and one read of the catalog the rest.
 */
export async function nearestUnscanned(search: Omit<TileSearch, "limit" | "box" | "frontier">, run: (request: SearchRequest) => Promise<unknown>): Promise<Nearest> {
	const { rows, complete, coveredRadiusLy } = await searchTiles({ ...search, limit: lookedUp }, unscannedFinder);
	const onlyWithinLy = complete ? undefined : coveredRadiusLy;
	if (!rows.length) return { stars: [], onlyWithinLy, unread: false };
	const read = await readNow(rows.map(({ address }) => address), run);
	const stars = rows.flatMap(({ address, x, y, z, seenDay, distance }): Unscanned[] => {
		const now = read?.get(address);
		if (now?.scanned) return [];
		return [{
			address, position: { x, y, z }, distanceLy: distance, finds: { ...noFinds, noTotal: true },
			name: now?.lead.name, star: now?.lead.star, seenAt: now?.lead.seenAt, routeOnly: now ? !now.lead.seenAt : seenDay === unknownDay,
		}];
	});
	return { stars: stars.slice(0, listed), onlyWithinLy, unread: !read };
}

/** What the catalog has about these systems now, or undefined if it could not be read. */
export async function readNow(addresses: readonly string[], run: (request: SearchRequest) => Promise<unknown>) {
	const answer = await run(checkRequest(addresses)).catch((error: unknown) => {
		if (!(error instanceof SearchFailure) || error.reason === "unauthorized") throw error;
	}) as { systems?: unknown } | undefined;
	if (!answer || !Array.isArray(answer.systems)) return;
	return new Map(answer.systems.flatMap(row => {
		const lead = parseLead(row);
		return lead ? [[lead.address, { lead, scanned: (row as { body_count?: unknown }).body_count != null }] as const] : [];
	}));
}

/** Where the list begins: a place that somebody pressed on the map, the commander, or the middle of the view. */
export type Near = "spot" | "commander" | "view";
export type Places = Readonly<Partial<Record<Near, Vec3>>> & { view: Vec3 };
/** The chosen place, or the commander's until somebody chooses. */
export const placeOf = (places: Places, chosen?: Near): Near => chosen && places[chosen] ? chosen : places.commander ? "commander" : "view";

/** The box around these, for the planner of a trip, which also looks for fuel and other targets in it. */
export function areaOf(stars: readonly Lead[]): Plan {
	const side = (pick: typeof Math.min, by: number) => (["x", "y", "z"] as const).map(axis => pick(...stars.map(({ position }) => position[axis])) + by) as unknown as Corner;
	return { size: "d", edgeLy: 80, cubes: 0, clipped: false, low: side(Math.min, -10), high: side(Math.max, 10) };
}
/** How far these are apart along the longest side of the box around them. */
export function spanOf(stars: readonly Lead[]) {
	const { low, high } = areaOf(stars);
	return Math.max(...high.map((end, axis) => end - low[axis]));
}
