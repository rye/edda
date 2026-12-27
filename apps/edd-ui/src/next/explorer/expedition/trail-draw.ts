// The trail on the map: a solid line through the systems that the commander really visited, brighter where it is
// recent, with a mark where something good was found.
import { project, type Projection } from "../camera";
import type { Mark } from "../overlay";
import { pointOf, type TrailStep } from "./progress";
import { isGood } from "./trail";

/** Lines that end farther away than this many CSS pixels are slow to draw and show nothing. */
export const farthest = 50_000;
/** Not the color of the plan, of the selection or of any reading of the map. */
export const trailColor = "#5fe3d2";
export const goodColor = "#ffc857";
/** The oldest part is still easy to see on black. */
const oldest = .35;
/** Steps of the same brightness are one stroke, so that a long trail stays quick to draw. */
const shades = 12;
/** Closer together than about this many pixels, the marks of ordinary systems would hide the line. */
const apart = 14;

export function drawTrail(ctx: CanvasRenderingContext2D, p: Projection, steps: readonly TrailStep[]): Mark[] {
	const points = steps.map(({ position_ly }) => {
		const position = pointOf(position_ly), at = position && project(p, position);
		return at && Math.max(Math.abs(at.x), Math.abs(at.y)) <= farthest ? { position, x: at.x, y: at.y } : undefined;
	});
	const shadeOf = (index: number) => Math.min(shades - 1, Math.floor(shades * (index + 1) / steps.length));
	const alphaOf = (shade: number) => oldest + (1 - oldest) * shade / (shades - 1);
	/** What the journal has no jump for is broken. Where a trip was resumed there is no line. */
	const stroke = (by: TrailStep["by"], shade: number) => {
		ctx.beginPath();
		let any = false;
		for (let i = 1; i < steps.length; i++) {
			const from = points[i - 1], to = points[i];
			if (!from || !to || steps[i].by !== by || shadeOf(i) !== shade) continue;
			ctx.moveTo(from.x, from.y);
			ctx.lineTo(to.x, to.y);
			any = true;
		}
		if (!any) return;
		ctx.setLineDash([]);
		ctx.globalAlpha = .7;
		ctx.strokeStyle = "#050403";
		ctx.lineWidth = 6;
		ctx.stroke();
		ctx.setLineDash(by === "other" ? [6, 6] : []);
		ctx.globalAlpha = alphaOf(shade);
		ctx.strokeStyle = trailColor;
		ctx.lineWidth = 3;
		ctx.stroke();
	};
	ctx.lineCap = "round";
	for (let shade = 0; shade < shades; shade++) {
		stroke("other", shade);
		stroke("jump", shade);
	}
	ctx.setLineDash([]);
	ctx.lineCap = "butt";

	const marks: Mark[] = [];
	const dot = (index: number, radius: number, color: string) => {
		const { x, y, position } = points[index]!;
		ctx.globalAlpha = 1;
		ctx.beginPath();
		ctx.arc(x, y, radius, 0, 2 * Math.PI);
		ctx.fillStyle = color;
		ctx.fill();
		ctx.strokeStyle = "#050403";
		ctx.lineWidth = 1.5;
		ctx.stroke();
		marks.push({ address: steps[index].address, position, x, y });
	};
	const good = steps.map(isGood), taken = new Set<string>();
	points.forEach((at, i) => {
		const square = at && `${Math.floor(at.x / apart)} ${Math.floor(at.y / apart)}`;
		if (!square || good[i] || taken.has(square)) return;
		taken.add(square);
		dot(i, 2.5, trailColor);
	});
	points.forEach((at, i) => { if (at && good[i]) dot(i, 4.5, goodColor); });
	ctx.globalAlpha = 1;
	return marks;
}
