import { expect, test } from "bun:test";
import { projection, project, type Camera } from "../src/next/explorer/camera";
import {
	bandColors, bandOf, drawPotential, estimateRequest, gapRequest, mostCubes, parseEstimates, parseNames, pickCube, planCubes, ranked, summarize,
	type Plan, type Potential,
} from "../src/next/explorer/potential";
import { ageStops, frameMode, unknownColor } from "../src/next/explorer/splat";
import { estimatesAnswer, gapsAnswer, neighborhood, type Synthetic } from "./potential-fixtures";

const around = (width: number, depth = width, x = 0, z = 0) => ({ minX: x - width / 2, maxX: x + width / 2, minZ: z - depth / 2, maxZ: z + depth / 2 });
const middle = { x: 0, z: 0 };
const read = (plan: Plan, at: (middle: [number, number, number]) => Synthetic) => parseEstimates(estimatesAnswer(estimateRequest(plan).body!, at)).cubes;

/** The largest request that edd-galaxy-search takes, counted as `Scope::new` in its boxel_estimate.rs does. */
function serverTakes({ low, high, size }: Plan) {
	const level = "abcdefgh".indexOf(size), edge = 10 * 2 ** level, reach = level <= 5 ? 3 : level === 6 ? 2 : 1, odd = level < 7 ? 1 : 0;
	const at = (axis: 0 | 2, value: number) => (value - [-49_985, 0, -24_105][axis]) / edge;
	const [x, z] = ([0, 2] as const).map(axis => {
		const last = Math.min(128 * 2 ** (7 - level) - 1, (at(axis, high[axis]) - 1 + reach) | odd);
		return { boxels: at(axis, high[axis]) - at(axis, low[axis]), columns: (last - (Math.max(0, at(axis, low[axis]) - reach) & ~odd) + 1) * edge / 32 + 1 };
	});
	return x.boxels * z.boxels <= 512 && x.columns * z.columns <= 16_384;
}

test("a plan has whole cubes at one height, of the tested class unless the view is wide", () => {
	const plan = planCubes(around(400), 0, middle)!;
	expect(plan).toEqual({ size: "d", edgeLy: 80, cubes: 36, clipped: false, low: [-225, -25, -265], high: [255, 55, 215] });
	expect(estimateRequest(plan)).toEqual({ path: "/v1/dashboard/search/galaxy/boxel-estimates", body: { bounds: { low_ly: [-225, -25, -265], high_ly: [255, 55, 215] }, size_class: "d" } });
	// The same cubes, so the same request, after a small move.
	expect(planCubes(around(400, 400, 4, 4), 20, middle)).toEqual(plan);
	expect(planCubes(around(400), 56, middle)).toMatchObject({ low: [-225, 55, -265], high: [255, 135, 215] });
	expect(planCubes(around(2400, 2000), 0, middle)).toMatchObject({ size: "e", clipped: false });
	// A box that ends where a cube begins has no space in that one.
	expect(planCubes({ minX: 15, maxX: 95, minZ: 55, maxZ: 135 }, 0, middle)).toMatchObject({ cubes: 1, low: [15, -25, 55], high: [95, 55, 135] });
});

test("a view of any size asks for no more than one request may, and says when that is only its middle", () => {
	for (const size of [undefined, "a", "b", "c", "d", "e", "f", "g", "h"] as const) for (const width of [1, 90, 700, 2000, 2900, 9000, 400_000]) for (const [x, z] of [[0, 0], [-49_000, -24_000], [111_000, 139_000]]) {
		const plan = planCubes(around(width, width / 1.6, x, z), 0, { x, z }, size)!;
		expect(plan.cubes).toBeLessThanOrEqual(mostCubes);
		expect(serverTakes(plan), `${size} ${width} ${x}`).toBe(true);
		expect(x >= plan.low[0] && x < plan.high[0] && z >= plan.low[2] && z < plan.high[2]).toBe(true);
		if (width === 1) expect(plan.clipped).toBe(false);
		if (width === 400_000) expect(plan.clipped).toBe(true);
	}
	expect(planCubes(around(400, 400, 300_000), 0, { x: 300_000, z: 0 })).toBeUndefined();
	expect(planCubes(around(400), 60_000, middle)).toBeUndefined();
});

test("sums have every gap once, and keep cubes apart that have no estimate", () => {
	const plan = planCubes({ minX: 15, maxX: 335, minZ: 55, maxZ: 135 }, 0, { x: 100, z: 100 })!;
	const cubes = read(plan, ([x]) => x < 90 ? { numbers: [0, 1, 3, 5], beyond: 4 } : x < 170 ? { state: "insufficient", numbers: [0, 7] }
		: x < 250 ? { numbers: [], beyond: 2.5, confidence: "low" } : { state: "unavailable" });
	expect(cubes.map(cube => [cube.state, cube.known, cube.gaps, cube.additional?.expected])).toEqual([
		["estimated", 4, 2, 6], ["insufficient", 2, 6, undefined], ["estimated", 0, 0, 2.5], ["unavailable", undefined, undefined, undefined],
	]);
	const sum = summarize(cubes);
	expect(sum).toEqual({ estimated: 2, unsure: 1, insufficient: 1, unavailable: 1, known: 6, additional: 8.5, beyond: 6.5, gaps: 2, otherGaps: 6 });
	expect(sum.additional).toBe(sum.gaps + sum.beyond);
	// Names of the same cubes: as many as the gaps, which the estimate has already.
	const names = parseNames(gapsAnswer(gapRequest(cubes[0], "d").body!, () => ({ numbers: [0, 1, 3, 5] })));
	expect(names.cubes.flatMap(({ candidates }) => candidates.map(({ number }) => number))).toEqual([2, 4]);
	expect(names).toMatchObject({ complete: true, continueAt: undefined, unread: 0, limited: false });
	// Another class is another request about the same space, and never part of the same sum.
	expect(gapRequest(plan, "d").body).toMatchObject({ size_classes: ["d"] });
	expect(estimateRequest(planCubes(around(300), 0, middle, "c")!).body).toMatchObject({ size_class: "c" });
});

test("an answer that makes no sense is not read as an empty region", () => {
	expect(parseEstimates(undefined)).toEqual({ cubes: [], readAt: undefined, newestReportAt: undefined, model: undefined });
	const bounds = { low_ly: [0, 0, 0], high_ly: [80, 80, 80] };
	const { cubes } = parseEstimates({ boxels: [
		{ first_address: "3", bounds, state: "estimated", known_systems: 0, numbered_gaps: 0 },
		{ first_address: "11", bounds, state: "new_state", known_systems: 0, numbered_gaps: 0 },
		{ first_address: "19", bounds, state: "insufficient", known_systems: null, numbered_gaps: 0 },
		{ first_address: "27", state: "estimated" }, null,
	] });
	expect(cubes.map(({ id, state, known }) => [id, state, known])).toEqual([["3", "unavailable", undefined], ["11", "unavailable", undefined], ["19", "unavailable", undefined]]);
	expect(summarize(cubes)).toMatchObject({ unavailable: 3, known: 0, additional: 0 });
	expect(parseNames({ boxels: [{ bounds, candidates: [{ number: 1 }] }], unread: [{}], limited_size_classes: ["g"] })).toEqual({ cubes: [], complete: false, continueAt: undefined, unread: 1, limited: true });
});

test("little evidence never ranks above support, and bands have fixed limits", () => {
	const plan = planCubes({ minX: 15, maxX: 335, minZ: 55, maxZ: 135 }, 0, { x: 100, z: 100 })!;
	const cubes = read(plan, ([x]) => ({ beyond: x < 90 ? 2 : x < 170 ? 99 : x < 250 ? 10 : 1.9, confidence: x > 90 && x < 170 ? "low" : "supported" }));
	expect(ranked(cubes).map(({ additional }) => additional!.expected)).toEqual([10, 2, 1.9, 99]);
	expect(cubes.map(bandOf)).toEqual(["some", "high", "high", "low"]);
	// The colors of the issue: the ages keep theirs, and the map under the estimates is the realistic one.
	expect([bandColors.high, bandColors.insufficient]).toEqual([ageStops[0], unknownColor]);
	expect(frameMode({ layer: "potential", threshold: null })).toBe("realistic");
});

/** Records what is painted, and tells the paint at a point. */
function paper() {
	type Shape = { points: { x: number; y: number }[][]; kind: "fill" | "stroke"; color: string; alpha: number; dash: boolean };
	const shapes: Shape[] = [];
	let path: { x: number; y: number }[][] = [], dash: number[] = [];
	const paint = (kind: Shape["kind"]) => () => { shapes.push({ kind, points: path.map(part => [...part]), color: String(kind === "fill" ? ctx.fillStyle : ctx.strokeStyle), alpha: ctx.globalAlpha, dash: dash.length > 0 }); };
	const ctx = {
		fillStyle: "", strokeStyle: "", lineWidth: 1, globalAlpha: 1,
		beginPath: () => { path = []; }, closePath: () => {}, moveTo: (x: number, y: number) => { path.push([{ x, y }]); }, lineTo: (x: number, y: number) => { path.at(-1)!.push({ x, y }); },
		setLineDash: (next: number[]) => { dash = next; }, fill: paint("fill"), stroke: paint("stroke"),
	};
	const covers = (points: { x: number; y: number }[], x: number, y: number) => points.length > 2 && points.reduce((odd, a, i) => {
		const b = points[(i + 1) % points.length];
		return (a.y > y) !== (b.y > y) && x < (b.x - a.x) * (y - a.y) / (b.y - a.y) + a.x ? !odd : odd;
	}, false);
	return { ctx: ctx as unknown as CanvasRenderingContext2D, shapes, at: ({ x, y }: { x: number; y: number }, kind: Shape["kind"]) => shapes.filter(shape => shape.kind === kind && shape.points.some(part => covers(part, x, y))) };
}

const viewport = { width: 960, height: 640 };
for (const mode of ["2d", "3d"] as const) test(`a region with much potential stands out from a thin one, from no evidence and from no answer in ${mode}`, () => {
	const camera: Camera = { mode, target: { x: 180, y: 0, z: 400 }, distance: 1400, yaw: 25, pitch: 50 };
	const p = projection(camera, viewport);
	const plan = planCubes(around(1000, 700, 180, 400), 0, { x: 180, z: 400 })!;
	const cubes = [...read(plan, neighborhood)];
	const paint = (drawn: readonly Potential[], selected?: Potential) => {
		const sheet = paper();
		drawPotential(sheet.ctx, p, mode, { cubes: drawn, plan, selected, waiting: false });
		return sheet;
	};
	const sheet = paint(cubes);
	const spot = ({ low, high }: Potential) => project(p, { x: (low[0] + high[0]) / 2, y: (low[1] + high[1]) / 2, z: (low[2] + high[2]) / 2 })!;
	const seen = new Set<string>();
	for (const cube of cubes) {
		const [fill, ...more] = sheet.at(spot(cube), "fill"), band = bandOf(cube);
		expect(more).toEqual([]);
		expect(fill.color).toBe(bandColors[band ?? "insufficient"]);
		// Only an estimate with support is filled for good.
		expect(fill.alpha > 0.4).toBe(!!cube.supported);
		seen.add(`${band} ${cube.supported}`);
		// What a press finds is what is drawn there.
		expect(pickCube(cubes, p, spot(cube))).toBe(cube);
	}
	expect([...seen].sort()).toEqual(["high true", "low true", "some false", "some true", "undefined undefined"]);
	// Cubes that were not read have no color at all, only a broken outline.
	const unread = paint(read(plan, () => ({ state: "unavailable" })));
	expect(unread.shapes.filter(({ kind }) => kind === "fill")).toEqual([]);
	expect(unread.shapes[0]).toMatchObject({ kind: "stroke", dash: true, color: unknownColor });
	// Without any answer there is the outline of what was asked for.
	expect(paint([]).shapes).toMatchObject([{ kind: "stroke", dash: true }]);
	// The outline of a cube shows its height only where there is one to see.
	expect(paint(cubes, cubes[0]).shapes.at(-1)!.points).toHaveLength(mode === "3d" ? 6 : 1);
	expect(pickCube(cubes, p, { x: 1, y: viewport.height * 9 })).toBeUndefined();
	expect(sheet.shapes.length).toBeLessThan(16);
});
