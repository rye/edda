// Tile requests and the decoded-tile cache ("Selection and budgets"): at
// most four requests at a time, aborted when their tile leaves the
// selection, and a 256-entry LRU of decoded tiles that never evicts a tile
// the latest selection read. DOM-free; the caller supplies the fetch.
import { decodeTile, parseTileKey, tilePath, TileFormatError, type Tile } from "./tile-format";

/** Resolves the uncompressed tile bytes, "absent" for a 404, or rejects. */
export type TileFetch = (path: string, signal: AbortSignal) => Promise<ArrayBuffer | "absent">;

export const tileCacheCapacity = 256;
export const tileConcurrency = 4;
/** Delay before a failed tile is requested again. */
export const tileRetryMs = 2000;

interface Flight {
	controller: AbortController;
	promise: Promise<Tile | "absent">;
	/** A pinned flight was asked for by `load` and survives `want`. */
	pinned: boolean;
}

export class TileCache {
	private readonly entries = new Map<string, Tile | "absent">();
	private readonly flights = new Map<string, Flight>();
	private readonly retryAt = new Map<string, number>();
	/** The selection round in which each entry was last read by `lookup` or stored for `want`. */
	private readonly usedIn = new Map<string, number>();
	/** Counts selection rounds: the lookups of one walk, closed by its `want`. */
	private round = 0;
	private readSinceWant = false;
	private queue: string[] = [];
	private disposed = false;
	/** Failed requests since creation, and the most recent failure. */
	failures = 0;
	lastError: unknown;

	constructor(
		readonly generation: string,
		private readonly fetchTile: TileFetch,
		/** Called after a tile is stored or fails. */
		private readonly onChange: () => void = () => {},
		readonly capacity = tileCacheCapacity,
		readonly concurrency = tileConcurrency,
		private readonly now: () => number = () => Date.now(),
	) {}

	/** Synchronous read for `selectTiles`; a hit becomes the most recently used entry. */
	readonly lookup = (key: string): Tile | "absent" | undefined => {
		const value = this.entries.get(key);
		if (value !== undefined) {
			this.entries.delete(key);
			this.entries.set(key, value);
			this.usedIn.set(key, this.round);
			this.readSinceWant = true;
		}
		return value;
	};

	get size() { return this.entries.size; }
	get pending() { return this.flights.size + this.queue.length; }
	inFlight() { return [...this.flights.keys()]; }

	/**
	 * Replaces the wanted list, nearest first. Unpinned requests for tiles no
	 * longer wanted are aborted; new ones start while fewer than
	 * `concurrency` are outstanding.
	 */
	want(keys: readonly string[]) {
		if (this.disposed) return;
		// The walk that produced `keys` is now the one whose tiles eviction spares.
		if (this.readSinceWant) {
			this.round++;
			this.readSinceWant = false;
		}
		const wanted = new Set(keys);
		for (const [key, flight] of this.flights) {
			if (flight.pinned || wanted.has(key)) continue;
			flight.controller.abort();
			this.flights.delete(key);
		}
		const now = this.now();
		this.queue = keys.filter(key => !this.entries.has(key) && !this.flights.has(key) && !((this.retryAt.get(key) ?? 0) > now));
		this.pump();
	}

	/** Loads one tile regardless of the wanted list (the stale search). Rejects on failure. */
	load(key: string): Promise<Tile | "absent"> {
		// Read without `lookup`, so a search's tiles stay evictable.
		const cached = this.entries.get(key);
		if (cached !== undefined) {
			this.entries.delete(key);
			this.entries.set(key, cached);
			return Promise.resolve(cached);
		}
		const flight = this.flights.get(key);
		if (flight) {
			flight.pinned = true;
			return flight.promise;
		}
		this.queue = this.queue.filter(queued => queued !== key);
		return this.start(key, true).promise;
	}

	dispose() {
		this.disposed = true;
		for (const flight of this.flights.values()) flight.controller.abort();
		this.flights.clear();
		this.queue = [];
	}

	private pump() {
		while (!this.disposed && this.flights.size < this.concurrency && this.queue.length) this.start(this.queue.shift()!, false);
	}

	private start(key: string, pinned: boolean): Flight {
		const controller = new AbortController();
		const id = parseTileKey(key);
		const flight = { controller, pinned } as Flight;
		flight.promise = this.fetchTile(tilePath(this.generation, id), controller.signal).then(bytes => {
			const tile = bytes === "absent" ? "absent" as const : decodeTile(bytes, id);
			if (!controller.signal.aborted && !this.disposed) this.store(key, tile, flight.pinned);
			return tile;
		});
		this.flights.set(key, flight);
		flight.promise.then(() => this.finish(key, flight), error => {
			if (!controller.signal.aborted && !this.disposed) {
				this.failures++;
				this.lastError = error;
				// A malformed tile will not improve on a retry within this generation.
				this.retryAt.set(key, error instanceof TileFormatError ? Infinity : this.now() + tileRetryMs);
			}
			this.finish(key, flight);
		});
		return flight;
	}

	private finish(key: string, flight: Flight) {
		if (this.flights.get(key) === flight) this.flights.delete(key);
		if (this.disposed || flight.controller.signal.aborted) return;
		this.pump();
		this.onChange();
	}

	private store(key: string, tile: Tile | "absent", pinned: boolean) {
		this.retryAt.delete(key);
		this.entries.delete(key);
		this.entries.set(key, tile);
		// A tile the selection asked for is kept until the next walk can read it.
		if (pinned) this.usedIn.delete(key);
		else this.usedIn.set(key, this.round);
		if (this.entries.size <= this.capacity) return;
		// Least recently used first, but never a tile the latest selection read:
		// it would be requested again at once, evicting another tile in turn, and
		// evicting the root blanks the map. A selection that reads more tiles
		// than the capacity holds the cache above it until the view changes.
		for (const candidate of this.entries.keys()) {
			if ((this.usedIn.get(candidate) ?? -Infinity) >= this.round - 1) continue;
			this.entries.delete(candidate);
			this.usedIn.delete(candidate);
			if (this.entries.size <= this.capacity) break;
		}
	}
}
