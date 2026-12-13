// Data sources, age steps and regions for the explorer view: the coverage
// snapshot fallback, the "not seen in N months" steps each source offers,
// and the X/Z box of the current view. DOM-free.
import type { CoverageFeed, DensityGrid, Snapshot } from "../feeds";
import { clampDistance, projection, unproject, type Camera, type Vec3, type Viewport } from "./camera";
import { cellCenter, layerFromGrid, staleCount, type AgeThreshold, type CellLayer } from "./layers";
import { staleThreshold, type Box } from "./stale";
import type { Manifest } from "./tile-format";

export interface SnapshotChoice {
	kind: "store" | "import";
	grid: "galaxy" | "detail";
	snapshot: Snapshot;
	layer: CellLayer;
}

const layers = new WeakMap<DensityGrid, CellLayer>();

/**
 * The coverage grid the explorer draws when no tiles are built: the store
 * snapshot's galaxy-wide grid, else the import snapshot's, else a detail
 * grid. Layers are cached per grid object.
 */
export function snapshotChoice(feed?: CoverageFeed): SnapshotChoice | undefined {
	for (const grid of ["galaxy", "detail"] as const) {
		for (const kind of ["store", "import"] as const) {
			const snapshot = feed?.snapshots?.[kind];
			const data = snapshot?.data;
			const map = data?.[`${grid}_grid`];
			const schema = Number(data?.schema);
			if (!snapshot || !map || (schema !== 1 && schema !== 2)) continue;
			let layer = layers.get(map);
			if (!layer) {
				layer = layerFromGrid(map, schema, data?.age_reference, `${kind}:${grid}:${snapshot.observed_at}`);
				layers.set(map, layer);
			}
			return { kind, grid, snapshot, layer };
		}
	}
}

/** One choice on the "not seen in" control. The URL keeps `months`. */
export interface AgeStep {
	months: number;
	label: string;
	threshold: AgeThreshold;
}

export function manifestSteps(manifest: Manifest): AgeStep[] {
	return manifest.ageMonths.map(months => {
		const threshold = staleThreshold(manifest, months)!;
		return { months, label: threshold.label, threshold };
	});
}

/** Snapshot edges with a month equivalent: 30 days, 90 days, 1 year and 3 years. */
const snapshotMonths = new Map([[30, 1], [90, 3], [365, 12], [1095, 36]]);

export function snapshotSteps(layer: CellLayer): AgeStep[] {
	return layer.scheme.thresholds.flatMap(threshold => {
		const months = threshold.unit === "day" ? snapshotMonths.get(threshold.value) : threshold.value;
		return months === undefined ? [] : [{ months, label: threshold.label, threshold }];
	});
}

/** The step for a URL value: exact, else the nearest older step, else the oldest. */
export function stepFor(steps: readonly AgeStep[], months: number | null) {
	if (months === null || !steps.length) return undefined;
	return steps.find(step => step.months === months) ?? steps.find(step => step.months > months) ?? steps.at(-1);
}

const corners = (viewport: Viewport) => [
	{ x: 0, y: 0 }, { x: viewport.width, y: 0 }, { x: 0, y: viewport.height }, { x: viewport.width, y: viewport.height },
	{ x: viewport.width / 2, y: viewport.height / 2 },
];

/**
 * X/Z box of what the camera shows on the plane through its target. Rays
 * above the horizon are replaced by a limit of four target distances, so
 * a shallow 3D view gives a bounded box.
 */
export function viewBox(camera: Camera, viewport: Viewport): Box {
	const p = projection(camera, viewport);
	const reach = 4 * clampDistance(camera.distance);
	const { x, z } = camera.target;
	let minX = Infinity, maxX = -Infinity, minZ = Infinity, maxZ = -Infinity;
	let missed = false;
	for (const corner of corners(viewport)) {
		const point = unproject(p, corner);
		if (!point) {
			missed = true;
			continue;
		}
		minX = Math.min(minX, point.x);
		maxX = Math.max(maxX, point.x);
		minZ = Math.min(minZ, point.z);
		maxZ = Math.max(maxZ, point.z);
	}
	if (missed) {
		minX = Math.min(minX, x - reach);
		maxX = Math.max(maxX, x + reach);
		minZ = Math.min(minZ, z - reach);
		maxZ = Math.max(maxZ, z + reach);
	}
	return {
		minX: Math.max(minX, x - reach), maxX: Math.min(maxX, x + reach),
		minZ: Math.max(minZ, z - reach), maxZ: Math.min(maxZ, z + reach),
	};
}

/** Box spanning two plane points, in either order. */
export const boxFrom = (a: Vec3, b: Vec3): Box =>
	({ minX: Math.min(a.x, b.x), maxX: Math.max(a.x, b.x), minZ: Math.min(a.z, b.z), maxZ: Math.max(a.z, b.z) });

export interface StaleCell {
	index: number;
	minX: number;
	maxX: number;
	minZ: number;
	maxZ: number;
	center: Vec3;
	stale: number;
	systems: number;
	populated: number;
	/** X/Z light years from the search center to the cell center. */
	distance: number;
}

export interface StaleCells {
	cells: StaleCell[];
	/** Cells with at least one stale system in the region. */
	matched: number;
	/** Stale systems in those cells. */
	stale: number;
	/** All systems in cells intersecting the region. */
	systems: number;
}

export const staleCellLimit = 50;

/**
 * Cells of a layer that intersect `box` and hold systems older than the
 * threshold, most stale first, then nearest to `center`.
 */
export function staleCells(layer: CellLayer, threshold: AgeThreshold, box: Box | undefined, center: Vec3, limit = staleCellLimit): StaleCells {
	const found: StaleCell[] = [];
	let stale = 0, systems = 0;
	for (let i = 0; i < layer.count; i++) {
		const minX = layer.originX + layer.cellX[i] * layer.cellLy, minZ = layer.originZ + layer.cellZ[i] * layer.cellLy;
		const maxX = minX + layer.cellLy, maxZ = minZ + layer.cellLy;
		if (box && (minX > box.maxX || maxX < box.minX || minZ > box.maxZ || maxZ < box.minZ)) continue;
		systems += layer.systems[i];
		const count = staleCount(layer, i, threshold);
		if (!count) continue;
		stale += count;
		const point = cellCenter(layer, i);
		found.push({
			index: i, minX, maxX, minZ, maxZ, center: point, stale: count, systems: layer.systems[i], populated: layer.populated[i],
			distance: Math.hypot(point.x - center.x, point.z - center.z),
		});
	}
	found.sort((a, b) => b.stale - a.stale || a.distance - b.distance || a.index - b.index);
	return { cells: found.slice(0, limit), matched: found.length, stale, systems };
}
