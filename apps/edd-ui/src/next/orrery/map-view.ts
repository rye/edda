/** Moving about on the flat map. All in CSS pixels of the canvas. */
import { leastFirst, type Chart } from "./map-layout";
import type { MapView } from "./engine";

/** The part of the canvas that no panel covers. */
export type Area = { left: number; top: number; right: number; bottom: number };

export const closest = 14;
/** How far a view zooms out past the one of the whole map before it leaves the system. */
const slack = 0.8;

const clamp = (value: number, low: number, high: number) => Math.min(high, Math.max(low, value));
const between = (value: number, one: number, two: number) => clamp(value, Math.min(one, two), Math.max(one, two));

/** The zoom at which all of the map shows. */
export const wholeZoom = ({ left, top, right, bottom }: Chart, area: Area) =>
	Math.min(1, (area.right - area.left) / Math.max(1, right - left), (area.bottom - area.top) / Math.max(1, bottom - top));

/** Smaller than this, the view leaves the system. */
export const farthest = (chart: Chart, area: Area) => wholeZoom(chart, area) * slack;

/** Keeps the map in the area, or the area on the map if that is larger. */
export function inArea(chart: Chart, area: Area, { x, y, zoom }: MapView): MapView {
	return {
		x: between(x, area.left - chart.left * zoom, area.right - chart.right * zoom),
		y: between(y, area.top - chart.top * zoom, area.bottom - chart.bottom * zoom), zoom,
	};
}

/** The first view: all of the map in the middle, or the start of it if that would be too small. */
export function firstView(chart: Chart, area: Area): MapView {
	const zoom = Math.max(wholeZoom(chart, area), chart.names ? 1 : leastFirst);
	const middle = (from: number, to: number, low: number, high: number) => {
		const [start, end] = [from - low * zoom, to - high * zoom];
		return start > end ? start : (start + end) / 2;
	};
	const x = middle(area.left, area.right, chart.left, chart.right), y = middle(area.top, area.bottom, chart.top, chart.bottom);
	return { x, y, zoom };
}

/** Zooms by a factor, with the point under the pointer in its place. */
export function zoomAt(chart: Chart, area: Area, view: MapView, factor: number, at: { x: number; y: number }): MapView {
	const zoom = clamp(view.zoom * factor, farthest(chart, area), closest);
	const by = zoom / view.zoom;
	return inArea(chart, area, { x: at.x - (at.x - view.x) * by, y: at.y - (at.y - view.y) * by, zoom });
}

/** What the arrows at the edges cover, and a little more. */
const edges = { across: 72, down: 48 };
/** The least that a view has to move for a place on the map to be well inside of the area. */
export function bringIn(chart: Chart, area: Area, view: MapView, { x, y, r }: { x: number; y: number; r: number }): MapView {
	const shift = (at: number, from: number, to: number, edge: number) => {
		const room = Math.min(r * view.zoom + edge, (to - from) / 2);
		return clamp(at, from + room, to - room) - at;
	};
	return inArea(chart, area, {
		...view, x: view.x + shift(x * view.zoom + view.x, area.left, area.right, edges.across), y: view.y + shift(y * view.zoom + view.y, area.top, area.bottom, edges.down),
	});
}

export type Side = "left" | "right" | "top" | "bottom";
/** How many bodies are past each edge. */
export function beyond({ bodies }: Chart, area: Area, { x, y, zoom }: MapView): Record<Side, number> {
	const out = { left: 0, right: 0, top: 0, bottom: 0 };
	for (const body of bodies.values()) {
		const [px, py] = [body.x * zoom + x, body.y * zoom + y];
		if (px < area.left - 2) out.left++;
		else if (px > area.right + 2) out.right++;
		else if (py < area.top - 2) out.top++;
		else if (py > area.bottom + 2) out.bottom++;
	}
	return out;
}
