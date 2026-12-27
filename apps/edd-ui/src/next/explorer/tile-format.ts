// Explorer tile formats 1 to 3, and pyramid geometry (docs/design/GALAXY-EXPLORER.md,
// "Tile pyramid", "Tile format 1" and "Manifest"). Pure: no DOM, no fetch.

export type TileFormat = 1 | 2 | 3;
export const heightEdges = [
	-4096, -2048, -1536, -1024, -896, -768, -640, -512, -384, -256, -128,
	0, 128, 256, 384, 512, 640, 768, 896, 1024, 1536, 2048, 4096,
] as const;
export const bands = heightEdges.length + 1;
export const headerBytes = 32;
export const gridSize = 64;
export const gridCells = gridSize * gridSize;
export const aggregateBuckets = 13;
export const unknownBucket = 12;
export const unknownDay = 65_535;
export const maxTileLevel = 13;
export const maxLeafRecords = 262_144;
export const dayMs = 86_400_000;
export const leafRecordBytes = 23;
export const aggregateRecordBytes = 16 + 4 * aggregateBuckets;

const littleEndian = new Uint8Array(new Uint16Array([1]).buffer)[0] === 1;

export interface TileId { level: number; x: number; z: number }

export interface Manifest {
	root: { x0: number; z0: number; edgeLy: number };
	grid: number;
	maxLevel: number;
	leafCap: number;
	dayEpoch: string;
	dayEpochMs: number;
	/** Thresholds in calendar months, ascending; `ageEdges[k]` is the edge of `ageMonths[k]`. */
	ageMonths: readonly number[];
	ageEdges: readonly string[];
	ageEdgesMs: readonly number[];
	/** Whole day numbers of the edges, so a leaf day `d` is older than edge `k` when `d < ageEdgeDays[k]`. */
	ageEdgeDays: readonly number[];
	systems: string;
	outside: string;
	withoutCoordinates: string;
	y: { min: number; max: number };
	tiles: { aggregate: number; leaf: number };
	payloadBytes: string;
	/** Format 3 only: how many systems have no scan on file, and what tells them from the others. */
	unscanned?: { systems: string; check: "bodies" | "totals" };
}

export type ExplorerStatus = "available" | "not_built" | "migration_required" | "not_configured" | "unavailable";
export type ExplorerFeed =
	| { status: "available"; generation: string; format: TileFormat; startedAt: string; completedAt: string | null; manifest: Manifest }
	| { status: Exclude<ExplorerStatus, "available"> };

interface TileHeader extends TileId {
	key: string;
	format: TileFormat;
	flags: number;
	truncated: boolean;
	childMask: number;
	systems: bigint;
	count: number;
	buckets: number;
}

export interface LeafTile extends TileHeader {
	kind: "leaf";
	/** Ascending unsigned addresses; format with `addressString`. */
	addresses: BigUint64Array;
	/** `x, y, z` per record, light years. */
	positions: Float32Array;
	/** Days since `manifest.dayEpoch`; `unknownDay` when unknown. */
	seenDays: Uint16Array;
	/** Bit 0 population known, bit 1 population ≥ 1. From format 3 on, bit 2 no scan on file. */
	systemFlags: Uint8Array;
}

export interface AggregateTile extends TileHeader {
	kind: "aggregate";
	/** From format 2 on. Cell-major, 24 unsigned counts per record. */
	heights?: Uint32Array;
	/** From format 3 on. The part of `heights` without a scan on file. */
	unscanned?: Uint32Array;
	/** Ascending cell indices `cz·64 + cx`. */
	cells: Uint16Array;
	meanY: Float32Array;
	stdY: Float32Array;
	counts: Uint32Array;
	populated: Uint32Array;
	/** Bucket-major: bucket `b` of record `i` is `ages[b·count + i]`. */
	ages: Uint32Array;
}

export type Tile = LeafTile | AggregateTile;

export class TileFormatError extends Error {}

const fail = (message: string): never => {
	throw new TileFormatError(message);
};

/**
 * Decodes the uncompressed bytes of a tile in the negotiated format. Typed arrays view the
 * input without copying when it starts on an 8-byte boundary; a misaligned
 * view is copied once. Throws `TileFormatError` on any malformed input.
 */
export function decodeTile(input: ArrayBuffer | ArrayBufferView, expected?: TileId, format: TileFormat = 1): Tile {
	if (!littleEndian) fail("Explorer tiles need a little-endian platform.");
	let buffer: ArrayBuffer;
	let offset = 0;
	if (input instanceof ArrayBuffer) buffer = input;
	else if (input.byteOffset % 8 === 0 && input.buffer instanceof ArrayBuffer) {
		buffer = input.buffer;
		offset = input.byteOffset;
	} else buffer = new Uint8Array(input.buffer, input.byteOffset, input.byteLength).slice().buffer;
	const length = input.byteLength;
	if (length < headerBytes) fail(`Tile is ${length} bytes, shorter than the ${headerBytes}-byte header.`);
	const view = new DataView(buffer, offset, length);
	if (view.getUint32(0) !== 0x45475430 + format) fail(`Tile magic is not EGT${format}.`);
	const kindCode = view.getUint8(4);
	const level = view.getUint8(5);
	const flags = view.getUint8(6);
	const childMask = view.getUint8(7);
	const x = view.getUint32(8, true);
	const z = view.getUint32(12, true);
	const systems = view.getBigUint64(16, true);
	const count = view.getUint32(24, true);
	const buckets = view.getUint8(28);
	if (kindCode !== 1 && kindCode !== 2) fail(`Tile kind ${kindCode} is not 1 (aggregate) or 2 (leaf).`);
	if (level > maxTileLevel) fail(`Tile level ${level} exceeds ${maxTileLevel}.`);
	const side = 2 ** level;
	if (x >= side || z >= side) fail(`Tile index ${x}/${z} is outside level ${level}.`);
	if (expected && (expected.level !== level || expected.x !== x || expected.z !== z))
		fail(`Tile ${level}/${x}/${z} does not match the requested ${tileKey(expected)}.`);
	if (flags & ~1) fail(`Tile flags ${flags} set reserved bits.`);
	if (view.getUint8(29) | view.getUint8(30) | view.getUint8(31)) fail("Tile header reserved bytes are not zero.");
	const header = { key: `${level}/${x}/${z}`, format, level, x, z, flags, truncated: (flags & 1) === 1, childMask, systems, count, buckets };
	const base = offset + headerBytes;
	if (kindCode === 2) {
		if (childMask !== 0) fail("Leaf tile has a child mask.");
		if (buckets !== 0) fail(`Leaf tile declares ${buckets} age buckets.`);
		if (count > maxLeafRecords) fail(`Leaf tile has ${count} records, more than ${maxLeafRecords}.`);
		const expectedLength = headerBytes + leafRecordBytes * count;
		if (length !== expectedLength) fail(`Leaf tile of ${count} records needs ${expectedLength} bytes, got ${length}.`);
		if (header.truncated ? systems <= BigInt(count) : systems !== BigInt(count))
			fail(`Leaf tile counts ${systems} systems for ${count} records${header.truncated ? " but is truncated" : ""}.`);
		if (count === 0 && (level !== 0 || systems !== 0n)) fail("Only an empty root leaf may hold no records.");
		const addresses = new BigUint64Array(buffer, base, count);
		for (let i = 1; i < count; i++) if (addresses[i] <= addresses[i - 1]) fail(`Leaf addresses are not ascending at record ${i}.`);
		const positions = new Float32Array(buffer, base + 8 * count, 3 * count);
		// NaN would pass every screen bound and distance test downstream.
		for (let i = 0; i < positions.length; i++) if (!Number.isFinite(positions[i])) fail(`Leaf record ${Math.floor(i / 3)} has a non-finite coordinate.`);
		const systemFlags = new Uint8Array(buffer, base + 22 * count, count);
		const flagBits = format >= 3 ? 7 : 3;
		for (let i = 0; i < count; i++) if (systemFlags[i] & ~flagBits) fail(`Leaf record ${i} sets reserved flag bits.`);
		return {
			...header, kind: "leaf", addresses, positions,
			seenDays: new Uint16Array(buffer, base + 20 * count, count),
			systemFlags,
		};
	}
	if (header.truncated) fail("Aggregate tile is flagged truncated.");
	if (childMask === 0 || childMask > 15) fail(`Aggregate child mask ${childMask} is not 1–15.`);
	if (level === maxTileLevel) fail("Aggregate tile at the maximum level.");
	if (buckets !== aggregateBuckets) fail(`Aggregate tile declares ${buckets} age buckets, not ${aggregateBuckets}.`);
	if (count === 0 || count > gridCells) fail(`Aggregate tile has ${count} records, not 1–${gridCells}.`);
	const a = alignedAggregateOffset(count);
	const expectedLength = a + aggregateRecordBytes * count;
	if (format >= 2) {
		// The profile of the systems without a scan can be empty.
		const least = format === 2 ? 7 : 8, most = format === 2 ? 99 : 198;
		if (length < expectedLength + least * count || length > expectedLength + most * count) fail("Invalid height profile length.");
	} else if (length !== expectedLength) fail(`Aggregate tile of ${count} records needs ${expectedLength} bytes, got ${length}.`);
	for (let i = headerBytes + 2 * count; i < a; i++) if (view.getUint8(i)) fail("Aggregate padding is not zero.");
	const column = offset + a;
	const tile: AggregateTile = {
		...header, kind: "aggregate",
		cells: new Uint16Array(buffer, base, count),
		meanY: new Float32Array(buffer, column, count),
		stdY: new Float32Array(buffer, column + 4 * count, count),
		counts: new Uint32Array(buffer, column + 8 * count, count),
		populated: new Uint32Array(buffer, column + 12 * count, count),
		ages: new Uint32Array(buffer, column + 16 * count, buckets * count),
	};
	let total = 0n;
	for (let i = 0; i < count; i++) {
		const cell = tile.cells[i];
		if (cell >= gridCells) fail(`Aggregate cell index ${cell} exceeds ${gridCells - 1}.`);
		if (i && cell <= tile.cells[i - 1]) fail(`Aggregate cells are not ascending at record ${i}.`);
		const systemsInCell = tile.counts[i];
		if (systemsInCell === 0) fail(`Aggregate cell ${cell} is empty.`);
		if (tile.populated[i] > systemsInCell) fail(`Aggregate cell ${cell} has more populated systems than systems.`);
		if (!Number.isFinite(tile.meanY[i]) || !(tile.stdY[i] >= 0) || !Number.isFinite(tile.stdY[i]))
			fail(`Aggregate cell ${cell} has a non-finite height summary.`);
		if (!(1 << quadrantOfCell(cell) & childMask)) fail(`Aggregate cell ${cell} lies in a quadrant without a child.`);
		let aged = 0;
		for (let b = 0; b < buckets; b++) aged += tile.ages[b * count + i];
		if (aged !== systemsInCell) fail(`Aggregate cell ${cell} age buckets sum to ${aged}, not ${systemsInCell}.`);
		total += BigInt(systemsInCell);
	}
	if (total !== systems) fail(`Aggregate cells sum to ${total} systems, header says ${systems}.`);
	if (format >= 2) decodeHeights(view, expectedLength, tile, format >= 3);
	return tile;
}

/** Reads the height profiles behind the columns: one per cell, or with `scans` a second one of its systems without a scan. */
function decodeHeights(view: DataView, offset: number, tile: AggregateTile, scans: boolean) {
	const heights = new Uint32Array(tile.count * bands), unscanned = scans ? new Uint32Array(tile.count * bands) : undefined;
	const profile = (into: Uint32Array, base: number, least: number) => {
		if (offset >= view.byteLength) fail("Missing height profile.");
		const runs = view.getUint8(offset++);
		if (runs < least || runs > bands / 2) fail("Invalid height run count.");
		let end = -1, sum = 0;
		for (let r = 0; r < runs; r++) {
			if (offset + 2 > view.byteLength) fail("Short height run.");
			const start = view.getUint8(offset++), length = view.getUint8(offset++);
			if (start <= end || !length || start + length > bands || offset + 4 * length > view.byteLength)
				fail("Invalid or incomplete height run.");
			end = start + length;
			for (let b = start; b < end; b++, offset += 4) {
				const weight = view.getUint32(offset, true);
				if (!weight) fail("Empty band inside height run.");
				into[base + b] = weight;
				sum += weight; // At most 24 u32s, exact in a JS number.
			}
		}
		return sum;
	};
	for (let i = 0; i < tile.count; i++) {
		const base = i * bands;
		if (profile(heights, base, 1) !== tile.counts[i]) fail("Height profile total differs from cell count.");
		if (!unscanned) continue;
		profile(unscanned, base, 0);
		for (let b = base; b < base + bands; b++) if (unscanned[b] > heights[b]) fail("More systems without a scan than systems.");
	}
	if (offset !== view.byteLength) fail("Trailing height profile data.");
	tile.heights = heights;
	tile.unscanned = unscanned;
}

/** Offset `a` of the first aggregate f32 column: `32 + 2n` rounded up to 4. */
export const alignedAggregateOffset = (count: number) => (headerBytes + 2 * count + 3) & ~3;

export const addressString = (addresses: BigUint64Array, index: number) => addresses[index].toString();

// Pyramid geometry.

export const tileKey = ({ level, x, z }: TileId) => `${level}/${x}/${z}`;

export function parseTileKey(key: string): TileId {
	const match = /^(\d{1,2})\/(\d{1,5})\/(\d{1,5})$/.exec(key);
	const id = match && { level: Number(match[1]), x: Number(match[2]), z: Number(match[3]) };
	if (!id || id.level > maxTileLevel || id.x >= 2 ** id.level || id.z >= 2 ** id.level) throw new TileFormatError(`Bad tile key ${key}.`);
	return id;
}

export const tileEdge = (manifest: Manifest, level: number) => manifest.root.edgeLy / 2 ** level;
export const cellEdge = (manifest: Manifest, level: number) => tileEdge(manifest, level) / manifest.grid;

export interface Bounds { minX: number; maxX: number; minZ: number; maxZ: number }

/** Half-open X/Z square `[minX, maxX) × [minZ, maxZ)` of a tile. */
export function tileBounds(manifest: Manifest, { level, x, z }: TileId): Bounds & { edge: number } {
	const edge = tileEdge(manifest, level);
	const minX = manifest.root.x0 + x * edge;
	const minZ = manifest.root.z0 + z * edge;
	return { minX, maxX: minX + edge, minZ, maxZ: minZ + edge, edge };
}

/** Square of cell `cz·64 + cx` within a tile. */
export function cellBounds(manifest: Manifest, tile: TileId, cell: number): Bounds & { edge: number } {
	const { minX, minZ, edge } = tileBounds(manifest, tile);
	const size = edge / manifest.grid;
	const x0 = minX + (cell % manifest.grid) * size;
	const z0 = minZ + Math.floor(cell / manifest.grid) * size;
	return { minX: x0, maxX: x0 + size, minZ: z0, maxZ: z0 + size, edge: size };
}

/** Child `i = dz·2 + dx`. */
export const childId = ({ level, x, z }: TileId, i: number): TileId => ({ level: level + 1, x: 2 * x + (i & 1), z: 2 * z + (i >> 1) });
export const childIds = (tile: TileId) => [0, 1, 2, 3].map(i => childId(tile, i));
export const parentId = ({ level, x, z }: TileId): TileId | undefined =>
	level ? { level: level - 1, x: x >> 1, z: z >> 1 } : undefined;
/** Index of a tile among its parent's children. */
export const childIndex = ({ x, z }: TileId) => (z & 1) * 2 + (x & 1);

/** The 32 × 32 block of a parent's cells that child `i` covers: `cx ∈ [cx0, cx0+32)`, same for z. */
export function childQuadrant(i: number, grid = gridSize) {
	const half = grid / 2;
	return { cx0: (i & 1) * half, cz0: (i >> 1) * half, size: half };
}

/** Quadrant (= child index) holding cell `cz·64 + cx`. */
export const quadrantOfCell = (cell: number, grid = gridSize) =>
	(Math.floor(cell / grid) >= grid / 2 ? 2 : 0) + (cell % grid >= grid / 2 ? 1 : 0);

/** Tile at `level` containing X/Z, or undefined outside the root square. */
export function tileAt(manifest: Manifest, level: number, x: number, z: number): TileId | undefined {
	const edge = tileEdge(manifest, level);
	const tx = Math.floor((x - manifest.root.x0) / edge);
	const tz = Math.floor((z - manifest.root.z0) / edge);
	const side = 2 ** level;
	return tx >= 0 && tz >= 0 && tx < side && tz < side ? { level, x: tx, z: tz } : undefined;
}

/** Epoch milliseconds of a leaf day number, or undefined when unknown. */
export const dayToMs = (manifest: Manifest, day: number) => day === unknownDay ? undefined : manifest.dayEpochMs + day * dayMs;

// Manifest and feed parsing.

type Json = Record<string, unknown>;
const isObject = (value: unknown): value is Json => typeof value === "object" && value !== null && !Array.isArray(value);
const finite = (value: unknown, name: string) => {
	const number = typeof value === "string" && value.trim() !== "" ? Number(value) : value;
	if (typeof number !== "number" || !Number.isFinite(number)) throw new TileFormatError(`Manifest ${name} is not a finite number.`);
	return number;
};
const integer = (value: unknown, name: string, min: number, max: number) => {
	const number = finite(value, name);
	if (!Number.isInteger(number) || number < min || number > max) throw new TileFormatError(`Manifest ${name} is not an integer in ${min}–${max}.`);
	return number;
};
const count = (value: unknown, name: string) => {
	const text = typeof value === "number" && Number.isSafeInteger(value) ? String(value) : value;
	if (typeof text !== "string" || !/^(0|[1-9]\d{0,19})$/.test(text)) throw new TileFormatError(`Manifest ${name} is not a non-negative integer.`);
	return text;
};
const instant = (value: unknown, name: string) => {
	const ms = typeof value === "string" ? Date.parse(value) : NaN;
	if (!Number.isFinite(ms)) throw new TileFormatError(`Manifest ${name} is not a timestamp.`);
	return ms;
};

/** Validates a manifest object from the feed (snake_case JSON) into `Manifest`. */
export function parseManifest(value: unknown, format: TileFormat = 1): Manifest {
	if (!isObject(value) || !isObject(value.root) || !isObject(value.y)) throw new TileFormatError("Manifest is not an object with root and y.");
	const heights = value.height_edges_ly;
	if (format >= 2 && (!Array.isArray(heights) || heights.length !== heightEdges.length || heightEdges.some((edge, i) => edge !== heights[i])))
		fail("Unexpected height_edges_ly.");
	const check = value.unscanned_check;
	if (format >= 3 && check !== "bodies" && check !== "totals") fail("Unknown unscanned_check.");
	const root = { x0: finite(value.root.x0, "root.x0"), z0: finite(value.root.z0, "root.z0"), edgeLy: finite(value.root.edge_ly, "root.edge_ly") };
	if (root.edgeLy <= 0) throw new TileFormatError("Manifest root.edge_ly is not positive.");
	const grid = integer(value.grid, "grid", gridSize, gridSize);
	const maxLevel = integer(value.max_level, "max_level", 0, maxTileLevel);
	const leafCap = integer(value.leaf_cap, "leaf_cap", 1, maxLeafRecords);
	const dayEpoch = typeof value.day_epoch === "string" ? value.day_epoch : "";
	const dayEpochMs = instant(dayEpoch, "day_epoch");
	if (dayEpochMs % dayMs) throw new TileFormatError("Manifest day_epoch is not a UTC midnight.");
	const months = value.age_months;
	const edges = value.age_edges;
	if (!Array.isArray(months) || !Array.isArray(edges) || months.length !== aggregateBuckets - 2 || edges.length !== months.length)
		throw new TileFormatError(`Manifest needs ${aggregateBuckets - 2} age_months and age_edges.`);
	const ageMonths = months.map((month, i) => integer(month, `age_months[${i}]`, 1, 1200));
	const ageEdgesMs = edges.map((edge, i) => instant(edge, `age_edges[${i}]`));
	for (let i = 1; i < ageMonths.length; i++) {
		if (ageMonths[i] <= ageMonths[i - 1]) throw new TileFormatError("Manifest age_months are not ascending.");
		if (ageEdgesMs[i] >= ageEdgesMs[i - 1]) throw new TileFormatError("Manifest age_edges are not descending.");
	}
	// Leaf days classify against the edges only when each edge is a UTC midnight.
	if (ageEdgesMs.some(ms => (ms - dayEpochMs) % dayMs)) throw new TileFormatError("Manifest age_edges are not UTC midnights.");
	const ageEdgeDays = ageEdgesMs.map(ms => Math.ceil((ms - dayEpochMs) / dayMs));
	const y = { min: finite(value.y.min, "y.min"), max: finite(value.y.max, "y.max") };
	if (y.min > y.max) throw new TileFormatError("Manifest y.min exceeds y.max.");
	const tiles = isObject(value.tiles) ? value.tiles : {};
	return {
		root, grid, maxLevel, leafCap, dayEpoch, dayEpochMs, ageMonths, ageEdges: edges as string[], ageEdgesMs, ageEdgeDays,
		systems: count(value.systems ?? "0", "systems"), outside: count(value.outside ?? "0", "outside"),
		withoutCoordinates: count(value.without_coordinates ?? "0", "without_coordinates"), y,
		tiles: { aggregate: integer(tiles.aggregate ?? 0, "tiles.aggregate", 0, Number.MAX_SAFE_INTEGER), leaf: integer(tiles.leaf ?? 0, "tiles.leaf", 0, Number.MAX_SAFE_INTEGER) },
		payloadBytes: count(value.payload_bytes ?? "0", "payload_bytes"),
		...format >= 3 && { unscanned: { systems: count(value.unscanned, "unscanned"), check: check as "bodies" } },
	};
}

const statuses: readonly ExplorerStatus[] = ["available", "not_built", "migration_required", "not_configured", "unavailable"];

/** Validates the `GET /v1/dashboard/galaxy/explorer` response. Parse it with `parseExact` so big integers stay strings. */
export function parseExplorerFeed(value: unknown): ExplorerFeed {
	if (!isObject(value) || !statuses.includes(value.status as ExplorerStatus)) throw new TileFormatError("Explorer feed has no known status.");
	const status = value.status as ExplorerStatus;
	if (status !== "available") return { status };
	const generation = count(value.generation, "generation");
	if (generation === "0") throw new TileFormatError("Explorer generation is zero.");
	const format = integer(value.format, "format", 1, 3) as TileFormat;
	const startedAt = typeof value.started_at === "string" ? value.started_at : "";
	instant(startedAt, "started_at");
	const completedAt = typeof value.completed_at === "string" ? value.completed_at : null;
	if (completedAt !== null) instant(completedAt, "completed_at");
	return { status, generation, format, startedAt, completedAt, manifest: parseManifest(value.manifest, format) };
}

/** Feed path of a tile in a generation. */
export const tilePath = (generation: string, { level, x, z }: TileId) => `/v1/dashboard/galaxy/explorer/tiles/${generation}/${level}/${x}/${z}`;
