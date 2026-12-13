import type { DensityGrid } from "./feeds";

export type Point = { x: number; y: number };
export type Position = { x: number; z: number };
export type View = { center: Position; zoom: number };
export type Scale = "log" | "sqrt" | "linear";
export type ColorSettings = { scale: Scale; low: number; high: number | null };

export const defaultColors: ColorSettings = { scale: "log", low: 0, high: null };
export const colorStorageKey = "edda-density-colors";
export const clamp = (value: number, low: number, high: number) => Math.max(low, Math.min(high, value));

export function readColors(storage: Pick<Storage, "getItem">): ColorSettings {
	const value = JSON.parse(storage.getItem(colorStorageKey) ?? "null");
	if (!value || !["log", "sqrt", "linear"].includes(value.scale) ||
		!Number.isSafeInteger(value.low) || value.low < 0 || value.low >= Number.MAX_SAFE_INTEGER ||
		(value.high !== null && (!Number.isSafeInteger(value.high) || value.high <= value.low))) return defaultColors;
	return value;
}

export function colorScale({ scale, low, high }: ColorSettings, peak: number) {
	const upper = high ?? Math.max(low + 1, peak);
	const forward = scale === "log" ? Math.log1p : scale === "sqrt" ? Math.sqrt : (n: number) => n;
	const inverse = scale === "log" ? Math.expm1 : scale === "sqrt" ? (n: number) => n * n : (n: number) => n;
	const start = forward(low);
	const span = forward(upper) - start;
	const position = (count: number) => clamp(span ? (forward(count) - start) / span : (count - low) / (upper - low), 0, 1);
	const midpoint = span ? inverse(start + span / 2) : low + (upper - low) / 2;
	const ticks = [...new Set([low, clamp(Math.round(midpoint), low, upper), upper])];
	return { position, ticks, color: (count: number) => ramp(position(count)) };
}

export const rampStops = ["#165c48", "#257960", "#359a7b", "#45bd98", "#46e2b4"];
const rampChannels = rampStops.map(stop => [1, 3, 5].map(offset => parseInt(stop.slice(offset, offset + 2), 16)));

export function ramp(fraction: number) {
	const position = clamp(fraction, 0, 1) * (rampStops.length - 1);
	const left = Math.min(Math.floor(position), rampStops.length - 2);
	const mix = position - left;
	return `rgb(${rampChannels[left].map((value, channel) =>
		Math.round(value + mix * (rampChannels[left + 1][channel] - value))).join(", ")})`;
}

export function gridExtent(map: DensityGrid) {
	const width = Number(map.width);
	const height = Number(map.height);
	const cell = Number(map.cell_ly);
	const west = Number(map.origin_x);
	const south = Number(map.origin_z);
	return { width, height, cell, west, south, east: west + width * cell, north: south + height * cell };
}

export function fullView(map: DensityGrid): View {
	const { west, east, south, north } = gridExtent(map);
	return { center: { x: (west + east) / 2, z: (south + north) / 2 }, zoom: 1 };
}

export function geometry(map: DensityGrid, size: number, view: View, referenceSize = size, anchor?: Position, minSpanLy?: number) {
	const { width, height, cell, west, south, east, north } = gridExtent(map);
	const referenceStep = (referenceSize - 2 * Math.min(20, referenceSize / 10)) / Math.max(width, height);
	const base = referenceStep * size / referenceSize;
	// The live grid can resolve smaller regions than the snapshot cell limit.
	const maxStep = minSpanLy ? Math.max(64, referenceSize * cell / minSpanLy) : 64;
	const maxZoom = Math.max(1, maxStep / referenceStep);
	const clampView = ({ center, zoom }: View): View => ({
		center: {
			x: clamp(center.x, Math.min(west + cell / 2, anchor?.x ?? Infinity), Math.max(east - cell / 2, anchor?.x ?? -Infinity)),
			z: clamp(center.z, Math.min(south + cell / 2, anchor?.z ?? Infinity), Math.max(north - cell / 2, anchor?.z ?? -Infinity)),
		},
		zoom: clamp(zoom, 1, maxZoom),
	});
	const current = clampView(view);
	const step = base * current.zoom;
	const pixelsPerLy = step / cell;
	const middle = size / 2;
	const toPixel = ({ x, z }: Position): Point => ({
		x: middle + (x - current.center.x) * pixelsPerLy,
		y: middle + (current.center.z - z) * pixelsPerLy,
	});
	const toLy = ({ x, y }: Point): Position => ({
		x: current.center.x + (x - middle) / pixelsPerLy,
		z: current.center.z - (y - middle) / pixelsPerLy,
	});
	return { maxZoom, view: current, clampView, toLy,
		...projectGrid(map, { size, pixelsPerLy, toPixel }) };
}

type Projection = { size: number; pixelsPerLy: number; toPixel: (position: Position) => Point };

export function projectGrid<T extends Projection>(map: DensityGrid, projection: T) {
	const { width, height, cell, west, north } = gridExtent(map);
	const step = cell * projection.pixelsPerLy;
	const { x: left, y: top } = projection.toPixel({ x: west, z: north });
	const toGrid = ({ x, y }: Point) => ({ x: (x - left) / step, y: (y - top) / step });
	const range = (a: Point, b: Point) => {
		const start = toGrid({ x: Math.min(a.x, b.x), y: Math.min(a.y, b.y) });
		const end = toGrid({ x: Math.max(a.x, b.x), y: Math.max(a.y, b.y) });
		return {
			left: clamp(Math.floor(start.x), 0, width), right: clamp(Math.ceil(end.x), 0, width),
			top: clamp(Math.floor(start.y), 0, height), bottom: clamp(Math.ceil(end.y), 0, height),
		};
	};
	return { ...projection, left, top, width, height, step, toGrid, range };
}

type Geometry = ReturnType<typeof geometry>;

export function zoomAt(g: Geometry, from: Point, factor: number, to = from): View {
	const zoom = clamp(g.view.zoom * factor, 1, g.maxZoom);
	const pixelsPerLy = g.pixelsPerLy * zoom / g.view.zoom;
	const anchor = g.toLy(from);
	return g.clampView({
		zoom,
		center: {
			x: anchor.x - (to.x - g.size / 2) / pixelsPerLy,
			z: anchor.z + (to.y - g.size / 2) / pixelsPerLy,
		},
	});
}

export function pan(g: Geometry, dx: number, dy: number): View {
	return g.clampView({ zoom: g.view.zoom, center: g.toLy({ x: g.size / 2 - dx, y: g.size / 2 - dy }) });
}

export function boxZoom(g: Geometry, a: Point, b: Point): View {
	if (Math.abs(a.x - b.x) < 4 || Math.abs(a.y - b.y) < 4) return g.view;
	const box = g.range(a, b);
	const extent = Math.max(box.right - box.left, box.bottom - box.top);
	if (!extent || box.right === box.left || box.bottom === box.top) return g.view;
	return zoomAt(g, {
		x: g.left + (box.left + box.right) * g.step / 2,
		y: g.top + (box.top + box.bottom) * g.step / 2,
	}, g.size / (extent * g.step), { x: g.size / 2, y: g.size / 2 });
}

export function keyboardView(map: DensityGrid, g: Geometry, key: string) {
	const center = { x: g.size / 2, y: g.size / 2 };
	switch (key) {
		case "+": case "=": return zoomAt(g, center, 1.25);
		case "-": return zoomAt(g, center, 1 / 1.25);
		case "ArrowLeft": return pan(g, 32, 0);
		case "ArrowRight": return pan(g, -32, 0);
		case "ArrowUp": return pan(g, 0, 32);
		case "ArrowDown": return pan(g, 0, -32);
		case "0": return fullView(map);
	}
}

type Cell = DensityGrid["cells"][number];
export const ageLabels = ["<1 day", "1–7 days", "7–30 days", "30–90 days", "90 days–1 year", "1–3 years", "3+ years", "Unknown"];
export type AgeFilter = { edge: number; direction: "older" | "newer" };

function countByAge(cell: Cell, { edge, direction }: AgeFilter) {
	if (edge === 0) return BigInt(cell[2]);
	const counts = cell[4];
	const matching = direction === "older" ? counts?.slice(edge, 7) : counts?.slice(0, edge);
	return matching?.reduce<bigint>((total, count) => total + BigInt(count), 0n) ?? 0n;
}

type IndexedCell = { cell: Cell; count: bigint };

export function indexGrid(map: DensityGrid, populated: boolean, filter?: AgeFilter) {
	const rows = new Map<number, Map<number, IndexedCell>>();
	let peak = 0;
	for (const cell of map.cells) {
		const count = filter ? countByAge(cell, filter) : BigInt(cell[populated ? 3 : 2]);
		const y = Number(map.height) - 1 - Number(cell[1]);
		let row = rows.get(y);
		if (!row) rows.set(y, row = new Map());
		row.set(Number(cell[0]), { cell, count });
		peak = Math.max(peak, Number(count));
	}
	return { rows, peak };
}

export function cellAt(map: DensityGrid, g: ReturnType<typeof geometry>, rows: ReturnType<typeof indexGrid>["rows"], point: Point, snap = true, filtered = false) {
	const gridPoint = g.toGrid(point);
	const x = Math.floor(gridPoint.x);
	const y = Math.floor(gridPoint.y);
	if (x < 0 || x >= g.width || y < 0 || y >= g.height) return;
	const exact = rows.get(y)?.get(x);
	let hit = exact && (!snap || exact.count > 0n) ? exact : undefined;
	if (!hit && snap && g.step < 8) {
		const a = { x: point.x - 4, y: point.y - 4 };
		const b = { x: point.x + 4, y: point.y + 4 };
		const bounds = g.range(a, b);
		let nearest = Infinity;
		for (let row = bounds.top; row < bounds.bottom; row++) {
			for (let column = bounds.left; column < bounds.right; column++) {
				const candidate = rows.get(row)?.get(column);
				const distance = Math.hypot(column + .5 - gridPoint.x, row + .5 - gridPoint.y);
				if (!candidate || candidate.count <= 0n || distance >= nearest) continue;
				hit = candidate;
				nearest = distance;
			}
		}
	}
	hit ??= exact;
	const cellSize = Number(map.cell_ly);
	const minX = Number(map.origin_x) + Number(hit?.cell[0] ?? x) * cellSize;
	const minZ = Number(map.origin_z) + Number(hit?.cell[1] ?? g.height - 1 - y) * cellSize;
	return { minX, maxX: minX + cellSize, minZ, maxZ: minZ + cellSize, systems: filtered ? hit?.count ?? 0n : hit?.cell[2] ?? 0, populated: hit?.cell[3] ?? 0, ...hit?.cell[4] && { ages: hit.cell[4] } };
}
