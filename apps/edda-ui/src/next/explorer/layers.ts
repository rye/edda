// A cell layer is anything drawn as a grid of X/Z cells with counts, a
// height summary and an age histogram: an explorer aggregate tile or the
// coverage snapshot's galaxy grid (the fallback when no tiles are built).
import type { DensityGrid } from "../feeds";
import { aggregateBuckets, cellEdge, gridSize, tileBounds, tileKey, unknownBucket, type AggregateTile, type Manifest } from "./tile-format";

export interface AgeThreshold {
	/** Threshold in `unit`s, e.g. 12 months or 30 days. */
	value: number;
	unit: "month" | "day";
	label: string;
	/** Systems last seen before this instant are older than the threshold. */
	edgeMs: number;
	/** Buckets wholly older than the edge; unknown is never included. */
	older: readonly number[];
}

export interface AgeScheme {
	buckets: number;
	unknownBucket: number | null;
	/** Instant ages are measured from, when the source states one. */
	referenceMs: number | null;
	/** Ascending thresholds; empty when the source has no ages. */
	thresholds: readonly AgeThreshold[];
	bucketLabels: readonly string[];
}

export type Counts = Uint32Array | Float64Array;

export interface CellLayer {
	key: string;
	originX: number;
	originZ: number;
	cellLy: number;
	width: number;
	height: number;
	/** Number of nonempty cell records. */
	count: number;
	cellX: Uint16Array;
	cellZ: Uint16Array;
	systems: Counts;
	populated: Counts;
	meanY: Float32Array;
	stdY: Float32Array;
	/** Bucket-major `buckets × count`, or null without ages. */
	ages: Counts | null;
	scheme: AgeScheme;
	/** Record index by `cz·width + cx`, built on first use; −1 when empty. */
	index?: Int32Array;
}

export const noAges: AgeScheme = { buckets: 0, unknownBucket: null, referenceMs: null, thresholds: [], bucketLabels: [] };

const plural = (value: number, unit: string) => `${value} ${unit}${value === 1 ? "" : "s"}`;
const range = (from: number, to: number) => Array.from({ length: to - from }, (_, i) => from + i);

const manifestSchemes = new WeakMap<Manifest, AgeScheme>();

/** Thirteen buckets from the manifest edges; threshold `k` counts buckets `k+1 … 11` as older. */
export function manifestScheme(manifest: Manifest): AgeScheme {
	let scheme = manifestSchemes.get(manifest);
	if (scheme) return scheme;
	const months = manifest.ageMonths;
	const last = months.length;
	scheme = {
		buckets: aggregateBuckets, unknownBucket, referenceMs: null,
		thresholds: months.map((value, k) => ({
			value, unit: "month" as const, label: plural(value, "month"), edgeMs: manifest.ageEdgesMs[k], older: range(k + 1, last + 1),
		})),
		bucketLabels: [
			`< ${plural(months[0], "month")}`,
			...months.slice(1).map((value, k) => `${months[k]}–${value} months`),
			`${months[last - 1]}+ months`, "Unknown",
		],
	};
	manifestSchemes.set(manifest, scheme);
	return scheme;
}

export const snapshotBucketLabels = ["<1 day", "1–7 days", "7–30 days", "30–90 days", "90 days–1 year", "1–3 years", "3+ years", "Unknown"];
const snapshotDays = [[7, "7 days"], [30, "30 days"], [90, "90 days"], [365, "1 year"], [1095, "3 years"]] as const;

/** Schema 2 snapshot buckets: edges 1, 7, 30, 90, 365 and 1,095 days of 24 h before `age_reference`. */
export function snapshotScheme(ageReference: string): AgeScheme {
	const referenceMs = Date.parse(ageReference);
	if (!Number.isFinite(referenceMs)) return noAges;
	return {
		buckets: 8, unknownBucket: 7, referenceMs, bucketLabels: snapshotBucketLabels,
		thresholds: snapshotDays.map(([value, label], k) => ({
			value, unit: "day" as const, label, edgeMs: referenceMs - value * 86_400_000, older: range(k + 2, 7),
		})),
	};
}

/** Layer of a snapshot grid. Schema 1 (or a missing reference) has no ages; Y summaries are zero. */
export function layerFromGrid(grid: DensityGrid, schema: number, ageReference?: string, key = "snapshot"): CellLayer {
	const count = grid.cells.length;
	const scheme = schema >= 2 && ageReference ? snapshotScheme(ageReference) : noAges;
	const layer: CellLayer = {
		key, originX: Number(grid.origin_x), originZ: Number(grid.origin_z), cellLy: Number(grid.cell_ly),
		width: Number(grid.width), height: Number(grid.height), count,
		cellX: new Uint16Array(count), cellZ: new Uint16Array(count),
		systems: new Float64Array(count), populated: new Float64Array(count),
		meanY: new Float32Array(count), stdY: new Float32Array(count),
		ages: scheme.buckets ? new Float64Array(scheme.buckets * count) : null, scheme,
	};
	grid.cells.forEach((cell, i) => {
		layer.cellX[i] = Number(cell[0]);
		layer.cellZ[i] = Number(cell[1]);
		layer.systems[i] = Number(cell[2]);
		layer.populated[i] = Number(cell[3]);
		const ages = cell[4];
		if (layer.ages) for (let b = 0; b < scheme.buckets; b++) layer.ages[b * count + i] = ages ? Number(ages[b]) : 0;
	});
	return layer;
}

const aggregateLayers = new WeakMap<AggregateTile, CellLayer>();

/** Layer of an aggregate tile; shares the tile's typed arrays and is cached per tile. */
export function layerFromAggregate(manifest: Manifest, tile: AggregateTile): CellLayer {
	let layer = aggregateLayers.get(tile);
	if (layer) return layer;
	const { minX, minZ } = tileBounds(manifest, tile);
	const cellX = new Uint16Array(tile.count);
	const cellZ = new Uint16Array(tile.count);
	for (let i = 0; i < tile.count; i++) {
		cellX[i] = tile.cells[i] % gridSize;
		cellZ[i] = tile.cells[i] >> 6;
	}
	layer = {
		key: tileKey(tile), originX: minX, originZ: minZ, cellLy: cellEdge(manifest, tile.level), width: gridSize, height: gridSize,
		count: tile.count, cellX, cellZ, systems: tile.counts, populated: tile.populated, meanY: tile.meanY, stdY: tile.stdY,
		ages: tile.ages, scheme: manifestScheme(manifest),
	};
	aggregateLayers.set(tile, layer);
	return layer;
}

/** Quadrant `dz·2 + dx` of a record; matches the child index for aggregate tiles. */
export const cellQuadrant = (layer: CellLayer, i: number) =>
	(layer.cellZ[i] >= layer.height / 2 ? 2 : 0) + (layer.cellX[i] >= layer.width / 2 ? 1 : 0);

/** Systems in record `i` older than the threshold. */
export function staleCount(layer: CellLayer, i: number, threshold: AgeThreshold) {
	if (!layer.ages) return 0;
	let total = 0;
	for (const b of threshold.older) total += layer.ages[b * layer.count + i];
	return total;
}

export const unknownCount = (layer: CellLayer, i: number) =>
	layer.ages && layer.scheme.unknownBucket !== null ? layer.ages[layer.scheme.unknownBucket * layer.count + i] : layer.systems[i];

/** Mean age position 0 (newest bucket) … 1 (oldest known bucket), or NaN without known ages. */
export function ageValue(layer: CellLayer, i: number) {
	const { ages, scheme } = layer;
	if (!ages || scheme.unknownBucket === null) return NaN;
	const last = scheme.unknownBucket - 1;
	let known = 0, sum = 0;
	for (let b = 0; b <= last; b++) {
		const n = ages[b * layer.count + i];
		known += n;
		sum += n * b;
	}
	return known ? sum / known / last : NaN;
}

export function cellCenter(layer: CellLayer, i: number) {
	return {
		x: layer.originX + (layer.cellX[i] + 0.5) * layer.cellLy,
		y: layer.meanY[i],
		z: layer.originZ + (layer.cellZ[i] + 0.5) * layer.cellLy,
	};
}

/** Record index of the cell containing X/Z, or −1. */
export function cellAt(layer: CellLayer, x: number, z: number) {
	const cx = Math.floor((x - layer.originX) / layer.cellLy);
	const cz = Math.floor((z - layer.originZ) / layer.cellLy);
	if (cx < 0 || cz < 0 || cx >= layer.width || cz >= layer.height) return -1;
	if (!layer.index) {
		layer.index = new Int32Array(layer.width * layer.height).fill(-1);
		for (let i = 0; i < layer.count; i++) layer.index[layer.cellZ[i] * layer.width + layer.cellX[i]] = i;
	}
	return layer.index[cz * layer.width + cx];
}
