// Separate from the timed profiler. Run this bundle in an Explorer tab on
// a local, unauthenticated tile service. Reads only the public tile feed.
// Serialize arrivals so each change has exactly one known input.
import { projection, projectTo, type Camera } from "../src/next/explorer/camera";
import { createGalaxyGL } from "../src/next/explorer/webgl";
import { landingSweep } from "../src/next/explorer/track";
import { diskBudgets, drawSignature, movingBudgets, selectTiles } from "../src/next/explorer/select";
import { buildFrame, createFrame, frameSources } from "../src/next/explorer/splat";
import { layerFromAggregate } from "../src/next/explorer/layers";
import { decodeTile, parseExplorerFeed, parseTileKey, tileBounds, tilePath, type Tile } from "../src/next/explorer/tile-format";

const viewport = { width: 1280, height: 661 };
const endpoint = "/v1/dashboard/galaxy/explorer?formats=1,2,3";

async function get(path: string) {
	const response = await fetch(path, { credentials: "omit", redirect: "error" });
	if (!response.ok) throw new Error(`Tile feed returned ${response.status}`);
	return response;
}

function difference(a: Uint8Array, b: Uint8Array) {
	let changed = 0, sum = 0, luma = 0;
	for (let i = 0; i < a.length; i += 4) {
		const delta = Math.max(Math.abs(a[i] - b[i]), Math.abs(a[i + 1] - b[i + 1]), Math.abs(a[i + 2] - b[i + 2]));
		if (delta >= 8) changed++;
		sum += delta;
		luma += 0.2126 * (b[i] - a[i]) + 0.7152 * (b[i + 1] - a[i + 1]) + 0.0722 * (b[i + 2] - a[i + 2]);
	}
	return { percent: 400 * changed / a.length, mean: 4 * sum / a.length, lumaDelta: 4 * luma / a.length };
}

async function measure(stop: number | Camera) {
	const camera = typeof stop === "number" ? landingSweep[stop].camera : stop;
	const feed = parseExplorerFeed(await (await get(endpoint)).json());
	if (feed.status !== "available") throw new Error("No tiles");
	const { manifest, generation } = feed;
	const tiles = new Map<string, Tile>();
	const fetched = new Map<string, Tile>();
	const select = (motion: boolean) => selectTiles(manifest, camera, viewport, key => tiles.get(key), motion ? movingBudgets(camera.distance, feed.format >= 2) : diskBudgets);
	const load = async (key: string) => {
		const cached = fetched.get(key);
		if (cached) {
			tiles.set(key, cached);
			return;
		}
		if (fetched.size >= 800) throw new Error("Diagnostic tile limit reached");
		const id = parseTileKey(key);
		const tile = decodeTile(await (await get(tilePath(generation, id))).arrayBuffer(), id, feed.format);
		fetched.set(key, tile);
		tiles.set(key, tile);
	};
	// Start with a complete moving selection at this exact pose. No
	// cross-stop cache carryover, unrelated network traffic or label changes.
	for (;;) {
		const keys = select(true).requests.slice(0, 4);
		if (!keys.length) break;
		await Promise.all(keys.map(load));
	}
	const root = tiles.get("0/0/0")!;
	const dust = root.kind === "aggregate" ? layerFromAggregate(manifest, root) : undefined;
	const canvas = document.createElement("canvas");
	const gpu = createGalaxyGL(canvas);
	if (!gpu) throw new Error("WebGL2 required");
	const gl = canvas.getContext("webgl2")!;
	const frame = createFrame();
	const render = (selection: ReturnType<typeof select>, motion: boolean) => {
		buildFrame(frame, frameSources(manifest, selection.draws), { layer: "realistic", threshold: null, yRange: manifest.y });
		if (!gpu.draw(frame, camera, viewport, 1, dust, motion)) throw new Error("Draw failed");
		const rgba = new Uint8Array(viewport.width * viewport.height * 4);
		gl.readPixels(0, 0, viewport.width, viewport.height, gl.RGBA, gl.UNSIGNED_BYTE, rgba);
		if (gl.getError() !== gl.NO_ERROR) throw new Error("Pixel read failed");
		return rgba;
	};
	// Experimental priority only. Estimate the projected area of the
	// parent's visible cells in each requested quadrant, once per pose.
	const p = projection(camera, viewport);
	const scores = new Map<string, number>();
	function score(key: string) {
		const cached = scores.get(key);
		if (cached !== undefined) return cached;
		const { level, x, z } = parseTileKey(key);
		const parent = tiles.get(`${level - 1}/${x >> 1}/${z >> 1}`);
		if (parent?.kind !== "aggregate") throw new Error("Missing parent");
		const { minX, minZ, edge } = tileBounds(manifest, parent);
		const cell = edge / 64, screen = [0, 0, 0];
		let area = 0;
		for (let i = 0; i < parent.count; i++) {
			const col = parent.cells[i] & 63, row = parent.cells[i] >> 6;
			if (col >> 5 !== (x & 1) || row >> 5 !== (z & 1)) continue;
			if (!projectTo(p, minX + (col + 0.5) * cell, parent.meanY[i], minZ + (row + 0.5) * cell, screen)) continue;
			if (screen[0] < 0 || screen[0] >= p.width || screen[1] < 0 || screen[1] >= p.height) continue;
			area += Math.min(128, cell * p.focal / screen[2]) ** 2;
		}
		scores.set(key, area);
		return area;
	}
	const baseline = new Map(tiles);
	const moving = select(true);
	async function trace(area: boolean) {
		tiles.clear();
		for (const [key, tile] of baseline) tiles.set(key, tile);
		const steps = [];
		let key = "detail";
		for (;;) {
			const selection = select(false);
			steps.push({ key, selection });
			const queue = selection.requests;
			if (!queue.length) return steps;
			key = area ? queue.reduce((a, b) => score(b) > score(a) ? b : a) : queue[0];
			await load(key);
		}
	}
	try {
		const current = await trace(false);
		const proposed = await trace(true);
		const final = render(current.at(-1)!.selection, false);
		const compare = (steps: typeof current) => {
			let pixels = render(moving, true), previous = "";
			return steps.map(({ key, selection }) => {
				const signature = drawSignature(selection.draws) + "/" + selection.draws.map(d => d.detail).join(",");
				const next = previous === signature ? pixels : render(selection, false);
				const row = { key, pending: selection.requests.length, ...difference(pixels, next), remaining: difference(next, final).mean };
				pixels = next;
				previous = signature;
				return row;
			});
		};
		return { stop, generation, rows: compare(current), byArea: compare(proposed) };
	} finally {
		gpu.dispose();
	}
}

Object.assign(window, { measureTileImpact: measure });
