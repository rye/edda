import { describe, expect, test } from "bun:test";
import { project, projection, type Camera } from "../src/next/explorer/camera";
import { ageValue, layerFromAggregate, layerFromGrid, staleCount, type CellLayer } from "../src/next/explorer/layers";
import { selectTiles } from "../src/next/explorer/select";
import {
	ageTable, backgroundPixel, buildFrame, createFrame, createSplatState, densityTable, dimTable, frameSources, gridSource,
	pickCell, pickSystem, renderFrame, samplesFor, staleTable, type FrameSource,
} from "../src/next/explorer/splat";
import { staleThreshold } from "../src/next/explorer/stale";
import { decodeTile, parseManifest, type AggregateTile, type LeafTile } from "../src/next/explorer/tile-format";
import type { DensityGrid } from "../src/next/feeds";
import { dayOf, encodeAggregate, encodeLeaf, fixtureMidnight, manifestJson, sharedPyramid, type SyntheticSystem } from "./explorer-fixtures";

const manifest = parseManifest(manifestJson());
const today = dayOf(fixtureMidnight);
const viewport = { width: 9, height: 7 };
const flat: Camera = { mode: "2d", target: { x: 0, y: 0, z: 0 }, distance: 0, yaw: 0, pitch: 45 };

function leaf(systems: SyntheticSystem[]) {
	return decodeTile(encodeLeaf({ level: 13, x: 4096, z: 2048 }, systems)) as LeafTile;
}

/** A points source whose spacing is tiny, so every point is one pixel. */
function points(tile: LeafTile): FrameSource {
	return { kind: "points", key: tile.key, tile, edgeLy: 1e-6, centerX: 0, centerZ: 0, dayEpochMs: manifest.dayEpochMs, edgeDays: manifest.ageEdgeDays };
}

function lit(pixels: Uint32Array, width: number) {
	const result: [number, number][] = [];
	pixels.forEach((pixel, i) => { if (pixel !== backgroundPixel) result.push([i % width, Math.floor(i / width)]); });
	return result;
}

const systems: SyntheticSystem[] = [
	{ address: 1n << 63n, x: 2, y: 5, z: 1, seenDay: today - 900, flags: 0 },
	{ address: (1n << 64n) - 1n, x: -3, y: -1, z: -2, seenDay: today - 3, flags: 1 },
];

describe("splat", () => {
	test("a point lands on its pixel in 2D, at device pixel ratio 2, and in 3D", () => {
		const tile = leaf([systems[0]]);
		const frame = buildFrame(createFrame(), [points(tile)], { layer: "density", threshold: null });
		// 1 px per ly: distance = height / (2 tan 25°).
		const camera = { ...flat, distance: 7 / (2 * Math.tan(25 * Math.PI / 180)) };
		const state = createSplatState();
		renderFrame(state, frame, camera, viewport);
		expect(projection(camera, viewport).scale).toBeCloseTo(1);
		// x = 4.5 + 2 → 6; y = 3.5 − 1 → 2.
		expect(lit(state.pixels, 9)).toEqual([[6, 2]]);
		expect(state.pixels[2 * 9 + 6]).toBe(densityTable[255]);
		renderFrame(state, frame, camera, viewport, 2);
		expect([state.width, state.height]).toEqual([18, 14]);
		expect(lit(state.pixels, 18)).toEqual([[13, 5]]);
		const deep: Camera = { mode: "3d", target: { x: 0, y: 0, z: 0 }, distance: 20, yaw: 30, pitch: 40 };
		const at = project(projection(deep, viewport), { x: 2, y: 5, z: 1 })!;
		renderFrame(state, frame, deep, viewport);
		expect(lit(state.pixels, 9)).toEqual([[Math.floor(at.x), Math.floor(at.y)]]);
	});

	test("close leaf points draw as a plus or a disc", () => {
		const tile = leaf([systems[0]]);
		const source = points(tile);
		const camera = { ...flat, target: { x: 2, y: 0, z: 1 }, distance: 7 / (2 * Math.tan(25 * Math.PI / 180)) };
		const state = createSplatState();
		for (const [edgeLy, count] of [[1e-6, 1], [10, 5], [30, 13]] as const) {
			const frame = buildFrame(createFrame(), [{ ...source, edgeLy } as FrameSource], { layer: "density", threshold: null });
			renderFrame(state, frame, camera, viewport);
			expect(lit(state.pixels, 9).length).toBe(count);
		}
	});

	test("stale highlighting and the age layer recolor without moving points", () => {
		const tile = leaf(systems);
		const camera = { ...flat, distance: 7 / (2 * Math.tan(25 * Math.PI / 180)) };
		const state = createSplatState();
		const year = staleThreshold(manifest, 12)!;
		const at = (x: number, z: number) => state.pixels[Math.floor(3.5 - z) * 9 + Math.floor(4.5 + x)];
		renderFrame(state, buildFrame(createFrame(), [points(tile)], { layer: "density", threshold: null }), camera, viewport);
		expect([at(2, 1), at(-3, -2)]).toEqual([densityTable[255], densityTable[255]]);
		renderFrame(state, buildFrame(createFrame(), [points(tile)], { layer: "density", threshold: year }), camera, viewport);
		expect(at(2, 1)).toBe(staleTable[255]);
		expect(at(-3, -2)).toBe(dimTable[255]);
		renderFrame(state, buildFrame(createFrame(), [points(tile)], { layer: "age", threshold: null }), camera, viewport);
		// 900 days is in the 24–36 month bucket (9 of 11); 3 days is bucket 0. Full alpha at the peak.
		expect(at(2, 1)).toBe(ageTable[Math.round(255 * 9 / 11)]);
		expect(at(-3, -2)).toBe(ageTable[0]);
	});

	test("aggregate samples skip hidden quadrants and are deterministic", () => {
		const ages = (bucket: number, n: number) => Array.from({ length: 13 }, (_, b) => b === bucket ? n : 0);
		const cells = [0, 63, 64 * 63, 64 * 64 - 1].map((index, i) => ({ index, meanY: 10 * i, stdY: 3, systems: 100, populated: 0, ages: ages(i * 3, 100) }));
		const tile = decodeTile(encodeAggregate({ level: 0, x: 0, z: 0 }, 15, cells)) as AggregateTile;
		const layer = layerFromAggregate(manifest, tile);
		const camera: Camera = { ...flat, target: { x: 0, y: 0, z: 32768 }, distance: 64 * 2048 / (2 * Math.tan(25 * Math.PI / 180)) };
		const square = { width: 64, height: 64 };
		const state = createSplatState();
		const style = { layer: "density" as const, threshold: null, yRange: manifest.y };
		const all = buildFrame(createFrame(), [{ kind: "cells", key: tile.key, layer, hidden: 0 }], style);
		const again = buildFrame(createFrame(), [{ kind: "cells", key: tile.key, layer, hidden: 0 }], style);
		expect(all.count).toBe(4 * 4);
		expect([...all.x.subarray(0, all.count)]).toEqual([...again.x.subarray(0, again.count)]);
		expect([...all.y.subarray(0, all.count)]).toEqual([...again.y.subarray(0, again.count)]);
		const image = [...renderFrame(state, all, camera, square).pixels];
		expect([...renderFrame(state, again, camera, square).pixels]).toEqual(image);
		// One pixel per cell: corner cells light the four corners of the 64 × 64 view.
		expect(lit(state.pixels, 64).sort()).toEqual([[0, 0], [0, 63], [63, 0], [63, 63]]);
		const hidden = buildFrame(createFrame(), [{ kind: "cells", key: tile.key, layer, hidden: 0b1001 }], style);
		expect(hidden.count).toBe(8);
		renderFrame(state, hidden, camera, square);
		// Quadrant 0 is bottom left (cx < 32, cz < 32), quadrant 3 top right.
		expect(lit(state.pixels, 64).sort()).toEqual([[0, 0], [63, 63]]);
		// Stale weight follows the threshold: only cells older than 12 months stay accented.
		const year = staleThreshold(manifest, 12)!;
		expect([0, 1, 2, 3].map(i => staleCount(layer, i, year))).toEqual([0, 0, 0, 100]);
		renderFrame(state, buildFrame(createFrame(), [{ kind: "cells", key: tile.key, layer, hidden: 0 }], { ...style, threshold: year }), camera, square);
		expect(state.pixels[0 * 64 + 63]).toBe(staleTable[255]);
		expect(state.pixels[63 * 64 + 0]).toBe(dimTable[255]);
	});

	test("a pyramid selection renders and picks", () => {
		const pyramid = sharedPyramid();
		const camera: Camera = { mode: "3d", target: { x: 0, y: 0, z: 0 }, distance: 40, yaw: 20, pitch: 50 };
		const view = { width: 320, height: 200 };
		const selection = selectTiles(pyramid.manifest, camera, view, pyramid.lookup);
		const frame = buildFrame(createFrame(), frameSources(pyramid.manifest, selection.draws), { layer: "density", threshold: null, yRange: pyramid.manifest.y });
		const state = renderFrame(createSplatState(), frame, camera, view, 1.5);
		expect(state.width).toBe(480);
		expect(lit(state.pixels, 480).length).toBeGreaterThan(1000);
		const p = projection(camera, view);
		let target: { x: number; y: number } | undefined;
		frame.sources.forEach((source, s) => {
			for (let i = frame.start[s]; source.kind === "points" && i < frame.end[s] && !target; i++) {
				const at = project(p, { x: frame.x[i], y: frame.y[i], z: frame.z[i] });
				if (at && at.x > 20 && at.x < 300 && at.y > 20 && at.y < 180) target = at;
			}
		});
		const picked = pickSystem(frame, camera, view, target!)!;
		expect(picked.distancePx).toBeLessThan(0.5);
		expect(pyramid.placed.some(s => s.address.toString() === picked.address && s.x === picked.position.x && s.z === picked.position.z)).toBe(true);
	});
});

describe("picking", () => {
	const tile = leaf(systems);
	const frame = buildFrame(createFrame(), [points(tile)], { layer: "density", threshold: null });
	const camera = { ...flat, distance: 70 / (2 * Math.tan(25 * Math.PI / 180)) };
	const view = { width: 90, height: 70 };

	test("selects the nearest drawn system within the radius", () => {
		// 1 px per ly; the first system is at (45 + 2, 35 − 1).
		expect(pickSystem(frame, camera, view, { x: 48, y: 35 })).toEqual({
			key: "13/4096/2048", index: 0, address: "9223372036854775808", position: { x: 2, y: 5, z: 1 }, distancePx: Math.hypot(1, 1),
		});
		expect(pickSystem(frame, camera, view, { x: 42.5, y: 37.5 })?.address).toBe("18446744073709551615");
		expect(pickSystem(frame, camera, view, { x: 70, y: 10 })).toBeUndefined();
		expect(pickSystem(frame, camera, view, { x: 70, y: 10 }, 40)?.index).toBe(0);
	});

	test("hits aggregate cells for fly-to, finest drawn first", () => {
		const cells = [{ index: 64 * 16 + 32, meanY: 12, stdY: 1, systems: 7, populated: 0, ages: [7, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0] }];
		const root = decodeTile(encodeAggregate({ level: 0, x: 0, z: 0 }, 2, cells)) as AggregateTile;
		const layer = layerFromAggregate(manifest, root);
		const sources: FrameSource[] = [{ kind: "cells", key: root.key, layer, hidden: 0 }];
		const cellFrame = buildFrame(createFrame(), sources, { layer: "density", threshold: null });
		// Cell (32, 16) of the root covers X 0–2048, Z 0–2048.
		const center: Camera = { ...flat, target: { x: 1000, y: 0, z: 1000 }, distance: 5000 };
		expect(pickCell(cellFrame, center, view, { x: 45, y: 35 })).toEqual({ key: "0/0/0", index: 0, center: { x: 1024, y: 12, z: 1024 }, sizeLy: 2048, systems: 7 });
		const covered = buildFrame(createFrame(), [{ ...sources[0], hidden: 2 } as FrameSource], { layer: "density", threshold: null });
		expect(pickCell(covered, center, view, { x: 45, y: 35 })).toBeUndefined();
	});
});

describe("snapshot fallback layer", () => {
	const grid: DensityGrid = {
		width: 256, height: 256, cell_ly: 371, origin_x: -47_488, origin_z: -23_744,
		cells: [[128, 64, "19", "4", [1, 2, 3, 4, 5, 2, 1, 1]], [10, 200, "9", "0", [0, 0, 0, 0, 0, 0, 9, 0]]],
	};

	test("adapts schema 2 grids with snapshot ages", () => {
		const layer = layerFromGrid(grid, 2, "2026-12-13T12:00:00.000000Z");
		expect(layer).toMatchObject({ originX: -47_488, cellLy: 371, width: 256, count: 2 });
		expect(layer.scheme.thresholds.map(t => t.label)).toEqual(["7 days", "30 days", "90 days", "1 year", "3 years"]);
		const month = layer.scheme.thresholds[1];
		expect(month.edgeMs).toBe(Date.parse("2026-11-13T12:00:00Z"));
		expect(staleCount(layer, 0, month)).toBe(4 + 5 + 2 + 1);
		expect(staleCount(layer, 1, layer.scheme.thresholds[4])).toBe(9);
		expect(ageValue(layer, 1)).toBe(1);
		const frame = buildFrame(createFrame(), [gridSource(layer)], { layer: "density", threshold: month });
		expect(frame.channels).toBe(2);
		// Each of the cell's samples carries an equal share: 12 stale and 7 newer systems.
		expect(samplesFor(19)).toBe(3);
		expect(frame.c0[0]).toBeCloseTo(12 / 3);
		expect(frame.c1[0]).toBeCloseTo(7 / 3);
	});

	test("schema 1 grids have no thresholds", () => {
		const layer: CellLayer = layerFromGrid({ ...grid, cells: grid.cells.map(([x, z, n, p]) => [x, z, n, p]) }, 1);
		expect(layer.scheme.thresholds).toEqual([]);
		expect(layer.ages).toBeNull();
		expect(Number.isNaN(ageValue(layer, 0))).toBe(true);
	});
});
