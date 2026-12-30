import { describe, expect, test } from "bun:test";
import { drawFadeFrom, project, projection, type Camera } from "../src/next/explorer/camera";
import { ageValue, layerFromAggregate, layerFromGrid, staleCount, unknownCount, type CellLayer } from "../src/next/explorer/layers";
import { defaultBudgets, hazeBudgets, selectTiles } from "../src/next/explorer/select";
import {
	accumulate, ageTable, backgroundPixel, brightDensity, buildFrame, cellCrowding, cloudDim, cloudFade, cloudFloor, collapse, createFrame,
	createSplatState, densityTable, frameMode, frameSources, gridSource, leafCrowding, leafGrid, pickCell, pickSystem,
	closeRange, closeness, hazeBright, hazeGlowRange, hazeLift, hazeLimit, diskTable, nightPixel, populatedPixel, rangeFade, renderFrame, toneMap, starFade, starPixel, starShare, toneOf, unknownPixel, type FrameSource, type FrameStyle, type SplatState,
} from "../src/next/explorer/splat";
import { stellarLight, stellarResults } from "../src/next/explorer/stellar";
import { instanceStride, packInstances } from "../src/next/explorer/webgl";
import { staleThreshold } from "../src/next/explorer/stale";
import { decodeTile, parseManifest, unknownDay, type AggregateTile, type LeafTile, type TileId } from "../src/next/explorer/tile-format";
import type { DensityGrid } from "../src/next/feeds";
import { ageCases, ageColors, ageFixtures, ageStyles, ageView, brightCell, hazeCamera, snapshotHaze, tileHaze } from "./explorer-age-colors";
import {
	dayOf, encodeAggregate, encodeLeaf, fixtureMidnight, manifestJson, sharedPyramid, type SyntheticCell, type SyntheticSystem,
} from "./explorer-fixtures";

const manifest = parseManifest(manifestJson());
const today = dayOf(fixtureMidnight);
const viewport = { width: 9, height: 7 };
const flat: Camera = { mode: "2d", target: { x: 0, y: 0, z: 0 }, distance: 0, yaw: 0, pitch: 45 };
const density: FrameStyle = { layer: "density", threshold: null };
const tan25 = Math.tan(25 * Math.PI / 180);
/** A top-down camera that shows `pxPerLy` CSS pixels per light year in a viewport of this height. */
const flatAt = (pxPerLy: number, height: number, target = { x: 0, y: 0, z: 0 }): Camera => ({ ...flat, target, distance: height / pxPerLy / (2 * tan25) });

function leaf(systems: SyntheticSystem[]) {
	return decodeTile(encodeLeaf({ level: 13, x: 4096, z: 2048 }, systems)) as LeafTile;
}

/** A leaf centered on the origin with this edge; its crowding grid has cells of `edgeLy / 32`. */
function points(tile: LeafTile, edgeLy: number): FrameSource {
	return { kind: "points", key: tile.key, tile, edgeLy, centerX: 0, centerZ: 0, dayEpochMs: manifest.dayEpochMs, edgeDays: manifest.ageEdgeDays };
}

const ages = (bucket: number, n: number) => Array.from({ length: 13 }, (_, b) => b === bucket ? n : 0);
function aggregate(tile: TileId, childMask: number, cells: SyntheticCell[]): FrameSource & { kind: "cells" } {
	const decoded = decodeTile(encodeAggregate(tile, childMask, cells)) as AggregateTile;
	return { kind: "cells", key: decoded.key, layer: layerFromAggregate(manifest, decoded), hidden: 0 };
}

const channelsOf = (pixel: number) => [pixel & 0xff, pixel >> 8 & 0xff, pixel >> 16 & 0xff];
/** Greatest channel difference between two packed pixels. */
const apart = (a: number, b: number) => Math.max(...channelsOf(a).map((value, c) => Math.abs(value - channelsOf(b)[c])));

/** Sum of one cloud channel over the collapsed cloud, spare border included. */
function cloudSum(state: SplatState, channel = 0) {
	let sum = 0;
	for (let o = channel; o < state.levels[0].length; o += state.channels) sum += state.levels[0][o];
	return state.top < 0 ? 0 : sum;
}

/** Systems held by the cloud of a 2D frame: the cloud is systems per square light year, a pixel is `1 / scale²` of one. */
const cloudSystems = (state: SplatState, camera: Camera, view: { width: number; height: number }) =>
	cloudSum(state) / (projection(camera, view).scale * state.cloudWidth / view.width) ** 2;

/** Cloud density at a cloud pixel, in systems per square light year. */
const cloudAt = (state: SplatState, x: number, y: number) => state.levels[0][((y + 2) * state.levelWidth[0] + x + 2) * state.channels];

/** Mean of a cloud channel over a square block of cloud pixels around a center. */
function cloudMean(state: SplatState, x: number, y: number, half: number, channel = 0) {
	let sum = 0;
	for (let py = y - half; py < y + half; py++) for (let px = x - half; px < x + half; px++) sum += state.levels[0][((py + 2) * state.levelWidth[0] + px + 2) * state.channels + channel];
	return sum / (4 * half * half);
}

function starOpacity(state: SplatState) {
	let sum = 0;
	for (let n = 0; n < state.starCount; n++) sum += state.stars[4 * n + 2];
	return sum;
}

const systems: SyntheticSystem[] = [
	{ address: 1n << 63n, x: 2, y: 5, z: 1, seenDay: today - 900, flags: 0 },
	{ address: (1n << 64n) - 1n, x: -3, y: -1, z: -2, seenDay: today - 3, flags: 1 },
];

describe("stars", () => {
	// Crowding cells of 20 ly at 1 px per ly: a lone system is far from the next, so it is drawn as a star.
	const edgeLy = 20 * leafGrid;

	test("3D disk sky, spikes and halos stay stable at a fixed pose", () => {
		const frame = buildFrame(createFrame(), [points(leaf(systems), edgeLy)], { layer: "realistic", threshold: null });
		const pixels = renderFrame(createSplatState(), frame, { ...flat, mode: "3d", distance: 150, yaw: 33 }, { width: 64, height: 64 }).image;
		// All RGBA bytes, including the near sky and star halos.
		expect(Bun.hash.crc32(pixels)).toBe(2687795629);
	});

	test("the far disc follows the camera beyond the draw range without becoming pickable", () => {
		const view = { width: 321, height: 181 };
		const camera: Camera = { ...flat, mode: "3d", distance: 60, pitch: 5 };
		const root = aggregate({ level: 0, x: 0, z: 0 }, 2, [
			{ index: 32 + 28 * 64, systems: 1000, ages: ages(0, 1000), populated: 0, meanY: 0, stdY: 250 },
		]).layer;
		const state = createSplatState();
		const frame = buildFrame(createFrame(), [], { layer: "realistic", threshold: null });
		const sample = (yaw: number, layer?: CellLayer) => {
			renderFrame(state, frame, { ...camera, yaw }, view, 1, layer);
			return state.image.slice();
		};
		const empty = sample(0);
		const ahead = sample(0, root);
		expect(ahead.some((v, i) => v > empty[i] + 20)).toBe(true);
		expect(state.starCount).toBe(0);
		expect(pickSystem(frame, camera, view, { x: 160, y: 90 })).toBeUndefined();
		expect(sample(180, root)).toEqual(empty);
		expect(sample(0, root)).toEqual(ahead);
		expect(sample(0)).toEqual(empty);
		buildFrame(frame, [], density);
		expect(sample(0, root)).toEqual(sample(0));
	});

	test("wide Realistic views taper the disc perimeter without dimming its center", () => {
		const view = { width: 640, height: 360 };
		const source = aggregate({ level: 0, x: 0, z: 0 }, 15, Array.from({ length: 32 * 32 }, (_, i) => ({
			index: 16 + i % 32 + Math.floor(i / 32) * 64, systems: 2000, ages: ages(0, 2000),
			populated: 0, meanY: 0, stdY: 450,
		})));
		const frame = buildFrame(createFrame(), [source], { layer: "realistic", threshold: null });
		const state = createSplatState();
		const camera: Camera = { ...flat, mode: "3d", pitch: 89.9, distance: 97_000 };
		const row = (pose: Camera, root?: CellLayer) => {
			renderFrame(state, frame, pose, view, 1, root);
			const center = view.width * view.height / 2 + view.width / 2;
			return Array.from(state.pixels.slice(center, center + 160), pixel => apart(pixel, nightPixel));
		};
		const original = row(camera);
		const soft = row(camera, source.layer);
		expect(soft[0]).toBe(original[0]);
		// The last cells are still lit but get progressively fainter.
		expect(soft[110]).toBeGreaterThan(soft[120]);
		expect(soft[120]).toBeGreaterThan(soft[128]);
		expect(soft[120]).toBeLessThan(original[120] * 0.8);
		expect(soft[128]).toBeGreaterThan(0);
		expect(soft[159]).toBe(0);
		expect(row({ ...camera, pitch: 5, distance: 400_000 }, source.layer)[0]).toBeGreaterThan(10);
		const close = { ...camera, distance: 7000 };
		expect(row(close, source.layer)).toEqual(row(close));
		expect(row(camera, source.layer)).toEqual(soft);
	});

	test("nearby main stars keep exact identity in both renderers and don't recolor analytical layers", () => {
		const lights = stellarResults({ rows: [
			{ address: "18446744073709551615", star_class: "K_giant", updated_at: "2026-01-01" },
			{ address: "18446744073709551614", star_class: "neutron_star" },
			{ address: "1", star_class: null },
			{ address: 42, star_class: "G" },
		] });
		expect(lights.size).toBe(2);
		expect(stellarLight("K")!.radius).toBeLessThan(stellarLight("B")!.radius);
		expect(stellarLight("black_hole")).toBeUndefined();
		const sources = [points(leaf(systems), edgeLy)];
		const frame = buildFrame(createFrame(), sources, { layer: "realistic", threshold: null, lights });
		expect([...frame.lights.keys()]).toEqual([1]);
		const light = frame.lights.get(1)!;
		expect(light.label).toBe("K giant");
		const state = renderFrame(createSplatState(), frame, { ...flat, mode: "3d", distance: 60 }, { width: 128, height: 128 });
		expect([...state.starColors.slice(0, 2)]).toEqual([starPixel, light.pixel]);
		const data = new Float32Array(2 * instanceStride);
		packInstances(frame, data);
		expect(data[instanceStride + 7]).toBeCloseTo(light.radius);
		expect(new Uint32Array(data.buffer)[instanceStride + 8]).toBe(light.pixel);
		const revision = frame.revision;
		buildFrame(frame, sources, { ...density, lights });
		expect(frame.lights.size).toBe(0);
		expect(frame.revision).toBeGreaterThan(revision);
	});

	test("a 3D view draws nothing past its draw range, fades toward it, and marks populated systems", () => {
		const view = { width: 200, height: 100 };
		const camera: Camera = { mode: "3d", target: { x: 0, y: 0, z: 0 }, distance: 20, yaw: 0, pitch: 89.9 };
		const { far } = projection(camera, view);
		// Straight below the eye: at the target, in the fade band, and past the range.
		const depths = [20, far * (1 + drawFadeFrom) / 2, far + 5];
		const tile = leaf(depths.map((depth, i) => ({ address: BigInt(i + 1), x: 0, y: 20 - depth, z: 0, seenDay: today, flags: i === 0 ? 3 : 1 })));
		const frame = buildFrame(createFrame(), [points(tile, edgeLy)], density);
		const state = renderFrame(createSplatState(), frame, camera, view);
		expect(state.starCount).toBe(2);
		expect(state.stars[2]).toBe(1);
		expect(state.stars[6]).toBeCloseTo(0.5);
		expect([state.starColors[0], state.starColors[1]]).toEqual([populatedPixel, starPixel]);
		// The nearer star is drawn larger.
		expect(state.stars[3]).toBeGreaterThan(state.stars[7]);
		expect([rangeFade(far * drawFadeFrom, far), rangeFade(far, far)]).toEqual([1, 0]);
		// A system that is not drawn cannot be picked; the same view in 2D draws and picks all three.
		const beyond = buildFrame(createFrame(), [points(leaf([{ address: 9n, x: 0, y: 15 - far, z: 0, seenDay: today, flags: 1 }]), edgeLy)], density);
		const center = { x: 100, y: 50 };
		expect(pickSystem(beyond, camera, view, center, 10)).toBeUndefined();
		expect(pickSystem(beyond, { ...camera, mode: "2d" }, view, center, 10)?.address).toBe("9");
		expect(renderFrame(createSplatState(), frame, { ...camera, mode: "2d" }, view).starCount).toBe(3);
	});

	test("the realistic view is stars on a dark ground with a cool disk and a warm core, and draws less", () => {
		expect(frameMode({ layer: "realistic", threshold: null })).toBe("realistic");
		expect(frameMode({ layer: "density", threshold: null })).toBe("density");
		expect(hazeBudgets.cellPx).toBe(defaultBudgets.cellPx);
		expect(hazeBudgets.points!).toBeLessThan(defaultBudgets.points);
		const [thinRed, , blue] = channelsOf(diskTable[64]);
		expect(blue).toBeGreaterThan(thinRed);
		expect(diskTable[0]).toBe(nightPixel);
		const view = { width: 64, height: 64 };
		const realistic: FrameStyle = { layer: "realistic", threshold: null };
		// A lone system: a star on the night ground. A crowd of 4,000 in the same place: haze and no stars.
		const lone = renderFrame(createSplatState(), buildFrame(createFrame(), [points(leaf([systems[0]]), edgeLy)], realistic), flatAt(1, 64), view);
		expect(lone.starCount).toBe(1);
		expect(lone.pixels[0]).toBe(nightPixel);
		const crowd = Array.from({ length: 4000 }, (_, i) => ({ address: BigInt(i + 1), x: (i % 64) / 8 - 4, y: 0, z: Math.floor(i / 64) / 8 - 4, seenDay: today, flags: 0 }));
		const hazy = renderFrame(createSplatState(), buildFrame(createFrame(), [points(leaf(crowd), leafGrid)], realistic), flatAt(1, 64), view);
		expect(hazy.starCount).toBe(0);
		const middle = channelsOf(hazy.pixels[32 * 64 + 32]);
		expect(middle[0]).toBeGreaterThan(channelsOf(nightPixel)[0] + 20);
		expect(middle[0] >= middle[1] && middle[1] >= middle[2]).toBe(true);
		// A view of the whole galaxy lifts the haze: the same thin field is brighter from far away, and only in this view.
		expect([hazeLift(60), hazeLift(hazeGlowRange[0]), hazeLift(hazeGlowRange[1]), hazeLift(200_000)]).toEqual([0, 0, 1, 1]);
		const thin = Array.from({ length: 16_384 }, (_, i) => ({ address: BigInt(i + 1), x: (i % 128) * 25 - 1600, y: 0, z: Math.floor(i / 128) * 25 - 1600, seenDay: today, flags: 0 }));
		const field = buildFrame(createFrame(), [points(leaf(thin), 3200)], realistic);
		const red = (state: SplatState) => channelsOf(state.pixels[32 * 64 + 32])[0];
		const far = flatAt(64 / 40_000, 64);
		const lifted = renderFrame(createSplatState(), field, far, view);
		expect(lifted.lift).toBeGreaterThan(0.9);
		const unlifted = createSplatState();
		accumulate(unlifted, field, far, view);
		unlifted.lift = 0;
		collapse(unlifted);
		expect(red(lifted)).toBeGreaterThan(red(toneMap(unlifted, "realistic")) + 15);
		expect(renderFrame(createSplatState(), buildFrame(createFrame(), [points(leaf(thin), 3200)], density), far, view).lift).toBe(0);
	});

	test("3D readings keep separated stars visible in a thick neighborhood at low pitch", () => {
		expect(starShare(10)).toBe(1);
		expect(starShare(10, true)).toBeLessThan(0.8);
		expect(starShare(14, true)).toBe(1);
		const view = { width: 256, height: 256 };
		const camera: Camera = { ...flat, mode: "3d", distance: 1000, pitch: 5 };
		const pair = (height: number) => points(leaf([-1, 1].map((side, i) => ({
			address: BigInt(i + 1), x: 0, y: height * side, z: side, seenDay: today, flags: 0,
		}))), 16 * leafGrid);
		const thick = pair(10), thin = pair(0);
		const visible = (source: FrameSource, pitch: number, style: FrameStyle = { layer: "realistic", threshold: null }) =>
			renderFrame(createSplatState(), buildFrame(createFrame(), [source], style), { ...camera, pitch }, view).starCount;
		expect(visible(thin, 89.9)).toBe(2);
		expect(visible(thin, 5)).toBe(0);
		for (const layer of ["density", "age", "potential"] as const) expect(visible(thick, 5, { layer, threshold: null })).toBe(2);
		for (const pitch of [89.9, 60, 30, 15, 5, -5]) expect(visible(thick, pitch)).toBe(2);
	});

	test("Realistic 3D gives bright sightlines headroom on either side of the disk", () => {
		expect(hazeLimit(0, 90)).toBe(hazeBright);
		expect(hazeLimit(1, 90)).toBe(1);
		expect(hazeLimit(1, 5)).toBe(hazeLimit(1, -5));
		expect(hazeLimit(1, 5)).toBeGreaterThan(5);
		expect(hazeLimit(1, 5)).toBeLessThan(10);
	});

	test("nearby Realistic 3D stars brighten above a smooth sky even without density tiles", () => {
		const style = { layer: "realistic", threshold: null } as const;
		const view = { width: 101, height: 101 };
		const camera: Camera = { ...flat, mode: "3d", pitch: 5, distance: 60 };
		const frame = buildFrame(createFrame(), [], style);
		const state = createSplatState();
		const middle = Math.floor(view.width * view.height / 2);
		const center = (pose: Camera) => channelsOf(renderFrame(state, frame, pose, view).pixels[middle]);
		const [red, green, blue] = center(camera);
		expect(red).toBeGreaterThan(center({ ...camera, pitch: 89.9 })[0]);
		expect(red).toBeLessThan(green);
		expect(green).toBeLessThan(blue);
		expect(blue).toBeLessThan(55);
		expect(center({ ...camera, mode: "2d" })).toEqual(channelsOf(nightPixel));
		let previous = red;
		for (let distance = 60; distance <= 260; distance += 2) {
			const value = center({ ...camera, distance })[0];
			expect(previous - value).toBeGreaterThanOrEqual(0);
			expect(previous - value).toBeLessThanOrEqual(1);
			previous = value;
		}
		expect(previous).toBe(channelsOf(nightPixel)[0]);
		const star = { ...systems[0], ...camera.target };
		buildFrame(frame, [points(leaf([star]), 131072)], style);
		const contrast = (distance: number) => {
			const pixels = renderFrame(state, frame, { ...camera, distance }, view).pixels;
			let light = 0;
			for (let i = middle - 5; i <= middle + 5; i++) light += (pixels[i] & 255) - (pixels[middle - 20] & 255);
			return light;
		};
		expect(contrast(60)).toBeGreaterThan(contrast(250) * 1.1);
	});

	test("a 3D view close to its target is stars without a cloud, and crossfades to the cloud farther out", () => {
		expect([closeness(2), closeness(closeRange[0]), closeness(closeRange[1]), closeness(50_000)]).toEqual([1, 1, 0, 0]);
		expect(closeness(Math.sqrt(closeRange[0] * closeRange[1]))).toBeCloseTo(0.5);
		const view = { width: 200, height: 100 };
		// 400 systems a light year apart: crowded on screen from any of these distances, so only closeness makes them stars.
		const crowd = Array.from({ length: 400 }, (_, i) => ({ address: BigInt(i + 1), x: i % 20 - 10, y: 0, z: Math.floor(i / 20) - 10, seenDay: today, flags: 1 }));
		const frame = buildFrame(createFrame(), [points(leaf(crowd), leafGrid)], density);
		const at = (distance: number) => renderFrame(createSplatState(), frame, { mode: "3d", target: { x: 0, y: 0, z: 0 }, distance, yaw: 0, pitch: 60 }, view);
		const near = at(closeRange[0]);
		expect([near.starCount, near.stars[2], near.cloudOpacity, near.top]).toEqual([400, 1, 0, -1]);
		expect(new Set(near.pixels).has(backgroundPixel)).toBe(true);
		const between = at(Math.sqrt(closeRange[0] * closeRange[1]));
		// Each star fades over its own interval. About half the total light is visible.
		expect(between.starCount).toBeGreaterThan(150);
		expect(between.starCount).toBeLessThan(250);
		expect(starOpacity(between)).toBeGreaterThan(175);
		expect(starOpacity(between)).toBeLessThan(225);
		expect(starOpacity(between)).toBeLessThan(between.starCount - 10);
		expect(between.cloudOpacity).toBeCloseTo(0.5);
		expect(between.top).toBeGreaterThanOrEqual(0);
		const far = at(closeRange[1]);
		expect([far.starCount, far.cloudOpacity]).toEqual([0, 1]);
	});

	test("a resolved system is a star on its pixel in 2D, at device pixel ratio 2, and in 3D", () => {
		const frame = buildFrame(createFrame(), [points(leaf([systems[0]]), edgeLy)], density);
		const camera = flatAt(1, 7);
		const state = createSplatState();
		renderFrame(state, frame, camera, viewport);
		expect(projection(camera, viewport).scale).toBeCloseTo(1);
		expect([state.starCount, state.stars[2]]).toEqual([1, 1]);
		// x = 4.5 + 2, y = 3.5 − 1: the middle of pixel (6, 2), a soft disc two pixels in radius.
		const at = (x: number, y: number) => state.pixels[y * 9 + x];
		expect(at(6, 2)).toBe(starPixel);
		for (const [x, y] of [[5, 2], [7, 2], [6, 1], [6, 3]]) expect(apart(at(x, y), at(3, 2))).toBeGreaterThan(60);
		// Away from the star only the dimmed cloud of one system shows.
		for (const [x, y] of [[3, 2], [6, 5], [0, 6], [2, 4]]) expect(apart(at(x, y), backgroundPixel)).toBeLessThan(20);
		renderFrame(state, frame, camera, viewport, 2);
		expect([state.width, state.height, state.cloudScale]).toEqual([18, 14, 2]);
		expect([state.stars[0], state.stars[1]]).toEqual([13, 5]);
		expect(apart(state.pixels[4 * 18 + 12], starPixel)).toBeLessThan(40);
		expect(apart(state.pixels[5 * 18 + 13], starPixel)).toBeLessThan(40);
		const deep: Camera = { mode: "3d", target: { x: 0, y: 0, z: 0 }, distance: 20, yaw: 30, pitch: 40 };
		const projected = project(projection(deep, viewport), { x: 2, y: 5, z: 1 })!;
		renderFrame(state, frame, deep, viewport);
		expect(state.stars[0]).toBeCloseTo(projected.x, 4);
		expect(state.stars[1]).toBeCloseTo(projected.y, 4);
	});

	test("the hue of a star follows the color mode", () => {
		const unknown: SyntheticSystem = { address: 5n, x: 0, y: 0, z: -3, seenDay: unknownDay, flags: 0 };
		const source = points(leaf([unknown, ...systems]), edgeLy);
		const camera = flatAt(1, 7);
		const state = createSplatState();
		const year = staleThreshold(manifest, 12)!;
		const at = (x: number, z: number) => state.pixels[Math.floor(3.5 - z) * 9 + Math.floor(4.5 + x)];
		const colors = () => [at(2, 1), at(-3, -2), at(0, -3)];
		renderFrame(state, buildFrame(createFrame(), [source], density), camera, viewport);
		expect(colors()).toEqual([starPixel, starPixel, starPixel]);
		// 900 days is in the 24–36 month bucket (9 of 11); 3 days is bucket 0.
		renderFrame(state, buildFrame(createFrame(), [source], { layer: "age", threshold: null }), camera, viewport);
		expect(colors()).toEqual([ageTable[Math.round(255 * 9 / 11)], ageTable[0], unknownPixel]);
		// A threshold shows the stale share whatever the layer: all or none for one system.
		for (const layer of ["density", "age"] as const) {
			const frame = buildFrame(createFrame(), [source], { layer, threshold: year });
			expect([frame.mode, frame.channels]).toEqual(["stale", 3]);
			renderFrame(state, frame, camera, viewport);
			expect(colors()).toEqual([ageTable[255], ageTable[0], unknownPixel]);
		}
		expect(frameMode({ layer: "age", threshold: null })).toBe("age");
		expect(frameMode(density)).toBe("density");
	});

	test("leaf date lookup changes buckets only before each UTC boundary", () => {
		const days = manifest.ageEdgeDays.flatMap(day => [day, day - 1]);
		const records = days.map((seenDay, i) => ({ ...systems[0], address: BigInt(i + 1), seenDay }));
		const frame = buildFrame(createFrame(), [points(leaf(records), edgeLy)], { layer: "age", threshold: null });
		for (let i = 0; i < days.length; i++) {
			expect(frame.c1[i]).toBe(1);
			expect(frame.c2[i]).toBeCloseTo(Math.ceil(i / 2) / manifest.ageEdgeDays.length);
		}
	});

	test("GPU age and stale weights exclude unknown dates and survive layer switches", () => {
		const cell = aggregate({ level: 0, x: 0, z: 0 }, 2, [
			{ index: 64 * 16 + 32, meanY: 0, stdY: 0, systems: 8, populated: 0, ages: [2, ...Array(8).fill(0), 4, 0, 0, 2] },
		]);
		const source = points(leaf([{ ...systems[0], address: 5n, seenDay: unknownDay }, ...systems]), edgeLy);
		const frame = createFrame(), data = new Float32Array(4 * instanceStride);
		const weights = (i: number) => [...data.slice(instanceStride * i + 10, instanceStride * i + 12)];
		const color = (i: number) => new Uint32Array(data.buffer)[instanceStride * i + 8];
		const set = (style: FrameStyle) => packInstances(buildFrame(frame, [cell, source], style), data);
		set({ layer: "age", threshold: null });
		expect(weights(1)[1]).toBeCloseTo(9 / 11);
		expect(weights(3)[1]).toBeCloseTo(4 * 9 / 11);
		set({ layer: "density", threshold: staleThreshold(manifest, 12)! });
		expect([weights(0), weights(1), weights(2), weights(3)]).toEqual([[0, 0], [1, 1], [1, 0], [6, 4]]);
		expect([color(0), color(1), color(2), color(3)]).toEqual([unknownPixel, ageTable[255], ageTable[0], ageTable[170]]);
		set({ layer: "age", threshold: staleThreshold(manifest, 36)! });
		expect(weights(1)).toEqual([1, 0]);
		expect(weights(3)).toEqual([6, 0]);
		set(density);
		expect([weights(0), weights(3)]).toEqual([[0, 0], [0, 0]]);
		expect(color(0)).toBe(starPixel);
	});

	test("3D refinement adds only measured stars, preserving nearby positions across buffer repacking", () => {
		const cell = aggregate({ level: 0, x: 0, z: 0 }, 2, [
			{ index: 64 * 16 + 32, meanY: 0, stdY: 0, systems: 2, populated: 0, ages: ages(0, 2) },
		]);
		const camera: Camera = { ...flat, mode: "3d", target: { x: 1024, y: 0, z: 1024 }, distance: 400 };
		const view = { width: 320, height: 200 };
		const frame = buildFrame(createFrame(), [cell], density);
		const state = renderFrame(createSplatState(), frame, camera, view);
		expect(state.starCount).toBe(0);
		expect(cloudSum(state)).toBeGreaterThan(0);
		const source = points(leaf(systems), edgeLy);
		const data = new Float32Array(3 * instanceStride);
		for (const sources of [[cell, source], [source], [source, cell]]) {
			buildFrame(frame, sources, density);
			packInstances(frame, data, { x: 1, y: 2, z: 3 });
			expect(frame.count - frame.cells).toBe(2);
			expect([...data.slice(0, 3)]).toEqual([1, 3, -2]);
			expect([...data.slice(instanceStride, instanceStride + 3)]).toEqual([-4, -3, -5]);
			if (frame.cells) expect(data[2 * instanceStride + 6]).toBe(2);
		}
	});

	test("sparse aggregate cells keep samples until leaf positions arrive", () => {
		// Root cells are 2048 ly; cell (32, 16) spans X 0–2048, Z 0–2048.
		const cell = (count: number) => aggregate({ level: 0, x: 0, z: 0 }, 2, [{ index: 64 * 16 + 32, meanY: 0, stdY: 0, systems: count, populated: 0, ages: ages(0, count) }]);
		const view = { width: 200, height: 200 };
		// 100 px per cell, centered on the cell.
		const camera = flatAt(100 / 2048, 200, { x: 1024, y: 0, z: 1024 });
		const state = createSplatState();
		const styles: FrameStyle[] = [density, { layer: "age", threshold: null }, { ...density, threshold: staleThreshold(manifest, 12)! }, { layer: "realistic", threshold: null }];
		for (const count of [1, 3, 40]) for (const style of styles) {
			const frame = buildFrame(createFrame(), [cell(count)], style);
			renderFrame(state, frame, camera, view);
			expect(state.starCount).toBe(style.layer === "realistic" && count > 8 ? 0 : Math.min(count, 8));
			renderFrame(state, frame, { ...camera, mode: "3d", pitch: 89.9 }, view);
			expect(state.starCount).toBe(0);
		}
	});
});

describe("cloud", () => {
	const center = { x: 0, y: 0, z: 32768 };
	const view = { width: 256, height: 256 };

	test("holds every system whatever the size of a cell on screen", () => {
		const source = aggregate({ level: 0, x: 0, z: 0 }, 2, [{ index: 64 * 16 + 32, meanY: 0, stdY: 900, systems: 1_000_000, populated: 0, ages: ages(0, 1_000_000) }]);
		const frame = buildFrame(createFrame(), [source], density);
		const state = createSplatState();
		// Up to the kernel a cell is one deposit; wider cells are a lattice of 2, 4 or 8 samples a side.
		for (const footprint of [0.3, 1, 1.7, 3, 6.5, 10, 23, 40, 90]) {
			const camera = flatAt(footprint / 2048, 256, { x: 1024, y: 0, z: 1024 });
			accumulate(state, frame, camera, view);
			collapse(state);
			expect(state.starCount).toBe(0);
			expect(cloudSystems(state, camera, view) / 1_000_000).toBeCloseTo(1, 4);
		}
		// At device pixel ratio 2 the cloud stays at CSS resolution.
		const camera = flatAt(6.5 / 2048, 256, { x: 1024, y: 0, z: 1024 });
		accumulate(state, frame, camera, view, 2);
		collapse(state);
		expect([state.cloudScale, state.cloudWidth, state.width]).toEqual([2, 256, 512]);
		expect(cloudSystems(state, camera, view) / 1_000_000).toBeCloseTo(1, 4);
	});

	// A uniform field 32 root cells wide around the root's center, as the root's cells and as the cells of
	// its four children: 1.9 systems per square light year, the top of the brightness scale.
	const perCell = 8_000_000, fieldDensity = perCell / 2048 ** 2;
	const block = (level: 0 | 1) => {
		const sources: (FrameSource & { kind: "cells" })[] = [];
		const per = level ? perCell / 4 : perCell, half = level ? 32 : 16;
		for (let tz = 0; tz <= level; tz++) for (let tx = 0; tx <= level; tx++) {
			const cells: SyntheticCell[] = [];
			for (let cz = 0; cz < 64; cz++) for (let cx = 0; cx < 64; cx++) {
				const gx = tx * 64 + cx, gz = tz * 64 + cz, middle = level ? 64 : 32;
				if (gx >= middle - half && gx < middle + half && gz >= middle - half && gz < middle + half) {
					cells.push({ index: cz * 64 + cx, meanY: 0, stdY: 300, systems: per, populated: 0, ages: ages(gx < middle ? 2 : 8, per) });
				}
			}
			sources.push(aggregate({ level, x: tx, z: tz }, 15, cells));
		}
		return sources;
	};
	const [root] = block(0);
	const children = block(1);
	/** Root cells west of the middle, child cells east of it. */
	const mixed: FrameSource[] = [{ ...root, hidden: 0b1010 }, children[1], children[3]];
	/** The cloud along the middle row, `reach` pixels either side of the center. */
	const row = (state: SplatState, reach: number) => Array.from({ length: 2 * reach }, (_, i) => cloudAt(state, 128 - reach + i, 128));
	const flatness = (values: number[]) => {
		const mean = values.reduce((a, b) => a + b, 0) / values.length;
		return { mean, worst: Math.max(...values.map(value => Math.abs(value / mean - 1))) };
	};

	test("the realistic disk stays continuous across a half-loaded tile boundary", () => {
		for (const footprint of [4, 8, 16]) for (const per of [40, 4000, perCell]) {
			const sources = mixed.map(source => {
				if (source.kind !== "cells") throw new Error("Expected aggregate");
				const systems = source.layer.systems.map(n => n * per / perCell);
				return { ...source, layer: { ...source.layer, systems } };
			});
			const frame = buildFrame(createFrame(), sources, { layer: "realistic", threshold: null });
			const camera = flatAt(footprint / 2048, 256, center);
			const state = renderFrame(createSplatState(), frame, camera, view);
			expect(state.starCount).toBe(0);
			const across = Array.from({ length: 32 }, (_, i) => state.pixels[128 * 256 + 112 + i]);
			expect(Math.max(...across.map(pixel => apart(pixel, across[0])))).toBeLessThanOrEqual(6);
			const overhead = renderFrame(createSplatState(), frame, { ...camera, mode: "3d", pitch: 89.9 }, view);
			expect(apart(across[16], overhead.pixels[128 * 256 + 128])).toBeLessThanOrEqual(6);
		}
	});

	test("a field looks the same from coarse cells, fine cells, and a mix of both", () => {
		// 6 px per root cell, 3 px per child cell.
		const camera = flatAt(6 / 2048, 256, center);
		const state = createSplatState();
		for (const sources of [[root], children, mixed]) {
			renderFrame(state, buildFrame(createFrame(), sources, density), camera, view);
			expect(state.starCount).toBe(0);
			expect(cloudSystems(state, camera, view) / (perCell * 32 * 32)).toBeCloseTo(1, 4);
			// The seam of the mix runs down the middle of the row.
			const { mean, worst } = flatness(row(state, 70));
			expect(Math.abs(mean / fieldDensity - 1)).toBeLessThan(0.02);
			expect(worst).toBeLessThan(0.02);
			expect(toneOf(mean)).toBeGreaterThan(0.97);
			expect(densityTable.subarray(245)).toContain(state.pixels[128 * 256 + 128]);
			expect(state.pixels[5 * 256 + 5]).toBe(backgroundPixel);
		}
	});

	test("brightness is a density per square light year, the same at every zoom", () => {
		const state = createSplatState();
		const frames = [[root], children, mixed].map(sources => buildFrame(createFrame(), sources, density));
		const pixels = new Set<number>();
		// From cells far narrower than the kernel to cells split 8 ways.
		for (const footprint of [0.5, 1.3, 3, 4.5, 7, 12, 20, 30]) for (const frame of frames) {
			renderFrame(state, frame, flatAt(footprint / 2048, 256, center), view);
			const reach = Math.min(100, Math.floor(footprint * 16 - 12));
			if (reach > 4) {
				const { mean, worst } = flatness(row(state, reach));
				expect(Math.abs(mean / fieldDensity - 1)).toBeLessThan(0.02);
				expect(worst).toBeLessThan(0.02);
			} else expect(cloudAt(state, 128, 128)).toBeGreaterThan(0);
			if (footprint >= 3) pixels.add(state.pixels[128 * 256 + 128]);
		}
		// One color at every zoom and level of detail, to within a step of the ramp.
		for (const pixel of pixels) expect(apart(pixel, densityTable[Math.round(255 * toneOf(fieldDensity))])).toBeLessThanOrEqual(4);
		expect([toneOf(0), toneOf(brightDensity), toneOf(brightDensity * 10)]).toEqual([0, 1, 1]);
		expect(toneOf(brightDensity / 100)).toBeLessThan(toneOf(brightDensity / 10));
	});

	test("a tilted field has no seam, and is brighter by the longer path through it", () => {
		const pitch = 55;
		const camera: Camera = { mode: "3d", target: center, distance: 150_000, yaw: 0, pitch };
		const state = createSplatState();
		const middle = (sources: FrameSource[]) => {
			renderFrame(state, buildFrame(createFrame(), sources, density), camera, view);
			return row(state, 16);
		};
		const coarse = middle([root]);
		const mix = middle(mixed);
		const fine = middle(children);
		const { mean, worst } = flatness(coarse);
		expect(mean / (fieldDensity / Math.sin(pitch * Math.PI / 180))).toBeCloseTo(1, 1);
		expect(worst).toBeLessThan(0.05);
		for (let i = 0; i < coarse.length; i++) {
			expect(Math.abs(mix[i] / coarse[i] - 1)).toBeLessThan(0.05);
			expect(Math.abs(fine[i] / coarse[i] - 1)).toBeLessThan(0.05);
		}
	});

	test("only the realistic haze suppresses isolated height spikes, ignoring unobserved neighbors", () => {
		const source = aggregate({ level: 0, x: 0, z: 0 }, 1, [100, 1000, 100].map((stdY, index) => ({
			index, meanY: 0, stdY, systems: 100, populated: 0, ages: ages(0, 100),
		})));
		const frame = createFrame();
		const widths = (style: FrameStyle) => Array.from(buildFrame(frame, [source], style).spread.slice(0, 3));
		expect(widths({ layer: "realistic", threshold: null })).toEqual([100, 500, 100]);
		expect(widths(density)).toEqual([100, 1000, 100]);
		expect(widths({ layer: "age", threshold: null })).toEqual([100, 1000, 100]);
	});

	test("tilting a tall column spreads it vertically without losing horizontal detail", () => {
		const source = aggregate({ level: 0, x: 0, z: 0 }, 2, [{ index: 64 * 16 + 32, meanY: 0, stdY: 6000, systems: 1_000_000, populated: 0, ages: ages(0, 1_000_000) }]);
		const frame = buildFrame(createFrame(), [source], { layer: "realistic", threshold: null });
		const state = createSplatState();
		const at = (pitch: number) => {
			const camera: Camera = { mode: "3d", target: { x: 1024, y: 0, z: 1024 }, distance: 75_000, yaw: 0, pitch };
			renderFrame(state, frame, camera, view);
			let mass = 0, xx = 0, yy = 0;
			for (let y = 0; y < 128; y++) for (let x = 0; x < 128; x++) {
				const value = cloudAt(state, x, y);
				mass += value;
				xx += value * (x - 63.5) ** 2;
				yy += value * (y - 63.5) ** 2;
			}
			return { mass, width: Math.sqrt(xx / mass), height: Math.sqrt(yy / mass) };
		};
		const top = at(89.9), tilted = at(45);
		expect(tilted.height).toBeGreaterThan(top.height * 2);
		expect(tilted.width / top.width).toBeCloseTo(1, 1);
		for (let pitch = 89; pitch >= 5; pitch--) expect(at(pitch).mass / top.mass).toBeCloseTo(1, 1);
		const edge = state.image.slice();
		at(89.9);
		at(5);
		expect(state.image).toEqual(edge);
	});

	test("hue modes mix the hue from the weights under each pixel", () => {
		const camera = flatAt(6 / 2048, 256, center);
		const state = createSplatState();
		const year = staleThreshold(manifest, 12)!;
		// West of the middle every system is in bucket 2 (2–3 months), east in bucket 8 (18–24 months).
		renderFrame(state, buildFrame(createFrame(), [root], { layer: "age", threshold: null }), camera, view);
		expect(state.channels).toBe(4);
		expect(apart(state.pixels[128 * 256 + 60], ageTable[Math.round(255 * 2 / 11)])).toBeLessThanOrEqual(4);
		expect(apart(state.pixels[128 * 256 + 196], ageTable[Math.round(255 * 8 / 11)])).toBeLessThanOrEqual(4);
		renderFrame(state, buildFrame(createFrame(), [root], { layer: "density", threshold: year }), camera, view);
		expect(apart(state.pixels[128 * 256 + 60], ageTable[0])).toBeLessThanOrEqual(4);
		expect(apart(state.pixels[128 * 256 + 196], ageTable[255])).toBeLessThanOrEqual(4);
		// Brightness is density in every mode: the cloud's first channel does not depend on the mode.
		const stale = cloudAt(state, 100, 128);
		renderFrame(state, buildFrame(createFrame(), [root], density), camera, view);
		expect(state.channels).toBe(2);
		expect(cloudAt(state, 100, 128)).toBeCloseTo(stale, 5);
	});

	test("aggregate cells skip hidden quadrants and are deterministic", () => {
		const count = 4_000_000;
		const cells = [0, 63, 64 * 63, 64 * 64 - 1].map((index, i) => ({ index, meanY: 10 * i, stdY: 3, systems: count, populated: 0, ages: ages(i * 3, count) }));
		const source = aggregate({ level: 0, x: 0, z: 0 }, 15, cells);
		// One pixel per cell, with a margin of 16 pixels around the root tile.
		const camera = flatAt(1 / 2048, 96, center);
		const square = { width: 96, height: 96 };
		const state = createSplatState();
		const style = { ...density, yRange: manifest.y };
		const all = buildFrame(createFrame(), [source], style);
		const again = buildFrame(createFrame(), [source], style);
		expect(all.count).toBe(4);
		expect([...all.c0.subarray(0, 4)]).toEqual([count, count, count, count]);
		expect([...all.y.subarray(0, 4)]).toEqual([0, 10, 20, 30]);
		const image = [...renderFrame(state, all, camera, square).pixels];
		expect([...renderFrame(state, again, camera, square).pixels]).toEqual(image);
		expect(cloudSystems(state, camera, square) / (4 * count)).toBeCloseTo(1, 4);
		// The corner cells light the corners of the tile and nothing in the middle.
		const lit = (x: number, y: number) => state.pixels[y * 96 + x] !== backgroundPixel;
		expect([lit(16, 16), lit(79, 16), lit(16, 79), lit(79, 79), lit(48, 48), lit(48, 16)]).toEqual([true, true, true, true, false, false]);
		const hidden = buildFrame(createFrame(), [{ ...source, hidden: 0b1001 }], style);
		expect(hidden.count).toBe(2);
		renderFrame(state, hidden, camera, square);
		expect(cloudSystems(state, camera, square) / (2 * count)).toBeCloseTo(1, 4);
		// Quadrant 0 is bottom left (cx < 32, cz < 32), quadrant 3 top right.
		expect([lit(16, 16), lit(79, 16), lit(16, 79), lit(79, 79)]).toEqual([true, false, false, true]);
		const year = staleThreshold(manifest, 12)!;
		expect([0, 1, 2, 3].map(i => staleCount(source.layer, i, year))).toEqual([0, 0, 0, count]);
		const stale = buildFrame(createFrame(), [source], { ...style, threshold: year });
		expect([...stale.c1.subarray(0, 4)]).toEqual([count, count, count, count]);
		expect([...stale.c2.subarray(0, 4)]).toEqual([0, 0, 0, count]);
	});
});

describe("cloud to stars", () => {
	// One system in the middle of every cell of the leaf's crowding grid: the spacing on screen is the zoom.
	const lattice: SyntheticSystem[] = [];
	for (let cz = 0; cz < leafGrid; cz++) for (let cx = 0; cx < leafGrid; cx++) {
		lattice.push({ address: BigInt(lattice.length + 1), x: cx - 15.5, y: 0, z: cz - 15.5, seenDay: today, flags: 0 });
	}
	const tile = leaf(lattice);
	const frame = buildFrame(createFrame(), [points(tile, leafGrid)], density);
	const view = { width: 512, height: 512 };

	test("stars come in, and the cloud dims, smoothly with the spacing between systems", () => {
		expect([starShare(starFade[0]), starShare((starFade[0] + starFade[1]) / 2), starShare(starFade[1])]).toEqual([0, 0.5, 1]);
		expect([cloudDim(cloudFade[0]), cloudDim(cloudFade[1]), cloudDim(1000)]).toEqual([0, 1, 1]);
		expect(cloudFade[0]).toBe(starFade[0]);
		expect(cloudFade[1]).toBeGreaterThan(starFade[1]);
		const state = createSplatState();
		let stars = -1, dimmed = -1, pixel = -1;
		for (const spacing of [1, 2.5, 2.9, 3.5, 5, 7, 9, 10.5, 11, 12.5]) {
			const camera = flatAt(spacing, 512);
			renderFrame(state, frame, camera, view);
			// Every system stays in the cloud; resolved ones are drawn as stars over it.
			expect(cloudSystems(state, camera, view) / lattice.length).toBeCloseTo(1, 4);
			expect(state.starCount).toBe(spacing > starFade[0] ? lattice.length : 0);
			const share = starOpacity(state) / lattice.length;
			expect(share).toBeCloseTo(starShare(spacing), 5);
			expect(share).toBeGreaterThanOrEqual(stars);
			stars = share;
			// The second channel is the part of the cloud that has thinned into stars.
			const thinned = cloudSum(state, 1) / cloudSum(state, 0);
			expect(thinned).toBeCloseTo(spacing > starFade[0] ? cloudDim(spacing) : 0, 4);
			expect(thinned).toBeGreaterThanOrEqual(dimmed);
			dimmed = thinned;
			// The field's density per square light year does not change, so the cloud between the stars only dims.
			expect(Math.abs(cloudMean(state, 256, 256, Math.min(32, Math.floor(spacing * 6))) - 1)).toBeLessThan(0.02);
			const between = state.pixels[Math.round(256 + spacing / 2) * 512 + Math.round(256 + spacing / 2)];
			if (spacing <= starFade[0]) pixel = between;
			else if (spacing < 6) expect(apart(between, pixel)).toBeLessThan(40);
		}
		expect(stars).toBe(1);
		expect(dimmed).toBeLessThan(1);
		expect(cloudFloor).toBeGreaterThan(0);
	});

	test("the cloud keeps a floor of its opacity where every system is a star", () => {
		const state = createSplatState();
		// One system per cell of 40 px: far past both fades.
		const camera = flatAt(40, 512);
		renderFrame(state, frame, camera, view);
		expect(starOpacity(state)).toBe(state.starCount);
		const density = cloudAt(state, 256, 256);
		expect(density).toBeCloseTo(1, 1);
		expect(cloudSum(state, 1) / cloudSum(state, 0)).toBeCloseTo(1, 4);
		const full = channelsOf(densityTable[Math.min(255, toneOf(density) * 255) | 0]), back = channelsOf(backgroundPixel);
		// The pixel between four stars: the cloud's color at `cloudFloor` of its opacity over the background.
		const pixel = channelsOf(state.pixels[256 * 512 + 256]);
		pixel.forEach((value, c) => expect(Math.abs(value - (back[c] + (full[c] - back[c]) * cloudFloor))).toBeLessThanOrEqual(3));
	});

	test("leaf systems and aggregate cells of the same density resolve alike", () => {
		const crowd = leafCrowding(tile, leafGrid, 0, 0);
		expect([...new Set(crowd.count)]).toEqual([1]);
		// The same field as cells of 4 ly holding 16 systems each: a quarter of the leaf grid's resolution.
		const cells: SyntheticCell[] = [];
		for (let cz = 0; cz < 8; cz++) for (let cx = 0; cx < 8; cx++) cells.push({ index: cz * 64 + cx, meanY: 0, stdY: 0, systems: 16, populated: 0, ages: ages(0, 16) });
		const layer: CellLayer = { ...aggregate({ level: 0, x: 0, z: 0 }, 1, cells).layer, originX: -16, originZ: -16, cellLy: 4 };
		// Cell (4, 4) is in the middle of the field; cells on its edge have empty neighbors.
		expect(cellCrowding(layer)[4 * 8 + 4]).toBe(16);
		const coarse = buildFrame(createFrame(), [gridSource(layer)], density);
		const state = createSplatState();
		for (const spacing of [2, 4, 6, 9, 12]) {
			const camera = flatAt(spacing, 512);
			accumulate(state, frame, camera, view);
			collapse(state);
			// Means over the middle of the field, clear of its edge.
			const half = Math.min(32, Math.floor(spacing * 8));
			const thinned = () => cloudMean(state, 256, 256, half, 1) / cloudMean(state, 256, 256, half);
			const fine = [cloudMean(state, 256, 256, half), thinned(), cloudSystems(state, camera, view)];
			accumulate(state, coarse, camera, view);
			collapse(state);
			expect(Math.abs(cloudMean(state, 256, 256, half) / fine[0] - 1)).toBeLessThan(0.03);
			expect(thinned()).toBeCloseTo(fine[1], 2);
			expect(cloudSystems(state, camera, view) / fine[2]).toBeCloseTo(1, 4);
		}
	});

	test("a lone system is spread over the space around it, not drawn as a dense spot", () => {
		const alone = buildFrame(createFrame(), [points(leaf([{ ...systems[0], x: 0, z: 0 }]), 20 * leafGrid)], density);
		const state = createSplatState();
		// However close the view, one system in an empty neighborhood stays at the dim end of the scale.
		for (const scale of [0.5, 2, 8, 30]) {
			renderFrame(state, alone, flatAt(scale, 512), view);
			expect(state.starCount).toBe(1);
			let peak = 0;
			for (let x = 0; x < 512; x++) peak = Math.max(peak, cloudAt(state, x, 256));
			expect(peak).toBeGreaterThan(0);
			expect(peak).toBeLessThan(1 / (20 * 20));
		}
		// The same holds for a cell that holds one system: its density is that of the empty cells around it too.
		const cell = buildFrame(createFrame(), [aggregate({ level: 0, x: 0, z: 0 }, 2, [{ index: 64 * 16 + 32, meanY: 0, stdY: 0, systems: 1, populated: 0, ages: ages(0, 1) }])], density);
		for (const footprint of [8, 60, 400, 3000]) {
			renderFrame(state, cell, flatAt(footprint / 2048, 512, { x: 1024, y: 0, z: 1024 }), view);
			let peak = 0;
			for (let x = 0; x < 512; x++) peak = Math.max(peak, cloudAt(state, x, 256));
			expect(peak).toBeGreaterThan(0);
			expect(peak).toBeLessThan(1 / 2048 ** 2);
		}
	});
});

describe("selections", () => {
	const pyramid = sharedPyramid();

	test("a pyramid selection renders and picks", () => {
		const camera: Camera = { mode: "3d", target: { x: 0, y: 0, z: 0 }, distance: 40, yaw: 20, pitch: 50 };
		const view = { width: 320, height: 200 };
		const selection = selectTiles(pyramid.manifest, camera, view, pyramid.lookup);
		const frame = buildFrame(createFrame(), frameSources(pyramid.manifest, selection.draws), { ...density, yRange: pyramid.manifest.y });
		const state = renderFrame(createSplatState(), frame, camera, view, 1.5);
		expect(state.width).toBe(480);
		expect(state.pixels.filter(pixel => pixel !== backgroundPixel).length).toBeGreaterThan(1000);
		expect(state.starCount).toBeGreaterThan(10);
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

	test("a coarser selection of the same view carries the same systems", () => {
		const view = { width: 480, height: 480 };
		const state = createSplatState();
		for (const camera of [
			{ ...flat, target: { x: 0, y: 0, z: 25_000 }, distance: 140_000 },
			{ ...flat, target: { x: -9530, y: 0, z: 19_808 }, distance: 6000 },
		] satisfies Camera[]) {
			const carried = [4, 16].map(cellPx => {
				const selection = selectTiles(pyramid.manifest, camera, view, pyramid.lookup, { cellPx });
				const frame = buildFrame(createFrame(), frameSources(pyramid.manifest, selection.draws), density);
				accumulate(state, frame, camera, view);
				collapse(state);
				return { tiles: selection.tiles, systems: cloudSystems(state, camera, view) };
			});
			expect(carried[0].tiles).toBeGreaterThan(carried[1].tiles);
			expect(carried[1].systems / carried[0].systems).toBeCloseTo(1, 1);
		}
	});
});

describe("picking", () => {
	const tile = leaf(systems);
	const frame = buildFrame(createFrame(), [points(tile, 20 * leafGrid)], density);
	const camera = flatAt(1, 70);
	const view = { width: 90, height: 70 };

	test("flat picking follows the rendered fade threshold", () => {
		const source = points(leaf([{ ...systems[0], x: 0, z: 0 }]), leafGrid);
		if (source.kind !== "points") throw new Error("expected leaf");
		for (const detail of [0.01, 0.5, 1]) for (const spacing of [3.2, 3.4, 3.6, 6, 10, 14]) {
			const frame = buildFrame(createFrame(), [{ ...source, detail }], { layer: "realistic", threshold: null });
			frame.crowd[0] = 1;
			const pose = flatAt(spacing, view.height);
			const state = renderFrame(createSplatState(), frame, pose, view);
			expect(!!pickSystem(frame, pose, view, { x: 45, y: 35 })).toBe(state.starCount === 1);
		}
	});

	test("a system still in the haze cannot take a visible star's click", () => {
		const hidden = points(leaf([systems[0]]), leafGrid);
		const visible = points(leaf([systems[1]]), 20 * leafGrid);
		const mixed = buildFrame(createFrame(), [hidden, visible], { layer: "realistic", threshold: null });
		expect(renderFrame(createSplatState(), mixed, camera, view).starCount).toBe(1);
		expect(pickSystem(mixed, camera, view, { x: 47, y: 34 })?.address).toBe(String(systems[1].address));
	});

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
		const source = aggregate({ level: 0, x: 0, z: 0 }, 2, [{ index: 64 * 16 + 32, meanY: 12, stdY: 1, systems: 7, populated: 0, ages: ages(0, 7) }]);
		const cellFrame = buildFrame(createFrame(), [source], density);
		// Cell (32, 16) of the root covers X 0–2048, Z 0–2048.
		const center: Camera = { ...flat, target: { x: 1000, y: 0, z: 1000 }, distance: 5000 };
		expect(pickCell(cellFrame, center, view, { x: 45, y: 35 })).toEqual({ key: "0/0/0", index: 0, center: { x: 1024, y: 12, z: 1024 }, sizeLy: 2048, systems: 7 });
		const covered = buildFrame(createFrame(), [{ ...source, hidden: 2 }], density);
		expect(pickCell(covered, center, view, { x: 45, y: 35 })).toBeUndefined();
	});
});

describe("colors of the age readings", () => {
	const middle = 150 * ageView.width + 200;

	test("yellow is recent or none stale, purple is old or all stale, and gray is undated, in haze, points and the snapshot", () => {
		const frame = createFrame(), state = createSplatState();
		for (const { name, source, style, camera, color } of ageCases()) {
			renderFrame(state, buildFrame(frame, [source], style), camera, ageView);
			const drawn = channelsOf(state.pixels[middle]);
			expect({ name, drawn, close: drawn.every((value, c) => Math.abs(value - color[c]) <= 3) }).toEqual({ name, drawn, close: true });
		}
	});

	test("the points of a sparse cell have the color of its haze", () => {
		for (const style of Object.values(ageStyles)) for (const fixture of ageFixtures) {
			const frame = buildFrame(createFrame(), [tileHaze(fixture, 2)], style);
			const state = renderFrame(createSplatState(), frame, { ...hazeCamera("2d"), distance: 2000 }, ageView);
			expect(state.starCount).toBeGreaterThan(0);
			const data = new Float32Array(frame.count * instanceStride);
			packInstances(frame, data);
			for (const pixel of [state.starColors[0], new Uint32Array(data.buffer)[8]])
				expect(Math.max(...channelsOf(pixel).map((value, c) => Math.abs(value - ageColors[fixture][c])))).toBeLessThanOrEqual(3);
		}
	});

	test("age changes the hue and never the brightness of a density", () => {
		const ground = channelsOf(backgroundPixel);
		for (const mode of ["2d", "3d"] as const) for (const haze of [tileHaze, snapshotHaze]) {
			const drawn = ageFixtures.map(fixture => {
				const source = haze(fixture, brightCell / 512);
				const frame = buildFrame(createFrame(), [source], ageStyles.age);
				const state = renderFrame(createSplatState(), frame, hazeCamera(mode), ageView);
				// How far the pixel is from the ground to the full color, in the channel that tells most.
				const color = ageColors[fixture], pixel = channelsOf(state.pixels[middle]);
				const c = [0, 1, 2].reduce((best, c) => Math.abs(color[c] - ground[c]) > Math.abs(color[best] - ground[best]) ? c : best);
				return { density: cloudAt(state, 200, 150), opacity: (pixel[c] - ground[c]) / (color[c] - ground[c]) };
			});
			for (const { density, opacity } of drawn) {
				expect(density).toBe(drawn[0].density);
				expect(Math.abs(opacity - drawn[0].opacity)).toBeLessThan(0.02);
				expect(opacity).toBeGreaterThan(0.2);
				expect(opacity).toBeLessThan(0.9);
			}
		}
	});
});

describe("snapshot fallback layer", () => {
	const grid: DensityGrid = {
		width: 256, height: 256, cell_ly: 371, origin_x: -47_488, origin_z: -23_744,
		cells: [[128, 64, "19", "4", [1, 2, 3, 4, 5, 2, 1, 1]], [10, 200, "9", "0", [0, 0, 0, 0, 0, 0, 9, 0]]],
	};

	test("adapts schema 2 grids with snapshot ages", () => {
		const layer = layerFromGrid(grid, { schema: 2, age_reference: "2026-12-13T12:00:00.000000Z" });
		expect(layer).toMatchObject({ originX: -47_488, cellLy: 371, width: 256, count: 2 });
		expect(layer.scheme.thresholds.map(t => t.label)).toEqual(["7 days", "30 days", "90 days", "1 year", "3 years"]);
		const month = layer.scheme.thresholds[1];
		expect(month.edgeMs).toBe(Date.parse("2026-11-13T12:00:00Z"));
		expect(staleCount(layer, 0, month)).toBe(4 + 5 + 2 + 1);
		expect(staleCount(layer, 1, layer.scheme.thresholds[4])).toBe(9);
		expect(ageValue(layer, 1)).toBe(1);
		const frame = buildFrame(createFrame(), [gridSource(layer)], { layer: "density", threshold: month });
		// One item per cell: its systems, those with a known age, and those older than the threshold.
		expect([frame.mode, frame.channels, frame.count]).toEqual(["stale", 3, 2]);
		expect([frame.c0[0], frame.c1[0], frame.c2[0]]).toEqual([19, 19 - unknownCount(layer, 0), 12]);
		expect(frame.size[0]).toBe(371);
	});

	test("schema 1 grids have no thresholds", () => {
		const layer: CellLayer = layerFromGrid({ ...grid, cells: grid.cells.map(([x, z, n, p]) => [x, z, n, p]) }, { schema: 1 });
		expect(layer.scheme.thresholds).toEqual([]);
		expect(layer.ages).toBeNull();
		expect(Number.isNaN(ageValue(layer, 0))).toBe(true);
		// Without ages every system is undated: hue modes draw the cell gray, at the same brightness.
		const frame = buildFrame(createFrame(), [gridSource(layer)], { layer: "age", threshold: null });
		expect([frame.c0[0], frame.c1[0], frame.c2[0]]).toEqual([19, 0, 0]);
	});
});
