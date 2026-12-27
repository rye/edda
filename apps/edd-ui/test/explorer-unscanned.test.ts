import { describe, expect, test } from "bun:test";
import type { Camera } from "../src/next/explorer/camera";
import { layerFromAggregate, unscannedCounts } from "../src/next/explorer/layers";
import { hazeBudgets, selectTiles } from "../src/next/explorer/select";
import { buildFrame, createFrame, createSplatState, frameSources, renderFrame, type FrameStyle } from "../src/next/explorer/splat";
import { searchTiles } from "../src/next/explorer/stale";
import { unknownDay } from "../src/next/explorer/tile-format";
import { areaOf, knowsScans, listed, mostLookedUp, nearestUnscanned, placeOf, readNow, spanOf, unscannedFinder, withoutScan } from "../src/next/explorer/unscanned";
import { SearchFailure, type SearchRequest } from "../src/next/search-api";
import { buildPyramid, routeRow, syntheticGalaxy, withUnscanned, type Pyramid, type SyntheticSystem } from "./explorer-fixtures";

const systems = withUnscanned(syntheticGalaxy(40_000));
const pyramid = buildPyramid(systems, { format: 3, leafCap: 256 }), old = buildPyramid(systems, { format: 2, leafCap: 256 });
const centers = [{ x: 0, y: 0, z: 0 }, { x: 3000, y: 200, z: 9000 }, { x: -9530, y: -910, z: 19_808 }];
const away = (center: typeof centers[0]) => ({ x, y, z }: SyntheticSystem) => Math.hypot(x - center.x, y - center.y, z - center.z);
const nearest = ({ placed }: Pyramid, center: typeof centers[0], matches: (system: SyntheticSystem) => boolean) =>
	placed.filter(matches).sort((a, b) => away(center)(a) - away(center)(b)).map(({ address }) => String(address));
const search = ({ manifest, loadTile }: Pyramid, center: typeof centers[0]) => ({ center, manifest, loadTile });
/** A catalog in which these have a scan by now. */
const catalog = (scanned: readonly string[] = [], asked: SearchRequest[] = []) => async (request: SearchRequest) => {
	asked.push(request);
	return { systems: (request.body!.systems as string[]).map((address, i) => i === 1 ? null : { ...routeRow(address), body_count: scanned.includes(address) ? 5 : null, updated_at: i % 2 ? "2026-11-02T12:00:00Z" : null }) };
};
/** The same without anything special. */
const scannedNow = (scanned: readonly string[], asked: string[][] = []) => async ({ body }: SearchRequest) => {
	asked.push(body!.systems as string[]);
	return { systems: asked.at(-1)!.map(address => ({ ...routeRow(address), body_count: scanned.includes(address) ? 5 : null })) };
};
const unscanned = ({ flags }: SyntheticSystem) => (flags & 4) !== 0;
const addresses = (stars: readonly { address: string }[]) => stars.map(({ address }) => address);

describe("the nearest systems without a scan", () => {
	test("are the ones that a look at every system finds", async () => {
		for (const center of centers) {
			const { rows, complete } = await searchTiles({ ...search(pyramid, center), limit: 30, tileBudget: 1000 }, unscannedFinder);
			expect(complete).toBe(true);
			expect(rows.map(({ address }) => address)).toEqual(nearest(pyramid, center, ({ flags }) => (flags & 4) !== 0).slice(0, 30));
		}
		expect(knowsScans(pyramid.manifest)).toBe(true);
	});

	test("are only those from plotted routes on a map from before the count", async () => {
		const { rows } = await searchTiles({ ...search(old, centers[1]), limit: 30, tileBudget: 1000 }, unscannedFinder);
		expect(rows.map(({ address }) => address)).toEqual(nearest(old, centers[1], ({ seenDay, flags }) => seenDay === unknownDay && !(flags & 2)).slice(0, 30));
		expect(knowsScans(old.manifest)).toBe(false);
		for (const tile of old.tiles.values()) if (tile.kind === "leaf") for (let i = 0; i < tile.count; i++) expect(withoutScan(tile, i)).toBe(tile.seenDays[i] === unknownDay && !(tile.systemFlags[i] & 2));
	});

	test("leave out what has a scan by now, after one read of the catalog", async () => {
		const expected = nearest(pyramid, centers[1], ({ flags }) => (flags & 4) !== 0), asked: SearchRequest[] = [];
		const { stars, unread, onlyWithinLy } = await nearestUnscanned(search(pyramid, centers[1]), catalog(expected.slice(2, 4), asked));
		expect(asked).toHaveLength(1);
		expect([unread, onlyWithinLy, stars.length]).toEqual([false, undefined, listed]);
		expect(stars.map(({ address }) => address)).toEqual([...expected.slice(0, 2), ...expected.slice(4, listed + 2)]);
		expect(stars[0]).toMatchObject({ name: `Synthuea ${expected[0]}`, star: "K", routeOnly: true, finds: { noTotal: true } });
		// One that the catalog no longer has keeps what the map says about it.
		expect(stars[1].name).toBeUndefined();
		const { seenDay } = pyramid.placed.find(({ address }) => String(address) === expected[1])!;
		expect([stars[1].undated, stars[1].routeOnly]).toEqual([seenDay === unknownDay, undefined]);
	});

	test("stay a list of places when the catalog cannot be read, but not after a refused sign-in", async () => {
		const down = await nearestUnscanned(search(pyramid, centers[1]), () => Promise.reject(new SearchFailure("unavailable")));
		expect([down.unread, down.stars.length, down.stars[0].name]).toEqual([true, listed, undefined]);
		expect(nearestUnscanned(search(pyramid, centers[0]), () => Promise.reject(new SearchFailure("unauthorized")))).rejects.toThrow();
		expect(await readNow(["1"], async () => ({ error: "odd" }))).toBeUndefined();
	});

	test("say where a short search ended, and a longer one finds more", async () => {
		const expected = nearest(pyramid, centers[0], ({ flags }) => (flags & 4) !== 0);
		const short = await nearestUnscanned(search(pyramid, centers[0]), catalog());
		expect(short.stars.length).toBeLessThan(listed);
		const { x, y, z } = pyramid.placed.find(({ address }) => String(address) === expected[short.stars.length])!;
		expect(short.onlyWithinLy!).toBeLessThanOrEqual(Math.hypot(x, y, z));
		const long = await nearestUnscanned({ ...search(pyramid, centers[0]), effort: 20 }, catalog());
		expect([long.onlyWithinLy, long.stars.map(({ address }) => address)]).toEqual([undefined, expected.slice(0, listed)]);
	});

	test("go on past those that have a scan by now, and are none only if the map has no more", async () => {
		const expected = nearest(pyramid, centers[1], unscanned), asked: string[][] = [];
		const some = await nearestUnscanned(search(pyramid, centers[1]), scannedNow(expected.slice(0, 30), asked));
		expect(addresses(some.stars)).toEqual(expected.slice(30, 30 + listed));
		expect([some.onlyWithinLy, asked.map(({ length }) => length)]).toEqual([undefined, [25, 100]]);
		expect(new Set(asked.flat()).size).toBe(125);
		// One search ends somewhere, says where, and a longer one goes on from there.
		const most = expected.slice(0, mostLookedUp + 5), catalogNow = scannedNow(most);
		const none = await nearestUnscanned(search(pyramid, centers[1]), catalogNow);
		expect(none.stars).toHaveLength(0);
		const last = pyramid.placed.find(({ address }) => String(address) === expected[mostLookedUp - 1])!;
		expect(none.onlyWithinLy).toBeCloseTo(away(centers[1])(last), 3);
		const more = await nearestUnscanned({ ...search(pyramid, centers[1]), effort: 2 }, catalogNow);
		expect(addresses(more.stars)).toEqual(expected.slice(most.length, most.length + listed));
		// A small map where all have a scan by now has no more.
		const small = buildPyramid(systems.filter(unscanned).slice(0, 40), { format: 3, leafCap: 256 });
		const gone = await nearestUnscanned(search(small, centers[0]), scannedNow(small.placed.map(({ address }) => String(address))));
		expect(gone).toEqual({ stars: [], onlyWithinLy: undefined, gap: false, unread: false });
	});

	test("say that a part of the map is missing, if that matters for the list", async () => {
		const { manifest, loadTile } = pyramid, visited: string[] = [];
		const whole = await nearestUnscanned({ center: centers[1], manifest, loadTile: key => { visited.push(key); return loadTile(key); } }, catalog());
		expect(whole.gap).toBe(false);
		const without = (missing: string) => nearestUnscanned({ center: centers[1], manifest, loadTile: async key => key === missing ? "absent" : loadTile(key) }, catalog());
		expect(await without("0/0/0")).toMatchObject({ stars: [], gap: true });
		expect((await without(visited.find(key => pyramid.tiles.get(key)!.kind === "leaf")!)).gap).toBe(true);
	});

	test("leave out a later scan without a total, and populated systems", async () => {
		const row = routeRow("1");
		const answers: [Record<string, unknown>, boolean, boolean][] = [
			[{}, true, true],
			[{ known_bodies: 1, bodies: [{ kind: "star" }] }, false, false],
			[{ known_bodies: 1, bodies: [{ kind: "planet" }] }, false, false],
			// A barycenter, and a body of which only signals are known.
			[{ known_bodies: 2, bodies: [{ kind: "barycenter" }, { body_id: 4 }] }, true, false],
			[{ body_count: 0 }, false, false],
			[{ population: 20_000 }, false, false],
			[{ population: 0 }, true, false],
			// Undated, but a carrier or somebody's report names it too.
			[{ known_stations: 1 }, true, false],
			[{ power_at: "2026-11-02T12:00:00Z" }, true, false],
			[{ updated_at: "2026-11-02T12:00:00Z" }, true, false],
		];
		for (const [facts, stays, routeOnly] of answers) {
			const asked: SearchRequest[] = [];
			const now = (await readNow(["1"], async request => { asked.push(request); return { systems: [{ ...row, ...facts }] }; }))!.get("1")!;
			expect([facts, now.unscanned, now.lead.routeOnly]).toEqual([facts, stays, routeOnly]);
			expect(asked[0].body).toMatchObject({ systems: ["1"], bodies: true, stations: true });
		}
	});

	test("end at the reach of the search", async () => {
		const all = nearest(pyramid, centers[1], ({ flags }) => (flags & 4) !== 0), reachLy = 400;
		const inside = pyramid.placed.filter(system => (system.flags & 4) !== 0 && away(centers[1])(system) <= reachLy).length;
		const { rows, complete } = await searchTiles({ ...search(pyramid, centers[1]), limit: 100_000, tileBudget: 1000, reachLy }, unscannedFinder);
		expect([complete, rows.map(({ address }) => address)]).toEqual([true, all.slice(0, inside)]);
		const none = await searchTiles({ ...search(pyramid, { x: 0, y: 0, z: 0 }), limit: 5, reachLy: 0 }, unscannedFinder);
		expect(none.rows).toHaveLength(0);
	});
});

test("a list begins at the spot, else at the commander, else in the middle of the view", () => {
	const view = centers[0], commander = centers[1], spot = centers[2];
	expect([placeOf({ view }), placeOf({ view, commander }), placeOf({ view, commander, spot }, "spot"), placeOf({ view, commander }, "spot"), placeOf({ view, commander }, "view")])
		.toEqual(["view", "commander", "spot", "commander", "view"]);
});

test("the area of a trip holds all of its stars", () => {
	const at = (x: number, y: number, z: number) => ({ address: "1", position: { x, y, z } }) as Parameters<typeof areaOf>[0][0];
	const stars = [at(5, -3, 100), at(-20, 8, 60)];
	expect(areaOf(stars)).toMatchObject({ low: [-30, -13, 50], high: [15, 18, 110], clipped: false });
	expect(spanOf(stars)).toBe(60);
});

describe("the picture", () => {
	const viewport = { width: 240, height: 160 };
	const potential: FrameStyle = { layer: "potential", threshold: null };
	/** The mean light over the middle of the picture, and how much more red and green than blue it has. */
	const light = (made: readonly SyntheticSystem[], format: 2 | 3 = 3, camera: Partial<Camera> = {}) => {
		const built = buildPyramid(made, { format, leafCap: 64, weight: 500 });
		const view: Camera = { mode: "2d", target: { x: 0, y: 0, z: 0 }, distance: 6000, yaw: 0, pitch: 60, ...camera };
		const { draws } = selectTiles(built.manifest, view, viewport, built.lookup, hazeBudgets, true);
		const { image } = renderFrame(createSplatState(), buildFrame(createFrame(), frameSources(built.manifest, draws), potential), view, viewport);
		let sum = 0, warm = 0, n = 0;
		for (let y = 50; y < 110; y++) for (let x = 80; x < 160; x++, n++) {
			const [r, g, b] = image.subarray(4 * (y * viewport.width + x));
			sum += 0.2126 * r + 0.7152 * g + 0.0722 * b;
			warm += (r + g) / 2 - b;
		}
		return { mean: sum / n, warm: warm / n };
	};
	const cloud = (count: number, every: number): SyntheticSystem[] => syntheticGalaxy(count * 40, 3).slice(0, count).map((system, i) => {
		const at = (step: number) => ((i * step) % 1) * 3000 - 1500;
		return { ...system, x: at(0.618034), y: at(0.414214) / 10, z: at(0.7548777), flags: i % every ? 0 : 4 };
	});

	test("a crowd where nearly all are scanned stays darker than a sparser pocket without scans", () => {
		const crowd = light(cloud(8000, 50)), pocket = light(cloud(1000, 1));
		expect(pocket.mean).toBeGreaterThan(2 * crowd.mean);
		expect(pocket.warm).toBeGreaterThan(20);
		expect(crowd.warm).toBeLessThan(0);
	});

	test("cells count each system without a scan once", () => {
		const root = pyramid.tiles.get("0/0/0")!;
		if (root.kind !== "aggregate") throw new Error("The root is no aggregate");
		const total = [...unscannedCounts(layerFromAggregate(pyramid.manifest, root))].reduce((sum, count) => sum + count, 0);
		expect(total).toBe(Number(pyramid.manifest.unscanned!.systems));
		expect(total).toBe(pyramid.placed.filter(({ flags }) => flags & 4).length);
	});
});
