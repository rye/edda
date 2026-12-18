// Same Rust profiles and camera path for the CPU and the offline WebGL check.
import golden from "../../../fixtures/explorer/golden-v2.json";
import type { Camera } from "../src/next/explorer/camera";
import { selectTiles } from "../src/next/explorer/select";
import { buildFrame, createFrame, frameSources, type Frame } from "../src/next/explorer/splat";
import { decodeTile, parseManifest, type AggregateTile } from "../src/next/explorer/tile-format";
import { encodeAggregate } from "./explorer-fixtures";

export const view = { width: 400, height: 300 };
const pitches = [89.9, 60, 30, 15, 5, -5];

export function heightSweep(draw: (frame: Frame, camera: Camera) => Uint8Array | Uint8ClampedArray) {
	const frame = createFrame();
	const manifest = parseManifest({ ...golden.manifest, y: { min: -1500, max: 1500 } }, 2);
	const profiles = ["layers", "center"].map(name => {
		const fixture = golden.tiles.find(tile => tile.file === `aggregate-${name}-v2.bin`)!;
		return decodeTile(encodeAggregate(fixture, fixture.child_mask, fixture.cells!.map(cell => ({
			...cell, meanY: cell.mean_y, stdY: cell.std_y,
		}))), fixture, 2) as AggregateTile;
	});
	const reference: Uint8Array[] = [];
	const results = [];
	for (const pitch of [...pitches, ...pitches.toReversed()]) {
		const camera: Camera = { mode: "3d", pitch, yaw: 0, distance: 12000, target: { x: -64512, y: 0, z: -31744 } };
		const reverse = results.length >= pitches.length;
		const middle = profiles.map((tile, i) => {
			const selection = selectTiles(manifest, camera, view, key => key === tile.key ? tile : undefined);
			buildFrame(frame, frameSources(manifest, selection.draws), { layer: "realistic", threshold: null, yRange: manifest.y });
			const total = frame.c0.subarray(0, frame.count).reduce((a, b) => a + b, 0);
			if (total !== 8 || frame.cells !== 2 + i) throw new Error("Profile lost weight or structure");
			// Eight systems across 2,048 ly are below the 8-bit display floor.
			// After checking actual weights, expose both images identically.
			for (let j = 0; j < frame.count; j++) frame.c0[j] *= 10_000;
			const pixels = draw(frame, camera);
			const strip = new Uint8Array(280);
			for (let y = 0; y < strip.length; y++) strip[y] = pixels[4 * ((10 + y) * view.width + 200)];
			if (reverse) {
				const first = reference[(2 * pitches.length - 1 - results.length) * 2 + i];
				if (strip.some((value, j) => value !== first[j])) throw new Error("Unstable reverse sweep");
			} else reference.push(strip);
			if (Math.max(...strip) <= 7) throw new Error(`Invisible profile at ${pitch}°`);
			return Math.max(...strip.slice(138, 142));
		});
		if (Math.abs(pitch) <= 15 && middle[0] >= middle[1]) throw new Error(`No midplane gap at ${pitch}°: ${middle}`);
		if (pitch === 89.9 && Math.abs(middle[0] - middle[1]) > 2) throw new Error("Face-on profiles disagree");
		results.push({ pitch, middle });
	}
	return results;
}
