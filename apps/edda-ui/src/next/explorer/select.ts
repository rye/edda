// Level-of-detail walk ("Selection and budgets"): which loaded tiles to
// draw for a camera, and which tiles to request next.
import { projection as project, type Camera, type Projection, type Viewport } from "./camera";
import { cellEdge, childId, gridSize, tileBounds, tileKey, type AggregateTile, type Manifest, type Tile, type TileId } from "./tile-format";

export interface Budgets {
	/** Most tiles drawn in one frame. */
	tiles: number;
	/** Most points queued: leaf records plus aggregate cells in visible quadrants. */
	points: number;
	/** An aggregate whose projected cell is larger than this many pixels is refined. */
	cellPx: number;
}
export const defaultBudgets: Budgets = { tiles: 96, points: 400_000, cellPx: 8 };

/** Synchronous cache read: a decoded tile, "absent" (404), or undefined while not loaded. */
export type TileLookup = (key: string) => Tile | "absent" | undefined;

export interface DrawTile {
	key: string;
	tile: Tile;
	/** Quadrants (bit `dz·2 + dx`) not to draw: replaced by loaded children or off screen. Always 0 for a leaf. */
	hidden: number;
	points: number;
}

export interface Selection {
	/** Tiles to draw, coarse to fine. A parent fully replaced by its children is omitted. */
	draws: DrawTile[];
	/** Tile keys to load, nearest first. */
	requests: string[];
	tiles: number;
	points: number;
	/** True when a budget stopped refinement. */
	limited: boolean;
	/** True when nothing more would be refined or loaded for this camera. */
	settled: boolean;
}

const quadrantPoints = new WeakMap<AggregateTile, number[]>();

/** Records per quadrant of an aggregate tile. */
export function pointsByQuadrant(tile: AggregateTile) {
	let totals = quadrantPoints.get(tile);
	if (!totals) {
		totals = [0, 0, 0, 0];
		for (let i = 0; i < tile.count; i++) {
			const cell = tile.cells[i];
			totals[((cell >> 6) >= gridSize / 2 ? 2 : 0) + ((cell & 63) >= gridSize / 2 ? 1 : 0)]++;
		}
		quadrantPoints.set(tile, totals);
	}
	return totals;
}

export function tilePoints(tile: Tile, hidden = 0) {
	if (tile.kind === "leaf") return tile.count;
	const totals = pointsByQuadrant(tile);
	let points = 0;
	for (let i = 0; i < 4; i++) if (!(hidden & 1 << i)) points += totals[i];
	return points;
}

interface Column { minX: number; maxX: number; minY: number; maxY: number; minZ: number; maxZ: number }

/** Culling and distance for tile columns under one projection. */
export function columnTester(manifest: Manifest, p: Projection) {
	const column = (tile: TileId): Column => {
		const { minX, maxX, minZ, maxZ } = tileBounds(manifest, tile);
		return { minX, maxX, minZ, maxZ, minY: manifest.y.min, maxY: manifest.y.max };
	};
	if (p.mode === "2d") {
		const margin = 4 / p.scale;
		const halfX = p.cx / p.scale + margin, halfZ = p.cy / p.scale + margin;
		const view = { minX: p.target.x - halfX, maxX: p.target.x + halfX, minZ: p.target.z - halfZ, maxZ: p.target.z + halfZ };
		return {
			visible: (tile: TileId) => {
				const c = column(tile);
				return c.minX <= view.maxX && c.maxX >= view.minX && c.minZ <= view.maxZ && c.maxZ >= view.minZ;
			},
			distance: (tile: TileId) => {
				const c = column(tile);
				return Math.hypot(Math.max(c.minX - p.target.x, 0, p.target.x - c.maxX), Math.max(c.minZ - p.target.z, 0, p.target.z - c.maxZ));
			},
			cellPx: (tile: TileId) => cellEdge(manifest, tile.level) * p.scale,
		};
	}
	const { right: r, up: u, forward: f, eye, tanX, tanY } = p;
	const planes = [
		{ x: r.x + f.x * tanX, y: r.y + f.y * tanX, z: r.z + f.z * tanX, d: 0 },
		{ x: -r.x + f.x * tanX, y: -r.y + f.y * tanX, z: -r.z + f.z * tanX, d: 0 },
		{ x: u.x + f.x * tanY, y: u.y + f.y * tanY, z: u.z + f.z * tanY, d: 0 },
		{ x: -u.x + f.x * tanY, y: -u.y + f.y * tanY, z: -u.z + f.z * tanY, d: 0 },
		{ x: f.x, y: f.y, z: f.z, d: p.near },
	];
	const distance = (tile: TileId) => {
		const c = column(tile);
		return Math.hypot(Math.max(c.minX - eye.x, 0, eye.x - c.maxX), Math.max(c.minY - eye.y, 0, eye.y - c.maxY), Math.max(c.minZ - eye.z, 0, eye.z - c.maxZ));
	};
	return {
		visible: (tile: TileId) => {
			const c = column(tile);
			return planes.every(n => n.x * ((n.x > 0 ? c.maxX : c.minX) - eye.x) + n.y * ((n.y > 0 ? c.maxY : c.minY) - eye.y)
				+ n.z * ((n.z > 0 ? c.maxZ : c.minZ) - eye.z) >= n.d);
		},
		distance,
		cellPx: (tile: TileId) => cellEdge(manifest, tile.level) * p.focal / Math.max(distance(tile), 1e-9),
	};
}

interface Candidate extends TileId { key: string; distance: number }
const before = (a: Candidate, b: Candidate) => a.distance - b.distance || a.level - b.level || a.z - b.z || a.x - b.x;

/**
 * Walks the quadtree nearest first, refining aggregates whose cells are
 * larger than `budgets.cellPx` while both budgets hold. The root, once
 * loaded, is always drawn. Deterministic for equal inputs.
 */
export function selectTiles(manifest: Manifest, camera: Camera, viewport: Viewport, lookup: TileLookup, budgets: Partial<Budgets> = {}): Selection {
	const limits = { ...defaultBudgets, ...budgets };
	const root = { level: 0, x: 0, z: 0 };
	const rootKey = tileKey(root);
	const rootTile = lookup(rootKey);
	if (rootTile === undefined) return { draws: [], requests: [rootKey], tiles: 0, points: 0, limited: false, settled: false };
	if (rootTile === "absent") return { draws: [], requests: [], tiles: 0, points: 0, limited: false, settled: true };
	const p = project(camera, viewport);
	const test = columnTester(manifest, p);
	const draws = new Map<string, DrawTile>();
	draws.set(rootKey, { key: rootKey, tile: rootTile, hidden: 0, points: tilePoints(rootTile) });
	let tiles = 1;
	let points = draws.get(rootKey)!.points;
	const requests = new Map<string, Candidate>();
	const queue: Candidate[] = [];
	const refinable = (id: TileId, tile: Tile) => tile.kind === "aggregate" && id.level < manifest.maxLevel && test.cellPx(id) > limits.cellPx;
	if (test.visible(root) && refinable(root, rootTile)) queue.push({ ...root, key: rootKey, distance: test.distance(root) });
	let limited = false;
	while (queue.length) {
		// Linear scan: the queue stays small (bounded by the tile budget × 4).
		let best = 0;
		for (let i = 1; i < queue.length; i++) if (before(queue[i], queue[best]) < 0) best = i;
		const candidate = queue[best];
		queue[best] = queue[queue.length - 1];
		queue.pop();
		const draw = draws.get(candidate.key)!;
		const parent = draw.tile as AggregateTile;
		let hidden = draw.hidden;
		const added: { id: TileId; key: string; tile: Tile }[] = [];
		const wanted: Candidate[] = [];
		for (let i = 0; i < 4; i++) {
			if (!(parent.childMask & 1 << i)) continue;
			const id = childId(parent, i);
			if (!test.visible(id)) {
				hidden |= 1 << i;
				continue;
			}
			const key = tileKey(id);
			const tile = lookup(key);
			if (tile === undefined) wanted.push({ ...id, key, distance: test.distance(id) });
			else if (tile !== "absent") {
				hidden |= 1 << i;
				added.push({ id, key, tile });
			}
		}
		const parentGone = ((hidden | ~parent.childMask) & 15) === 15;
		const nextTiles = tiles + added.length - (parentGone ? 1 : 0);
		const parentPoints = parentGone ? 0 : tilePoints(parent, hidden);
		const nextPoints = points - draw.points + parentPoints + added.reduce((total, child) => total + tilePoints(child.tile), 0);
		if (nextTiles > limits.tiles || nextPoints > limits.points) {
			limited = true;
			break;
		}
		for (const request of wanted) requests.set(request.key, request);
		tiles = nextTiles;
		points = nextPoints;
		if (parentGone) draws.delete(candidate.key);
		else {
			draw.hidden = hidden;
			draw.points = parentPoints;
		}
		for (const child of added) {
			draws.set(child.key, { key: child.key, tile: child.tile, hidden: 0, points: tilePoints(child.tile) });
			if (refinable(child.id, child.tile)) queue.push({ ...child.id, key: child.key, distance: test.distance(child.id) });
		}
	}
	const ordered = [...draws.values()].sort((a, b) => a.tile.level - b.tile.level || a.tile.z - b.tile.z || a.tile.x - b.tile.x);
	return {
		draws: ordered, requests: [...requests.values()].sort(before).map(request => request.key),
		tiles, points, limited, settled: !limited && requests.size === 0,
	};
}
