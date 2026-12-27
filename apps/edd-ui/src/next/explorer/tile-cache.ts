// Tile requests and the decoded-tile cache ("Selection and budgets"): at
// most four view requests at a time and a byte-bounded LRU that spares tiles
// the latest selection read. DOM-free; the caller supplies the fetch.
import { decodeTile, parseTileKey, tilePath, TileFormatError, type Tile, type TileFormat } from "./tile-format";

/** Resolves the uncompressed tile bytes, "absent" for a 404, or rejects. */
export type TileFetch = (path: string, signal: AbortSignal) => Promise<ArrayBuffer | "absent">;

export const tileCacheCapacity = 640;
/** Retained tile buffers. Derived grids and the active drawing have their own storage. */
export const tileCacheBytes = 128 * 1024 * 1024;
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
	private bytes = 0;
	private readonly flights = new Map<string, Flight>();
	private pausedUntil = 0;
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
		readonly format: TileFormat,
		private readonly fetchTile: TileFetch,
		/** Called after a tile is stored or fails. */
		private readonly onChange: () => void = () => {},
		readonly capacity = tileCacheCapacity,
		readonly concurrency = tileConcurrency,
		private readonly now: () => number = () => Date.now(),
		readonly byteLimit = tileCacheBytes,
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
	get retainedBytes() { return this.bytes; }
	get pending() { return this.flights.size + this.queue.length; }
	inFlight() { return [...this.flights.keys()]; }

	/** A quiet view needs a wake-up when its last outstanding read failed.
	 * Never wake for a malformed tile or an abandoned part of the map. */
	retryDelay(keys: readonly string[]) {
		if (!keys.length) return;
		const now = this.now();
		if (this.pausedUntil > now) return this.pausedUntil - now;
		let first = Infinity;
		for (const key of keys) {
			const time = this.retryAt.get(key);
			if (time === undefined || this.flights.has(key)) continue;
			if (time <= now && this.queue.includes(key)) continue;
			first = Math.min(first, time);
		}
		if (Number.isFinite(first)) return Math.max(0, first - now);
	}

	/** Whether any of these tiles failed and has not loaded since. A tile that is
	 * being requested again still counts, and "failed" means no retry will follow. */
	trouble(keys: readonly string[]): "retrying" | "failed" | undefined {
		const failed = keys.map(key => this.retryAt.get(key)).filter(time => time !== undefined);
		return failed.some(Number.isFinite) ? "retrying" : failed.length ? "failed" : undefined;
	}

	/**
	 * Replaces the wanted list, nearest first. Settled views cancel unwanted
	 * work and refill the queue. Moving views start up to two concurrent
	 * reads without queuing speculative work.
	 */
	want(keys: readonly string[], moving = false) {
		if (this.disposed) return;
		// The walk that produced `keys` is now the one whose tiles eviction spares.
		if (this.readSinceWant) {
			this.round++;
			this.readSinceWant = false;
			this.trim();
		}
		const now = this.now();
		const missing = (key: string) => !this.entries.has(key) && !this.flights.has(key) && (this.retryAt.get(key) ?? 0) <= now;
		// Do not keep dispatching the previous pose's queue or repeatedly
		// cancel work the server already started. Sample the latest priorities
		// at each draw, leaving capacity for the final view.
		if (moving) {
			this.queue = [];
			if (now < this.pausedUntil) return;
			const limit = Math.min(this.concurrency, 2);
			for (const key of keys) {
				if (this.flights.size >= limit) break;
				if (missing(key)) this.start(key, false);
			}
			return;
		}
		const wanted = new Set(keys);
		for (const [key, flight] of this.flights) {
			if (flight.pinned || wanted.has(key)) continue;
			flight.controller.abort();
			this.flights.delete(key);
		}
		this.queue = keys.filter(missing);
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
		if (this.now() < this.pausedUntil) return;
		while (!this.disposed && this.flights.size < this.concurrency && this.queue.length) this.start(this.queue.shift()!, false);
	}

	private start(key: string, pinned: boolean): Flight {
		const controller = new AbortController();
		const id = parseTileKey(key);
		const flight = { controller, pinned } as Flight;
		flight.promise = this.fetchTile(tilePath(this.generation, id), controller.signal).then(bytes => {
			const tile = bytes === "absent" ? "absent" as const : decodeTile(bytes, id, this.format);
			if (!controller.signal.aborted && !this.disposed) this.store(key, tile, flight.pinned);
			return tile;
		});
		this.flights.set(key, flight);
		flight.promise.then(() => this.finish(key, flight), error => {
			if (!controller.signal.aborted && !this.disposed) {
				this.failures++;
				this.lastError = error;
				// A busy service rejects the entire queue. Respect the tile
				// endpoint's Retry-After (1 s) across keys, including new poses.
				if (error instanceof Error && "status" in error && error.status === 503) {
					this.pausedUntil = this.now() + 1000;
				}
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
		this.entries.set(key, tile);
		this.bytes += bufferSize(tile);
		// A tile the selection asked for is kept until the next walk can read it.
		if (pinned) this.usedIn.delete(key);
		else this.usedIn.set(key, this.round);
		this.trim();
	}

	private trim() {
		if (this.entries.size <= this.capacity && this.bytes <= this.byteLimit) return;
		// Least recently used first, but never a tile the latest selection read:
		// it would be requested again at once, evicting another tile in turn, and
		// evicting the root blanks the map. A selection that reads more tiles
		// than the capacity holds the cache above it until the view changes.
		for (const [candidate, tile] of this.entries) {
			if ((this.usedIn.get(candidate) ?? -Infinity) >= this.round - 1) continue;
			this.bytes -= bufferSize(tile);
			this.entries.delete(candidate);
			this.usedIn.delete(candidate);
			if (this.entries.size <= this.capacity && this.bytes <= this.byteLimit) break;
		}
	}
}

// Formats 2 and 3 allocate one or two more fixed-width arrays of band counts.
function bufferSize(tile: Tile | "absent") {
	if (tile === "absent") return 0;
	if (tile.kind === "leaf") return tile.positions.buffer.byteLength;
	return tile.cells.buffer.byteLength + (tile.heights?.byteLength ?? 0) + (tile.unscanned?.byteLength ?? 0);
}
