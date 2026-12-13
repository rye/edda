import { expect, test } from "bun:test";
import { Window } from "happy-dom";
import { act, useState } from "react";
import {
	boxZoom, cellAt, colorScale, defaultColors, fullView, geometry, indexGrid, keyboardView, pan, ramp, readColors, zoomAt,
} from "../src/next/density-map";
import { expandCoverageGrids, type CoverageFeed, type DensityGrid } from "../src/next/feeds";
import { densityParameters } from "../src/density";
import { maxDensityCells, maxDensitySpanLy, minDensityCellLy } from "../src/density-limits";
import { GalaxyView } from "../src/next/galaxy-view";

import { useDensityView } from "../src/next/use-density-view";
import { fineRequest } from "../src/next/use-fine-density";

const galaxy: DensityGrid = {
	width: 256, height: 256, cell_ly: 10, origin_x: -1_280, origin_z: -1_280,
	cells: [[100, 155, "19", "4"], [101, 155, "0", "0"], [120, 135, "99", "9"], [200, 55, "9999", "111"]],
};
const size = 560;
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
	const full = geometry(map, 800, view, undefined, undefined, 256);
	const zoomed = zoomAt(full, { x: 400, y: 400 }, 800 / full.pixelsPerLy / 2000);
	const primary = geometry(map, 800, zoomed, undefined, undefined, 256);
	const comparison = geometry(map, 400, zoomed, 800, undefined, 256);
	expect(primary.size / primary.pixelsPerLy).toBeCloseTo(2000);
	expect(comparison.size / comparison.pixelsPerLy).toBeCloseTo(2000);
});

test("live requests nest in snapshot cells and the feed serves the same lattice", () => {
	const map = { ...galaxy, cell_ly: 95_000 / 256, origin_x: -42_000, origin_z: -20_000 };
	const full = geometry(map, 800, fullView(map), undefined, undefined, 256);
	expect(fineRequest(full, map)).toBeUndefined();
	let finest = Infinity;
	for (const span of [12_000, 8_000, 2_000, 500, 256]) {
		const view = zoomAt(full, full.toPixel({ x: 25, z: 25_000 }), 800 / full.pixelsPerLy / span, { x: 400, y: 400 });
		const g = geometry(map, 800, view, undefined, undefined, 256);
		const query = new URLSearchParams(fineRequest(g, map));
		const [x0, z0, x1, z1, cells] = ["x0", "z0", "x1", "z1", "cells"].map(name => Number(query.get(name)));
		const [, , , , cell, width, height] = densityParameters(query);
		const ratio = Number(map.cell_ly) / cell;
		expect(Math.log2(ratio)).toBe(Math.round(Math.log2(ratio)));
		expect(ratio).toBeGreaterThan(1);
		expect(cell).toBeGreaterThanOrEqual(minDensityCellLy);
		expect(cell).toBeLessThan(finest);
		finest = cell;
		const lattice = (value: number, origin: number) => (value - origin) / cell;
		expect(lattice(x0, Number(map.origin_x))).toBeCloseTo(Math.round(lattice(x0, Number(map.origin_x))), 6);
		expect(lattice(z0, Number(map.origin_z))).toBeCloseTo(Math.round(lattice(z0, Number(map.origin_z))), 6);
		expect(Math.max(width, height)).toBe(cells);
		expect(width * cell).toBeCloseTo(x1 - x0, 6);
		expect(height * cell).toBeCloseTo(z1 - z0, 6);
		expect(cells).toBeLessThanOrEqual(maxDensityCells);
		expect(Math.max(x1 - x0, z1 - z0)).toBeLessThanOrEqual(maxDensitySpanLy);
		const southwest = g.toLy({ x: 0, y: 800 });
		const northeast = g.toLy({ x: 800, y: 0 });
		expect(x0).toBeLessThanOrEqual(southwest.x);
		expect(z0).toBeLessThanOrEqual(southwest.z);
		expect(x1).toBeGreaterThanOrEqual(northeast.x);
		expect(z1).toBeGreaterThanOrEqual(northeast.z);
	}
	expect(() => densityParameters(new URLSearchParams({ x0: "0", z0: "0", x1: "16385", z1: "1", cells: "256" })))
		.toThrow("at most 16,384 ly");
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
		if (scenario === "age" || scenario === "fine") {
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
		const render = () => act(() => root.render(<GalaxyView data={data} />));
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
				expect(mount.textContent).toContain("Age data unavailable");
				expect(get<HTMLSelectElement>("label:has(option[value='2']) select").disabled).toBe(true);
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
				act(() => get<HTMLButtonElement>(".density button").click());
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
				expect(caption()).toBe("11.03× · 118 systems in view · peak 99 per 10 ly cell · Loading live grid…");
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
				const paths: URL[] = [];
				const requested = Promise.withResolvers<void>();
				const second = Promise.withResolvers<void>();
				const fallback = Promise.withResolvers<Response>();
				const response = Promise.withResolvers<Response>();
				globalThis.fetch = Object.assign(async (input: URL | string | Request) => {
					const path = new URL(String(input), "http://fixture.test");
					paths.push(path);
					if (paths.length > 1) {
						second.resolve();
						return fallback.promise;
					}
					requested.resolve();
					return response.promise;
				}, { preconnect: originalFetch.preconnect });
				try {
					render();
					key("+");
					// At 1.25× no nested grid fits within the feed's cell limit.
					expect(caption()).not.toContain("live grid");
					for (let i = 0; i < 4; i++) key("+");
					change("label:has(option[value='2']) select", "2");
					expect(caption()).toContain("per 10 ly cell · Loading live grid…");
					await act(async () => { await requested.promise; });
					expect(paths).toHaveLength(1);
					const path = paths[0];
					expect(path.pathname).toBe("/v1/dashboard/galaxy/density");
					const [x0, z0, x1, z1, cells] = ["x0", "z0", "x1", "z1", "cells"].map(name => Number(path.searchParams.get(name)));
					const cell = Math.max(x1 - x0, z1 - z0) / cells;
					// Live cells halve the snapshot cell and start on its lattice, so they nest exactly.
					expect(cell).toBe(5);
					expect((x0 - Number(galaxy.origin_x)) % (16 * cell)).toBe(0);
					expect((z0 - Number(galaxy.origin_z)) % (16 * cell)).toBe(0);
					expect(cells).toBeLessThanOrEqual(256);
					const view = geometry(galaxy, size, { ...fullView(galaxy), zoom: 1.25 ** 5 });
					const sw = view.toLy({ x: 0, y: size });
					const ne = view.toLy({ x: size, y: 0 });
					expect(x0).toBeLessThanOrEqual(sw.x);
					expect(z0).toBeLessThanOrEqual(sw.z);
					expect(x1).toBeGreaterThanOrEqual(ne.x);
					expect(z1).toBeGreaterThanOrEqual(ne.z);
					const [, , , , served, width, height] = densityParameters(path.searchParams);
					expect([served, width, height]).toEqual([cell, (x1 - x0) / cell, (z1 - z0) / cell]);
					await act(async () => {
						response.resolve(Response.json({ status: "available", age_reference: "2026-11-02T12:00:00.000000Z", grid: {
							width, height, cell_ly: cell, origin_x: x0, origin_z: z0,
							cells: [[-x0 / cell, -z0 / cell, 12, 3, [2, 0, 10, 0, 0, 0, 0, 0]]],
						} }));
					});
					expect(caption()).toContain("12 systems in view · peak 12 per 5 ly cell · Live grid");
					expect(get(".density-filtered .density-stats").textContent).toContain("10 systems in view");
					act(() => { panFrame?.(performance.now() + 200); });
					// Snapshot cells stay beneath a veil over the live box, and the live cell
					// at the origin starts exactly at the canvas center.
					const veil = rectangles.findIndex(([left, top, w, h]) => left <= 0 && top <= 0 && left + w >= size && top + h >= size);
					expect(veil).toBeGreaterThan(0);
					expect(rectangles.slice(veil + 1)).toEqual([[size / 2, size / 2 - 3, 3, 3]]);
					pointer("pointermove", { x: size / 2 + 1, y: size / 2 - 1 });
					expect(readout()).toContain("X 0 to 5 ly · Z 0 to 5 ly · 12 systems · 3 populated");
					for (let i = 0; i < 3; i++) key("ArrowLeft");
					// The previous live grid stays in place while the new box loads.
					expect(caption()).toContain("per 5 ly cell · Updating live grid…");
					await act(async () => { await second.promise; });
					await act(async () => { fallback.resolve(new Response(null, { status: 404 })); });
					expect(caption()).toContain("per 10 ly cell · Live grid unavailable · snapshot cells");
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

test("zoom requests nested live cells for both maps, keeps them while panning, and falls back to snapshot cells", () => verifyMap("fine"));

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
