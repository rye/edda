import { expect, test } from "bun:test";
import { layerFromAggregate, staleCount } from "../src/next/explorer/layers";
import {
	compareRows, formatAge, isStaleDay, searchStale, staleByQuadrant, staleInLeaf, staleThreshold, stepThreshold,
	type Box, type StaleRow,
} from "../src/next/explorer/stale";
import { tileBounds, tileKey, unknownDay } from "../src/next/explorer/tile-format";
import { dayOf, fixtureMidnight, sharedPyramid } from "./explorer-fixtures";

const pyramid = sharedPyramid();
const { manifest } = pyramid;

function bruteForce(center: { x: number; y: number; z: number }, months: number, box?: Box): StaleRow[] {
	const edgeDay = staleThreshold(manifest, months)!.edgeDay;
	return pyramid.placed
		.filter(s => isStaleDay(s.seenDay, edgeDay) && (!box || (s.x >= box.minX && s.x <= box.maxX && s.z >= box.minZ && s.z <= box.maxZ)))
		.map(s => ({ address: s.address.toString(), x: s.x, y: s.y, z: s.z, seenDay: s.seenDay, distance: Math.hypot(s.x - center.x, s.y - center.y, s.z - center.z) }))
		.sort(compareRows);
}

const centers = [
	{ x: 0, y: 0, z: 0 }, { x: -9530.5, y: -910.3, z: 19808.1 }, { x: 12000, y: 300, z: 30000 }, { x: 150_000, y: 0, z: -90_000 },
];

test("thresholds come from the manifest steps", () => {
	const year = staleThreshold(manifest, 12)!;
	expect(year.edgeMs).toBe(Date.parse("2025-12-13T00:00:00Z"));
	expect(year.edgeDay).toBe(dayOf("2025-12-13T00:00:00Z"));
	expect(year.older).toEqual([7, 8, 9, 10, 11]);
	expect(staleThreshold(manifest, 5)).toBeUndefined();
	expect(isStaleDay(unknownDay, 1e9)).toBe(false);
	expect(isStaleDay(year.edgeDay - 1, year.edgeDay)).toBe(true);
	expect(isStaleDay(year.edgeDay, year.edgeDay)).toBe(false);
	expect(stepThreshold(manifest.ageMonths, null, 1)).toBe(1);
	expect(stepThreshold(manifest.ageMonths, 12, 1)).toBe(18);
	expect(stepThreshold(manifest.ageMonths, 60, 1)).toBe(60);
	expect(stepThreshold(manifest.ageMonths, 1, -1)).toBeNull();
});

test("formats ages in whole months", () => {
	const reference = Date.parse(fixtureMidnight);
	expect(formatAge(dayOf("2025-03-13T00:00:00Z"), manifest.dayEpochMs, reference)).toBe("21 months");
	expect(formatAge(dayOf("2025-03-14T00:00:00Z"), manifest.dayEpochMs, reference)).toBe("20 months");
	expect(formatAge(dayOf("2026-11-13T00:00:00Z"), manifest.dayEpochMs, reference)).toBe("1 month");
	expect(formatAge(dayOf("2026-12-01T00:00:00Z"), manifest.dayEpochMs, reference)).toBe("12 days");
	expect(formatAge(dayOf(fixtureMidnight), manifest.dayEpochMs, reference)).toBe("today");
	expect(formatAge(unknownDay, manifest.dayEpochMs, reference)).toBe("unknown");
});

test("aggregate stale counts equal the leaf systems below them", () => {
	for (const months of [1, 24]) {
		const threshold = staleThreshold(manifest, months)!;
		const expected = new Map<string, number>();
		for (const tile of pyramid.tiles.values()) {
			if (tile.kind !== "leaf") continue;
			for (let i = 0; i < tile.count; i++) {
				if (!isStaleDay(tile.seenDays[i], threshold.edgeDay)) continue;
				const x = tile.positions[3 * i], z = tile.positions[3 * i + 2];
				for (let level = tile.level - 1; level >= 0; level--) {
					const edge = manifest.root.edgeLy / 2 ** level;
					const id = { level, x: Math.floor((x - manifest.root.x0) / edge), z: Math.floor((z - manifest.root.z0) / edge) };
					const { minX, minZ } = tileBounds(manifest, id);
					const cell = Math.floor((z - minZ) / (edge / 64)) * 64 + Math.floor((x - minX) / (edge / 64));
					const key = `${tileKey(id)}#${cell}`;
					expected.set(key, (expected.get(key) ?? 0) + 1);
				}
			}
		}
		let checked = 0;
		const mismatched: string[] = [];
		for (const tile of pyramid.tiles.values()) {
			if (tile.kind !== "aggregate") continue;
			const layer = layerFromAggregate(manifest, tile);
			for (let i = 0; i < tile.count; i++) {
				if (staleCount(layer, i, threshold) !== (expected.get(`${tile.key}#${tile.cells[i]}`) ?? 0)) mismatched.push(`${tile.key}#${tile.cells[i]}`);
				checked++;
			}
			// Quadrant totals equal the stale systems in each child subtree's top tile.
			const quadrants = staleByQuadrant(tile, threshold);
			for (let q = 0; q < 4; q++) {
				const child = pyramid.tiles.get(`${tile.level + 1}/${2 * tile.x + (q & 1)}/${2 * tile.z + (q >> 1)}`);
				const below = !child ? 0 : child.kind === "leaf" ? staleInLeaf(child, threshold.edgeDay)
					: staleByQuadrant(child, threshold).reduce((a, b) => a + b, 0);
				expect(quadrants[q]).toBe(below);
			}
		}
		expect(mismatched).toEqual([]);
		expect(checked).toBeGreaterThan(10_000);
	}
});

test("search returns exactly the nearest stale systems", async () => {
	for (const center of centers) {
		for (const months of [1, 12, 60]) {
			const expected = bruteForce(center, months).slice(0, 200);
			const result = await searchStale({ center, months, manifest, loadTile: pyramid.loadTile, tileBudget: 10_000 });
			expect(result.rows).toEqual(expected);
			expect(result.complete).toBe(true);
			expect(result.frontier).toBeNull();
			expect(result.coveredRadiusLy).toBe(expected.at(-1)!.distance);
			expect(result.absent).toEqual([]);
		}
	}
	const few = await searchStale({ center: centers[0], months: 60, limit: 1_000_000, manifest, loadTile: pyramid.loadTile, tileBudget: 100_000 });
	expect(few.rows.length).toBe(bruteForce(centers[0], 60).length);
	expect(few.coveredRadiusLy).toBe(Infinity);
});

test("a budget stop reports the covered radius and continues to the same answer", async () => {
	for (const center of centers) {
		const expected = bruteForce(center, 12).slice(0, 300);
		let loads = 0;
		const loadTile = (key: string) => {
			loads++;
			return pyramid.loadTile(key);
		};
		const rows: StaleRow[] = [];
		let result = await searchStale({ center, months: 12, limit: 300, tileBudget: 6, manifest, loadTile });
		let calls = 1;
		const first = result;
		while (true) {
			expect(result.tilesLoaded).toBeLessThanOrEqual(6);
			// Everything nearer than the covered radius is already returned.
			rows.push(...result.rows);
			expect(rows).toEqual(expected.slice(0, rows.length));
			expect(expected.filter(row => row.distance < result.coveredRadiusLy).length).toBeLessThanOrEqual(rows.length);
			if (!result.frontier) break;
			expect(result.complete).toBe(false);
			result = await searchStale({ center, months: 12, limit: 300, tileBudget: 6, manifest, loadTile, frontier: result.frontier });
			calls++;
		}
		expect(rows).toEqual(expected);
		expect(result.complete).toBe(true);
		expect(calls).toBeGreaterThan(1);
		expect(first.complete).toBe(false);
		expect(Number.isFinite(first.coveredRadiusLy)).toBe(true);
		expect(loads).toBeLessThanOrEqual(6 * calls);
	}
});

test("a box restricts the walk and the rows", async () => {
	const box = { minX: -500, maxX: 2000, minZ: -300, maxZ: 400 };
	const expected = bruteForce(centers[2], 6, box).slice(0, 150);
	expect(expected.length).toBe(150);
	const keys: string[] = [];
	const result = await searchStale({
		center: centers[2], months: 6, limit: 150, tileBudget: 10_000, box, manifest,
		loadTile: key => (keys.push(key), pyramid.loadTile(key)),
	});
	expect(result.rows).toEqual(expected);
	for (const key of keys) {
		const [level, x, z] = key.split("/").map(Number);
		const bounds = tileBounds(manifest, { level, x, z });
		expect(bounds.minX <= box.maxX && bounds.maxX >= box.minX && bounds.minZ <= box.maxZ && bounds.maxZ >= box.minZ).toBe(true);
	}
});

test("absent tiles are reported and rejects unknown thresholds", async () => {
	const result = await searchStale({ center: centers[0], months: 12, manifest, loadTile: async key => key === "0/0/0" ? "absent" : pyramid.lookup(key) });
	expect(result).toMatchObject({ rows: [], absent: ["0/0/0"], tilesLoaded: 1 });
	expect(searchStale({ center: centers[0], months: 5, manifest, loadTile: pyramid.loadTile })).rejects.toThrow();
});
