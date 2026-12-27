// The trip on the map: a line for each leg, broken where nobody looked at what is between its ends.
import { project, type Projection, type Vec3 } from "../camera";
import type { Leg } from "./planner";

export interface Route {
	start: Vec3;
	legs: readonly Leg[];
	/** Systems to mark, each with its number in the list. */
	marks: readonly { position: Vec3; label: string; address?: string }[];
}

/** Lines that end farther away than this many CSS pixels are slow to draw and show nothing. */
const farthest = 50_000;

export function drawRoute(ctx: CanvasRenderingContext2D, p: Projection, { start, legs }: Route) {
	let from = project(p, start);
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
}
