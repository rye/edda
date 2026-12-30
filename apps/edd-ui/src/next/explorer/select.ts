// Level-of-detail walk ("Selection and budgets"): which loaded tiles to
// draw for a camera, and which tiles to request next.
import { bandView, bandWindow, type BandWindow } from "./band-window";
import { localFieldLy, projection as project, type Camera, type Projection, type Viewport } from "./camera";
import { bands, cellEdge, childId, heightEdges, quadrantOfCell, tileBounds, tileKey, type AggregateTile, type Manifest, type Tile, type TileId } from "./tile-format";

export interface Budgets {
	/** Most tiles drawn in one frame. */
	tiles: number;
	/** Most points queued: leaf records plus aggregate cells or occupied bands in visible quadrants. */
	points: number;
	/** An aggregate whose projected cell is larger than this many pixels is refined. */
	cellPx: number;
}
export const defaultBudgets: Budgets = { tiles: 128, points: 300_000, cellPx: 4 };
/** Extra detail for Realistic 3D when the GPU can reuse the settled frame. */
export const diskBudgets: Partial<Budgets> = { points: 360_000 };
/** Keep parent coverage while the camera is moving through the disk. */
export const motionBudgets: Partial<Budgets> = { points: 120_000, cellPx: 6 };

// Keep enough local detail for stars on both sides of a boundary. Use
// small steps so crossing 250 ly never switches straight to settled detail.
const localBudgets = Array.from({ length: 9 }, (_, step) => ({
	points: 120_000 + step * 10_000, cellPx: 6 - step / 4,
}));
export function movingBudgets(distance: number, measured: boolean) {
	if (!measured || distance >= 650) return motionBudgets;
	return localBudgets[Math.min(8, Math.ceil((650 - distance) / 50))];
}

/** Ignore pointer jitter and small corrections. Measure translation against
 * the scale at the target, and take the short turn across north. */
export function diskMoving(camera: Camera, settled: Camera, measured = false) {
	if (camera.mode !== settled.mode) return true;
	if (camera === settled || (camera.mode === "3d" && !measured && camera.distance <= 250)) return false;
	const a = camera.target, b = settled.target;
	const yaw = Math.abs(camera.yaw - settled.yaw);
	return Math.min(yaw, 360 - yaw) > 1 || Math.abs(camera.pitch - settled.pitch) > 1
		|| Math.abs(camera.distance - settled.distance) > settled.distance * 0.03
		|| Math.hypot(a.x - b.x, a.y - b.y, a.z - b.z) > settled.distance * 0.02;
}

/** Match the settled disk's cell size within the smaller flat point budget. */
export const hazeBudgets: Partial<Budgets> = { points: 150_000, cellPx: defaultBudgets.cellPx };
export const flatMotionBudgets: Partial<Budgets> = { points: motionBudgets.points, cellPx: 8 };

/** Synchronous cache read: a decoded tile, "absent" (404), or undefined while not loaded. */
export type TileLookup = (key: string) => Tile | "absent" | undefined;

export interface DrawTile {
	key: string;
	/** Visibility of individual systems as this leaf approaches the refinement limit. */
	detail?: number;
	tile: Tile;
	/** Measured 3D only. Maximum span of band centers that fits below one CSS pixel. */
	mergeLy?: number;
	bandWindow?: BandWindow;
	/** Quadrants (bit `dz·2 + dx`) not to draw: replaced by loaded children or off screen. Always 0 for a leaf. */
	hidden: number;
	points: number;
}

export interface Selection {
	/** Tiles to draw, coarse to fine. A parent fully replaced by its children is omitted. */
	draws: DrawTile[];
	/** Tile keys to load, in refinement order. */
	requests: string[];
	tiles: number;
	points: number;
	/** True when a budget stopped refinement. */
	limited: boolean;
	/** True when nothing more would be refined or loaded for this camera. */
	settled: boolean;
}

/** Repack on a change of visible quadrants or band grouping. Leaf detail
 * is a per-source uniform, so changes to it do not invalidate the upload. */
export const drawSignature = (draws: readonly DrawTile[]) =>
	draws.map(draw => `${draw.key}:${draw.hidden}:${draw.mergeLy ?? ""}:${draw.bandWindow?.key ?? ""}`).join(",");

const quadrantPoints = new WeakMap<AggregateTile, number[]>();
const quadrantBands = new WeakMap<AggregateTile, number[]>();

/** Records per quadrant of an aggregate tile. */
export function pointsByQuadrant(tile: AggregateTile, measured = false) {
	const heights = measured && tile.heights;
	const cache = heights ? quadrantBands : quadrantPoints;
	let totals = cache.get(tile);
	if (!totals) {
		totals = [0, 0, 0, 0];
		for (let i = 0; i < tile.count; i++) {
			const q = quadrantOfCell(tile.cells[i]);
			if (!heights) totals[q]++;
			else for (let j = i * bands; j < (i + 1) * bands; j++) if (heights[j]) totals[q]++;
		}
		cache.set(tile, totals);
	}
	return totals;
}

export function tilePoints(tile: Tile, hidden = 0, measured = false) {
	if (tile.kind === "leaf") return tile.count;
	const totals = pointsByQuadrant(tile, measured);
	let points = 0;
	for (let i = 0; i < 4; i++) if (!(hidden & 1 << i)) points += totals[i];
	return points;
}

/** A height range in light years. */
export interface Heights { min: number; max: number }

/** Deviations of Y either side of a cell's mean that count as the cell's height range. */
const heightSpread = 2.5;
const tileHeights = new WeakMap<Tile, Heights[]>();
const measuredHeights = new WeakMap<Tile, Heights[]>();

/**
 * Height ranges of a loaded tile: the whole tile, then each quadrant. A
 * leaf's range is exact. Measured haze covers all occupied bands.
 * Cell summaries use `heightSpread` deviations around the mean.
 * An empty quadrant has an empty range.
 */
export function heightsOf(tile: Tile, measured = false): Heights[] {
	const profile = measured && tile.kind === "aggregate" && tile.heights;
	const cache = profile ? measuredHeights : tileHeights;
	let heights = cache.get(tile);
	if (heights) return heights;
	heights = Array.from({ length: 5 }, () => ({ min: Infinity, max: -Infinity }));
	const widen = (range: Heights, low: number, high: number) => {
		if (low < range.min) range.min = low;
		if (high > range.max) range.max = high;
	};
	if (tile.kind === "leaf") for (let i = 0; i < tile.count; i++) widen(heights[0], tile.positions[3 * i + 1], tile.positions[3 * i + 1]);
	else for (let i = 0; i < tile.count; i++) {
		const cell = tile.cells[i];
		const reach = heightSpread * tile.stdY[i];
		let low = tile.meanY[i] - reach, high = tile.meanY[i] + reach;
		if (profile) {
			let first = 0, last = bands - 1;
			while (!profile[i * bands + first]) first++;
			while (!profile[i * bands + last]) last--;
			// columnTester clips the open tails to the manifest.
			low = heightEdges[first - 1] ?? -Infinity;
			high = heightEdges[last] ?? Infinity;
		}
		widen(heights[0], low, high);
		widen(heights[1 + quadrantOfCell(cell)], low, high);
	}
	cache.set(tile, heights);
	return heights;
}

interface Column { minX: number; maxX: number; minY: number; maxY: number; minZ: number; maxZ: number }

/** Extra view on every side, as a share of the view, so footprints that straddle the edge are still drawn. */
const viewMargin = 0.06;

/** Culling, distance and projected cell size for tile columns under one projection. Heights default to the manifest's range. */
export function columnTester(manifest: Manifest, p: Projection) {
	const column = (tile: TileId, heights?: Heights): Column => {
		const { minX, maxX, minZ, maxZ } = tileBounds(manifest, tile);
		const minY = heights ? Math.max(manifest.y.min, heights.min) : manifest.y.min;
		const maxY = heights ? Math.min(manifest.y.max, heights.max) : manifest.y.max;
		return { minX, maxX, minZ, maxZ, minY, maxY: Math.max(minY, maxY) };
	};
	if (p.mode === "2d") {
		const halfX = p.cx / p.scale * (1 + 2 * viewMargin), halfZ = p.cy / p.scale * (1 + 2 * viewMargin);
		const view = { minX: p.target.x - halfX, maxX: p.target.x + halfX, minZ: p.target.z - halfZ, maxZ: p.target.z + halfZ };
		return {
			visible: (tile: TileId, _heights?: Heights) => {
				const c = column(tile);
				return c.minX <= view.maxX && c.maxX >= view.minX && c.minZ <= view.maxZ && c.maxZ >= view.minZ;
			},
			distance: (tile: TileId, _heights?: Heights) => {
				const c = column(tile);
				return Math.hypot(Math.max(c.minX - p.target.x, 0, p.target.x - c.maxX), Math.max(c.minZ - p.target.z, 0, p.target.z - c.maxZ));
			},
			cellPx: (tile: TileId, _heights?: Heights) => cellEdge(manifest, tile.level) * p.scale,
		};
	}
	const { right: r, up: u, forward: f, eye } = p;
	const tanX = p.tanX * (1 + 2 * viewMargin), tanY = p.tanY * (1 + 2 * viewMargin);
	const planes = [
		{ x: r.x + f.x * tanX, y: r.y + f.y * tanX, z: r.z + f.z * tanX, d: 0 },
		{ x: -r.x + f.x * tanX, y: -r.y + f.y * tanX, z: -r.z + f.z * tanX, d: 0 },
		{ x: u.x + f.x * tanY, y: u.y + f.y * tanY, z: u.z + f.z * tanY, d: 0 },
		{ x: -u.x + f.x * tanY, y: -u.y + f.y * tanY, z: -u.z + f.z * tanY, d: 0 },
		{ x: f.x, y: f.y, z: f.z, d: p.near },
	];
	const distance = (tile: TileId, heights?: Heights) => {
		const c = column(tile, heights);
		return Math.hypot(Math.max(c.minX - eye.x, 0, eye.x - c.maxX), Math.max(c.minY - eye.y, 0, eye.y - c.maxY), Math.max(c.minZ - eye.z, 0, eye.z - c.maxZ));
	};
	return {
		visible: (tile: TileId, heights?: Heights) => {
			// Nothing past the draw range is drawn, so its tiles are neither loaded nor counted against the budgets.
			if (distance(tile, heights) >= p.far) return false;
			const c = column(tile, heights);
			return planes.every(n => n.x * ((n.x > 0 ? c.maxX : c.minX) - eye.x) + n.y * ((n.y > 0 ? c.maxY : c.minY) - eye.y)
				+ n.z * ((n.z > 0 ? c.maxZ : c.minZ) - eye.z) >= n.d);
		},
		distance,
		cellPx: (tile: TileId, heights?: Heights) => cellEdge(manifest, tile.level) * p.focal / Math.max(distance(tile, heights), 1e-9),
	};
}

// Bound the perspective derivative for a vertical line throughout the tile.
// Its magnitude is at most focal * horizontal distance / depth². Quantize
// down so small camera changes usually reuse the same frame and GPU upload.
function mergeSpan(manifest: Manifest, tile: AggregateTile, p: Projection) {
	const { minX, maxX, minZ, maxZ } = tileBounds(manifest, tile);
	const { eye, forward: f } = p;
	const range = heightsOf(tile, true)[0];
	const y = f.y < 0 ? Math.min(manifest.y.max, range.max) : Math.max(manifest.y.min, range.min);
	const depth = ((f.x < 0 ? maxX : minX) - eye.x) * f.x + (y - eye.y) * f.y + ((f.z < 0 ? maxZ : minZ) - eye.z) * f.z;
	if (depth <= p.near) return 0;
	const farthest = Math.hypot(Math.max(maxX - eye.x, eye.x - minX), Math.max(maxZ - eye.z, eye.z - minZ));
	return 2 ** Math.floor(Math.log2(depth * depth / (p.focal * farthest)));
}

interface Candidate extends TileId { key: string; size: number; distance: number; priority: number }
/** Use the same stable order for refinement and requests. */
const before = (a: Candidate, b: Candidate) =>
	b.priority - a.priority || a.distance - b.distance || a.level - b.level || a.z - b.z || a.x - b.x;

/**
 * Refine projected cells larger than the pixel threshold while both
 * budgets hold. A step that would cross a budget keeps its parent. A
 * later, smaller step may still fit. The loaded root is always available.
 * With `volume`, 3D goes by the measured heights of the cells, and single
 * systems fade in: the realistic view and the exploration potential.
 */
export function selectTiles(manifest: Manifest, camera: Camera, viewport: Viewport, lookup: TileLookup, budgets: Partial<Budgets> = {}, volume = true): Selection {
	const measured = volume && camera.mode === "3d";
	const limits = { ...defaultBudgets, ...budgets };
	const root = { level: 0, x: 0, z: 0 };
	const rootKey = tileKey(root);
	const rootTile = lookup(rootKey);
	if (rootTile === undefined) return { draws: [], requests: [rootKey], tiles: 0, points: 0, limited: false, settled: false };
	if (rootTile === "absent") return { draws: [], requests: [], tiles: 0, points: 0, limited: false, settled: true };
	const p = project(camera, viewport);
	const view = measured && rootTile.kind === "aggregate" && rootTile.heights && p.far < manifest.root.edgeLy ? bandView(p, viewMargin) : undefined;
	const windows = new Map<Tile, BandWindow | undefined>();
	const cost = (tile: Tile, hidden = 0) => {
		if (view && tile.kind === "aggregate") {
			if (!windows.has(tile)) windows.set(tile, bandWindow(manifest, tile, view));
			const win = windows.get(tile);
			if (win) {
				let n = 0;
				for (let q = 0; q < 4; q++) if (!(hidden & 1 << q)) n += win.points[q];
				return n;
			}
		}
		return tilePoints(tile, hidden, measured);
	};
	const test = columnTester(manifest, p);
	const draws = new Map<string, DrawTile>();
	draws.set(rootKey, { key: rootKey, tile: rootTile, hidden: 0, points: cost(rootTile) });
	let tiles = 1;
	let points = draws.get(rootKey)!.points;
	const requests = new Map<string, Candidate>();
	const queue: Candidate[] = [];
	// The nearest point of a column jumps between neighbours as the
	// eye crosses an edge. Give nearby columns a common distance floor.
	// Weighting by sqrt(edge) favours nearby stars over distant coarse
	// cells. Keep the actual projected size for refinement and opacity.
	const rank = (id: TileId, key: string, size: number, distance: number): Candidate => {
		if (!view) return { ...id, key, size, distance, priority: size };
		const range = Math.max(distance, p.distance / 4);
		return { ...id, key, size, distance: range, priority: Math.sqrt(cellEdge(manifest, id.level)) / range };
	};
	// At regional scales, columns straddling the eye have arbitrarily
	// large projections. Avoid spending the budget on one foreground
	// quadrant when its individual stars have already faded into haze.
	const minDepth = measured && rootTile.kind === "aggregate" && rootTile.heights
		? 1.5 * Math.max(0, p.distance - localFieldLy) : 0;
	const consider = (id: TileId, key: string, tile: Tile) => {
		if (tile.kind !== "aggregate" || id.level >= manifest.maxLevel) return;
		const heights = heightsOf(tile, measured)[0];
		const size = Math.min(test.cellPx(id, heights), minDepth > 0 ? cellEdge(manifest, id.level) * p.focal / minDepth : Infinity);
		if (size > limits.cellPx) {
			const distance = test.distance(id, heights);
			queue.push(rank(id, key, size, distance));
		}
	};
	if (test.visible(root, heightsOf(rootTile, measured)[0])) consider(root, rootKey, rootTile);
	let limited = false;
	const refinements: { size: number; cost: number; points: number }[] = [];
	while (queue.length) {
		// Linear scan: the queue stays small (bounded by the tile budget × 4).
		let best = 0;
		for (let i = 1; i < queue.length; i++) if (before(queue[i], queue[best]) < 0) best = i;
		const candidate = queue[best];
		queue[best] = queue[queue.length - 1];
		queue.pop();
		const draw = draws.get(candidate.key)!;
		const parent = draw.tile as AggregateTile;
		const quadrants = heightsOf(parent, measured);
		let hidden = draw.hidden;
		const added: { id: TileId; key: string; tile: Tile }[] = [];
		const wanted: Candidate[] = [];
		for (let i = 0; i < 4; i++) {
			if (!(parent.childMask & 1 << i)) continue;
			const id = childId(parent, i);
			if (!test.visible(id, quadrants[1 + i])) {
				hidden |= 1 << i;
				continue;
			}
			const key = tileKey(id);
			const tile = lookup(key);
			if (tile === undefined) wanted.push(rank(id, key, test.cellPx(id, quadrants[1 + i]), test.distance(id, quadrants[1 + i])));
			else if (tile !== "absent") {
				hidden |= 1 << i;
				added.push({ id, key, tile });
			}
		}
		const parentGone = ((hidden | ~parent.childMask) & 15) === 15;
		const nextTiles = tiles + added.length - (parentGone ? 1 : 0);
		const parentPoints = parentGone ? 0 : cost(parent, hidden);
		const nextPoints = points - draw.points + parentPoints + added.reduce((total, child) => total + cost(child.tile), 0);
		if (nextTiles > limits.tiles || nextPoints > limits.points) {
			limited = true;
			continue;
		}
		for (const request of wanted) requests.set(request.key, request);
		if (volume || camera.mode === "3d") refinements.push({ size: candidate.size, cost: nextTiles - tiles, points: nextPoints - points });
		tiles = nextTiles;
		points = nextPoints;
		if (parentGone) draws.delete(candidate.key);
		else {
			draw.hidden = hidden;
			draw.points = parentPoints;
		}
		for (const child of added) {
			draws.set(child.key, {
				key: child.key, tile: child.tile, hidden: 0, points: cost(child.tile),
				detail: child.tile.kind === "leaf" && (volume || camera.mode === "3d") ? candidate.size : undefined,
			});
			consider(child.id, child.key, child.tile);
		}
	}
	// Estimate the refinement boundary from the last 30% of each budget.
	// Unused slots count at the normal cell threshold. Averaging keeps a
	// single arriving sibling group from changing the whole view at once.
	// Bound the contribution of columns containing the eye (unbounded size).
	const tail = 0.3;
	let tileCutoff = limits.cellPx, pointCutoff = limits.cellPx;
	let slots = tiles - limits.tiles * (1 - tail), records = points - limits.points * (1 - tail);
	for (let i = refinements.length - 1; i >= 0 && (slots > 0 || records > 0); i--) {
		const step = refinements[i];
		const extra = Math.min(step.size, 4 * limits.cellPx) - limits.cellPx;
		tileCutoff += extra * Math.max(0, Math.min(slots, step.cost)) / (limits.tiles * tail);
		pointCutoff += extra * Math.max(0, Math.min(records, step.points)) / (limits.points * tail);
		slots -= step.cost;
		records -= step.points;
	}
	const cutoff = Math.max(tileCutoff, pointCutoff);
	// Use the parent's projected size for a leaf's opacity. Ease in over
	// the next 40% above the cutoff, identically on the way back out.
	for (const draw of draws.values()) if (draw.detail !== undefined) {
		const t = Math.max(0, Math.min(1, (draw.detail / cutoff - 1) / 0.4));
		draw.detail = t * t * (3 - 2 * t);
	}
	if (measured) for (const draw of draws.values()) {
		if (draw.tile.kind === "aggregate" && draw.tile.heights) {
			draw.mergeLy = mergeSpan(manifest, draw.tile, p);
			draw.bandWindow = windows.get(draw.tile);
		}
	}
	const ordered = [...draws.values()].sort((a, b) => a.tile.level - b.tile.level || a.tile.z - b.tile.z || a.tile.x - b.tile.x);
	return {
		draws: ordered, requests: [...requests.values()].sort(before).map(request => request.key),
		tiles, points, limited, settled: !limited && requests.size === 0,
	};
}
