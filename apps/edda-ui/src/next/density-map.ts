import type { DensityGrid } from "./feeds";

export type Point = { x: number; y: number };
export type View = Point & { zoom: number };
export type Scale = "log" | "sqrt" | "linear";
export type ColorSettings = { scale: Scale; low: number; high: number | null };

export const fullView: View = { x: 0, y: 0, zoom: 1 };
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

export function ramp(fraction: number) {
	return `hsl(169 52% ${42 + 43 * fraction}%)`;
}

export function geometry(map: DensityGrid, size: number, view: View) {
	const width = Number(map.width);
	const height = Number(map.height);
	const base = (size - 2 * Math.min(20, size / 10)) / Math.max(width, height);
	const step = base * view.zoom;
	const left = (size - width * step) / 2 + view.x;
	const top = (size - height * step) / 2 + view.y;
	const toGrid = ({ x, y }: Point) => ({ x: (x - left) / step, y: (y - top) / step });
	const range = (a: Point, b: Point) => {
		const start = toGrid({ x: Math.min(a.x, b.x), y: Math.min(a.y, b.y) });
		const end = toGrid({ x: Math.max(a.x, b.x), y: Math.max(a.y, b.y) });
		return {
			left: clamp(Math.floor(start.x), 0, width), right: clamp(Math.ceil(end.x), 0, width),
			top: clamp(Math.floor(start.y), 0, height), bottom: clamp(Math.ceil(end.y), 0, height),
		};
	};
	return { left, top, width, height, step, maxZoom: Math.max(1, 64 / base), toGrid, range };
}

export function zoomAt(view: View, size: number, maxZoom: number, from: Point, factor: number, to = from): View {
	const zoom = clamp(view.zoom * factor, 1, maxZoom);
	const ratio = zoom / view.zoom;
	return {
		zoom,
		x: to.x - size / 2 + (view.x + size / 2 - from.x) * ratio,
		y: to.y - size / 2 + (view.y + size / 2 - from.y) * ratio,
	};
}

export function boxZoom(map: DensityGrid, size: number, view: View, a: Point, b: Point) {
	if (Math.abs(a.x - b.x) < 4 || Math.abs(a.y - b.y) < 4) return view;
	const g = geometry(map, size, view);
	const box = g.range(a, b);
	const extent = Math.max(box.right - box.left, box.bottom - box.top);
	if (!extent || box.right === box.left || box.bottom === box.top) return view;
	return zoomAt(view, size, g.maxZoom, {
		x: g.left + (box.left + box.right) * g.step / 2,
		y: g.top + (box.top + box.bottom) * g.step / 2,
	}, size / (extent * g.step), { x: size / 2, y: size / 2 });
}

export function keyboardView(view: View, size: number, maxZoom: number, key: string) {
	const center = { x: size / 2, y: size / 2 };
	switch (key) {
		case "+": case "=": return zoomAt(view, size, maxZoom, center, 1.25);
		case "-": return zoomAt(view, size, maxZoom, center, 1 / 1.25);
		case "ArrowLeft": return { ...view, x: view.x + 32 };
		case "ArrowRight": return { ...view, x: view.x - 32 };
		case "ArrowUp": return { ...view, y: view.y + 32 };
		case "ArrowDown": return { ...view, y: view.y - 32 };
		case "0": return fullView;
	}
}

type Cell = DensityGrid["cells"][number];

export function indexGrid(map: DensityGrid, populated: boolean) {
	const rows = new Map<number, Map<number, Cell>>();
	let peak = 0;
	for (const cell of map.cells) {
		const y = Number(map.height) - 1 - Number(cell[1]);
		let row = rows.get(y);
		if (!row) rows.set(y, row = new Map());
		row.set(Number(cell[0]), cell);
		peak = Math.max(peak, Number(cell[populated ? 3 : 2]));
	}
	return { rows, peak };
}

export function cellAt(map: DensityGrid, g: ReturnType<typeof geometry>, rows: ReturnType<typeof indexGrid>["rows"], point: Point) {
	const gridPoint = g.toGrid(point);
	const x = Math.floor(gridPoint.x);
	const y = Math.floor(gridPoint.y);
	if (x < 0 || x >= g.width || y < 0 || y >= g.height) return;
	let hit = rows.get(y)?.get(x);
	if (!hit && g.step < 8) {
		const a = { x: point.x - 4, y: point.y - 4 };
		const b = { x: point.x + 4, y: point.y + 4 };
		const bounds = g.range(a, b);
		let nearest = Infinity;
		for (let row = bounds.top; row < bounds.bottom; row++) {
			for (let column = bounds.left; column < bounds.right; column++) {
				const cell = rows.get(row)?.get(column);
				const distance = Math.hypot(column + .5 - gridPoint.x, row + .5 - gridPoint.y);
				if (!cell || distance >= nearest) continue;
				hit = cell;
				nearest = distance;
			}
		}
	}
	const cellSize = Number(map.cell_ly);
	const minX = Number(map.origin_x) + Number(hit?.[0] ?? x) * cellSize;
	const minZ = Number(map.origin_z) + Number(hit?.[1] ?? g.height - 1 - y) * cellSize;
	return { minX, maxX: minX + cellSize, minZ, maxZ: minZ + cellSize, systems: hit?.[2] ?? 0, populated: hit?.[3] ?? 0 };
}
