// Places near the commander with many stars without a scan close together. DOM-free.
import type { SearchRequest } from "../search-api";
import type { Vec3 } from "./camera";
import type { Lead } from "./expedition/leads";
import { searchTiles, type StaleRow, type TileSearch } from "./stale";
import { readNow, unscannedFinder } from "./unscanned";

/** Stars within this many light years of a star are in its pocket. */
export const pocketLy = 20;
/** How far around the commander the search looks. */
export const pocketReachLy = 250;
const mostPockets = 5, mostStars = 5000, mostTiles = 24;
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
}

/** The pockets around a place. Those whose middle has been scanned since the map was built are left out. */
export async function pocketsNear(search: Pick<TileSearch, "center" | "manifest" | "loadTile">, run: (request: SearchRequest) => Promise<unknown>): Promise<Nearby> {
	const { rows, coveredRadiusLy } = await searchTiles({ ...search, limit: mostStars, tileBudget: mostTiles, reachLy: pocketReachLy }, unscannedFinder);
	const pockets = findPockets(rows), middle = ({ members }: Pocket) => members.slice(0, 3);
	const read = pockets.length ? await readNow(pockets.flatMap(middle).map(({ address }) => address), run) : undefined;
	return {
		withinLy: Math.min(coveredRadiusLy, pocketReachLy),
		pockets: pockets.flatMap(pocket => {
			const star = middle(pocket).find(({ address }) => read?.get(address)?.unscanned !== false);
			if (!star) return [];
			const { address, x, y, z, distance } = star;
			return [{ ...pocket, distanceLy: distance, target: { address, name: read?.get(address)?.lead.name, position: { x, y, z } as Vec3 } }];
		}),
	};
}
