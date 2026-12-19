import { expect, test } from "bun:test";
import { bandBlock, bandView, bandWindow } from "../src/next/explorer/band-window";
import { project, projection, type Camera } from "../src/next/explorer/camera";
import { columnTester, defaultBudgets, diskBudgets, diskMoving, drawSignature, heightsOf, motionBudgets, movingBudgets, selectTiles } from "../src/next/explorer/select";
import { buildFrame, createFrame, createSplatState, frameSources, pickSystem, renderFrame, type Frame } from "../src/next/explorer/splat";
import { staleThreshold } from "../src/next/explorer/stale";
import { TileCache } from "../src/next/explorer/tile-cache";
import { bands, decodeTile, heightEdges, parseManifest, quadrantOfCell, tileBounds, unknownDay } from "../src/next/explorer/tile-format";
import { instanceStride, packInstances } from "../src/next/explorer/webgl";
import { buildPyramid, encodeAggregate, manifestJson, type SyntheticSystem } from "./explorer-fixtures";
import { heightSweep, view } from "./explorer-height-sweep";
import { boundarySweep, boundaryView } from "./explorer-boundary-sweep";

test("a small orbit across a boundary keeps stars on both halves under budget pressure", () => {
	const state = createSplatState();
	const result = boundarySweep((frame, pose) => renderFrame(state, frame, pose, boundaryView, 1).image);
	expect(result.frames).toBe(432);
	expect(result.limited).toBeGreaterThan(0);
});

test("equal-moment profiles keep their gap through both directions of the CPU sweep", () => {
	const state = createSplatState();
	const results = heightSweep((frame, camera) => renderFrame(state, frame, camera, view).image);
	expect(results.slice(0, 6)).toEqual(results.slice(6).reverse());
});

const root = "0/0/0";
const camera: Camera = { mode: "3d", distance: 150_000, target: { x: 0, y: 0, z: 32768 }, pitch: 89.9, yaw: 0 };
const realistic = { layer: "realistic", threshold: null } as const;
const total = (frame: Frame) => frame.c0.subarray(0, frame.count).reduce((sum, weight) => sum + weight, 0);
const systems: SyntheticSystem[] = [-192, -64, 64, 64, 576].flatMap((y, i) => [-1, 1].map(sign => ({
	y, x: 1024 * sign, z: 1024, address: (1n << 63n) + BigInt(i * 2 + (sign + 1) / 2), flags: i % 2,
	seenDay: i === 0 ? unknownDay : i === 1 ? 1 : 4700,
})));

test("subpixel merging, partial refinement and leaf replacement conserve counts and identities", () => {
	const { manifest, tiles } = buildPyramid(systems, { format: 2, leafCap: 5 });
	for (const loaded of [1, 2, 3]) {
		const visible = new Map([...tiles].slice(0, loaded));
		const { draws, points } = selectTiles(manifest, camera, view, key => visible.get(key), { cellPx: 1 });
		const frame = buildFrame(createFrame(), frameSources(manifest, draws), realistic);
		expect(total(frame)).toBe(systems.length);
		expect(frame.count).toBeLessThanOrEqual(points);
		if (loaded === 1) {
			expect(points).toBe(8);
			expect(frame.count).toBe(4);
			expect([...frame.c0.slice(0, 4)]).toEqual([4, 1, 4, 1]);
			expect(frame.y[0]).toBe(-32);
			expect(pickSystem(frame, camera, view, { x: 200, y: 150 })).toBeUndefined();
		} else {
			expect(frame.count - frame.cells).toBe((loaded - 1) * 5);
			const hit = pickSystem(frame, camera, view, project(projection(camera, view), systems[0])!);
			expect(systems.some(s => s.address.toString() === hit?.address)).toBe(true);
		}
	}
});

test("occupied tails reach the view even when the cell summary would cull the quadrant", () => {
	const high = { ...camera, target: { x: 1024, y: 5000, z: 31744 }, distance: 1200, pitch: 5 };
	const rows = Array.from({ length: 101 }, (_, i) => ({ ...systems[1], z: 31744, address: BigInt(i), y: i ? 0 : 5000 }));
	const { manifest, tiles } = buildPyramid(rows, { format: 2, leafCap: 100 });
	const tile = tiles.get(root)!;
	const tester = columnTester(manifest, projection(high, view));
	const child = { level: 1, x: 1, z: 0 };
	expect(tester.visible(child, heightsOf(tile)[2])).toBe(false);
	expect(tester.visible(child, heightsOf(tile, true)[2])).toBe(true);
	const selection = selectTiles(manifest, high, view, key => key === root ? tile : undefined);
	expect(selection.requests).toContain("1/1/0");
	const frame = buildFrame(createFrame(), frameSources(manifest, selection.draws), realistic);
	// The other 100 systems are below this view. Moving to them must
	// invalidate the upload even though the same tile is still selected.
	expect(frame.count).toBe(1);
	expect(frame.y[0]).toBeGreaterThan(4096);
	expect(frame.c0[0]).toBe(1);
	const low = { ...high, target: { ...high.target, y: 0 } };
	const lower = selectTiles(manifest, low, view, key => key === root ? tile : undefined);
	expect(drawSignature(lower.draws)).not.toBe(drawSignature(selection.draws));
	buildFrame(frame, frameSources(manifest, lower.draws), realistic);
	expect(frame.count).toBe(1);
	expect(frame.c0[0]).toBe(100);
	expect(frame.y[0]).toBe(64);
});

test("measured zoom keeps moving detail and resolution on both sides of 250 ly", () => {
	const start = { ...camera, distance: 1000 };
	for (const distance of [70, 159, 249, 250, 251, 400, 650, 1200]) {
		const pose = { ...start, distance };
		expect(diskMoving(pose, start, true)).toBe(true);
		expect(diskMoving(pose, pose, true)).toBe(false);
		expect(movingBudgets(distance, true).points).toBeLessThanOrEqual(200_000);
	}
	expect(movingBudgets(249, true)).toEqual(movingBudgets(251, true));
	expect(movingBudgets(650, true)).toEqual(motionBudgets);
	expect(movingBudgets(159, false)).toEqual(motionBudgets);
});

test("2D and analytical modes on both projections retain format 1 pixels and channel weights", () => {
	for (const mode of ["2d", "3d"] as const) for (const layer of ["realistic", "density", "age", "stale"] as const) {
		if (mode === "3d" && layer === "realistic") continue;
		const pose = { ...camera, mode, target: { x: 0, y: 0, z: 1024 }, distance: 7000, pitch: 5 };
		const [before, after] = ([1, 2] as const).map(format => {
			const { manifest, tiles } = buildPyramid(systems, { format, leafCap: 5 });
			const selection = selectTiles(manifest, pose, view, key => key === root ? tiles.get(root) : undefined, {}, layer === "realistic");
			const style = layer === "stale" ? { layer: "density" as const, threshold: staleThreshold(manifest, 12)! } : { layer, threshold: null };
			const frame = buildFrame(createFrame(), frameSources(manifest, selection.draws), style);
			expect(frame.count).toBe(2);
			expect(frame.measured).toBe(false);
			return { image: renderFrame(createSplatState(), frame, pose, view).image,
				weights: [frame.c0, frame.c1, frame.c2].map(channel => channel.slice(0, frame.count)) };
		});
		expect(after).toEqual(before);
	}
});

async function denseAggregate() {
	const file = Bun.file(new URL("../../../fixtures/explorer/aggregate-full-v2.bin.gz", import.meta.url));
	const raw = new Uint8Array(Bun.gunzipSync(await file.arrayBuffer()));
	const full = decodeTile(raw, undefined, 2);
	if (full.kind !== "aggregate") throw new Error("Expected full aggregate");
	return { raw, full };
}

test("rounded culling planes retain every visible band across projections and draw ranges", async () => {
	const { full } = await denseAggregate();
	const manifest = parseManifest(manifestJson());
	const tile = { ...full, level: 5, x: 15, z: 9 };
	const { minX, minZ, edge } = tileBounds(manifest, tile);
	const heights = [-5000, ...heightEdges, 5000];
	let checked = 0;
	for (const pitch of [-89.9, -37, -5, 5, 37, 89.9]) {
		for (let i = 0; i < bands; i++) {
			const target = { x: minX + edge * 0.51, z: minZ + edge * 0.44, y: (heights[i] + heights[i + 1]) / 2 };
			const distance = [64, 159, 511, 850][i % 4];
			const p = projection({ ...camera, target, distance, yaw: i * 137 % 360, pitch }, i % 2 ? view : { width: 280, height: 600 });
			const window = bandWindow(manifest, tile, bandView(p, 0));
			if (!window) continue;
			for (let row = 0; row < 64; row += 3) for (let col = 0; col < 64; col += 3) {
				const x = minX + (col + 0.5) * edge / 64, z = minZ + (row + 0.5) * edge / 64;
				const block = bandBlock(col, row);
				for (let b = 0; b < bands; b++) {
					const y = (heights[b] + heights[b + 1]) / 2;
					if (Math.hypot(x - p.eye.x, y - p.eye.y, z - p.eye.z) >= p.far) continue;
					const pixel = project(p, { x, y, z });
					if (!pixel || pixel.x < 0 || pixel.x >= p.width || pixel.y < 0 || pixel.y >= p.height) continue;
					expect(b >= window.first[block] && b < window.end[block]).toBe(true);
					checked++;
				}
			}
		}
	}
	expect(checked).toBeGreaterThan(1000);
});

test("densest Rust aggregate fits motion, CPU and GPU budgets and retains every quadrant when refinement overflows", async () => {
	const { raw, full } = await denseAggregate();
	const bytes = raw.byteLength + full.heights!.byteLength;
	expect(bytes).toBe(692_256 + 393_216);
	// Repeat the full fixture in four children and independently sum each
	// 2x2 block for the parent. All 24 bands stay occupied at both levels.
	const parent = encodeAggregate(full, 15, Array.from({ length: 4096 }, (_, index) => {
		const first = (index & 31) * 2 + (index >> 6 & 31) * 128;
		const records = [first, first + 1, first + 64, first + 65];
		const sum = (value: (i: number) => number) => records.reduce((s, i) => s + value(i), 0);
		const systems = sum(i => full.counts[i]), meanY = sum(i => full.meanY[i] * full.counts[i]) / systems;
		const variance = sum(i => full.counts[i] * (full.stdY[i] ** 2 + (full.meanY[i] - meanY) ** 2)) / systems;
		return { index, systems, meanY, stdY: Math.sqrt(variance), populated: sum(i => full.populated[i]),
			ages: Array.from({ length: 13 }, (_, b) => sum(i => full.ages[b * 4096 + i])),
			heights: Array.from({ length: 24 }, (_, b) => sum(i => full.heights![i * 24 + b])) };
	}));
	const cache = new TileCache("42", 2, async path => {
		const [level, x, z] = path.split("/").slice(-3).map(Number);
		if (!level) return parent;
		const copy = raw.slice();
		const header = new DataView(copy.buffer);
		header.setUint8(5, level);
		header.setUint32(8, x, true);
		header.setUint32(12, z, true);
		return copy.buffer;
	});
	const manifest = parseManifest(manifestJson());
	await cache.load(root);
	cache.lookup(root);
	for (const id of ["1/0/0", "1/1/0", "1/0/1", "1/1/1"]) await cache.load(id);
	expect(cache.retainedBytes).toBe(5 * bytes);
	const wide = { width: 1280, height: 900 };
	for (const limits of [motionBudgets, defaultBudgets, diskBudgets]) {
		const selection = selectTiles(manifest, camera, wide, cache.lookup, limits);
		expect(selection.limited).toBe(true);
		expect(selection.points).toBe(98_304);
		expect(selection.points).toBeLessThanOrEqual(limits.points!);
		const frame = buildFrame(createFrame(), frameSources(manifest, selection.draws), realistic);
		expect(frame.count).toBe(98_304);
		const packed = new Float32Array(frame.count * instanceStride);
		packInstances(frame, packed);
		const weights = [0, 0, 0, 0];
		for (let i = 0; i < frame.count; i++) weights[quadrantOfCell(frame.record[i])] += packed[i * instanceStride + 6];
		expect(weights).toEqual(Array(4).fill(Number(full.systems)));
	}
	// A stale search passes the LRU limit while the view remains pinned.
	for (let x = 0; x < 128; x++) {
		await cache.load(`7/${x}/0`);
		expect(cache.retainedBytes).toBeLessThanOrEqual(cache.byteLimit);
	}
	expect(cache.size).toBe(Math.floor(cache.byteLimit / bytes));
	expect(cache.lookup(root)).toBeDefined();
	expect(cache.lookup("7/0/0")).toBeUndefined();
});
