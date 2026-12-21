// Offline frame intervals on a warm cache. One pose per animation frame.
// No network, readback, React or overlay work in the timed loop.
import { layerFromAggregate } from "../src/next/explorer/layers";
import { drawSignature, motionBudgets, selectTiles } from "../src/next/explorer/select";
import { buildFrame, createFrame, createSplatState, frameSources, renderFrame } from "../src/next/explorer/splat";
import { TileCache } from "../src/next/explorer/tile-cache";
import { cameraOn, sweep } from "../src/next/explorer/track";
import { createGalaxyGL } from "../src/next/explorer/webgl";
import { buildPyramid, syntheticGalaxy } from "./explorer-fixtures";

async function compare() {
	const canvas = document.createElement("canvas");
	const gpu = createGalaxyGL(canvas);
	if (!gpu) throw new Error("WebGL2 floating-point rendering unavailable");
	const gl = canvas.getContext("webgl2")!;
	document.body.append(canvas);
	const view = { width: 800, height: 450 };
	const systems = syntheticGalaxy(100_000);
	const poses = Array.from({ length: 71 }, (_, i) => cameraOn(sweep, i * 200));
	for (const format of [1, 2] as const) {
		const { bytes, manifest } = buildPyramid(systems, { format });
		const cache = new TileCache(String(format), format, async path => bytes.get(path.split("/").slice(-3).join("/"))!.slice(0));
		for (const key of bytes.keys()) await cache.load(key);
		if (cache.size !== bytes.size || cache.retainedBytes > cache.byteLimit) throw new Error("Warm pyramid exceeds cache");
		const root = cache.lookup("0/0/0");
		if (!root || root === "absent" || root.kind !== "aggregate") throw new Error("Missing root");
		const dust = layerFromAggregate(manifest, root);
		for (const renderer of ["CPU", "WebGL2"]) {
			const frame = createFrame(), state = createSplatState();
			const times: number[] = [];
			let last = 0;
			let previous = "", peak = 0, cloud = 0;
			// Discard one complete pass and the interval back to the start.
			for (const camera of [...poses, poses[0], ...poses]) {
				await new Promise(requestAnimationFrame);
				const start = performance.now();
				const selection = selectTiles(manifest, camera, view, cache.lookup, motionBudgets);
				if (selection.requests.length) throw new Error("Expected warm selection");
				const sources = frameSources(manifest, selection.draws);
				const signature = drawSignature(selection.draws);
				if (signature !== previous) buildFrame(frame, sources, { layer: "realistic", threshold: null, yRange: manifest.y });
				else frame.sources = sources;
				if (renderer === "CPU") renderFrame(state, frame, camera, view);
				else if (!gpu.draw(frame, camera, view, 1, dust, true)) throw new Error("Draw failed");
				if (previous) times.push(start - last);
				last = start;
				previous = signature;
				peak = Math.max(peak, frame.count);
				cloud = Math.max(cloud, frame.count + (frame.measured ? 0 : 2 * frame.cells));
			}
			if (gl.getError() !== gl.NO_ERROR) throw new Error("Draw failed");
			times.splice(0, poses.length);
			times.sort((a, b) => a - b);
			document.body.append(JSON.stringify({ renderer, format, bytes: cache.retainedBytes, peak,
				cloudInstances: renderer === "WebGL2" ? cloud : undefined, median: times[35], p95: times[67] }));
		}
		cache.dispose();
	}
	gpu.dispose();
	document.body.append(" PASS");
}
void compare().catch(error => document.body.append(String(error)));
