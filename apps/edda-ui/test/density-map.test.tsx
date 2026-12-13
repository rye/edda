import { expect, test } from "bun:test";
import { Window } from "happy-dom";
import { act } from "react";
import {
	boxZoom, cellAt, colorScale, defaultColors, fullView, geometry, indexGrid, zoomAt,
} from "../src/next/density-map";
import type { CoverageFeed, DensityGrid } from "../src/next/feeds";
import { GalaxyView } from "../src/next/galaxy-view";

const galaxy: DensityGrid = {
	width: 256, height: 256, cell_ly: 10, origin_x: -1_280, origin_z: -1_280,
	cells: [[100, 155, "19", "4"], [120, 135, "99", "9"], [200, 55, "9999", "111"]],
};
const size = 560;
const initial = geometry(galaxy, size, fullView);
const point = (x: number, y: number) => ({ x: initial.left + x * initial.step, y: initial.top + y * initial.step });

test("zoom anchors the pointer and clamps the cell size", () => {
	const anchor = point(103.5, 101.5);
	const result = geometry(galaxy, size, zoomAt(fullView, size, initial.maxZoom, anchor, 100));
	expect(result.step).toBeCloseTo(64);
	expect(result.toGrid(anchor).x).toBeCloseTo(103.5);
	expect(result.toGrid(anchor).y).toBeCloseTo(101.5);
	const moved = { x: anchor.x + 15, y: anchor.y - 25 };
	const pinch = geometry(galaxy, size, zoomAt(fullView, size, initial.maxZoom, anchor, 2, moved));
	expect(pinch.toGrid(moved).x).toBeCloseTo(103.5);
	expect(pinch.toGrid(moved).y).toBeCloseTo(101.5);
});

test("box zoom fits the selected cells and full view covers the grid", () => {
	const selection = boxZoom(galaxy, size, fullView, point(100.1, 100.1), point(124.9, 124.9));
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
	expect(read(-1, 50)).toBeUndefined();
});

test("scale and clipping change colors and use the same count axis as the color bar", () => {
	const log = colorScale(defaultColors, 9999);
	const sqrt = colorScale({ ...defaultColors, scale: "sqrt" }, 9999);
	const linear = colorScale({ ...defaultColors, scale: "linear" }, 9999);
	expect(new Set([log.color(99), sqrt.color(99), linear.color(99)]).size).toBe(3);
	expect(log.ticks).toEqual([0, 99, 9999]);
	expect(log.position(99)).toBeCloseTo(.5);
	const clip = colorScale({ scale: "linear", low: 20, high: 100 }, 9999);
	expect(clip.ticks).toEqual([20, 60, 100]);
	expect(clip.position(60)).toBe(.5);
	expect(clip.color(19)).toBe(clip.color(20));
	expect(clip.color(9999)).toBe(clip.color(100));
	expect(clip.color(99)).not.toBe(linear.color(99));
});

test("map controls update visible counts, reset the view, and restore the scale and clips on reload", async () => {
	const window = new Window({ url: "http://fixture.test" });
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
		const render = () => act(async () => root.render(<GalaxyView data={data} />));
		const get = <T extends Element>(selector: string) => mount.querySelector<T>(selector)!;
		const key = (value: string) => act(async () => {
			get("canvas").dispatchEvent(new window.KeyboardEvent("keydown", { bubbles: true, key: value }) as unknown as Event);
		});
		const change = (selector: string, value: string) => act(async () => {
			const select = get<HTMLSelectElement>(selector);
			select.value = value;
			select.dispatchEvent(new window.Event("change", { bubbles: true }) as unknown as Event);
		});
		const pointer = (type: string, { x, y }: { x: number; y: number }, shiftKey = false) =>
			act(async () => {
				get("canvas").dispatchEvent(new window.PointerEvent(type, {
					bubbles: true, pointerId: 1, clientX: x, clientY: y, shiftKey,
				}) as unknown as Event);
			});
		const caption = () => get(".density > p:last-child").textContent;
		const full = "1.00× · 10,117 systems in view · peak 9,999 per 10 ly cell";
		try {
			await render();
			expect(caption()).toBe(full);
			get<HTMLCanvasElement>("canvas").focus();
			for (let i = 0; i < 3; i++) await key("+");
			expect(caption()).toBe("1.95× · 118 systems in view · peak 99 per 10 ly cell");
			await key("-");
			expect(caption()).toContain("1.56×");
			for (const value of ["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown"]) {
				const event = new window.KeyboardEvent("keydown", { bubbles: true, cancelable: true, key: value });
				await act(async () => { get("canvas").dispatchEvent(event as unknown as Event); });
				expect(event.defaultPrevented).toBe(true);
			}
			await key("0");
			expect(caption()).toBe(full);
			await key("+");
			await act(async () => get<HTMLButtonElement>(".density button").click());
			expect(caption()).toBe(full);
			await key("+");
			await change(".density select", "galaxy");
			expect(caption()).toBe(full);

			const p = point(100.5, 100.5);
			await pointer("pointerdown", point(100.1, 100.1), true);
			await pointer("pointermove", point(124.9, 124.9), true);
			expect(get(".density-selection")).toBeTruthy();
			await pointer("pointerup", point(124.9, 124.9), true);
			expect(caption()).toBe("11.03× · 118 systems in view · peak 99 per 10 ly cell");
			await key("0");
			await act(async () => {
				const event = new window.WheelEvent("wheel", { cancelable: true, deltaY: -250 });
				// Happy DOM's WheelEvent omits the inherited mouse coordinates.
				Object.defineProperties(event, { clientX: { value: p.x }, clientY: { value: p.y } });
				get("canvas").dispatchEvent(event as unknown as Event);
			});
			expect(caption()).toContain("1.65×");
			expect(get(".density-cell").textContent).toContain("19 systems · 4 populated");
			await key("0");
			await pointer("pointermove", p);
			expect(get(".density-cell").textContent).toBe("X -280 to -270 ly · Z 270 to 280 ly · 19 systems · 4 populated");

			const scale = ".density select:has(option[value=linear])";
			await change(scale, "linear");
			get<HTMLInputElement>("[name=low]").value = "20";
			get<HTMLInputElement>("[name=high]").value = "100";
			await act(async () => {
				get("form").dispatchEvent(new window.Event("submit", { bubbles: true, cancelable: true }) as unknown as Event);
			});
			const ticks = () => [...mount.querySelectorAll(".density-ticks span")].map(tick => tick.textContent);
			expect(ticks()).toEqual(["20", "60", "100"]);
			await act(async () => root.unmount());
			root = createRoot(mount);
			await render();
			expect(get<HTMLSelectElement>(scale).value).toBe("linear");
			expect(get<HTMLInputElement>("[name=low]").value).toBe("20");
			expect(get<HTMLInputElement>("[name=high]").value).toBe("100");
			expect(ticks()).toEqual(["20", "60", "100"]);
			expect(caption()).toBe(full);
		} finally {
			await act(async () => root.unmount());
		}
	} finally {
		for (const [key, value] of Object.entries(previous)) {
			if (value) Object.defineProperty(globalThis, key, value);
			else Reflect.deleteProperty(globalThis, key);
		}
		await window.happyDOM.close();
	}
});
