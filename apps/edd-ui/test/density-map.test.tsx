import { expect, test } from "bun:test";
import { Window } from "happy-dom";
import { act, useState } from "react";
import {
	boxZoom, cellAt, colorScale, defaultColors, fullView, geometry, indexGrid, keyboardView, pan, ramp, readColors, zoomAt,
} from "../src/next/density-map";
import { expandCoverageGrids, supportedData, type CoverageFeed, type DensityGrid } from "../src/next/feeds";
import { TileCache } from "../src/next/explorer/tile-cache";
import { explorerFeedPath } from "../src/next/explorer/tile-fetch";
import { cellEdge, unknownDay } from "../src/next/explorer/tile-format";
import { loadGrid } from "../src/next/explorer/tile-grid";
import { Density, useDensityColors } from "../src/next/density-figure";
import { useDensityView } from "../src/next/use-density-view";
import { fineBox, maxFineCells, minFineCellLy, tileBox } from "../src/next/use-fine-density";
import { bucketOf, buildPyramid, dayOf, type SyntheticSystem } from "./explorer-fixtures";

const galaxy: DensityGrid = {
	width: 256, height: 256, cell_ly: 10, origin_x: -1_280, origin_z: -1_280,
	cells: [[100, 155, "19", "4"], [101, 155, "0", "0"], [120, 135, "99", "9"], [200, 55, "9999", "111"]],
};
const size = 560;
const Maps = ({ data }: { data: CoverageFeed }) => <Density data={supportedData(data.snapshots?.store)} {...useDensityColors()} />;
const initial = geometry(galaxy, size, fullView(galaxy));
const point = (x: number, y: number) => ({ x: initial.left + x * initial.step, y: initial.top + y * initial.step });

test("zoom anchors the pointer and clamps the cell size", () => {
	const anchor = point(103.5, 101.5);
	const result = geometry(galaxy, size, zoomAt(initial, anchor, 100));
	expect(result.step).toBeCloseTo(64);
	expect(result.toGrid(anchor).x).toBeCloseTo(103.5);
	expect(result.toGrid(anchor).y).toBeCloseTo(101.5);
	const moved = { x: anchor.x + 15, y: anchor.y - 25 };
	const pinch = geometry(galaxy, size, zoomAt(initial, anchor, 2, moved));
	expect(pinch.toGrid(moved).x).toBeCloseTo(103.5);
	expect(pinch.toGrid(moved).y).toBeCloseTo(101.5);
});

test("clamps the center during repeated pans and preserves its light-year position on resize", () => {
	let view = zoomAt(initial, point(50.5, 80.5), 8, { x: size / 2, y: size / 2 });
	const center = { x: -775, z: 475 };
	for (const width of [560, 400, 2400]) {
		const g = geometry(galaxy, width, view);
		expect(g.toPixel(center)).toEqual({ x: width / 2, y: width / 2 });
		expect(g.toLy({ x: width / 2, y: width / 2 })).toEqual(center);
		expect(g.step).toBeLessThanOrEqual(64);
	}
	for (let i = 0; i < 1000; i++) {
		view = keyboardView(galaxy, geometry(galaxy, size, view), "ArrowLeft")!;
	}
	expect(view.center).toEqual({ x: -1275, z: 475 });
	expect(pan(geometry(galaxy, size, view), -50_000, -50_000).center).toEqual({ x: 1275, z: -1275 });
	expect(pan(geometry(galaxy, size, view), 50_000, 50_000).center).toEqual({ x: -1275, z: 1275 });
});

test("a smaller comparison map keeps the main map's geographic extent at maximum zoom", () => {
	const view = zoomAt(initial, point(100.5, 130.5), 100, { x: size / 2, y: size / 2 });
	const primary = geometry(galaxy, size, view);
	const smaller = geometry(galaxy, 310, view, size);
	expect(smaller.view).toEqual(primary.view);
	expect(smaller.maxZoom).toBe(primary.maxZoom);
	expect(smaller.toLy({ x: 0, y: 0 }).x).toBeCloseTo(primary.toLy({ x: 0, y: 0 }).x);
	expect(smaller.toLy({ x: 0, y: 0 }).z).toBeCloseTo(primary.toLy({ x: 0, y: 0 }).z);
});

test("the live galaxy view can zoom into a 2,000 ly region on a wide canvas", () => {
	const map = { ...galaxy, cell_ly: 95_000 / 256 };
	const view = fullView(map);
	const full = geometry(map, 800, view, undefined, 256);
	const zoomed = zoomAt(full, { x: 400, y: 400 }, 800 / full.pixelsPerLy / 2000);
	const primary = geometry(map, 800, zoomed, undefined, 256);
	const comparison = geometry(map, 400, zoomed, 800, 256);
	expect(primary.size / primary.pixelsPerLy).toBeCloseTo(2000);
	expect(comparison.size / comparison.pixelsPerLy).toBeCloseTo(2000);
});

/** A snapshot grid as the tile build stores it: level-2 cells, cropped to the occupied area. */
const stored: DensityGrid = { width: 160, height: 150, cell_ly: 512, origin_x: -80 * 512, origin_z: -40 * 512, cells: [] };

test("fine boxes nest in snapshot cells, cover the view and are cells of the tiles", () => {
	const { manifest } = buildPyramid([]);
	const full = geometry(stored, 800, fullView(stored), undefined, 256);
	let finest = Infinity;
	for (const span of [60_000, 12_000, 8_000, 2_000, 500, 256]) {
		const view = zoomAt(full, full.toPixel({ x: 25, z: 25_000 }), 800 / full.pixelsPerLy / span, { x: 400, y: 400 });
		const g = geometry(stored, 800, view, undefined, 256);
		const fine = fineBox(g, stored)!;
		expect(fine.cell).toBeGreaterThanOrEqual(minFineCellLy);
		expect(fine.cell).toBeLessThan(finest);
		finest = fine.cell;
		expect(Math.max(fine.width, fine.height)).toBeLessThanOrEqual(maxFineCells);
		const southwest = g.toLy({ x: 0, y: 800 });
		const northeast = g.toLy({ x: 800, y: 0 });
		expect(fine.x0).toBeLessThanOrEqual(southwest.x);
		expect(fine.z0).toBeLessThanOrEqual(southwest.z);
		expect(fine.x0 + fine.width * fine.cell).toBeGreaterThanOrEqual(northeast.x);
		expect(fine.z0 + fine.height * fine.cell).toBeGreaterThanOrEqual(northeast.z);
		const box = tileBox(manifest, fine)!;
		expect(cellEdge(manifest, box.level)).toBe(fine.cell);
		expect([box.x % 16, box.z % 16]).toEqual([0, 0]);
	}
	// A grid with other cells has no finer ones in the tiles.
	expect(tileBox(manifest, { x0: 0, z0: 0, width: 1, height: 1, cell: 95_000 / 1024 })).toBeUndefined();
	expect(tileBox(manifest, { x0: 3, z0: 0, width: 1, height: 1, cell: 256 })).toBeUndefined();
});

/** A dense cluster near Sol in a sparse field, so a box reads aggregates and leaves of several levels. */
function field() {
	let seed = 7;
	const random = () => (seed = seed * 48_271 % 2_147_483_647) / 2_147_483_647;
	const today = dayOf("2026-12-13T00:00:00Z");
	return Array.from({ length: 3000 }, (_, i): SyntheticSystem => {
		const spread = i % 2 ? 120 : 20_000;
		return {
			address: BigInt(i + 1), x: Math.fround((random() - .5) * spread), y: 0, z: Math.fround((random() - .5) * spread),
			seenDay: i % 11 ? today - Math.floor(random() * 2500) : unknownDay, flags: i % 7 ? 1 : 3,
		};
	});
}

test("a box of tiles counts every system in it once", async () => {
	const pyramid = buildPyramid(field(), { leafCap: 40 });
	const { manifest } = pyramid;
	for (const [level, width, x0, z0] of [[3, 256, -32_768, -32_768], [6, 160, -2048, -1536], [9, 48, -64, -100], [11, 256, -128, -128]]) {
		const cell = cellEdge(manifest, level);
		const box = tileBox(manifest, { x0, z0, width, height: width - 7, cell })!;
		expect(box.level).toBe(level);
		const grid = await loadGrid(manifest, box, pyramid.loadTile);
		const expected = new Map<string, [number, number, number, number, number[]]>();
		for (const system of pyramid.placed) {
			const x = Math.floor((system.x - x0) / cell), z = Math.floor((system.z - z0) / cell);
			if (x < 0 || z < 0 || x >= width || z >= width - 7) continue;
			let entry = expected.get(`${x}/${z}`);
			if (!entry) expected.set(`${x}/${z}`, entry = [x, z, 0, 0, Array(13).fill(0)]);
			entry[2]++;
			if (system.flags & 2) entry[3]++;
			entry[4][bucketOf(manifest, system.seenDay)]++;
		}
		expect(expected.size).toBeGreaterThan(20);
		expect(grid).toEqual({ width, height: width - 7, cell_ly: cell, origin_x: x0, origin_z: z0,
			cells: [...expected.values()].sort((a, b) => a[1] - b[1] || a[0] - b[0]) });
	}
	// A moved box reads only tiles that the cache does not have.
	const paths: string[] = [];
	const cache = new TileCache("1", 1, async path => {
		paths.push(path);
		return pyramid.bytes.get(path.split("/").slice(-3).join("/")) ?? "absent";
	});
	const at = (x0: number) => loadGrid(manifest, tileBox(manifest, { x0, z0: 0, width: 64, height: 64, cell: 1 })!, key => cache.load(key));
	await at(0);
	const first = paths.length;
	await at(16);
	expect(new Set(paths).size).toBe(paths.length);
	expect(paths.length - first).toBeLessThan(first);
	// A tile that its parent lists but the server no longer has belongs to a replaced generation.
	await expect(loadGrid(manifest, tileBox(manifest, { x0: 0, z0: 0, width: 64, height: 64, cell: 1 })!,
		async key => key === "0/0/0" ? pyramid.loadTile(key) : "absent")).rejects.toThrow("replaced");
});

test("box zoom fits the selected cells and full view covers the grid", () => {
	const selection = boxZoom(initial, point(100.6, 100.6), point(124.4, 124.4));
	const result = geometry(galaxy, size, selection);
	expect(result.toGrid({ x: 0, y: 0 }).x).toBeCloseTo(100);
	expect(result.toGrid({ x: 0, y: 0 }).y).toBeCloseTo(100);
	expect(result.toGrid({ x: size, y: size }).x).toBeCloseTo(125);
	expect(result.toGrid({ x: size, y: size }).y).toBeCloseTo(125);
	expect(initial.range({ x: 0, y: 0 }, { x: size, y: size })).toEqual({ left: 0, right: 256, top: 0, bottom: 256 });
});

test("hover reads X/Z bounds and both counts with an enlarged sparse-cell target", () => {
	const { rows } = indexGrid(galaxy, false);
	const read = (x: number, y: number) => cellAt(galaxy, initial, rows, point(x, y));
	const expected = { minX: -280, maxX: -270, minZ: 270, maxZ: 280, systems: "19", populated: "4" };
	expect(read(100.5, 100.5)).toEqual(expected);
	expect(read(102, 100.5)).toEqual(expected);
	expect(read(50, 50)?.systems).toBe(0);
	expect(read(108, 100.5)?.systems).toBe(0);
	expect(read(-1, 50)).toBeUndefined();
});

test("populated hit testing skips cells that have no populated systems", () => {
	const map: DensityGrid = { ...galaxy, cells: [[100, 155, 99, 0], [101, 155, 33, 7]] };
	const pointer = point(100.5, 100.5);
	expect(cellAt(map, initial, indexGrid(map, false).rows, pointer)?.systems).toBe(99);
	const populated = indexGrid(map, true);
	expect(cellAt(map, initial, populated.rows, pointer)?.populated).toBe(7);
	expect(cellAt(map, initial, populated.rows, pointer, false)?.populated).toBe(0);
	expect(cellAt(map, initial, populated.rows, pointer, false)?.systems).toBe(99);
	const zoomed = geometry(map, size, zoomAt(initial, pointer, 8));
	expect(zoomed.step).toBeGreaterThanOrEqual(8);
	expect(cellAt(map, zoomed, populated.rows, pointer)).toMatchObject({ systems: 99, populated: 0 });
});

test("rejects corrupt stored color settings", () => {
	for (const settings of [
		{ scale: "rainbow", low: 0, high: null },
		{ scale: "log", low: -1, high: 5 },
		{ scale: "sqrt", low: 3, high: 2 },
		{ scale: "linear", low: 0, high: "5" },
		{ scale: "log", low: .5, high: null },
		{ scale: "log", low: 0 },
	]) expect(readColors({ getItem: () => JSON.stringify(settings) })).toEqual(defaultColors);
});

test("scale and clipping change colors and use the same count axis as the color bar", () => {
	const log = colorScale(defaultColors, 9999);
	const sqrt = colorScale({ ...defaultColors, scale: "sqrt" }, 9999);
	const linear = colorScale({ ...defaultColors, scale: "linear" }, 9999);
	expect(new Set([log.color(99), sqrt.color(99), linear.color(99)]).size).toBe(3);
	expect(log.ticks).toEqual([0, 99, 9999]);
	expect(log.position(99)).toBeCloseTo(.5);
	expect(ramp(0)).toBe("rgb(22, 92, 72)");
	expect(ramp(.5)).toBe("rgb(53, 154, 123)");
	expect(ramp(1)).toBe("rgb(70, 226, 180)");
	expect(log.color(9999)).toBe(ramp(1));
	const clip = colorScale({ scale: "linear", low: 20, high: 100 }, 9999);
	expect(clip.ticks).toEqual([20, 60, 100]);
	expect(clip.position(60)).toBe(.5);
	expect(clip.color(19)).toBe(clip.color(20));
	expect(clip.color(9999)).toBe(clip.color(100));
	expect(clip.color(99)).not.toBe(linear.color(99));
});

async function verifyMap(scenario: "keyboard" | "pointer" | "colors" | "shared" | "age" | "fine") {
	const window = new Window({ url: "http://fixture.test" });
	let ratioQuery: ReturnType<typeof window.matchMedia>;
	const matchMedia = window.matchMedia.bind(window);
	window.matchMedia = query => ratioQuery = matchMedia(query);
	window.devicePixelRatio = 2;
	let panFrame: FrameRequestCallback | undefined;
	window.requestAnimationFrame = callback => { panFrame = callback; return setImmediate(() => {}); };
	window.cancelAnimationFrame = frame => { clearImmediate(frame); panFrame = undefined; };
	const rectangles: number[][] = [];
	const transforms: number[][] = [];
	const canvasPrototype = window.HTMLCanvasElement.prototype;
	const originalContext = Object.getOwnPropertyDescriptor(canvasPrototype, "getContext")!;
	Object.defineProperty(canvasPrototype, "getContext", { ...originalContext, value: () => ({
		clearRect: () => { rectangles.length = 0; },
		fillRect: (...rect: number[]) => rectangles.push(rect),
		setTransform: (...transform: number[]) => transforms.push(transform),
		strokeRect: () => {},
	}) });
	const settings = { window, document: window.document, FormData: window.FormData, IS_REACT_ACT_ENVIRONMENT: true };
	const previous = Object.fromEntries(Object.keys(settings).map(key => [key, Object.getOwnPropertyDescriptor(globalThis, key)]));
	for (const [key, value] of Object.entries(settings)) {
		Object.defineProperty(globalThis, key, { value, configurable: true, writable: true });
	}
	try {
		const { createRoot } = await import("react-dom/client");
		const data: CoverageFeed = { status: "ok", snapshots: { store: {
			complete: true, observed_at: "", data: { schema: 1, galaxy_grid: galaxy, detail_grid: galaxy },
		} } };
		const pyramid = buildPyramid(field(), { leafCap: 40 });
		if (scenario === "fine") {
			const { manifest } = pyramid;
			data.snapshots!.store!.data = {
				schema: 3, age_reference: "2026-12-13T00:00:00Z", age_months: [...manifest.ageMonths], age_edges: [...manifest.ageEdges],
				galaxy_grid: await loadGrid(manifest, { level: 2, x: 80, z: 24, width: 80, height: 80 }, pyramid.loadTile),
			};
		}
		if (scenario === "age") {
			data.snapshots!.store!.data = {
				schema: 2,
				age_reference: "2026-11-01T12:00:00.000000Z",
				galaxy_grid: { ...galaxy, cells: [
					[100, 155, 19, 4, [3, 2, 7, 0, 0, 0, 0, 7]],
					[120, 135, 99, 9, [40, 5, 4, 0, 0, 0, 0, 50]],
					[200, 55, 9999, 111, [0, 0, 0, 0, 0, 0, 9999, 0]],
				] },
			};
		}
		const mount = document.createElement("div");
		document.body.append(mount);
		let root = createRoot(mount);
		const render = () => act(() => root.render(<Maps data={data} />));
		const get = <T extends Element>(selector: string) => mount.querySelector<T>(selector)!;
		const key = (value: string, modifiers = {}) => {
			const event = new window.KeyboardEvent("keydown", { bubbles: true, cancelable: true, key: value, ...modifiers });
			act(() => { get("canvas").dispatchEvent(event as unknown as Event); });
			return event.defaultPrevented;
		};
		const change = (selector: string, value: string) => act(() => {
			const select = get<HTMLSelectElement>(selector);
			select.value = value;
			select.dispatchEvent(new window.Event("change", { bubbles: true }) as unknown as Event);
		});
		const pointer = (type: string, { x, y }: { x: number; y: number }, options = {}) =>
			act(() => {
				get("canvas").dispatchEvent(new window.PointerEvent(type, {
					bubbles: true, pointerId: 1, clientX: x, clientY: y, ...options,
				}) as unknown as Event);
			});
		const caption = () => get(".density-stats").textContent;
		const readout = () => get(".density-cell").textContent;
		const wheel = (deltaY: number, { x, y }: { x: number; y: number }, ctrlKey = false) => {
			const event = new window.WheelEvent("wheel", { cancelable: true, deltaY });
			// Happy DOM's WheelEvent omits the inherited mouse coordinates and modifiers.
			Object.defineProperties(event, { clientX: { value: x }, clientY: { value: y }, ctrlKey: { value: ctrlKey } });
			act(() => { get("canvas").dispatchEvent(event as unknown as Event); });
			return event.defaultPrevented;
		};
		const full = "1.00× · 10,117 systems in view · peak 9,999 per 10 ly cell";
		try {
			if (scenario === "keyboard") {
				render();
				expect(caption()).toBe(full);
				expect(mount.textContent).toContain("This snapshot has no ages.");
				expect(get<HTMLSelectElement>("label:has(option[value='0']) select").disabled).toBe(true);
				expect(get<HTMLSelectElement>("label:has(option[value=newer]) select").disabled).toBe(true);
				expect(mount.querySelectorAll("canvas")).toHaveLength(1);
				const canvas = get<HTMLCanvasElement>("canvas");
				expect(canvas.getAttribute("role")).toBe("application");
				expect(canvas.getAttribute("aria-roledescription")).toBe("map");
				expect(get("[aria-live=polite]:has(.density-cell)").contains(get(".density-stats"))).toBe(true);
				expect(rectangles).toHaveLength(3);
				expect(canvas.width).toBe(1120);
				expect(transforms.at(-1)).toEqual([2, 0, 0, 2, 0, 0]);
				act(() => {
					window.devicePixelRatio = 1.5;
					ratioQuery.dispatchEvent(new window.Event("change"));
				});
				expect(canvas.width).toBe(840);
				expect(transforms.at(-1)).toEqual([1.5, 0, 0, 1.5, 0, 0]);
				act(() => canvas.focus());
				expect(readout()).toContain("X 0 to 10 ly");
				for (const modifier of ["ctrlKey", "metaKey", "altKey"]) {
					expect(key("+", { [modifier]: true })).toBe(false);
					expect(caption()).toBe(full);
				}
				for (let i = 0; i < 3; i++) key("+");
				expect(caption()).toBe("1.95× · 118 systems in view · peak 99 per 10 ly cell");
				key("-");
				expect(caption()).toContain("1.56×");
				const center = readout();
				expect(key("ArrowLeft")).toBe(true);
				expect(readout()).toContain("X -110 to -100 ly");
				expect(key("ArrowRight")).toBe(true);
				expect(readout()).toBe(center);
				expect(key("ArrowUp")).toBe(true);
				expect(readout()).toContain("Z 100 to 110 ly");
				expect(key("ArrowDown")).toBe(true);
				expect(readout()).toBe(center);
				key("0");
				expect(caption()).toBe(full);
				key("+");
				act(() => ([...mount.querySelectorAll("button")].find(button => button.textContent === "Reset view") as HTMLButtonElement).click());
				expect(caption()).toBe(full);
				key("+");
				change(".density select", "galaxy");
				expect(caption()).toBe(full);
			}
			if (scenario === "pointer") {
				render();
				const p = point(100.5, 100.5);
				pointer("pointerdown", point(100.6, 100.6), { shiftKey: true });
				pointer("pointermove", point(124.4, 124.4), { shiftKey: true });
				expect(get(".density-selection")).toBeTruthy();
				pointer("pointerup", point(124.4, 124.4), { shiftKey: true });
				expect(caption()).toBe("11.03× · 118 systems in view · peak 99 per 10 ly cell");
				key("0");
				expect(wheel(250, p)).toBe(false);
				expect(wheel(-250, p)).toBe(true);
				expect(caption()).toContain("1.65×");
				expect(readout()).toContain("19 systems · 4 populated");
				key("0");
				expect(wheel(-250, p, true)).toBe(true);
				expect(caption()).toContain("12.18×");
				expect(wheel(-500, p, true)).toBe(true);
				expect(wheel(-500, p, true)).toBe(true);
				expect(wheel(-500, p)).toBe(false);
				key("0");
				pointer("pointerdown", point(100.6, 100.6), { shiftKey: true });
				pointer("pointermove", point(124.4, 124.4), { shiftKey: true });
				expect(key("Escape")).toBe(true);
				expect(get(".density-selection")).toBeNull();
				pointer("pointerup", point(124.4, 124.4));
				expect(caption()).toBe(full);

				// The low-count cell begins at the first pinch midpoint. Moving the
				// second finger doubles the spread and moves that cell with the midpoint.
				const first = { x: p.x - 20, y: p.y };
				const second = { x: p.x + 20, y: p.y };
				const moved = { x: p.x + 60, y: p.y };
				pointer("pointerdown", first, { pointerType: "touch" });
				pointer("pointerdown", second, { pointerType: "touch", pointerId: 2 });
				pointer("pointermove", moved, { pointerType: "touch", pointerId: 2 });
				expect(caption()).toContain("2.00×");
				const [x, y, width, height] = rectangles[0];
				expect(Math.abs(x + width / 2 - (p.x + 20))).toBeLessThan(.5);
				expect(Math.abs(y + height / 2 - p.y)).toBeLessThan(.5);
				pointer("pointerup", moved, { pointerType: "touch", pointerId: 2 });
				pointer("pointerup", first, { pointerType: "touch" });
				key("0");
				pointer("pointerdown", p);
				const centered = readout();
				pointer("pointermove", { x: p.x + 10, y: p.y });
				pointer("pointermove", { x: p.x + 30, y: p.y });
				expect(readout()).toBe(centered);
				expect(panFrame).toBeDefined();
				act(() => { panFrame?.(0); });
				expect(readout()).toContain("X -150 to -140 ly");
				pointer("pointerup", { x: p.x + 30, y: p.y });
				key("0");
				pointer("pointermove", p);
				expect(get(".density-cell").textContent).toBe("X -280 to -270 ly · Z 270 to 280 ly · 19 systems · 4 populated");
			}
			if (scenario === "colors") {
				render();
				const scale = ".density select:has(option[value=linear])";
				change(scale, "linear");
				get<HTMLInputElement>("[name=low]").value = "20";
				get<HTMLInputElement>("[name=high]").value = "100";
				act(() => {
					get("form").dispatchEvent(new window.Event("submit", { bubbles: true, cancelable: true }) as unknown as Event);
				});
				const ticks = () => [...mount.querySelectorAll(".density-ticks span")].map(tick => tick.textContent);
				expect(ticks()).toEqual(["20", "60", "100"]);
				act(() => root.unmount());
				root = createRoot(mount);
				render();
				expect(get<HTMLSelectElement>(scale).value).toBe("linear");
				expect(get<HTMLInputElement>("[name=low]").value).toBe("20");
				expect(get<HTMLInputElement>("[name=high]").value).toBe("100");
				expect(ticks()).toEqual(["20", "60", "100"]);
				expect(caption()).toBe(full);
			}
			if (scenario === "age") {
				render();
				const filtered = () => get(".density-filtered .density-stats").textContent;
				const sumAges = () => [...mount.querySelectorAll(".density-ages li > :last-child")]
					.reduce((sum, count) => sum + Number(count.textContent?.replaceAll(",", "")), 0);
				const heading = () => get(".density-filtered h3").textContent;
				const matched = () => [...mount.querySelectorAll(".density-ages li[data-matched=true] > :first-child")]
					.map(label => label.textContent);
				expect(filtered()).toBe(full);
				expect(heading()).toBe("Systems of any age");
				expect(sumAges()).toBe(10117);
				expect(mount.textContent).toContain("measured from 2026-11-01T12:00:00.000000Z");
				change("label:has(option[value='2']) select", "2");
				expect(filtered()).toContain("10,010 systems in view");
				expect(heading()).toBe("Not observed in the last 7 days");
				expect(get(".density-filtered canvas").getAttribute("aria-label")).toStartWith("Not observed in the last 7 days per cell.");
				expect(matched()).toEqual(["7–30 days, matches filter", "30–90 days, matches filter", "90 days–1 year, matches filter",
					"1–3 years, matches filter", "3+ years, matches filter"]);
				change("label:has(option[value=newer]) select", "newer");
				expect(filtered()).toContain("50 systems in view");
				expect(heading()).toBe("Observed in the last 7 days");
				expect(matched()).toEqual(["<1 day, matches filter", "1–7 days, matches filter"]);
				expect(rectangles).toHaveLength(2);
				for (let i = 0; i < 3; i++) key("+");
				expect(caption()).toContain("1.95× · 118 systems in view");
				expect(filtered()).toContain("1.95× · 50 systems in view");
				expect(sumAges()).toBe(118);
				const primary = get<HTMLCanvasElement>(".density-primary canvas");
				const secondary = get<HTMLCanvasElement>(".density-filtered canvas");
				const coordinates = () => [".density-primary", ".density-filtered"].map(map =>
					get(map + " .density-cell").textContent?.split(" · ").slice(0, 2));
				act(() => primary.dispatchEvent(new window.FocusEvent("focusin", { bubbles: true }) as unknown as Event));
				act(() => secondary.dispatchEvent(new window.FocusEvent("focusin", { bubbles: true }) as unknown as Event));
				const before = coordinates();
				expect(before[0]).toEqual(before[1]);
				act(() => secondary.dispatchEvent(new window.KeyboardEvent("keydown", {
					key: "ArrowLeft", bubbles: true,
				}) as unknown as Event));
				const after = coordinates();
				expect(after[0]).not.toEqual(before[0]);
				expect(after[0]).toEqual(after[1]);
			}

			if (scenario === "fine") {
				const originalFetch = globalThis.fetch;
				let available = true;
				globalThis.fetch = Object.assign(async (input: URL | string | Request) => {
					const { pathname, search } = new URL(String(input), "http://fixture.test");
					if (pathname + search === `${explorerFeedPath}?formats=1,2,3`) return Response.json(available ? {
						status: "available", generation: "4", format: 1, started_at: "2026-12-13T01:00:00Z", completed_at: null, manifest: pyramid.manifestJson,
					} : { status: "unavailable" });
					expect(pathname).toStartWith(`${explorerFeedPath}/tiles/4/`);
					const bytes = pyramid.bytes.get(pathname.split("/").slice(-3).join("/"));
					return new Response(bytes ?? null, { status: bytes ? 200 : 404 });
				}, { preconnect: originalFetch.preconnect });
				const waitFor = async (check: () => boolean) => {
					for (let attempt = 0; attempt < 200 && !check(); attempt++) await act(() => Bun.sleep(10));
					expect(check()).toBe(true);
				};
				const inView = (text: string | null) => text!.match(/([\d,]+) (?:populated )?systems in view/)![1];
				try {
					render();
					expect(caption()).toContain("3,000 systems in view");
					expect(caption()).toContain("per 512 ly cell · Loading finer cells…");
					await waitFor(() => caption()!.includes("per 256 ly cell"));
					expect(caption()).toContain("3,000 systems in view");
					expect(caption()).not.toContain("finer");
					// The ages come from the tiles too, and the steps are the tiles' months.
					expect([...get("label:has(option[value='2']) select").querySelectorAll("option")].slice(0, 3).map(option => option.textContent))
						.toEqual(["Any", "1 month", "2 months"]);
					change("label:has(option[value='7']) select", "7");
					const { manifest, placed } = pyramid;
					const old = placed.filter(system => [7, 8, 9, 10, 11].includes(bucketOf(manifest, system.seenDay))).length;
					expect(get(".density-filtered h3").textContent).toBe("Not observed in the last 12 months");
					expect(inView(get(".density-filtered .density-stats").textContent)).toBe(old.toLocaleString());
					for (let i = 0; i < 10; i++) key("+");
					// The last fine cells stay in place while the new box loads.
					expect(caption()).toContain("per 256 ly cell · Updating finer cells…");
					await waitFor(() => !caption()!.includes("finer"));
					expect(caption()).toContain("per 32 ly cell");
					available = false;
					for (let i = 0; i < 3; i++) key("+");
					await waitFor(() => caption()!.includes("unavailable"));
					expect(caption()).toContain("per 512 ly cell · Finer cells unavailable · snapshot cells");
				} finally {
					globalThis.fetch = originalFetch;
				}
			}

			if (scenario === "shared") {
				function SharedMap({ control }: { control: NonNullable<Parameters<typeof useDensityView>[1]> }) {
					const { canvas, g, handlers } = useDensityView(galaxy, control);
					return <canvas ref={canvas} data-view={JSON.stringify(g.view)} {...handlers} />;
				}
				function SharedMaps() {
					const [view, onViewChange] = useState(() => fullView(galaxy));
					const control = { view, onViewChange };
					return <><SharedMap control={control} /><SharedMap control={control} /></>;
				}
				act(() => root.render(<SharedMaps />));
				const maps = [...mount.querySelectorAll("canvas")];
				const views = () => maps.map(map => JSON.parse(map.dataset.view!));
				for (const [map, key] of [[maps[0], "+"], [maps[1], "ArrowLeft"], [maps[1], "+"], [maps[0], "ArrowDown"]] as const) {
					const before = views()[0];
					act(() => {
						map.dispatchEvent(new window.KeyboardEvent("keydown", { key, bubbles: true }) as unknown as Event);
					});
					const [first, second] = views();
					expect(first).toEqual(second);
					if (key === "+") expect(first.zoom).toBeCloseTo(before.zoom * 1.25);
					else expect(first.center).not.toEqual(before.center);
				}
			}

		} finally {
			act(() => root.unmount());
		}
	} finally {
		Object.defineProperty(canvasPrototype, "getContext", originalContext);
		for (const [key, value] of Object.entries(previous)) {
			if (value) Object.defineProperty(globalThis, key, value);
			else Reflect.deleteProperty(globalThis, key);
		}
		await window.happyDOM.close();
	}
}
test("keyboard controls update density readouts and reset the view", () => verifyMap("keyboard"));
test("pointer controls pan, zoom, and read density cells", () => verifyMap("pointer"));
test("density scale and clips persist across reloads", () => verifyMap("colors"));
test("two controlled maps follow zoom and pan from either map", () => verifyMap("shared"));
test("age controls filter plotted cells and both maps share the viewport used by the histogram", () => verifyMap("age"));

test("both maps read finer cells from the tiles, keep them while loading, and fall back to snapshot cells", () => verifyMap("fine"));

test("compressed grids retain exact age counts", async () => {
	const cells = "[[0,0,9007199254740993,0,[0,0,0,0,0,0,9007199254740993,0]]]";
	const encoded = Buffer.from(Bun.gzipSync(cells)).toString("base64");
	const grid: DensityGrid = { ...galaxy, cells: [], cells_gzip: encoded };
	const feed: CoverageFeed = { status: "ok", snapshots: { store: {
		complete: true, observed_at: "", data: { schema: 2, galaxy_grid: grid },
	} } };
	await expandCoverageGrids(feed);
	expect(grid.cells).toEqual([[0, 0, "9007199254740993", 0, [0, 0, 0, 0, 0, 0, "9007199254740993", 0]]]);
	expect(grid.cells_gzip).toBeUndefined();
});
