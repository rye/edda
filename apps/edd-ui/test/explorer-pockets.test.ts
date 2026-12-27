import { expect, test } from "bun:test";
import { findPockets, pocketLy, pocketReachLy, pocketsNear } from "../src/next/explorer/pockets";
import type { StaleRow } from "../src/next/explorer/stale";
import type { SearchRequest } from "../src/next/search-api";
import { buildPyramid, syntheticGalaxy, withUnscanned, type SyntheticSystem } from "./explorer-fixtures";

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
	return { systems: (request.body!.systems as string[]).map(address => ({ address, name: `Synthuea ${address}`, position_ly: [0, 0, 0], star_class: "K", body_count: scanned.includes(address) ? 5 : null, updated_at: null })) };
};

test("a middle that was scanned since the map was built gives way to the next star, and a pocket without one goes", async () => {
	const asked: SearchRequest[] = [];
	const { pockets, withinLy } = await pocketsNear({ center, manifest, loadTile }, catalog([], asked));
	expect([asked.length, withinLy]).toEqual([1, pocketReachLy]);
	expect(pockets.map(({ stars }) => stars)).toEqual([12, 4]);
	const [first] = pockets;
	expect(first.target.name).toBe(`Synthuea ${first.target.address}`);
	const next = await pocketsNear({ center, manifest, loadTile }, catalog([first.target.address!]));
	expect(next.pockets[0].target.address).toBe(first.members[1].address);
	const gone = await pocketsNear({ center, manifest, loadTile }, catalog(first.members.slice(0, 3).map(({ address }) => address)));
	expect(gone.pockets.map(({ stars }) => stars)).toEqual([4]);
	const unread = await pocketsNear({ center, manifest, loadTile }, async () => ({}));
	expect(unread.pockets.map(({ target }) => target.name)).toEqual([undefined, undefined]);
});

test("a place with nothing around says how far the search came", async () => {
	expect(await pocketsNear({ center: { x: 60_000, y: 0, z: -30_000 }, manifest, loadTile }, catalog([]))).toEqual({ pockets: [], withinLy: pocketReachLy });
});
