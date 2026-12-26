import { expect, test } from "bun:test";
import { drawRange, minDrawRange, project, projection, type Camera } from "../src/next/explorer/camera";
import { cameraOn, starSweep } from "../src/next/explorer/track";
import { rangeFade } from "../src/next/explorer/splat";
import { columnTester, defaultBudgets, diskBudgets, diskMoving, flatMotionBudgets, hazeBudgets, motionBudgets, selectTiles, type Budgets, type DrawTile, type Selection, type TileLookup } from "../src/next/explorer/select";
import { childIndex, parentId, tileKey, type Tile } from "../src/next/explorer/tile-format";
import { random, sharedPyramid } from "./explorer-fixtures";

const viewport = { width: 960, height: 640 };
const pyramid = sharedPyramid();
const { manifest } = pyramid;

function cameras(count: number, seed: number): Camera[] {
	const next = random(seed);
	return Array.from({ length: count }, () => {
		const anchor = pyramid.placed[Math.floor(next() * pyramid.placed.length)];
		return {
			mode: next() < 0.5 ? "2d" : "3d",
			target: next() < 0.8 ? { x: anchor.x, y: anchor.y, z: anchor.z } : { x: (next() - 0.5) * 140_000, y: 0, z: (next() - 0.2) * 130_000 },
			distance: 2 * 200_000 ** next(),
			yaw: next() * 360,
			pitch: (next() < 0.15 ? -1 : 1) * (5 + next() * 84.9),
		};
	});
}

/** A tile is drawn at most once and never overlaps a drawn ancestor's visible quadrant. */
function assertConsistent(selection: Selection) {
	const drawn = new Map(selection.draws.map(draw => [draw.key, draw]));
	expect(drawn.size).toBe(selection.draws.length);
	expect(selection.tiles).toBe(selection.draws.length);
	expect(selection.points).toBe(selection.draws.reduce((total, draw) => total + draw.points, 0));
	for (const draw of selection.draws) {
		if (draw.tile.kind === "leaf") expect(draw.hidden).toBe(0);
		let child = draw.tile as { level: number; x: number; z: number };
		for (let parent = parentId(child); parent; child = parent, parent = parentId(parent)) {
			const ancestor = drawn.get(tileKey(parent));
			if (ancestor) expect(ancestor.hidden & 1 << childIndex(child)).not.toBe(0);
		}
	}
}

const everything: TileLookup = key => pyramid.lookup(key);
const budgets: Partial<Budgets>[] = [{}, diskBudgets, motionBudgets, hazeBudgets, flatMotionBudgets, { tiles: 12, points: 6000 }, { tiles: 30, points: 40_000, cellPx: 4 }];

test("only substantial 3D moves outside the local star view lower the disk budget", () => {
	const start: Camera = { mode: "3d", target: { x: 0, y: 0, z: 0 }, distance: 1200, pitch: 5, yaw: 359.8 };
	expect(diskMoving({ ...start, yaw: 0.2, pitch: 5.4, distance: 1210 }, start)).toBe(false);
	for (const change of [{ pitch: 30 }, { yaw: 270 }, { distance: 1800 }, { target: { x: 50, y: 0, z: 0 } }]) {
		const moved = { ...start, ...change };
		expect(diskMoving(moved, start)).toBe(true);
		expect(diskMoving(moved, moved)).toBe(false);
	}
	expect(diskMoving({ ...start, distance: 200 }, start)).toBe(false);
	expect(diskMoving({ ...start, mode: "2d", distance: 5000 }, start)).toBe(true);
});

test("flat motion coarsens the disk until the camera settles", () => {
	const start: Camera = { mode: "2d", target: { x: 0, y: 0, z: 0 }, distance: 36_000, pitch: 30, yaw: 0 };
	const moved = { ...start, distance: 34_000 };
	expect(diskMoving(moved, start)).toBe(true);
	expect(diskMoving(moved, moved)).toBe(false);
	expect(flatMotionBudgets.cellPx!).toBeGreaterThan(hazeBudgets.cellPx!);
	expect(flatMotionBudgets.points).toBe(120_000);
	expect(flatMotionBudgets.cellPx).toBe(8);
	expect(hazeBudgets.points).toBe(150_000);
	expect(diskMoving({ ...moved, mode: "3d" }, start)).toBe(true);
});

test("never exceeds the budgets over a camera sweep", () => {
	let leaves = 0, limited = 0;
	for (const camera of cameras(400, 7)) {
		for (const budget of budgets) {
			const limits = { ...defaultBudgets, ...budget };
			const selection = selectTiles(manifest, camera, viewport, everything, budget);
			expect(selection.draws.length).toBeGreaterThan(0);
			expect(selection.tiles).toBeLessThanOrEqual(Math.max(1, limits.tiles));
			expect(selection.points).toBeLessThanOrEqual(limits.points);
			expect(selection.requests).toEqual([]);
			assertConsistent(selection);
			if (selection.draws.some(draw => draw.tile.kind === "leaf")) leaves++;
			if (selection.limited) limited++;
		}
	}
	expect(leaves).toBeGreaterThan(100);
	expect(limited).toBeGreaterThan(50);
});

test("progressive loading stays within budget and settles", () => {
	for (const camera of cameras(40, 11)) {
		const cache = new Map<string, Tile | "absent">();
		const lookup: TileLookup = key => cache.get(key);
		let selection = selectTiles(manifest, camera, viewport, lookup);
		expect(selection).toMatchObject({ draws: [], requests: ["0/0/0"] });
		for (let round = 0; round < 400 && selection.requests.length; round++) {
			// The client loads four at a time, in request order.
			for (const key of selection.requests.slice(0, 4)) cache.set(key, pyramid.lookup(key));
			selection = selectTiles(manifest, camera, viewport, lookup);
			expect(selection.draws.length).toBeGreaterThan(0);
			expect(selection.tiles).toBeLessThanOrEqual(defaultBudgets.tiles);
			expect(selection.points).toBeLessThanOrEqual(defaultBudgets.points);
			assertConsistent(selection);
		}
		expect(selection.requests).toEqual([]);
		const full = selectTiles(manifest, camera, viewport, everything);
		expect(selection.draws.map(draw => [draw.key, draw.hidden])).toEqual(full.draws.map(draw => [draw.key, draw.hidden]));
	}
});

test("zooming in on Sol reaches leaves in 2D and 3D", () => {
	for (const mode of ["2d", "3d"] as const) {
		const camera: Camera = { mode, target: { x: 0, y: 0, z: 0 }, distance: 20, yaw: 0, pitch: 60 };
		const selection = selectTiles(manifest, camera, viewport, everything);
		const deepest = Math.max(...selection.draws.map(draw => draw.tile.level));
		expect(deepest).toBeGreaterThanOrEqual(12);
		expect(selection.draws.find(draw => draw.tile.level === deepest)?.tile.kind).toBe("leaf");
		const far = selectTiles(manifest, { ...camera, distance: 300_000 }, viewport, everything);
		expect(Math.max(...far.draws.map(draw => draw.tile.level))).toBeLessThanOrEqual(3);
	}
});

test("a 3D view close to a system selects only tiles within its draw range", () => {
	expect([drawRange(2), drawRange(20)]).toEqual([minDrawRange, minDrawRange]);
	expect(drawRange(60)).toBeCloseTo(168);
	// A view of the galaxy reaches all of it.
	expect(drawRange(100_000)).toBeGreaterThan(1_000_000);
	const camera: Camera = { mode: "3d", target: { x: 0, y: 0, z: 0 }, distance: 20, yaw: 0, pitch: 8 };
	expect(projection({ ...camera, mode: "2d" }, viewport).far).toBe(Infinity);
	const p = projection(camera, viewport);
	expect(p.far).toBe(minDrawRange);
	const test = columnTester(manifest, p);
	const selection = selectTiles(manifest, camera, viewport, everything);
	assertConsistent(selection);
	// Looking almost along the plane, every tile drawn below the root's children reaches into the range.
	for (const draw of selection.draws) if (draw.tile.level > 1) expect(test.distance(draw.tile)).toBeLessThan(p.far);
	// The same view in 2D has no range, and a view from far away keeps its horizon.
	const wide = selectTiles(manifest, { ...camera, distance: 5000 }, viewport, everything);
	expect(wide.draws.some(draw => draw.tile.level > 1 && test.distance(draw.tile) > 10_000)).toBe(true);
});

test("is deterministic and orders requests by size on screen", () => {
	for (const camera of cameras(30, 3)) {
		const partial: TileLookup = key => key.split("/")[0] <= "2" ? pyramid.lookup(key) : undefined;
		const a = selectTiles(manifest, camera, viewport, partial);
		const b = selectTiles(manifest, camera, viewport, partial);
		expect(b).toEqual(a);
	}
	const near = selectTiles(manifest, { mode: "2d", target: { x: 0, y: 0, z: 0 }, distance: 20, yaw: 0, pitch: 45 }, viewport,
		key => key === "0/0/0" ? pyramid.lookup(key) : undefined);
	expect(near.requests[0]).toBe("1/0/0");
	expect(near.draws.map(draw => draw.key)).toEqual(["0/0/0"]);
});

test("an absent child leaves its quadrant to the parent", () => {
	const camera: Camera = { mode: "2d", target: { x: 0, y: 0, z: 0 }, distance: 5000, yaw: 0, pitch: 45 };
	const missing = "1/0/0";
	const selection = selectTiles(manifest, camera, viewport, key => key === missing ? "absent" : pyramid.lookup(key));
	const root = selection.draws.find(draw => draw.key === "0/0/0")!;
	expect(root.hidden & 1).toBe(0);
	expect(selection.draws.some(draw => draw.key.startsWith("2/"))).toBe(false);
});

test("visible stars fade through tile changes on the slow zoom, even at the tile limit", () => {
	const view = { width: 1440, height: 771 };
	let previous = new Map<string, DrawTile>();
	let limited = 0, faded = 0, largestStep = 0;
	// The second half repeats the same camera poses in reverse.
	for (let i = 0; i <= 36 * 60; i++) {
		const camera = cameraOn(starSweep, i * 1000 / 60);
		const selection = selectTiles(manifest, camera, view, everything);
		if (selection.limited) limited++;
		const leaves = new Map(selection.draws.filter(d => d.tile.kind === "leaf").map(d => [d.key, d]));
		const p = projection(camera, view);
		if (i) for (const key of new Set([...previous.keys(), ...leaves.keys()])) {
			const before = previous.get(key), after = leaves.get(key);
			const step = Math.abs((before?.detail ?? 0) - (after?.detail ?? 0));
			if (step > 0 && step < 1) faded++;
			// A culled tile can disappear outright. Only count the change
			// where a star can actually be seen, including draw-range fade.
			if (step <= largestStep) continue;
			const tile = (after ?? before)!.tile;
			if (tile.kind !== "leaf") throw new Error("Expected leaf");
			for (let j = 0; j < tile.positions.length; j += 3) {
				const x = tile.positions[j], y = tile.positions[j + 1], z = tile.positions[j + 2];
				const pixel = project(p, { x, y, z });
				if (!pixel || pixel.x < 0 || pixel.x > view.width || pixel.y < 0 || pixel.y > view.height) continue;
				const range = Math.hypot(x - p.eye.x, y - p.eye.y, z - p.eye.z);
				largestStep = Math.max(largestStep, step * rangeFade(range, p.far));
			}
		}
		previous = leaves;
	}
	expect(limited).toBeGreaterThan(100);
	expect(faded).toBeGreaterThan(100);
	expect(largestStep).toBeLessThan(0.2);
});
