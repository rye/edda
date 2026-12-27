// The colors of the age readings, for the CPU test and the offline WebGL
// check. They are written out here so that neither check can agree with a
// wrong palette by reading it.
import type { Camera } from "../src/next/explorer/camera";
import { layerFromAggregate, layerFromGrid, manifestScheme } from "../src/next/explorer/layers";
import { brightDensity, gridSource, type FrameSource, type FrameStyle } from "../src/next/explorer/splat";
import { decodeTile, parseManifest, unknownDay, type AggregateTile, type LeafTile } from "../src/next/explorer/tile-format";
import { dayOf, encodeAggregate, encodeLeaf, fixtureMidnight, manifestJson } from "./explorer-fixtures";

export const ageColors = {
	recent: [251, 212, 109], // Yellow: seen recently, or none stale.
	mixed: [201, 71, 122], // The middle of the ramp: half of each.
	old: [75, 58, 158], // Purple: the oldest bucket, or all stale.
	undated: [107, 119, 133], // Gray.
} as const;
export type AgeFixture = keyof typeof ageColors;
export const ageFixtures = Object.keys(ageColors) as AgeFixture[];
/** An odd size, so that the target is the center of a pixel. */
export const ageView = { width: 401, height: 301 };

const manifest = parseManifest(manifestJson());
const today = dayOf(fixtureMidnight);
const cells = 64, cellLy = 2048;
const field = { x: 0, y: 0, z: 32_768 };
const inBuckets = (length: number, fixture: AgeFixture, n: number) => {
	// The last bucket holds unknown dates and the one before it the oldest.
	const ages = Array<number>(length).fill(0);
	if (fixture === "undated") ages[length - 1] = n;
	else if (fixture === "mixed") ages[0] = ages[length - 2] = n / 2;
	else ages[fixture === "recent" ? 0 : length - 2] = n;
	return ages;
};
const each = <T>(make: (x: number, z: number) => T) => Array.from({ length: cells * cells }, (_, i) => make(i % cells, Math.floor(i / cells)));

/** An even field of this many systems in every root cell, from the tiles. */
export const tileHaze = (fixture: AgeFixture, systems: number): FrameSource => {
	const tile = decodeTile(encodeAggregate({ level: 0, x: 0, z: 0 }, 15, each((x, z) => ({
		index: z * cells + x, meanY: 0, stdY: 0, systems, populated: 0, ages: inBuckets(13, fixture, systems),
	})))) as AggregateTile;
	return { kind: "cells", key: tile.key, layer: layerFromAggregate(manifest, tile), hidden: 0 };
};
/** The same field from the grid of a coverage snapshot. */
export const snapshotHaze = (fixture: AgeFixture, systems: number): FrameSource => gridSource(layerFromGrid({
	width: cells, height: cells, cell_ly: cellLy, origin_x: -65_536, origin_z: -32_768,
	cells: each((x, z) => [x, z, systems, 0, inBuckets(8, fixture, systems)]),
}, { schema: 2, age_reference: fixtureMidnight }));
/** One system by itself, drawn as a point. */
const point = (fixture: Exclude<AgeFixture, "mixed">): FrameSource => {
	const seenDay = { recent: today, old: today - 2000, undated: unknownDay }[fixture];
	const tile = decodeTile(encodeLeaf({ level: 13, x: 4096, z: 2048 }, [{ address: 1n, x: 0, y: 0, z: 0, seenDay, flags: 3 }])) as LeafTile;
	return { kind: "points", key: tile.key, tile, edgeLy: 640, centerX: 0, centerZ: 0, dayEpochMs: manifest.dayEpochMs, edgeDays: manifest.ageEdgeDays };
};

/** Systems in a root cell that is as bright as the scale goes, seen from above. */
export const brightCell = 4 * brightDensity * cellLy ** 2;
export const ageStyles: Record<"age" | "stale", FrameStyle> = {
	age: { layer: "age", threshold: null },
	stale: { layer: "age", threshold: manifestScheme(manifest).thresholds.find(threshold => threshold.value === 12)! },
};
const distance = ageView.height * cellLy / 6 / (2 * Math.tan(25 * Math.PI / 180));
export const hazeCamera = (mode: Camera["mode"]): Camera => ({ mode, target: field, distance, pitch: 55, yaw: 22 });

/** Every fixture with the color that the middle of its image must have. */
export function ageCases() {
	return (["2d", "3d"] as const).flatMap(mode => (["age", "stale"] as const).flatMap(reading => ageFixtures.flatMap(fixture => {
		const style = ageStyles[reading], color = ageColors[fixture], name = `${mode} ${reading} ${fixture}`;
		const snapshot = snapshotHaze(fixture, brightCell);
		if (snapshot.kind !== "cells") throw new Error("Missing snapshot layer");
		const year = snapshot.layer.scheme.thresholds.find(threshold => threshold.value === 365)!;
		return [
			{ name: `${name} haze`, source: tileHaze(fixture, brightCell), style, camera: hazeCamera(mode), color },
			{ name: `${name} snapshot`, source: snapshot, style: { ...style, threshold: style.threshold && year }, camera: hazeCamera(mode), color },
			...fixture === "mixed" ? [] : [{
				name: `${name} point`, source: point(fixture), style, color,
				camera: { mode, target: { x: 0, y: 0, z: 0 }, distance: 100, pitch: 55, yaw: 22 } satisfies Camera,
			}],
		];
	})));
}
