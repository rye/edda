// The trip on the map: a line for each leg, broken where nobody looked at what is between its ends.
import { project, type Projection, type Vec3 } from "../camera";
import type { Mark } from "../overlay";
import { drawTrail, farthest } from "./trail-draw";
import type { TrailStep } from "./progress";

export interface Route {
	/** Without it, there is nothing to draw a line from. */
	start?: Vec3;
	/** A broken line leads to a stop that is `unverified`. */
	legs: readonly { to: { position: Vec3 }; unverified: boolean }[];
	/** Systems to mark, each with its number in the list. */
	marks: readonly { position: Vec3; label: string; address?: string }[];
	/** Where the commander really went, the oldest first. */
	trail?: readonly TrailStep[];
}

/** Where to look to see all of a trip, and from how far. */
export function overview(places: readonly Vec3[]): { center: Vec3; distance: number } {
	const ends = (axis: keyof Vec3) => [Math.min(...places.map(at => at[axis])), Math.max(...places.map(at => at[axis]))];
	const [x, y, z] = [ends("x"), ends("y"), ends("z")];
	return { center: { x: (x[0] + x[1]) / 2, y: (y[0] + y[1]) / 2, z: (z[0] + z[1]) / 2 }, distance: Math.max(60, 2.2 * Math.max(...[x, y, z].map(([low, high]) => high - low))) };
}

/** Returns the systems of the trail that somebody can press. */
export function drawRoute(ctx: CanvasRenderingContext2D, p: Projection, { start, legs, trail }: Route): Mark[] {
	const marks = trail ? drawTrail(ctx, p, trail) : [];
	let from = start && project(p, start);
	ctx.lineCap = "round";
	for (const { to, unverified } of legs) {
		const end = project(p, to.position);
		if (from && end && Math.max(Math.abs(from.x), Math.abs(from.y), Math.abs(end.x), Math.abs(end.y)) <= farthest) {
			ctx.beginPath();
			ctx.moveTo(from.x, from.y);
			ctx.lineTo(end.x, end.y);
			ctx.setLineDash([]);
			ctx.globalAlpha = .7;
			ctx.strokeStyle = "#050403";
			ctx.lineWidth = 5;
			ctx.stroke();
			ctx.globalAlpha = 1;
			ctx.setLineDash(unverified ? [2, 7] : []);
			ctx.strokeStyle = "#ffffff";
			ctx.lineWidth = 2;
			ctx.stroke();
		}
		from = end;
	}
	ctx.setLineDash([]);
	ctx.lineCap = "butt";
	ctx.globalAlpha = 1;
	return marks;
}
