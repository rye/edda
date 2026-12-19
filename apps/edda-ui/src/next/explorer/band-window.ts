import type { Projection } from "./camera";
import { bands, gridSize, heightEdges, tileBounds, type AggregateTile, type Manifest } from "./tile-format";

// A tile can span thousands of light years while the camera draws only
// a few hundred. Count occupied bands in 8×8 cell blocks so that distant
// parts of a loaded tile cannot spend the budget of a neighboring tile.
const blocks = 8;
const blockCells = gridSize / blocks;
const stride = bands + 1;
const bandTotals = new WeakMap<AggregateTile, Uint16Array>();

export function bandBlock(x: number, z: number) {
	return Math.floor(z / blockCells) * blocks + Math.floor(x / blockCells);
}

function blockTotals(tile: AggregateTile, heights: Uint32Array) {
	let totals = bandTotals.get(tile);
	if (totals) return totals;
	totals = new Uint16Array(blocks * blocks * stride);
	for (let i = 0; i < tile.count; i++) {
		const cell = tile.cells[i];
		const base = bandBlock(cell % gridSize, Math.floor(cell / gridSize)) * stride;
		for (let b = 0; b < bands; b++) if (heights[i * bands + b]) totals[base + b + 1]++;
	}
	for (let i = 0; i < totals.length; i += stride) {
		for (let b = 1; b <= bands; b++) totals[i + b] += totals[i + b - 1];
	}
	bandTotals.set(tile, totals);
	return totals;
}

export interface BandWindow {
	// Each character stores [first, end) in base 32. Equal windows reuse
	// the same frame even while the camera moves.
	key: string;
	points: number[];
	first: Uint8Array;
	end: Uint8Array;
}

export function bandView(p: Projection, margin: number) {
	// Snap the bounding sphere outwards, keeping the exact projection
	// in the renderer. Small changes can then reuse the same GPU upload.
	const unit = 2 ** Math.floor(Math.log2(p.far / 16));
	const snap = (n: number) => unit * Math.round(n / unit);
	const eye = { x: snap(p.eye.x), y: snap(p.eye.y), z: snap(p.eye.z) };
	const radius = unit * Math.ceil(p.far / unit) + unit;
	const direction = (n: number) => Math.round(n * 16) / 16;
	// Rounding a unit normal to sixteenths moves a plane by at most
	// sqrt(3) / 32 of the radius. Include that and the snapped eye error.
	const planes = [];
	for (const [axis, tan] of [[p.right, p.tanX], [p.up, p.tanY]] as const) {
		for (const sign of [-1, 1]) {
			const slope = (1 + 2 * margin) * tan;
			const length = Math.hypot(1, slope);
			const x = direction((slope * p.forward.x + sign * axis.x) / length);
			const y = direction((slope * p.forward.y + sign * axis.y) / length);
			const z = direction((slope * p.forward.z + sign * axis.z) / length);
			planes.push({ x, y, z, corner: Math.max(0, x) + Math.max(0, z) });
		}
	}
	return { eye, radius, planes, padding: unit + radius / 16 };
}

export function bandWindow(manifest: Manifest, tile: AggregateTile, view: ReturnType<typeof bandView>): BandWindow | undefined {
	if (!tile.heights) return;
	const totals = blockTotals(tile, tile.heights);
	const { minX, minZ, edge } = tileBounds(manifest, tile);
	const step = edge / blocks;
	const { eye, radius, planes, padding } = view;
	const points = [0, 0, 0, 0];
	const starts = new Uint8Array(blocks * blocks), ends = new Uint8Array(blocks * blocks);
	let key = "", skipped = false;
	for (let z = 0; z < blocks; z++) {
		const z0 = minZ + z * step - eye.z;
		const dz = Math.max(0, z0, -z0 - step);
		for (let x = 0; x < blocks; x++) {
			const base = (z * blocks + x) * stride;
			const all = totals[base + bands];
			const x0 = minX + x * step - eye.x;
			const dx = Math.max(0, x0, -x0 - step);
			const square = radius * radius - dx * dx - dz * dz;
			let first = 0, end = 0;
			if (all && square > 0) {
				// Bound visible heights on the whole block, keeping the
				// best corner for each plane and rounding out to band edges.
				let high = Math.sqrt(square), low = -high;
				for (const plane of planes) {
					const depth = plane.x * x0 + plane.z * z0 + step * plane.corner + padding;
					if (plane.y > 0) low = Math.max(low, -depth / plane.y);
					else if (plane.y < 0) high = Math.min(high, -depth / plane.y);
					else if (depth < 0) { low = Infinity; break; }
				}
				if (low <= high) {
					low += eye.y;
					high += eye.y;
					while (heightEdges[first] < low) first++;
					end = bands;
					while (heightEdges[end - 2] > high) end--;
				}
			}
			const n = totals[base + end] - totals[base + first];
			points[(z >= blocks / 2 ? 2 : 0) + (x >= blocks / 2 ? 1 : 0)] += n;
			skipped ||= n < all;
			const block = z * blocks + x;
			starts[block] = n && n < all ? first : 0;
			ends[block] = !n ? 0 : n === all ? bands : end;
			key += String.fromCharCode(1024 + starts[block] * 32 + ends[block]);
		}
	}
	return skipped ? { key, points, first: starts, end: ends } : undefined;
}
