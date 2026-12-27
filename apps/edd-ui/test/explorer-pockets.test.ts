import { expect, test } from "bun:test";
import { findPockets, pocketLy, pocketReachLy, pocketsNear } from "../src/next/explorer/pockets";
import type { StaleRow } from "../src/next/explorer/stale";
import type { SearchRequest } from "../src/next/search-api";
import { buildPyramid, routeRow, syntheticGalaxy, withUnscanned, type SyntheticSystem } from "./explorer-fixtures";

let address = 0;
const star = (x: number, y = 0, z = 0): StaleRow => ({ address: String(++address), x, y, z, seenDay: 1, distance: Math.hypot(x, y, z) });
const group = (count: number, x: number, z = 0) => Array.from({ length: count }, (_, i) => star(x + i % 3, i % 5, z + i % 2));

test("a pocket is where many stars are close together, and a near one is worth more than a far one", () => {
	const near = group(6, 30), full = group(30, 200), far = group(7, 0, 220), alone = star(-60);
	const found = findPockets([...near, ...full, ...far, alone]);
	expect(found.map(({ stars }) => stars)).toEqual([30, 6, 7, 1]);
	expect(found[1].distanceLy).toBeGreaterThanOrEqual(30);
	expect(new Set(found.flatMap(({ members }) => members.map(({ address }) => address))).size).toBe(44);
	expect(findPockets([...near, ...full, ...far, alone], 2)).toHaveLength(2);
	expect(findPockets([])).toEqual([]);
});

test("pockets do not share stars, and count as a look at each star does", () => {
	const rows = Array.from({ length: 400 }, (_, i) => star((i * 61.8) % 180 - 90, (i * 41.4) % 60 - 30, (i * 75.5) % 180 - 90));
	const found = findPockets(rows), all = found.flatMap(({ members }) => members);
	expect(new Set(all).size).toBe(all.length);
	for (const { stars, members: [middle] } of found)
		expect(stars).toBe(rows.filter(({ x, y, z }) => Math.hypot(x - middle.x, y - middle.y, z - middle.z) <= pocketLy).length);
});

const systems: SyntheticSystem[] = [
	...withUnscanned(syntheticGalaxy(5000)).filter(({ x, y, z }) => Math.hypot(x - 5000, y, z - 5000) > 400),
	...Array.from({ length: 12 }, (_, i) => ({ address: BigInt(9000 + i), x: 5100 + i, y: 3, z: 5000, seenDay: 65_535, flags: 4 })),
	...Array.from({ length: 5 }, (_, i) => ({ address: BigInt(9100 + i), x: 5000, y: i, z: 4900, seenDay: 65_535, flags: i ? 4 : 0 })),
];
const { manifest, loadTile } = buildPyramid(systems, { format: 3, leafCap: 256 }), center = { x: 5000, y: 0, z: 5000 };
const catalog = (scanned: readonly string[], asked: SearchRequest[] = []) => async (request: SearchRequest) => {
	asked.push(request);
	return { systems: (request.body!.systems as string[]).map(address => ({ ...routeRow(address), body_count: scanned.includes(address) ? 5 : null })) };
};

test("stars that were scanned since the map was built do not count, and a pocket without others goes", async () => {
	const asked: SearchRequest[] = [];
	const { pockets, withinLy } = await pocketsNear({ center, manifest, loadTile }, catalog([], asked));
	expect([asked.length, withinLy]).toEqual([1, pocketReachLy]);
	expect(pockets.map(({ stars }) => stars)).toEqual([12, 4]);
	const [first] = pockets;
	expect(first.target.name).toBe(`Synthuea ${first.target.address}`);
	const next = await pocketsNear({ center, manifest, loadTile }, catalog([first.target.address!]));
	expect(next.pockets[0].stars).toBe(11);
	expect(first.members.slice(1).map(({ address }) => address)).toContain(next.pockets[0].target.address!);
	const all = first.members.map(({ address }) => address), reads: SearchRequest[] = [];
	const fewer = await pocketsNear({ center, manifest, loadTile }, catalog(all.slice(0, 3), reads));
	expect([fewer.pockets.map(({ stars }) => stars), reads.length]).toEqual([[9, 4], 2]);
	const gone = await pocketsNear({ center, manifest, loadTile }, catalog(all));
	expect(gone.pockets.map(({ stars }) => stars)).toEqual([4]);
	const unread = await pocketsNear({ center, manifest, loadTile }, async () => ({}));
	expect(unread.pockets.map(({ target }) => target.name)).toEqual([undefined, undefined]);
});

test("a place with nothing around says how far the search came", async () => {
	expect(await pocketsNear({ center: { x: 60_000, y: 0, z: -30_000 }, manifest, loadTile }, catalog([]))).toEqual({ pockets: [], withinLy: pocketReachLy, gap: false });
	const gone = await pocketsNear({ center, manifest, loadTile: async () => "absent" as const }, catalog([]));
	expect(gone).toMatchObject({ pockets: [], gap: true });
});

test("a crowd on the corners of the tiles, such as the one at Sol, is searched as far as anywhere else", async () => {
	// 120,000 stars in 500 × 300 × 500 light years, of which 5% have no scan.
	const spread = (i: number, step: number, size: number) => ((i * step) % 1 - 0.5) * size;
	const crowd = Array.from({ length: 120_000 }, (_, i): SyntheticSystem => ({
		address: BigInt(1_000_000 + i), x: spread(i, 0.8191725134, 500), y: spread(i, 0.6710436067, 300), z: spread(i, 0.5497004779, 500), seenDay: 4000, flags: i % 20 ? 0 : 4,
	}));
	const made = buildPyramid(crowd, { format: 3 });
	for (const [x, z] of [[0, 0], [5, 5], [20, -15], [60, 40], [100, 90]]) {
		let leaves = 0, all = 0;
		const loadTile = async (key: string) => {
			const tile = await made.loadTile(key);
			all++;
			if (tile !== "absent" && tile.kind === "leaf") leaves++;
			return tile;
		};
		const { pockets, withinLy } = await pocketsNear({ center: { x, y: 0, z }, manifest: made.manifest, loadTile }, catalog([]));
		expect(pockets).toHaveLength(5);
		expect(leaves).toBeLessThanOrEqual(24);
		expect(all).toBeLessThan(80);
		expect([x, z, withinLy > 75]).toEqual([x, z, true]);
	}
});
