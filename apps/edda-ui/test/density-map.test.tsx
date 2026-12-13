import { expect, test } from "bun:test";
import { Window } from "happy-dom";
import { act, useState } from "react";
import {
	boxZoom, cellAt, colorScale, defaultColors, fullView, geometry, indexGrid, keyboardView, pan, ramp, readColors, zoomAt,
} from "../src/next/density-map";
import type { CoverageFeed, DensityGrid } from "../src/next/feeds";
import { GalaxyView } from "../src/next/galaxy-view";

import { useDensityView } from "../src/next/use-density-view";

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

async function verifyMap(scenario: "keyboard" | "pointer" | "colors" | "shared") {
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
		const mount = document.createElement("div");
		document.body.append(mount);
		let root = createRoot(mount);
		const render = () => act(() => root.render(<GalaxyView data={data} />));
		const get = <T extends Element>(selector: string) => mount.querySelector<T>(selector)!;
		const key = async (value: string, modifiers = {}) => {
			const event = new window.KeyboardEvent("keydown", { bubbles: true, cancelable: true, key: value, ...modifiers });
			await act(() => { get("canvas").dispatchEvent(event as unknown as Event); });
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
		const wheel = async (deltaY: number, { x, y }: { x: number; y: number }, ctrlKey = false) => {
			const event = new window.WheelEvent("wheel", { cancelable: true, deltaY });
			// Happy DOM's WheelEvent omits the inherited mouse coordinates and modifiers.
			Object.defineProperties(event, { clientX: { value: x }, clientY: { value: y }, ctrlKey: { value: ctrlKey } });
			await act(() => { get("canvas").dispatchEvent(event as unknown as Event); });
			return event.defaultPrevented;
		};
		const full = "1.00× · 10,117 systems in view · peak 9,999 per 10 ly cell";
		try {
			if (scenario === "keyboard") {
				await render();
				expect(caption()).toBe(full);
				const canvas = get<HTMLCanvasElement>("canvas");
				expect(canvas.getAttribute("role")).toBe("application");
				expect(canvas.getAttribute("aria-roledescription")).toBe("map");
				expect(get("[aria-live=polite]:has(.density-cell)").contains(get(".density-stats"))).toBe(true);
				expect(rectangles).toHaveLength(3);
				expect(canvas.width).toBe(1120);
				expect(transforms.at(-1)).toEqual([2, 0, 0, 2, 0, 0]);
				await act(() => {
					window.devicePixelRatio = 1.5;
					ratioQuery.dispatchEvent(new window.Event("change"));
				});
				expect(canvas.width).toBe(840);
				expect(transforms.at(-1)).toEqual([1.5, 0, 0, 1.5, 0, 0]);
				await act(() => canvas.focus());
				expect(readout()).toContain("X 0 to 10 ly");
				for (const modifier of ["ctrlKey", "metaKey", "altKey"]) {
					expect(await key("+", { [modifier]: true })).toBe(false);
					expect(caption()).toBe(full);
				}
				for (let i = 0; i < 3; i++) await key("+");
				expect(caption()).toBe("1.95× · 118 systems in view · peak 99 per 10 ly cell");
				await key("-");
				expect(caption()).toContain("1.56×");
				const center = readout();
				expect(await key("ArrowLeft")).toBe(true);
				expect(readout()).toContain("X -110 to -100 ly");
				expect(await key("ArrowRight")).toBe(true);
				expect(readout()).toBe(center);
				expect(await key("ArrowUp")).toBe(true);
				expect(readout()).toContain("Z 100 to 110 ly");
				expect(await key("ArrowDown")).toBe(true);
				expect(readout()).toBe(center);
				await key("0");
				expect(caption()).toBe(full);
				await key("+");
				await act(() => get<HTMLButtonElement>(".density button").click());
				expect(caption()).toBe(full);
				await key("+");
				await change(".density select", "galaxy");
				expect(caption()).toBe(full);
			}
			if (scenario === "pointer") {
				await render();
				const p = point(100.5, 100.5);
				await pointer("pointerdown", point(100.6, 100.6), { shiftKey: true });
				await pointer("pointermove", point(124.4, 124.4), { shiftKey: true });
				expect(get(".density-selection")).toBeTruthy();
				await pointer("pointerup", point(124.4, 124.4), { shiftKey: true });
				expect(caption()).toBe("11.03× · 118 systems in view · peak 99 per 10 ly cell");
				await key("0");
				expect(await wheel(250, p)).toBe(false);
				expect(await wheel(-250, p)).toBe(true);
				expect(caption()).toContain("1.65×");
				expect(readout()).toContain("19 systems · 4 populated");
				await key("0");
				expect(await wheel(-250, p, true)).toBe(true);
				expect(caption()).toContain("12.18×");
				expect(await wheel(-500, p, true)).toBe(true);
				expect(await wheel(-500, p, true)).toBe(true);
				expect(await wheel(-500, p)).toBe(false);
				await key("0");
				await pointer("pointerdown", point(100.6, 100.6), { shiftKey: true });
				await pointer("pointermove", point(124.4, 124.4), { shiftKey: true });
				expect(await key("Escape")).toBe(true);
				expect(get(".density-selection")).toBeNull();
				await pointer("pointerup", point(124.4, 124.4));
				expect(caption()).toBe(full);

				// The low-count cell begins at the first pinch midpoint. Moving the
				// second finger doubles the spread and moves that cell with the midpoint.
				const first = { x: p.x - 20, y: p.y };
				const second = { x: p.x + 20, y: p.y };
				const moved = { x: p.x + 60, y: p.y };
				await pointer("pointerdown", first, { pointerType: "touch" });
				await pointer("pointerdown", second, { pointerType: "touch", pointerId: 2 });
				await pointer("pointermove", moved, { pointerType: "touch", pointerId: 2 });
				expect(caption()).toContain("2.00×");
				const [x, y, width, height] = rectangles[0];
				expect(Math.abs(x + width / 2 - (p.x + 20))).toBeLessThan(.5);
				expect(Math.abs(y + height / 2 - p.y)).toBeLessThan(.5);
				await pointer("pointerup", moved, { pointerType: "touch", pointerId: 2 });
				await pointer("pointerup", first, { pointerType: "touch" });
				await key("0");
				await pointer("pointerdown", p);
				const centered = readout();
				await pointer("pointermove", { x: p.x + 10, y: p.y });
				await pointer("pointermove", { x: p.x + 30, y: p.y });
				expect(readout()).toBe(centered);
				expect(panFrame).toBeDefined();
				await act(() => { panFrame?.(0); });
				expect(readout()).toContain("X -150 to -140 ly");
				await pointer("pointerup", { x: p.x + 30, y: p.y });
				await key("0");
				await pointer("pointermove", p);
				expect(get(".density-cell").textContent).toBe("X -280 to -270 ly · Z 270 to 280 ly · 19 systems · 4 populated");
			}
			if (scenario === "colors") {
				await render();
				const scale = ".density select:has(option[value=linear])";
				await change(scale, "linear");
				get<HTMLInputElement>("[name=low]").value = "20";
				get<HTMLInputElement>("[name=high]").value = "100";
				await act(() => {
					get("form").dispatchEvent(new window.Event("submit", { bubbles: true, cancelable: true }) as unknown as Event);
				});
				const ticks = () => [...mount.querySelectorAll(".density-ticks span")].map(tick => tick.textContent);
				expect(ticks()).toEqual(["20", "60", "100"]);
				await act(() => root.unmount());
				root = createRoot(mount);
				await render();
				expect(get<HTMLSelectElement>(scale).value).toBe("linear");
				expect(get<HTMLInputElement>("[name=low]").value).toBe("20");
				expect(get<HTMLInputElement>("[name=high]").value).toBe("100");
				expect(ticks()).toEqual(["20", "60", "100"]);
				expect(caption()).toBe(full);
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
				await act(() => root.render(<SharedMaps />));
				const maps = [...mount.querySelectorAll("canvas")];
				const views = () => maps.map(map => JSON.parse(map.dataset.view!));
				for (const [map, key] of [[maps[0], "+"], [maps[1], "ArrowLeft"], [maps[1], "+"], [maps[0], "ArrowDown"]] as const) {
					const before = views()[0];
					await act(() => {
						map.dispatchEvent(new window.KeyboardEvent("keydown", { key, bubbles: true }) as unknown as Event);
					});
					const [first, second] = views();
					expect(first).toEqual(second);
					if (key === "+") expect(first.zoom).toBeCloseTo(before.zoom * 1.25);
					else expect(first.center).not.toEqual(before.center);
				}
			}

		} finally {
			await act(() => root.unmount());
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
