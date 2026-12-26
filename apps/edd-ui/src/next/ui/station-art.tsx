import { useMemo } from "react";
import { stationShape, type StationShape } from "./icons/station";

type Point = readonly [x: number, y: number, z: number];
type Edge = readonly [Point, Point];

/** Joins the corners that are closest to each other, which are the edges of a regular solid. */
function solid(corners: Point[]): Edge[] {
	const pairs = corners.flatMap((a, index) => corners.slice(index + 1).map((b): [Edge, number] => [[a, b], Math.hypot(a[0] - b[0], a[1] - b[1], a[2] - b[2])]));
	const shortest = Math.min(...pairs.map(([, length]) => length));
	return pairs.filter(([, length]) => length < shortest * 1.01).map(([edge]) => edge);
}
const loop = (points: Point[]): Edge[] => points.map((point, index) => [point, points[(index + 1) % points.length]]);
function box(x: number, y: number, z: number, width: number, height: number, depth: number): Edge[] {
	const corners = (side: number): Point[] => [[-1, -1], [1, -1], [1, 1], [-1, 1]].map(([a, b]) => [x + a * width / 2, y + side * height / 2, z + b * depth / 2]);
	const [low, high] = [corners(-1), corners(1)];
	return [...loop(low), ...loop(high), ...low.map((corner, index): Edge => [corner, high[index]])];
}
/** Around the vertical axis. */
const circle = (radius: number, y: number, count: number) => Array.from({ length: count }, (_, index): Point => {
	const angle = index / count * 2 * Math.PI;
	return [radius * Math.cos(angle), y, radius * Math.sin(angle)];
});
function drum(rings: [radius: number, y: number][], count: number): Edge[] {
	const circles = rings.map(([radius, y]) => circle(radius, y, count));
	return [...circles.flatMap(loop), ...circles.slice(1).flatMap((ring, index) => ring.map((point, at): Edge => [circles[index][at], point]))];
}
const signs = [-1, 1], golden = (1 + Math.sqrt(5)) / 2;
const move = (edges: Edge[], x: number, y: number, z: number, scale = 1) => edges.map(edge => edge.map(([a, b, c]): Point => [a * scale + x, b * scale + y, c * scale + z]) as unknown as Edge);
const ground = () => [30, 62, 96].flatMap(radius => loop(circle(radius * 1.25, 40, 36)));

/** About 100 units in each direction from the center, with y down. */
const shapes: Record<StationShape, () => Edge[]> = {
	coriolis: () => [
		...move(solid(signs.flatMap(a => signs.flatMap((b): Point[] => [[a, b, 0], [a, 0, b], [0, a, b]]))), 0, 0, 0, 82),
		...box(0, 0, 82, 46, 15, 2), ...box(0, 0, 82, 58, 27, 2), ...box(0, -96, 0, 10, 30, 10), ...box(0, 96, 0, 10, 30, 10),
	],
	orbis: () => [...drum([[112, -9], [112, 9], [92, 9], [92, -9], [112, -9]], 30), ...drum([[14, -78], [22, -46], [22, 52], [12, 92]], 10), ...drum([[44, -62], [44, -54]], 16),
		...[0, 60, 120, 180, 240, 300].flatMap((turn): Edge[] => { const angle = turn * Math.PI / 180, [x, z] = [Math.cos(angle), Math.sin(angle)]; return [[[22 * x, -5, 22 * z], [92 * x, -5, 92 * z]], [[22 * x, 5, 22 * z], [92 * x, 5, 92 * z]]]; })],
	ocellus: () => [...drum(Array.from({ length: 9 }, (_, index): [number, number] => { const angle = (index + .6) / 9.2 * Math.PI; return [82 * Math.sin(angle), -82 * Math.cos(angle) - 8]; }), 20), ...drum([[15, 72], [15, 104], [26, 108], [26, 114]], 12), ...drum([[8, -90], [8, -108]], 8)],
	dodec: () => [...move(solid([
		...signs.flatMap(a => signs.flatMap(b => signs.map((c): Point => [a, b, c]))),
		...signs.flatMap(a => signs.flatMap((b): Point[] => [[0, a / golden, b * golden], [a / golden, b * golden, 0], [a * golden, 0, b / golden]])),
	]), 0, 0, 0, 58), ...box(0, 0, 80, 40, 13, 2)],
	asteroid: () => [...drum(Array.from({ length: 8 }, (_, index): [number, number] => { const angle = (index + .5) / 8 * Math.PI; return [(82 + 13 * Math.sin(index * 2.3)) * Math.sin(angle), -84 * Math.cos(angle)]; }), 11), ...box(4, 4, 88, 50, 17, 8), ...box(4, 4, 88, 66, 32, 8), ...box(-36, -88, 0, 12, 26, 12)],
	outpost: () => [...box(0, 0, 0, 14, 190, 14), ...box(0, -30, 0, 150, 8, 8), ...box(-88, -30, 0, 44, 6, 52), ...box(88, -30, 0, 44, 6, 52), ...box(0, 40, 0, 96, 8, 8), ...box(0, 40, 58, 44, 6, 44), ...box(0, 40, 24, 8, 6, 24), ...drum([[24, -70], [30, -58], [30, -48]], 10), ...drum([[20, 62], [20, 84]], 8)],
	ship: () => [...box(0, 0, 0, 200, 30, 44), ...box(-36, -28, 0, 84, 26, 32), ...box(-60, -52, 0, 22, 22, 20), ...box(76, 0, 0, 40, 46, 64), ...box(20, 22, 0, 90, 14, 28), ...box(112, 0, -18, 24, 16, 16), ...box(112, 0, 18, 24, 16, 16)],
	carrier: () => [...box(0, 0, 0, 210, 12, 70), ...box(16, 22, 0, 150, 32, 44), ...box(42, -30, -14, 46, 48, 26), ...box(48, -62, -14, 24, 16, 14), ...[-86, -52, -18].flatMap(x => box(x, -8, 14, 26, 4, 28)), ...box(100, 14, -20, 20, 20, 20), ...box(100, 14, 20, 20, 20, 20)],
	port: () => [...ground(), ...drum([[62, 40], [58, 14], [40, -10], [14, -22]], 18), ...box(0, -50, 0, 9, 56, 9), ...box(-88, 35, 20, 34, 6, 34), ...box(84, 35, 34, 34, 6, 34), ...box(80, 28, -36, 26, 22, 26)],
	settlement: () => [...ground(), ...box(-46, 22, 0, 46, 36, 40), ...box(10, 10, -26, 34, 60, 34), ...box(52, 26, 18, 40, 28, 40), ...drum([[18, 40], [18, 18], [9, 8]], 12).map(edge => edge.map(([x, y, z]): Point => [x - 2, y, z + 46]) as unknown as Edge), ...box(10, -34, -26, 4, 30, 4), ...box(-96, 36, 40, 30, 5, 30)],
	building: () => [...[-60, -20, 20, 60].flatMap(x => [-46, -6, 34].flatMap(y => box(x, y + 6, 0, 40, 40, 44))), ...box(0, -96, 0, 180, 7, 7), ...box(-70, -80, 0, 7, 26, 7), ...[-60, 20].flatMap((x): Edge[] => [[[x - 20, 60, 22], [x + 20, 20, 22]], [[x + 20, 20, 22], [x - 20, -20, 22]], [[x - 20, -20, 22], [x + 20, -60, 22]]]), [[70, -92, 0], [70, -66, 0]], ...box(70, -60, 0, 14, 12, 14)],
	unknown: () => drum(Array.from({ length: 7 }, (_, index): [number, number] => { const angle = (index + .5) / 7 * Math.PI; return [78 * Math.sin(angle), -78 * Math.cos(angle)]; }), 14),
};

const pieces = 6, turn = .62, tilt = .34;

/**
 * A station as a drawing of light, for a hero. It shows the kind of station and not the station itself.
 * `built`, from 0 to 1, leaves what is still missing as faint dots, from the bottom up.
 */
export function StationArt({ type, built = 1 }: { type?: string | null; built?: number }) {
	const paths = useMemo(() => {
		const edges = shapes[stationShape(type)]();
		const heights = edges.flat().map(([, y]) => y);
		const [top, bottom] = [Math.min(...heights), Math.max(...heights)];
		const line = bottom - built * (bottom - top);
		const depths = ["", "", "", ""];
		let missing = "";
		const project = ([x, y, z]: Point) => {
			const [a, b] = [x * Math.cos(turn) + z * Math.sin(turn), z * Math.cos(turn) - x * Math.sin(turn)];
			const depth = b * Math.cos(tilt) - y * Math.sin(tilt), scale = 2.35 * 620 / (620 - depth);
			return [a * scale, (y * Math.cos(tilt) + b * Math.sin(tilt)) * scale, depth] as const;
		};
		for (const [from, to] of edges) for (let piece = 0; piece < pieces; piece++) {
			const [a, b] = [piece, piece + 1].map(step => from.map((value, axis) => value + (to[axis] - value) * step / pieces) as unknown as Point);
			const [p, q] = [project(a), project(b)];
			const path = `M${p[0].toFixed(1)} ${p[1].toFixed(1)}L${q[0].toFixed(1)} ${q[1].toFixed(1)}`;
			if (built < 1 && (a[1] + b[1]) / 2 < line) missing += path;
			else depths[Math.min(3, Math.max(0, Math.floor((p[2] + 110) / 55)))] += path;
		}
		return { depths, missing };
	}, [type, built]);
	return <svg viewBox="-560 -320 920 640" preserveAspectRatio="xMidYMid meet" aria-hidden="true" fill="none" strokeLinecap="round">
		<defs><radialGradient id="station-art-glow"><stop offset="0" stopColor="var(--accent)" stopOpacity=".2" /><stop offset="1" stopColor="var(--accent)" stopOpacity="0" /></radialGradient></defs>
		<circle r="330" fill="url(#station-art-glow)" />
		{paths.missing && <path d={paths.missing} stroke="var(--line-strong)" strokeWidth="1.1" strokeDasharray=".1 6" />}
		{paths.depths.map((d, index) => d && <g key={index} stroke="var(--accent)">
			{index > 1 && <path d={d} strokeWidth="7" opacity=".09" />}
			<path d={d} strokeWidth={1 + index * .3} opacity={.2 + index * .24} stroke={index === 3 ? "var(--accent-strong)" : undefined} />
		</g>)}
	</svg>;
}
