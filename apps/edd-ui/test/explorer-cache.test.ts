import { expect, test } from "bun:test";
import { homeCamera, projection, project, type Camera } from "../src/next/explorer/camera";
import { layerFromGrid } from "../src/next/explorer/layers";
import { scaleBar } from "../src/next/explorer/overlay";
import { manifestSteps, snapshotChoice, snapshotSteps, staleCells, stepFor, viewBox } from "../src/next/explorer/region";
import { TileCache, tileRetryMs } from "../src/next/explorer/tile-cache";
import type { CoverageFeed, DensityGrid } from "../src/next/feeds";
import { buildPyramid, encodeLeaf } from "./explorer-fixtures";

function deferredFetch() {
	const calls: { path: string; signal: AbortSignal; resolve: (value: ArrayBuffer | "absent") => void; reject: (error: unknown) => void }[] = [];
	const fetchTile = (path: string, signal: AbortSignal) => new Promise<ArrayBuffer | "absent">((resolve, reject) => {
		calls.push({ path, signal, resolve, reject });
		signal.addEventListener("abort", () => reject(new DOMException("aborted", "AbortError")));
	});
	return { calls, fetchTile };
}

// Only the root may be an empty leaf, so each stand-in holds one system.
const leaf = (level: number, x: number, z: number) => encodeLeaf({ level, x, z }, [{ address: 1n, x: 0, y: 0, z: 0, seenDay: 0, flags: 0 }]);
const keys = (count: number) => Array.from({ length: count }, (_, i) => `5/${i}/0`);
const settle = () => new Promise(resolve => setTimeout(resolve, 0));

test("the tile cache keeps four requests outstanding, nearest first, and aborts tiles that leave the selection", async () => {
	const { calls, fetchTile } = deferredFetch();
	let changes = 0;
	const cache = new TileCache("9", 1, fetchTile, () => changes++);
	cache.want(keys(10));
	expect(calls.map(call => call.path)).toEqual(keys(4).map(key => `/v1/dashboard/galaxy/explorer/tiles/9/${key}`));
	calls[0].resolve(leaf(5, 0, 0));
	await settle();
	expect(cache.lookup("5/0/0")).toMatchObject({ kind: "leaf", level: 5, x: 0 });
	expect(changes).toBe(1);
	expect(calls).toHaveLength(5);
	expect(calls[4].path.endsWith("/5/4/0")).toBe(true);
	// Tiles 1–4 leave the selection; the new ones start in their place.
	cache.want(["5/0/0", "5/8/0", "5/9/0"]);
	expect(calls.slice(1, 5).every(call => call.signal.aborted)).toBe(true);
	expect(calls.slice(5).map(call => call.path.split("/").slice(-3).join("/"))).toEqual(["5/8/0", "5/9/0"]);
	expect(cache.inFlight()).toEqual(["5/8/0", "5/9/0"]);
	await settle();
	expect(changes).toBe(1);
	cache.dispose();
});

test("motion discards the old queue, finishes started reads and uses the latest priorities on settle", async () => {
	const { calls, fetchTile } = deferredFetch();
	const cache = new TileCache("9", 1, fetchTile);
	cache.want(keys(10));
	cache.want(keys(10).reverse(), true);
	expect(cache.pending).toBe(4);
	for (let i = 0; i < 4; i++) calls[i].resolve(leaf(5, i, 0));
	await settle();
	expect(calls).toHaveLength(4);
	cache.want(keys(10).reverse(), true);
	expect(cache.inFlight()).toEqual(["5/9/0", "5/8/0"]);
	cache.want(keys(7), true);
	expect(calls.some(call => call.signal.aborted)).toBe(false);
	calls[4].resolve(leaf(5, 9, 0));
	await settle();
	expect(cache.pending).toBe(1);
	cache.want(keys(10));
	expect(cache.inFlight()).toEqual(["5/8/0", "5/4/0", "5/5/0", "5/6/0"]);
	expect(cache.pending).toBe(5);
	expect(cache.lookup("5/9/0")).toBeDefined();
	cache.dispose();
});

test("the byte limit counts shared tile buffers once and releases an oversized view when it moves on", async () => {
	const bytes = leaf(5, 0, 0).byteLength;
	const cache = new TileCache("9", 1, async path => leaf(5, Number(path.split("/").at(-2)), 0), undefined, 10, 4, Date.now, 2 * bytes);
	cache.want(keys(3));
	await settle();
	expect(cache.retainedBytes).toBe(3 * bytes);
	for (const key of keys(3)) expect(cache.lookup(key)).toBeDefined();
	cache.want([]);
	expect(cache.size).toBe(3);
	cache.lookup("5/0/0");
	cache.want([]);
	expect(cache.retainedBytes).toBe(2 * bytes);
	expect(cache.lookup("5/1/0")).toBeUndefined();
	expect(cache.lookup("5/0/0")).toBeDefined();
	await cache.load("5/3/0");
	expect(cache.retainedBytes).toBe(2 * bytes);
	expect(cache.lookup("5/2/0")).toBeUndefined();
});

test("a pinned load survives selection changes and a 404 is cached as absent", async () => {
	const { calls, fetchTile } = deferredFetch();
	const cache = new TileCache("9", 1, fetchTile);
	cache.want(["1/0/0"]);
	const loaded = cache.load("1/0/0");
	const other = cache.load("1/1/0");
	cache.want([]);
	expect(calls.every(call => !call.signal.aborted)).toBe(true);
	calls[0].resolve(leaf(1, 0, 0));
	calls[1].resolve("absent");
	expect((await loaded) !== "absent" && (await loaded as { key: string }).key).toBe("1/0/0");
	expect(await other).toBe("absent");
	expect(cache.lookup("1/1/0")).toBe("absent");
	expect(await cache.load("1/1/0")).toBe("absent");
	expect(calls).toHaveLength(2);
});

test("the cache evicts the least recently used tile and retries failures after a delay", async () => {
	let now = 1000;
	const { calls, fetchTile } = deferredFetch();
	const cache = new TileCache("9", 1, fetchTile, undefined, 2, 4, () => now);
	for (const key of ["2/0/0", "2/1/0"]) {
		const promise = cache.load(key);
		calls.at(-1)!.resolve(leaf(2, Number(key.split("/")[1]), 0));
		await promise;
	}
	cache.lookup("2/0/0");
	const third = cache.load("2/2/0");
	calls.at(-1)!.resolve(leaf(2, 2, 0));
	await third;
	expect(cache.size).toBe(2);
	expect(cache.lookup("2/1/0")).toBeUndefined();
	expect(cache.lookup("2/0/0")).toBeDefined();
	cache.want(["3/0/0"]);
	calls.at(-1)!.reject(new Error("503"));
	await settle();
	expect(cache.failures).toBe(1);
	expect([cache.trouble(["3/0/0"]), cache.trouble(["2/0/0"])]).toEqual(["retrying", undefined]);
	const before = calls.length;
	cache.want(["3/0/0"]);
	expect(calls).toHaveLength(before);
	now += tileRetryMs + 1;
	cache.want(["3/0/0"]);
	expect(calls).toHaveLength(before + 1);
	// A tile whose header names another tile is malformed and not retried.
	calls.at(-1)!.resolve(leaf(3, 1, 0));
	await settle();
	now += 10 * tileRetryMs;
	cache.want(["3/0/0"]);
	expect(calls).toHaveLength(before + 1);
	expect(cache.failures).toBe(2);
	expect(cache.trouble(["3/0/0"])).toBe("failed");
});

test("the cache keeps every tile the latest selection read, even beyond its capacity", async () => {
	const { calls, fetchTile } = deferredFetch();
	const cache = new TileCache("9", 1, fetchTile, undefined, 2);
	const fill = async (wanted: string[]) => {
		const from = calls.length;
		cache.want(wanted);
		for (const call of calls.slice(from)) {
			const [x] = call.path.split("/").slice(-2);
			call.resolve(leaf(5, Number(x), 0));
		}
		await settle();
	};
	await fill(keys(2));
	// A walk that reads both tiles and asks for two more: neither read tile may go, or the next walk would ask for it again.
	for (const key of keys(2)) cache.lookup(key);
	await fill(keys(4).slice(2));
	expect(keys(4).map(key => cache.lookup(key) !== undefined)).toEqual([true, true, true, true]);
	expect(cache.size).toBe(4);
	cache.want([]);
	// The view moves on: the next walk reads only the last tile, and a new arrival evicts down to the capacity.
	cache.lookup("5/3/0");
	await fill(["5/4/0"]);
	expect(cache.size).toBe(2);
	expect(cache.lookup("5/3/0")).toBeDefined();
	expect(cache.lookup("5/4/0")).toBeDefined();
	// A search's tiles never hold the cache above its capacity.
	cache.want([]);
	for (const x of [6, 7, 8]) {
		const loaded = cache.load(`5/${x}/0`);
		calls.at(-1)!.resolve(leaf(5, x, 0));
		await loaded;
	}
	expect(cache.size).toBe(2);
	cache.dispose();
});

const grid: DensityGrid = {
	width: 4, height: 4, cell_ly: 1000, origin_x: -2000, origin_z: -2000,
	cells: [[0, 0, 10, 1, [1, 1, 1, 1, 1, 2, 3, 0]], [2, 3, 50, 5, [0, 0, 0, 0, 10, 20, 20, 0]], [3, 1, 5, 0, [5, 0, 0, 0, 0, 0, 0, 0]]],
};

test("snapshot steps keep the month-sized edges and the URL value snaps to the nearest older step", () => {
	const layer = layerFromGrid(grid, { schema: 2, age_reference: "2026-12-13T00:00:00Z" });
	const steps = snapshotSteps(layer);
	expect(steps.map(step => [step.months, step.label])).toEqual([[1, "30 days"], [3, "90 days"], [12, "1 year"], [36, "3 years"]]);
	expect(stepFor(steps, 12)?.label).toBe("1 year");
	expect(stepFor(steps, 7)?.months).toBe(12);
	expect(stepFor(steps, 60)?.months).toBe(36);
	expect(stepFor(steps, null)).toBeUndefined();
	expect(snapshotSteps(layerFromGrid(grid, { schema: 1 }))).toEqual([]);
	const manifest = buildPyramid([]).manifest;
	expect(manifestSteps(manifest).map(step => step.months)).toEqual([1, 2, 3, 4, 6, 9, 12, 18, 24, 36, 60]);
	expect(manifestSteps(manifest)[6].threshold.older).toEqual([7, 8, 9, 10, 11]);
	// A snapshot stored with the tiles has the tiles' steps.
	const stored = layerFromGrid({ ...grid, cells: [[0, 0, 13, 0, Array(13).fill(1)]] },
		{ schema: 3, age_reference: "2026-12-13T00:00:00Z", age_months: [...manifest.ageMonths], age_edges: [...manifest.ageEdges] });
	expect(manifestSteps(manifest)).toMatchObject(snapshotSteps(stored));
	expect(staleCells(stored, snapshotSteps(stored)[6].threshold, undefined, { x: 0, y: 0, z: 0 }).stale).toBe(5);
});

test("the fallback prefers the store snapshot's galaxy grid", () => {
	const snapshot = (map: DensityGrid, galaxy: boolean) => ({
		observed_at: "2026-12-13T00:00:00Z", complete: true,
		data: { schema: 2, age_reference: "2026-12-13T00:00:00Z", ...galaxy ? { galaxy_grid: map } : { detail_grid: map } },
	});
	const feed: CoverageFeed = { status: "available", snapshots: { import: snapshot(grid, true), store: snapshot(structuredClone(grid), false) } };
	expect(snapshotChoice(feed)).toMatchObject({ kind: "import", grid: "galaxy" });
	feed.snapshots!.store = snapshot(structuredClone(grid), true);
	const choice = snapshotChoice(feed)!;
	expect(choice).toMatchObject({ kind: "store", grid: "galaxy" });
	expect(snapshotChoice(feed)!.layer).toBe(choice.layer);
	expect(snapshotChoice({ status: "available" })).toBeUndefined();
});

test("stale cells are filtered by region and ordered by stale count, then distance", () => {
	const layer = layerFromGrid(grid, { schema: 2, age_reference: "2026-12-13T00:00:00Z" });
	const year = snapshotSteps(layer)[2].threshold;
	const all = staleCells(layer, year, undefined, { x: 0, y: 0, z: 0 });
	expect(all.cells.map(cell => [cell.minX, cell.minZ, cell.stale, cell.systems])).toEqual([[0, 1000, 40, 50], [-2000, -2000, 5, 10]]);
	expect([all.matched, all.stale, all.systems]).toEqual([2, 45, 65]);
	const boxed = staleCells(layer, year, { minX: -1500, maxX: -1200, minZ: -1500, maxZ: -1200 }, { x: 0, y: 0, z: 0 });
	expect(boxed.cells.map(cell => cell.stale)).toEqual([5]);
	expect(boxed.systems).toBe(10);
	expect(staleCells(layer, year, undefined, { x: 0, y: 0, z: 0 }, 1).cells).toHaveLength(1);
});

test("the view box matches the 2D view and stays bounded in a shallow 3D view", () => {
	const viewport = { width: 800, height: 600 };
	const flat: Camera = { mode: "2d", target: { x: 100, y: 0, z: 200 }, distance: 1000, yaw: 0, pitch: 45 };
	const box = viewBox(flat, viewport);
	const p = projection(flat, viewport);
	expect(project(p, { x: box.minX, y: 0, z: box.maxZ })!.x).toBeCloseTo(0);
	expect(project(p, { x: box.minX, y: 0, z: box.maxZ })!.y).toBeCloseTo(0);
	expect(project(p, { x: box.maxX, y: 0, z: box.minZ })!.x).toBeCloseTo(800);
	const shallow = viewBox({ ...flat, mode: "3d", pitch: 6 }, viewport);
	expect(shallow.maxZ - shallow.minZ).toBeLessThanOrEqual(8000);
	expect(shallow.maxX - shallow.minX).toBeLessThanOrEqual(8000);
	const home = homeCamera({ root: { x0: -45000, z0: -20000, edgeLy: 90000 } }, viewport);
	expect(viewBox(home, viewport).maxZ - viewBox(home, viewport).minZ).toBeCloseTo(90000, -1);
});

test("the scale bar picks a round length within its width", () => {
	expect(scaleBar(0.1)).toEqual({ ly: 1000, px: 100 });
	expect(scaleBar(2)).toEqual({ ly: 50, px: 100 });
	expect(scaleBar(0)).toBeUndefined();
});

test("a busy server pauses the queue and only current tiles schedule a retry", async () => {
	let now = 1000;
	const { calls, fetchTile } = deferredFetch();
	const cache = new TileCache("9", 1, fetchTile, undefined, 10, 1, () => now);
	const [a, b] = keys(2);
	cache.want([a, b]);
	calls[0].reject(Object.assign(new Error("busy"), { status: 503 }));
	await settle();
	expect(calls).toHaveLength(1);
	expect(cache.retryDelay([])).toBeUndefined();
	expect(cache.retryDelay([b])).toBe(1000);
	cache.want([b], true);
	cache.want([a, b]);
	expect(calls).toHaveLength(1);
	now += 1000;
	cache.want([a, b]);
	expect(cache.inFlight()).toEqual([b]);
	expect(cache.retryDelay([b])).toBeUndefined();
	expect(cache.retryDelay([a, b])).toBe(tileRetryMs - 1000);
	now += tileRetryMs;
	calls[1].resolve(leaf(5, 1, 0));
	await settle();
	cache.want([a]);
	expect(cache.inFlight()).toEqual([a]);
	expect(cache.retryDelay([a])).toBeUndefined();
	calls[2].resolve(leaf(5, 1, 0));
	await settle();
	cache.want([a]);
	expect(cache.retryDelay([a])).toBeUndefined();
	expect(calls).toHaveLength(3);
	cache.dispose();
});
