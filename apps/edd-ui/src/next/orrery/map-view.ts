/** Moving about on the flat map. All in CSS pixels of the canvas. */
import type { Chart } from "./map-layout";
import type { MapView } from "./engine";

/** The part of the canvas that no panel covers. */
export type Area = { left: number; top: number; right: number; bottom: number };

/** Even the largest system starts no smaller than this, and goes on past the edges instead. */
const leastFirst = 0.62;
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

/** The first view: all of the map, with the line of a single star through the middle if the moons leave room for that. */
export function firstView(chart: Chart, area: Area): MapView {
	const zoom = Math.max(wholeZoom(chart, area), chart.names ? 1 : leastFirst);
	const middle = (from: number, to: number, low: number, high: number) => {
		const [start, end] = [from - low * zoom, to - high * zoom];
		return start > end ? start : (start + end) / 2;
	};
	const x = middle(area.left, area.right, chart.left, chart.right), y = middle(area.top, area.bottom, chart.top, chart.bottom);
	if (chart.rows.length !== 1) return { x, y, zoom };
	const wide = (chart.right - chart.left) * zoom <= area.right - area.left, high = (chart.bottom - chart.top) * zoom <= area.bottom - area.top;
	return inArea(chart, area, chart.down ? { x: wide ? (area.left + area.right) / 2 : x, y, zoom } : { x, y: high ? (area.top + area.bottom) / 2 : y, zoom });
}

/** Zooms by a factor, with the point under the pointer in its place. */
export function zoomAt(chart: Chart, area: Area, view: MapView, factor: number, at: { x: number; y: number }): MapView {
	const zoom = clamp(view.zoom * factor, farthest(chart, area), closest);
	const by = zoom / view.zoom;
	return inArea(chart, area, { x: at.x - (at.x - view.x) * by, y: at.y - (at.y - view.y) * by, zoom });
}

/** The least that a view has to move for a place on the map to be well inside of the area. */
export function bringIn(chart: Chart, area: Area, view: MapView, { x, y, r }: { x: number; y: number; r: number }): MapView {
	const room = r * view.zoom + 30;
	const shift = (at: number, from: number, to: number) => to - from < 2 * room ? (from + to) / 2 - at : clamp(at, from + room, to - room) - at;
	return inArea(chart, area, { ...view, x: view.x + shift(x * view.zoom + view.x, area.left, area.right), y: view.y + shift(y * view.zoom + view.y, area.top, area.bottom) });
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
