// Places near the commander with many stars without a scan close together. DOM-free.
import type { SearchRequest } from "../search-api";
import type { Lead } from "./expedition/leads";
import { searchTiles, type StaleRow, type TileSearch } from "./stale";
import { readNow, unscannedFinder, type Now } from "./unscanned";

/** Stars within this many light years of a star are in its pocket. */
export const pocketLy = 20;
/** How far around the commander the search looks. */
export const pocketReachLy = 250;
const mostPockets = 5, mostStars = 5000;
/** Tiles with single systems, and all of them. A place on a corner, such as Sol, needs four ways down to them. */
const mostLeaves = 24, mostTiles = 120;
/** Reads of the catalog, if one middle after the other has been scanned. */
const mostReads = 4;
/** At this distance, a pocket needs twice as many stars as one right here. */
const worthLy = 100;

export interface Pocket {
	/** How many had no scan when the map was built. */
	stars: number;
	distanceLy: number;
	/** Nearest to the middle of the pocket first. */
	members: readonly StaleRow[];
}

/** The best pockets among these stars, which do not share any star. */
export function findPockets(rows: readonly StaleRow[], most = mostPockets): Pocket[] {
	const cell = (value: number) => Math.floor(value / pocketLy), grid = new Map<string, StaleRow[]>();
	for (const row of rows) {
		const key = `${cell(row.x)},${cell(row.y)},${cell(row.z)}`, there = grid.get(key);
		if (there) there.push(row);
		else grid.set(key, [row]);
	}
	const away = (a: StaleRow, b: StaleRow) => Math.hypot(a.x - b.x, a.y - b.y, a.z - b.z);
	const around = (row: StaleRow) => {
		const found: StaleRow[] = [];
		for (let x = -1; x <= 1; x++) for (let y = -1; y <= 1; y++) for (let z = -1; z <= 1; z++)
			for (const other of grid.get(`${cell(row.x) + x},${cell(row.y) + y},${cell(row.z) + z}`) ?? []) if (away(row, other) <= pocketLy) found.push(other);
		return found;
	};
	const ranked = rows.map(row => ({ row, worth: around(row).length / (1 + row.distance / worthLy) })).sort((a, b) => b.worth - a.worth || a.row.distance - b.row.distance);
	const chosen: StaleRow[] = [];
	for (const { row } of ranked) {
		if (chosen.length === most) break;
		if (chosen.every(other => away(row, other) > 2 * pocketLy)) chosen.push(row);
	}
	return chosen.map(row => {
		const members = around(row).sort((a, b) => away(row, a) - away(row, b));
		return { stars: members.length, distanceLy: row.distance, members };
	});
}

export interface NamedPocket extends Pocket {
	/** The system to fly to. It had no scan a moment ago, unless the catalog could not be read. */
	target: Pick<Lead, "address" | "name" | "position">;
}
export interface Nearby {
	pockets: NamedPocket[];
	/** Everything within this many light years was looked at. */
	withinLy: number;
	/** A part of the map around the place could not be read. */
	gap: boolean;
}

/**
 * The pockets around a place. The middle of each is checked with the catalog. Those that have
 * been scanned since the map was built no longer count, and the search for pockets starts again.
 */
export async function pocketsNear(search: Pick<TileSearch, "center" | "manifest" | "loadTile">, run: (request: SearchRequest) => Promise<unknown>): Promise<Nearby> {
	const { rows, coveredRadiusLy, absent, truncated } = await searchTiles({ ...search, limit: mostStars, tileBudget: mostTiles, leafBudget: mostLeaves, reachLy: pocketReachLy }, unscannedFinder);
	let left = rows, pockets = findPockets(left);
	const known = new Map<string, Now | undefined>();
	for (let round = 0; round < mostReads; round++) {
		const asked = pockets.flatMap(({ members }) => members.slice(0, 3)).map(({ address }) => address).filter(address => !known.has(address));
		const read = asked.length ? await readNow(asked, run) : undefined;
		if (!read) break;
		for (const address of asked) known.set(address, read.get(address));
		if (asked.every(address => known.get(address)?.unscanned !== false)) break;
		left = left.filter(({ address }) => known.get(address)?.unscanned !== false);
		pockets = findPockets(left);
	}
	return {
		withinLy: Math.min(coveredRadiusLy, pocketReachLy), gap: truncated || absent.length > 0,
		pockets: pockets.map(pocket => {
			const { address, x, y, z } = pocket.members[0];
			return { ...pocket, target: { address, name: known.get(address)?.lead.name, position: { x, y, z } } };
		}),
	};
}
