// Synthetic explorer tiles: encoders and a pyramid builder that
// follows docs/design/GALAXY-EXPLORER.md, for tests only.
import {
	aggregateBuckets, aggregateRecordBytes, alignedAggregateOffset, dayMs, decodeTile, gridSize, headerBytes, heightEdges, leafRecordBytes, type TileFormat,
	maxLeafRecords, maxTileLevel, parseManifest, tileKey, unknownBucket, unknownDay, type Manifest, type Tile, type TileId,
} from "../src/next/explorer/tile-format";

export interface SyntheticSystem { address: bigint; x: number; y: number; z: number; seenDay: number; flags: number }
export interface SyntheticCell { index: number; meanY: number; stdY: number; systems: number; populated: number; ages: readonly number[]; heights?: readonly number[]; unscanned?: readonly number[] }

function header(bytes: ArrayBuffer, format: TileFormat, kind: 1 | 2, tile: TileId, flags: number, childMask: number, systems: bigint, count: number, buckets: number) {
	const view = new DataView(bytes);
	new Uint8Array(bytes).set([0x45, 0x47, 0x54, 0x30 + format]);
	view.setUint8(4, kind);
	view.setUint8(5, tile.level);
	view.setUint8(6, flags);
	view.setUint8(7, childMask);
	view.setUint32(8, tile.x, true);
	view.setUint32(12, tile.z, true);
	view.setBigUint64(16, systems, true);
	view.setUint32(24, count, true);
	view.setUint8(28, buckets);
	return view;
}

/** Leaf bytes; records must already be in ascending address order. */
export function encodeLeaf(tile: TileId, records: readonly SyntheticSystem[], options: { systems?: bigint; format?: TileFormat } = {}) {
	const n = records.length;
	const bytes = new ArrayBuffer(headerBytes + leafRecordBytes * n);
	const systems = options.systems ?? BigInt(n);
	const view = header(bytes, options.format ?? 1, 2, tile, systems > BigInt(n) ? 1 : 0, 0, systems, n, 0);
	records.forEach((record, i) => {
		view.setBigUint64(headerBytes + 8 * i, record.address, true);
		view.setFloat32(headerBytes + 8 * n + 12 * i, record.x, true);
		view.setFloat32(headerBytes + 8 * n + 12 * i + 4, record.y, true);
		view.setFloat32(headerBytes + 8 * n + 12 * i + 8, record.z, true);
		view.setUint16(headerBytes + 20 * n + 2 * i, record.seenDay, true);
		view.setUint8(headerBytes + 22 * n + i, record.flags);
	});
	return bytes;
}

/** Aggregate bytes; cells must be nonempty and in ascending index order. */
export function encodeAggregate(tile: TileId, childMask: number, cells: readonly SyntheticCell[]) {
	const n = cells.length;
	const a = alignedAggregateOffset(n);
	const profiles: number[] = [];
	const format = cells[0]?.unscanned ? 3 : cells[0]?.heights ? 2 : 1;
	for (const cell of cells) for (const heights of [cell.heights, cell.unscanned]) if (heights) {
		const runs = profiles.push(0) - 1;
		for (let b = 0; b < heights.length;) {
			if (!heights[b]) { b++; continue; }
			profiles[runs]++;
			const length = profiles.push(b, 0) - 1;
			while (heights[b]) {
				const count = heights[b++];
				profiles[length]++;
				profiles.push(count & 255, count >>> 8 & 255, count >>> 16 & 255, count >>> 24);
			}
		}
	}
	const bytes = new ArrayBuffer(a + aggregateRecordBytes * n + profiles.length);
	const systems = cells.reduce((total, cell) => total + BigInt(cell.systems), 0n);
	const view = header(bytes, format, 1, tile, 0, childMask, systems, n, aggregateBuckets);
	new Uint8Array(bytes, a + aggregateRecordBytes * n).set(profiles);
	cells.forEach((cell, i) => {
		view.setUint16(headerBytes + 2 * i, cell.index, true);
		view.setFloat32(a + 4 * i, cell.meanY, true);
		view.setFloat32(a + 4 * n + 4 * i, cell.stdY, true);
		view.setUint32(a + 8 * n + 4 * i, cell.systems, true);
		view.setUint32(a + 12 * n + 4 * i, cell.populated, true);
		for (let b = 0; b < aggregateBuckets; b++) view.setUint32(a + 16 * n + 4 * (b * n + i), cell.ages[b] ?? 0, true);
	});
	return bytes;
}

const months = [1, 2, 3, 4, 6, 9, 12, 18, 24, 36, 60];

/** UTC midnight `m` calendar months before `midnight`, clamping the day of month. */
export function monthsBefore(midnight: string, m: number) {
	const date = new Date(midnight);
	const total = date.getUTCFullYear() * 12 + date.getUTCMonth() - m;
	const year = Math.floor(total / 12);
	const month = total - year * 12;
	const last = new Date(Date.UTC(year, month + 1, 0)).getUTCDate();
	return new Date(Date.UTC(year, month, Math.min(date.getUTCDate(), last))).toISOString().replace(".000Z", "Z");
}

export const fixtureMidnight = "2026-12-13T00:00:00Z";
export const dayEpoch = "2014-01-01T00:00:00Z";
export const dayOf = (instant: string) => Math.floor((Date.parse(instant) - Date.parse(dayEpoch)) / dayMs);

export function manifestJson(overrides: Record<string, unknown> = {}) {
	return {
		root: { x0: -65536, z0: -32768, edge_ly: 131072 },
		grid: 64, max_level: 13, leaf_cap: 4096,
		day_epoch: dayEpoch,
		age_months: months,
		age_edges: months.map(m => monthsBefore(fixtureMidnight, m)),
		systems: "0", outside: "0", without_coordinates: "0",
		y: { min: -5000, max: 5000 },
		tiles: { aggregate: 0, leaf: 0 },
		payload_bytes: "0",
		...overrides,
	};
}

/** Age bucket 0–12 of a leaf day under a manifest. */
export function bucketOf(manifest: Manifest, day: number) {
	if (day === unknownDay) return unknownBucket;
	let bucket = 0;
	while (bucket < manifest.ageEdgeDays.length && day < manifest.ageEdgeDays[bucket]) bucket++;
	return bucket;
}

export interface Pyramid {
	manifest: Manifest;
	manifestJson: ReturnType<typeof manifestJson>;
	bytes: Map<string, ArrayBuffer>;
	tiles: Map<string, Tile>;
	lookup: (key: string) => Tile | "absent";
	loadTile: (key: string) => Promise<Tile | "absent">;
	loads: string[];
	placed: SyntheticSystem[];
}

/**
 * Builds a consistent pyramid: a node with at most `leafCap` systems or at
 * `maxLevel` is a leaf (truncated to the lowest `maxLeafRecords` addresses),
 * otherwise an aggregate whose cells summarize every system below it. With a
 * `weight`, every system counts that many times, so that few can stand for many.
 */
export function buildPyramid(systems: readonly SyntheticSystem[], options: { format?: TileFormat; leafCap?: number; maxLevel?: number; maxLeafRecords?: number; y?: { min: number; max: number }; weight?: number } = {}): Pyramid {
	const format = options.format ?? 1;
	const leafCap = options.leafCap ?? 4096;
	const maxLevel = options.maxLevel ?? maxTileLevel, weight = options.weight ?? 1;
	const leafLimit = options.maxLeafRecords ?? maxLeafRecords;
	const json = manifestJson({ ...format >= 2 && { height_edges_ly: heightEdges }, ...format >= 3 && { unscanned: "0", unscanned_check: "bodies" }, leaf_cap: leafCap, max_level: maxLevel, ...options.y && { y: options.y } });
	const manifest = parseManifest(json, format);
	const { x0, z0, edgeLy } = manifest.root;
	const placed = systems.filter(s => s.x >= x0 && s.x < x0 + edgeLy && s.z >= z0 && s.z < z0 + edgeLy)
		.sort((a, b) => a.address < b.address ? -1 : a.address > b.address ? 1 : 0);
	const bytes = new Map<string, ArrayBuffer>();
	const counts = { aggregate: 0, leaf: 0 };
	const visit = (tile: TileId, members: SyntheticSystem[]) => {
		const edge = edgeLy / 2 ** tile.level;
		const minX = x0 + tile.x * edge;
		const minZ = z0 + tile.z * edge;
		if (members.length <= leafCap || tile.level === maxLevel) {
			// Before format 3, no bit says that a system has no scan.
			const kept = members.slice(0, leafLimit).map(system => format >= 3 ? system : { ...system, flags: system.flags & 3 });
			bytes.set(tileKey(tile), encodeLeaf(tile, kept, { format, systems: BigInt(members.length * weight) }));
			counts.leaf++;
			return;
		}
		const cell = edge / gridSize;
		const sums = new Map<number, { n: number; sum: number; squares: number; populated: number; ages: number[]; ys: number[]; unscanned: number[] }>();
		const children: SyntheticSystem[][] = [[], [], [], []];
		for (const system of members) {
			const cx = Math.min(gridSize - 1, Math.floor((system.x - minX) / cell));
			const cz = Math.min(gridSize - 1, Math.floor((system.z - minZ) / cell));
			const index = cz * gridSize + cx;
			let entry = sums.get(index);
			if (!entry) sums.set(index, entry = { n: 0, sum: 0, squares: 0, populated: 0, ages: Array(aggregateBuckets).fill(0), ys: [], unscanned: [] });
			entry.n++;
			entry.ys.push(system.y);
			if (system.flags & 4) entry.unscanned.push(system.y);
			entry.sum += system.y;
			if (system.flags & 2) entry.populated++;
			entry.ages[bucketOf(manifest, system.seenDay)]++;
			children[(cz >= gridSize / 2 ? 2 : 0) + (cx >= gridSize / 2 ? 1 : 0)].push(system);
		}
		const cells = [...sums.entries()].sort((a, b) => a[0] - b[0]).map(([index, entry]) => {
			const mean = entry.sum / entry.n;
			const variance = entry.ys.reduce((total, y) => total + (y - mean) ** 2, 0) / entry.n;
			const profile = (ys: readonly number[]) => {
				const counts: number[] = Array(heightEdges.length + 1).fill(0);
				for (const y of ys) counts[heightEdges.filter(edge => edge <= y).length] += weight;
				return counts;
			};
			return { index, heights: format >= 2 ? profile(entry.ys) : undefined, unscanned: format >= 3 ? profile(entry.unscanned) : undefined, meanY: mean, stdY: Math.sqrt(variance), systems: entry.n * weight, populated: entry.populated * weight, ages: entry.ages.map(count => count * weight) };
		});
		let mask = 0;
		children.forEach((child, i) => { if (child.length) mask |= 1 << i; });
		bytes.set(tileKey(tile), encodeAggregate(tile, mask, cells));
		counts.aggregate++;
		children.forEach((child, i) => {
			if (child.length) visit({ level: tile.level + 1, x: 2 * tile.x + (i & 1), z: 2 * tile.z + (i >> 1) }, child);
		});
	};
	visit({ level: 0, x: 0, z: 0 }, placed);
	json.systems = String(placed.length * weight);
	json.outside = String(systems.length - placed.length);
	json.tiles = counts;
	if (format >= 3) Object.assign(json, { unscanned: String(placed.filter(({ flags }) => flags & 4).length * weight) });
	const tiles = new Map<string, Tile>();
	for (const [key, value] of bytes) tiles.set(key, decodeTile(value, undefined, format));
	const loads: string[] = [];
	const lookup = (key: string) => tiles.get(key) ?? "absent";
	return {
		manifest: parseManifest(json, format), manifestJson: json, bytes, tiles, lookup, loads, placed,
		loadTile: async key => {
			loads.push(key);
			return lookup(key);
		},
	};
}

/** Deterministic 32-bit generator. */
export function random(seed: number) {
	let state = seed >>> 0;
	return () => {
		state = (state + 0x6d2b79f5) >>> 0;
		let t = state;
		t = Math.imul(t ^ (t >>> 15), t | 1);
		t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
		return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
	};
}

const snap = (value: number) => Math.round(value * 32) / 32;

/**
 * A galaxy-like population: a dense bubble around Sol, a cluster near
 * Colonia, a disc around the core and a sparse halo. Coordinates are
 * multiples of 1/32 ly; about 2% of ages are unknown.
 */
export function syntheticGalaxy(count: number, seed = 1): SyntheticSystem[] {
	const next = random(seed);
	const gauss = () => Math.sqrt(-2 * Math.log(1 - next())) * Math.cos(2 * Math.PI * next());
	const today = dayOf(fixtureMidnight);
	const systems: SyntheticSystem[] = [];
	for (let i = 0; i < count; i++) {
		const kind = next();
		let x: number, y: number, z: number;
		if (kind < 0.35) [x, y, z] = [gauss() * 120, gauss() * 60, gauss() * 120];
		else if (kind < 0.45) [x, y, z] = [-9530 + gauss() * 300, -910 + gauss() * 80, 19808 + gauss() * 300];
		else if (kind < 0.95) {
			const radius = Math.sqrt(next()) * 40000;
			const angle = next() * 2 * Math.PI;
			[x, y, z] = [radius * Math.cos(angle), gauss() * 400, 25900 + radius * Math.sin(angle)];
		} else [x, y, z] = [(next() - 0.5) * 120000, gauss() * 1500, (next() - 0.3) * 110000];
		const seen = next();
		const seenDay = seen < 0.02 ? unknownDay : Math.max(0, today - Math.floor(next() ** 2 * 3000));
		const address = BigInt(i + 1) * 0x9e3779b97f4a7c15n % (1n << 64n);
		systems.push({ address, x: snap(x), y: snap(y), z: snap(z), seenDay, flags: next() < 0.1 ? 3 : next() < 0.5 ? 1 : 0 });
	}
	return systems;
}

/**
 * Marks systems without a scan: few of them in the crowd around Sol and along a busy way to Colonia,
 * and elsewhere between a tenth and nearly all, in pockets thousands of light years wide. Nobody ever
 * dated two of five, because they are known from plotted routes alone.
 */
export function withUnscanned(systems: readonly SyntheticSystem[], seed = 11): SyntheticSystem[] {
	const next = random(seed);
	return systems.map(system => {
		const { x, y, z } = system;
		const along = Math.max(0, Math.min(1, (x * -9530 + z * 19808) / (9530 ** 2 + 19808 ** 2)));
		const busy = Math.hypot(x, y, z) < 800 || Math.hypot(x + 9530 * along, z - 19808 * along) < 700;
		const pocket = 0.5 + 0.25 * (Math.sin(x / 1900 + Math.cos(z / 2700)) + Math.sin(z / 2300 + y / 260));
		if (next() >= (busy ? 0.04 : 0.1 + 0.85 * pocket ** 2)) return system;
		return { ...system, flags: system.flags & 1 | 4, seenDay: next() < 0.4 ? unknownDay : system.seenDay };
	});
}

/** What `read-systems` answers for a system of which only a plotted route is known. */
export const routeRow = (address: string) => ({
	address, name: `Synthuea ${address}`, position_ly: [0, 0, 0], star_class: "K", body_count: null, population: null,
	updated_at: null, society_at: null, factions_at: null, power_at: null, known_bodies: 0, bodies: null, known_stations: 0, stations: null,
});

let shared: Pyramid | undefined;
/** 200,000 synthetic systems with a 512-system leaf cap, built once per test process. */
export const sharedPyramid = () => shared ??= buildPyramid(syntheticGalaxy(200_000), { leafCap: 512 });
