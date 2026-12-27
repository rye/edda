// "Not seen in N months": thresholds, counts and the best-first search
// ("Staleness search"). Pure; tiles come from a caller-supplied loader.
import { manifestScheme, type AgeThreshold } from "./layers";
import {
	childId, dayMs, gridSize, tileBounds, tileKey, unknownDay,
	type AggregateTile, type LeafTile, type Manifest, type Tile, type TileId,
} from "./tile-format";
import type { Vec3 } from "./camera";

export interface StaleThreshold extends AgeThreshold {
	/** Leaf day numbers below this are older than the threshold. */
	edgeDay: number;
}

/** Threshold for `months` from the manifest, or undefined if it is not one of the manifest's steps. */
export function staleThreshold(manifest: Manifest, months: number): StaleThreshold | undefined {
	const k = manifest.ageMonths.indexOf(months);
	if (k < 0) return;
	return { ...manifestScheme(manifest).thresholds[k], edgeDay: manifest.ageEdgeDays[k] };
}

/** True when a leaf day is known and older than the edge. Unknown never matches. */
export const isStaleDay = (day: number, edgeDay: number) => day !== unknownDay && day < edgeDay;

export function staleInLeaf(tile: LeafTile, edgeDay: number) {
	let total = 0;
	for (let i = 0; i < tile.count; i++) if (isStaleDay(tile.seenDays[i], edgeDay)) total++;
	return total;
}

/** Stale systems per quadrant (child index) of an aggregate tile. */
export function staleByQuadrant(tile: AggregateTile, threshold: Pick<AgeThreshold, "older">) {
	const totals = [0, 0, 0, 0];
	const n = tile.count;
	for (let i = 0; i < n; i++) {
		const cell = tile.cells[i];
		let stale = 0;
		for (const b of threshold.older) stale += tile.ages[b * n + i];
		totals[((cell >> 6) >= gridSize / 2 ? 2 : 0) + ((cell & 63) >= gridSize / 2 ? 1 : 0)] += stale;
	}
	return totals;
}

/** Steps to the next older (`+1`) or newer (`−1`) threshold; null is "no threshold", below the newest. */
export function stepThreshold(values: readonly number[], current: number | null, direction: 1 | -1): number | null {
	const index = current === null ? -1 : values.indexOf(current);
	const next = Math.max(-1, Math.min(values.length - 1, index + direction));
	return next < 0 ? null : values[next];
}

/** Whole calendar months from `fromMs` to `toMs` (0 when not later). */
export function wholeMonths(fromMs: number, toMs: number) {
	const from = new Date(fromMs), to = new Date(toMs);
	let months = (to.getUTCFullYear() - from.getUTCFullYear()) * 12 + to.getUTCMonth() - from.getUTCMonth();
	const shifted = new Date(fromMs);
	shifted.setUTCDate(1);
	shifted.setUTCMonth(from.getUTCMonth() + months);
	const last = new Date(Date.UTC(shifted.getUTCFullYear(), shifted.getUTCMonth() + 1, 0)).getUTCDate();
	shifted.setUTCDate(Math.min(from.getUTCDate(), last));
	if (shifted.getTime() > toMs) months--;
	return Math.max(0, months);
}

/** "21 months", "1 month", "12 days", "today" or "unknown" for a leaf day at a reference instant. */
export function formatAge(seenDay: number, dayEpochMs: number, referenceMs: number) {
	if (seenDay === unknownDay) return "unknown";
	const seenMs = dayEpochMs + seenDay * dayMs;
	const months = wholeMonths(seenMs, referenceMs);
	if (months >= 1) return `${months} month${months === 1 ? "" : "s"}`;
	const days = Math.floor((referenceMs - seenMs) / dayMs);
	return days <= 0 ? "today" : `${days} day${days === 1 ? "" : "s"}`;
}

/** Calendar date of a leaf day, `YYYY-MM-DD`, or undefined when unknown. */
export const formatDay = (seenDay: number, dayEpochMs: number) =>
	seenDay === unknownDay ? undefined : new Date(dayEpochMs + seenDay * dayMs).toISOString().slice(0, 10);

// Best-first search.

export interface StaleRow { address: string; x: number; y: number; z: number; seenDay: number; distance: number }
/** X/Z box, inclusive; optional Y bounds. */
export interface Box { minX: number; maxX: number; minZ: number; maxZ: number; minY?: number; maxY?: number }
export interface FrontierEntry extends TileId { bound: number }
export interface StaleFrontier {
	center: Vec3;
	box?: Box;
	queue: FrontierEntry[];
	/** Found but not yet confirmed rows, nearest first. */
	pending: StaleRow[];
	/** Rows already returned by earlier calls, and the distance of the last one. */
	emitted: number;
	lastDistance: number;
}
export interface TileSearch {
	center: Vec3;
	limit?: number;
	tileBudget?: number;
	/** The most tiles with single systems. The way down to them is short, and does not count. */
	leafBudget?: number;
	manifest: Manifest;
	loadTile: (key: string) => Promise<Tile | "absent">;
	box?: Box;
	/** Nothing farther away than this is looked for, in light years. */
	reachLy?: number;
	/** Continue an earlier search; its center, box, limit and what it looks for must be the same. */
	frontier?: StaleFrontier;
}
export interface StaleSearch extends TileSearch { months: number }
/** What a search looks for: how many there are per quadrant of an aggregate tile, and whether a record of a leaf is one. */
export interface Finder {
	quadrants: (tile: AggregateTile) => readonly number[];
	matches: (tile: LeafTile, record: number) => boolean;
}
export interface StaleResult {
	/** Newly confirmed rows, nearest first (distance, then address). */
	rows: StaleRow[];
	/** True when every row of the full answer has been returned. */
	complete: boolean;
	/**
	 * Every matching system nearer than this has been returned across the chain:
	 * the frontier's nearest bound after a budget stop, the last row's
	 * distance once `limit` rows are held, or Infinity when the tree is exhausted.
	 */
	coveredRadiusLy: number;
	/** Resume point when the tile budget stopped the search, else null. */
	frontier: StaleFrontier | null;
	tilesLoaded: number;
	/** Keys of tiles the loader reported absent; their systems are missing. */
	absent: string[];
	/** True when a visited leaf was truncated, so systems beyond its cap are missing. */
	truncated: boolean;
}

export const defaultStaleLimit = 200;
export const defaultStaleTileBudget = 48;

const compareAddress = (a: string, b: string) => a.length - b.length || (a < b ? -1 : a > b ? 1 : 0);
export const compareRows = (a: StaleRow, b: StaleRow) => a.distance - b.distance || compareAddress(a.address, b.address);
const compareEntries = (a: FrontierEntry, b: FrontierEntry) => a.bound - b.bound || a.level - b.level || a.z - b.z || a.x - b.x;

/** X/Z distance from a point to a tile square: a lower bound on the 3D distance to anything inside. */
export function distanceToTile(manifest: Manifest, center: Vec3, tile: TileId) {
	const { minX, maxX, minZ, maxZ } = tileBounds(manifest, tile);
	const dx = Math.max(minX - center.x, 0, center.x - maxX);
	const dz = Math.max(minZ - center.z, 0, center.z - maxZ);
	return Math.hypot(dx, dz);
}

function intersects(manifest: Manifest, tile: TileId, box?: Box) {
	if (!box) return true;
	const { minX, maxX, minZ, maxZ } = tileBounds(manifest, tile);
	return minX <= box.maxX && maxX >= box.minX && minZ <= box.maxZ && maxZ >= box.minZ;
}

const inBox = (box: Box | undefined, x: number, y: number, z: number) => !box ||
	(x >= box.minX && x <= box.maxX && z >= box.minZ && z <= box.maxZ &&
		(box.minY === undefined || y >= box.minY) && (box.maxY === undefined || y <= box.maxY));

class Heap {
	items: FrontierEntry[];
	constructor(items: FrontierEntry[]) {
		this.items = [...items].sort(compareEntries);
	}
	get size() { return this.items.length; }
	peek() { return this.items[0]; }
	push(entry: FrontierEntry) {
		const items = this.items;
		items.push(entry);
		let i = items.length - 1;
		while (i > 0) {
			const parent = (i - 1) >> 1;
			if (compareEntries(items[parent], items[i]) <= 0) break;
			[items[parent], items[i]] = [items[i], items[parent]];
			i = parent;
		}
	}
	pop() {
		const items = this.items;
		const top = items[0];
		const last = items.pop()!;
		if (items.length) {
			items[0] = last;
			let i = 0;
			for (;;) {
				const left = 2 * i + 1, right = left + 1;
				let least = i;
				if (left < items.length && compareEntries(items[left], items[least]) < 0) least = left;
				if (right < items.length && compareEntries(items[right], items[least]) < 0) least = right;
				if (least === i) break;
				[items[least], items[i]] = [items[i], items[least]];
				i = least;
			}
		}
		return top;
	}
}

/** Nearest systems to `center` that were last seen more than `months` ago. */
export async function searchStale({ months, ...search }: StaleSearch): Promise<StaleResult> {
	const threshold = staleThreshold(search.manifest, months);
	if (!threshold) throw new Error(`${months} months is not one of the manifest's age steps.`);
	return searchTiles(search, {
		quadrants: tile => staleByQuadrant(tile, threshold),
		matches: (tile, i) => isStaleDay(tile.seenDays[i], threshold.edgeDay),
	});
}

/**
 * Nearest matching systems to `center`, best-first over the quadtree. Loads
 * tiles one at a time, at most `tileBudget` per call, and `leafBudget` of them leaves. Children whose
 * quadrant of the parent's cells holds no match are pruned. When
 * the budget stops the walk, `frontier` resumes it and the next call
 * returns the following rows; `limit` counts rows across the whole chain.
 */
export async function searchTiles(search: TileSearch, { quadrants, matches }: Finder): Promise<StaleResult> {
	const { center, manifest, loadTile, box, reachLy = Infinity } = search;
	const limit = search.limit ?? defaultStaleLimit;
	const tileBudget = search.tileBudget ?? defaultStaleTileBudget, leafBudget = search.leafBudget ?? Infinity;
	const root = { level: 0, x: 0, z: 0 };
	const resumed = search.frontier;
	const heap = new Heap(resumed ? resumed.queue : intersects(manifest, root, box) ? [{ ...root, bound: distanceToTile(manifest, center, root) }] : []);
	let pending = resumed ? [...resumed.pending] : [];
	let emitted = resumed?.emitted ?? 0;
	let lastDistance = resumed?.lastDistance ?? 0;
	const rows: StaleRow[] = [];
	const absent: string[] = [];
	let tilesLoaded = 0, leavesLoaded = 0;
	let truncated = false;
	const confirm = (radius: number) => {
		let taken = 0;
		while (taken < pending.length && emitted + taken < limit && pending[taken].distance < radius) taken++;
		rows.push(...pending.slice(0, taken));
		if (taken) lastDistance = pending[taken - 1].distance;
		pending = pending.slice(taken);
		emitted += taken;
	};
	// Rows beyond the `limit − emitted` nearest pending ones can never be returned.
	const cutoff = () => emitted + pending.length >= limit ? Math.min(reachLy, pending[limit - emitted - 1].distance) : reachLy;
	while (heap.size && emitted < limit) {
		const next = heap.peek();
		confirm(next.bound);
		if (emitted >= limit || next.bound > cutoff()) break;
		if (tilesLoaded >= tileBudget || leavesLoaded >= leafBudget) {
			return {
				rows, complete: false, coveredRadiusLy: next.bound, tilesLoaded, absent, truncated,
				frontier: { center, box, queue: [...heap.items], pending, emitted, lastDistance },
			};
		}
		heap.pop();
		const key = tileKey(next);
		tilesLoaded++;
		const tile = await loadTile(key);
		if (tile === "absent") {
			absent.push(key);
			continue;
		}
		if (tile.kind === "aggregate") {
			const found = quadrants(tile);
			for (let i = 0; i < 4; i++) {
				if (!(tile.childMask & 1 << i) || !found[i]) continue;
				const child = childId(tile, i);
				if (!intersects(manifest, child, box)) continue;
				const bound = distanceToTile(manifest, center, child);
				if (bound <= cutoff()) heap.push({ ...child, bound });
			}
			continue;
		}
		leavesLoaded++;
		truncated ||= tile.truncated;
		const found: StaleRow[] = [];
		for (let i = 0; i < tile.count; i++) {
			if (!matches(tile, i)) continue;
			const x = tile.positions[3 * i], y = tile.positions[3 * i + 1], z = tile.positions[3 * i + 2];
			if (!inBox(box, x, y, z)) continue;
			const distance = Math.hypot(x - center.x, y - center.y, z - center.z);
			if (distance <= reachLy) found.push({ address: tile.addresses[i].toString(), x, y, z, seenDay: tile.seenDays[i], distance });
		}
		if (found.length) {
			pending = pending.concat(found).sort(compareRows);
			if (pending.length > limit - emitted) pending.length = limit - emitted;
		}
	}
	confirm(Infinity);
	return {
		rows, complete: true, coveredRadiusLy: emitted >= limit ? lastDistance : reachLy, frontier: null,
		tilesLoaded, absent, truncated,
	};
}
