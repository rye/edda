// Systems whose place is known and of which nobody shared a scan. What counts as one is in
// docs/EXPLORATION-POTENTIAL.md. DOM-free.
import { SearchFailure, type SearchRequest } from "../search-api";
import type { Vec3 } from "./camera";
import { noFinds, parseLead, type Lead } from "./expedition/leads";
import { checkRequest } from "./expedition/read";
import { defaultStaleTileBudget, distanceToTile, searchTiles, type Finder, type TileSearch } from "./stale";
import type { Corner, Plan } from "./potential";
import { bands, parseTileKey, quadrantOfCell, unknownBucket, unknownDay, type AggregateTile, type LeafTile, type Manifest } from "./tile-format";

/**
 * Whether a record of a leaf has no scan on file. Before format 3 a tile only knows the
 * systems that nobody ever dated. Most of them are known from plotted routes alone.
 */
export const withoutScan = (tile: LeafTile, i: number) => tile.format >= 3 ? (tile.systemFlags[i] & 4) !== 0
	: tile.seenDays[i] === unknownDay && !(tile.systemFlags[i] & 2);

/** Whether these tiles know every system without a scan, and not only those without a dated visit. */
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

export interface Unscanned extends Lead {
	distanceLy: number;
	/** No report has a time at which somebody was there. */
	undated: boolean;
}
export interface Nearest {
	/** Nearest first. */
	stars: Unscanned[];
	/** The list is short, and there can be more: only this far was everything looked at. Undefined if the map has no more. */
	onlyWithinLy?: number;
	/** A part of the map that matters for the list could not be read, so some can be missing from it. */
	gap: boolean;
	/** Names, classes and later scans could not be read. */
	unread: boolean;
}

/** Systems in the list. */
export const listed = 10;
/** Systems that are looked up first: a few more, because some have been scanned since the map was built. */
const lookedUp = 25;
/** The most that one search looks up, if nearly all of them have been scanned. "Look farther" doubles it, then triples it. */
export const mostLookedUp = 225;
/** The most that one read of the catalog may name. */
const mostRead = 100;

/**
 * The systems nearest to a place that had no scan when the map was built, without those
 * that have one by now. The map gives the places, and the catalog the rest. When too many
 * have been scanned, it goes on with the next ones. `effort` is how often to look farther.
 */
export async function nearestUnscanned({ effort = 1, ...search }: Omit<TileSearch, "limit" | "tileBudget" | "box" | "frontier"> & { effort?: number },
	run: (request: SearchRequest) => Promise<unknown>): Promise<Nearest> {
	const stars: Unscanned[] = [];
	let done = 0, unread = false;
	for (let limit = lookedUp; ; limit = Math.min(limit + mostRead, effort * mostLookedUp)) {
		// From the start, but the tiles are still there.
		const { rows, complete, coveredRadiusLy, absent, truncated } = await searchTiles({ ...search, limit, tileBudget: effort * defaultStaleTileBudget }, unscannedFinder);
		const fresh = rows.slice(done);
		done = rows.length;
		const read = fresh.length ? await readNow(fresh.map(({ address }) => address), run) : new Map<string, Now>();
		unread ||= !read;
		for (const { address, x, y, z, seenDay, distance } of fresh) {
			const now = read?.get(address);
			if (now && !now.unscanned) continue;
			stars.push({
				address, position: { x, y, z }, distanceLy: distance, finds: { ...noFinds, noTotal: true },
				name: now?.lead.name, star: now?.lead.star, seenAt: now?.lead.seenAt, routeOnly: now?.lead.routeOnly, undated: now ? !now.lead.seenAt : seenDay === unknownDay,
			});
		}
		const full = stars.length >= listed, all = complete && rows.length < limit;
		if (!full && !all && !unread && complete && limit < effort * mostLookedUp) continue;
		const farthest = full ? stars[listed - 1].distanceLy : Infinity;
		return {
			stars: stars.slice(0, listed), unread, onlyWithinLy: full || all ? undefined : coveredRadiusLy,
			// In a cell that is too full for the map, there is no telling where the others are.
			gap: truncated || absent.some(key => distanceToTile(search.manifest, search.center, parseTileKey(key)) < farthest),
		};
	}
}

/** What the catalog has about a system now. */
export type Now = { lead: Lead; unscanned: boolean };
type Row = Readonly<Record<string, unknown>>;
const isScan = (body: Row) => body.kind === "star" || body.kind === "planet";
/** The same as `route_only` in docs/GALAXY-SEARCH.md: no report but the place itself. */
const onlyPlace = (row: Row) => row.known_bodies === 0 && row.known_stations === 0 &&
	(["updated_at", "society_at", "factions_at", "power_at", "population", "body_count"] as const).every(fact => row[fact] === null);

/**
 * What the catalog has about these systems now, or undefined if it could not be read. A system still
 * is without a scan if it has no reported number of bodies, no star or planet, and no population.
 */
export async function readNow(addresses: readonly string[], run: (request: SearchRequest) => Promise<unknown>): Promise<Map<string, Now> | undefined> {
	const request = checkRequest(addresses);
	// The arrival star is among the first bodies.
	const answer = await run({ ...request, body: { ...request.body, bodies: true, stations: true, limit: 10 } }).catch((error: unknown) => {
		if (!(error instanceof SearchFailure) || error.reason === "unauthorized") throw error;
	}) as { systems?: unknown } | undefined;
	if (!answer || !Array.isArray(answer.systems)) return;
	return new Map(answer.systems.flatMap(value => {
		const lead = parseLead(value);
		if (!lead) return [];
		const row = value as Row, bodies = Array.isArray(row.bodies) ? row.bodies as Row[] : [];
		const unscanned = row.body_count == null && !(Number(row.population) > 0) && !bodies.some(isScan);
		return [[lead.address, { lead: { ...lead, routeOnly: onlyPlace(row) }, unscanned }] as const];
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
