import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import {
	alignedAggregateOffset, cellBounds, childId, childIds, childIndex, childQuadrant, decodeTile, parentId, parseExplorerFeed,
	parseManifest, parseTileKey, quadrantOfCell, tileAt, tileBounds, tileKey, TileFormatError, unknownDay,
} from "../src/next/explorer/tile-format";
import { encodeAggregate, encodeLeaf, fixtureMidnight, manifestJson, monthsBefore, type SyntheticSystem } from "./explorer-fixtures";

const manifest = parseManifest(manifestJson());
const big = (1n << 64n) - 3n;
const systems: SyntheticSystem[] = [
	{ address: 10477373803n, x: 0, y: 0, z: 0, seenDay: 4000, flags: 3 },
	{ address: 1n << 63n, x: 25.21875, y: -20.90625, z: 25899.96875, seenDay: unknownDay, flags: 1 },
	{ address: big, x: -9530.5, y: -910.28125, z: 19808.125, seenDay: 0, flags: 0 },
];

describe("leaf codec", () => {
	test("round-trips records, including addresses above 2^63", () => {
		const tile = decodeTile(encodeLeaf({ level: 9, x: 256, z: 64 }, systems));
		expect(tile.kind).toBe("leaf");
		if (tile.kind !== "leaf") return;
		expect(tile.key).toBe("9/256/64");
		expect(tile.systems).toBe(3n);
		expect(tile.truncated).toBe(false);
		expect([...tile.addresses]).toEqual(systems.map(s => s.address));
		expect(tile.addresses[2].toString()).toBe("18446744073709551613");
		expect([...tile.positions]).toEqual(systems.flatMap(s => [s.x, s.y, s.z]));
		expect([...tile.seenDays]).toEqual([4000, unknownDay, 0]);
		expect([...tile.systemFlags]).toEqual([3, 1, 0]);
	});

	test("reads a hand-written byte sequence at the documented offsets", () => {
		const n = 2;
		const bytes = new Uint8Array(32 + 23 * n);
		const view = new DataView(bytes.buffer);
		bytes.set([0x45, 0x47, 0x54, 0x31, 2, 13, 1, 0]);
		view.setUint32(8, 4097, true);
		view.setUint32(12, 8191, true);
		view.setBigUint64(16, 300_000n, true);
		view.setUint32(24, n, true);
		view.setBigUint64(32, 5n, true);
		view.setBigUint64(40, 0xfedcba9876543210n, true);
		[1.5, -2.25, 3, 4, 5, 6].forEach((value, i) => view.setFloat32(32 + 8 * n + 4 * i, value, true));
		view.setUint16(32 + 20 * n, 17, true);
		view.setUint16(32 + 20 * n + 2, 65535, true);
		bytes[32 + 22 * n] = 2;
		bytes[32 + 22 * n + 1] = 1;
		const tile = decodeTile(bytes.buffer, { level: 13, x: 4097, z: 8191 });
		if (tile.kind !== "leaf") throw new Error("not a leaf");
		expect(tile).toMatchObject({ level: 13, x: 4097, z: 8191, truncated: true, systems: 300_000n, count: 2, buckets: 0 });
		expect(tile.addresses[1].toString()).toBe("18364758544493064720");
		expect([...tile.positions]).toEqual([1.5, -2.25, 3, 4, 5, 6]);
		expect([...tile.seenDays]).toEqual([17, 65535]);
		expect([...tile.systemFlags]).toEqual([2, 1]);
		// Views share the input buffer rather than copying it.
		expect(tile.positions.buffer).toBe(bytes.buffer);
	});

	test("copies a misaligned view once", () => {
		const encoded = new Uint8Array(encodeLeaf({ level: 0, x: 0, z: 0 }, systems));
		const padded = new Uint8Array(encoded.length + 3);
		padded.set(encoded, 3);
		const tile = decodeTile(padded.subarray(3));
		expect(tile.kind === "leaf" && tile.addresses[2]).toBe(big);
	});
});

describe("aggregate codec", () => {
	const cells = [
		{ index: 0, meanY: 1.5, stdY: 0.5, systems: 10, populated: 2, ages: [1, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 3, 4] },
		{ index: 65, meanY: -7, stdY: 0, systems: 1, populated: 0, ages: [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0] },
		{ index: 4095, meanY: 100, stdY: 25, systems: 70_000, populated: 7, ages: [70_000, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0] },
	];

	test("round-trips cells", () => {
		const tile = decodeTile(encodeAggregate({ level: 2, x: 1, z: 3 }, 0b1001, cells));
		if (tile.kind !== "aggregate") throw new Error("not an aggregate");
		expect(tile).toMatchObject({ key: "2/1/3", childMask: 9, systems: 70_011n, count: 3, buckets: 13 });
		expect([...tile.cells]).toEqual([0, 65, 4095]);
		expect([...tile.meanY]).toEqual([1.5, -7, 100]);
		expect([...tile.stdY]).toEqual([0.5, 0, 25]);
		expect([...tile.counts]).toEqual([10, 1, 70_000]);
		expect([...tile.populated]).toEqual([2, 0, 7]);
		expect(tile.ages[11 * 3 + 1]).toBe(1);
		expect(tile.ages[12 * 3 + 0]).toBe(4);
	});

	test("aligns the first column to four bytes", () => {
		expect(alignedAggregateOffset(1)).toBe(36);
		expect(alignedAggregateOffset(2)).toBe(36);
		expect(alignedAggregateOffset(3)).toBe(40);
		const bytes = new Uint8Array(encodeAggregate({ level: 0, x: 0, z: 0 }, 15, cells));
		const view = new DataView(bytes.buffer);
		expect(bytes.length).toBe(40 + 68 * 3);
		expect(view.getUint16(32 + 2 * 1, true)).toBe(65);
		expect(view.getFloat32(40 + 4 * 2, true)).toBe(100);
		expect(view.getUint32(40 + 8 * 3, true)).toBe(10);
		expect(view.getUint32(40 + 16 * 3 + 4 * (12 * 3), true)).toBe(4);
	});

	test("rejects malformed input", () => {
		const good = new Uint8Array(encodeAggregate({ level: 2, x: 1, z: 3 }, 0b1001, cells));
		const leaf = new Uint8Array(encodeLeaf({ level: 1, x: 1, z: 0 }, systems));
		const mutate = (source: Uint8Array, change: (bytes: Uint8Array, view: DataView) => void) => {
			const bytes = source.slice();
			change(bytes, new DataView(bytes.buffer));
			return bytes.buffer;
		};
		const cases: [string, ArrayBuffer][] = [
			["empty", new ArrayBuffer(0)],
			["truncated", good.slice(0, good.length - 1).buffer],
			["trailing", mutate(new Uint8Array([...good, 0]), () => {})],
			["garbage", new Uint8Array(64).fill(0xab).buffer],
			["magic", mutate(good, bytes => { bytes[3] = 0x32; })],
			["kind", mutate(good, bytes => { bytes[4] = 3; })],
			["level", mutate(good, bytes => { bytes[5] = 14; })],
			["index", mutate(good, (_, view) => view.setUint32(8, 4, true))],
			["buckets", mutate(good, bytes => { bytes[28] = 12; })],
			["reserved", mutate(good, bytes => { bytes[30] = 1; })],
			["records", mutate(good, (_, view) => view.setUint32(24, 4, true))],
			["order", mutate(good, (_, view) => view.setUint16(34, 0, true))],
			["sum", mutate(good, (_, view) => view.setBigUint64(16, 1n, true))],
			["mask", mutate(good, bytes => { bytes[7] = 1; })],
			["leaf count", mutate(leaf, (_, view) => view.setUint32(24, 2, true))],
			["leaf systems", mutate(leaf, (_, view) => view.setBigUint64(16, 4n, true))],
			["leaf order", mutate(leaf, (_, view) => view.setBigUint64(32, big, true))],
			["leaf mask", mutate(leaf, bytes => { bytes[7] = 1; })],
			["leaf NaN", mutate(leaf, (_, view) => view.setFloat32(32 + 8 * systems.length + 4, NaN, true))],
			["leaf infinity", mutate(leaf, (_, view) => view.setFloat32(32 + 8 * systems.length, Infinity, true))],
			["mean NaN", mutate(good, (_, view) => view.setFloat32(alignedAggregateOffset(cells.length), NaN, true))],
			["negative deviation", mutate(good, (_, view) => view.setFloat32(alignedAggregateOffset(cells.length) + 4 * cells.length, -1, true))],
		];
		for (const [name, bytes] of cases) expect(() => decodeTile(bytes), name).toThrow(TileFormatError);
		expect(() => decodeTile(good.buffer, { level: 2, x: 1, z: 2 })).toThrow("does not match");
	});
});

describe("geometry", () => {
	test("tile, child and cell bounds follow the root square", () => {
		expect(tileBounds(manifest, { level: 0, x: 0, z: 0 })).toEqual({ minX: -65536, maxX: 65536, minZ: -32768, maxZ: 98304, edge: 131072 });
		expect(tileBounds(manifest, { level: 13, x: 4096, z: 2048 })).toEqual({ minX: 0, maxX: 16, minZ: 0, maxZ: 16, edge: 16 });
		expect(cellBounds(manifest, { level: 5, x: 16, z: 8 }, 64 + 2)).toEqual({ minX: 128, maxX: 192, minZ: 64, maxZ: 128, edge: 64 });
		expect(tileAt(manifest, 13, 0.5, 15.9)).toEqual({ level: 13, x: 4096, z: 2048 });
		expect(tileAt(manifest, 3, 65536, 0)).toBeUndefined();
		expect(childIds({ level: 3, x: 2, z: 5 }).map(tileKey)).toEqual(["4/4/10", "4/5/10", "4/4/11", "4/5/11"]);
		expect(parentId(childId({ level: 3, x: 2, z: 5 }, 3))).toEqual({ level: 3, x: 2, z: 5 });
		expect(childIndex({ level: 4, x: 5, z: 10 })).toBe(1);
		expect(childQuadrant(2)).toEqual({ cx0: 0, cz0: 32, size: 32 });
		expect([0, 31, 32, 32 * 64, 64 * 64 - 1].map(cell => quadrantOfCell(cell))).toEqual([0, 0, 1, 2, 3]);
		expect(parseTileKey("13/4096/2048")).toEqual({ level: 13, x: 4096, z: 2048 });
		expect(() => parseTileKey("2/4/0")).toThrow();
	});
});

describe("manifest feed", () => {
	test("parses an available feed with big counts as strings", () => {
		const feed = parseExplorerFeed({
			status: "available", generation: "12345678901234567", format: 1,
			started_at: "2026-12-13T01:00:00Z", completed_at: "2026-12-13T02:00:00Z",
			manifest: { ...manifestJson(), systems: "9007199254740993" },
		});
		if (feed.status !== "available") throw new Error("not available");
		expect(feed.generation).toBe("12345678901234567");
		expect(feed.manifest.systems).toBe("9007199254740993");
		expect(feed.manifest.ageEdges[0]).toBe("2026-11-13T00:00:00Z");
		expect(feed.manifest.ageEdgeDays[0]).toBe((Date.parse("2026-11-13T00:00:00Z") - Date.parse("2014-01-01T00:00:00Z")) / 86_400_000);
		expect(parseExplorerFeed({ status: "not_built" })).toEqual({ status: "not_built" });
	});

	test("rejects bad feeds and manifests", () => {
		expect(() => parseExplorerFeed({ status: "ready" })).toThrow();
		expect(() => parseExplorerFeed({ status: "available", generation: 5, format: 2, started_at: "2026-12-13T01:00:00Z", manifest: manifestJson() })).toThrow();
		expect(() => parseManifest({ ...manifestJson(), grid: 32 })).toThrow();
		expect(() => parseManifest({ ...manifestJson(), age_months: [1, 2] })).toThrow();
		expect(() => parseManifest({ ...manifestJson(), age_edges: [...manifestJson().age_edges].reverse() })).toThrow();
		expect(() => parseManifest({ ...manifestJson(), y: { min: 1, max: 0 } })).toThrow();
		const edges = [...manifestJson().age_edges];
		edges[3] = edges[3].replace("T00:", "T06:");
		expect(() => parseManifest({ ...manifestJson(), age_edges: edges })).toThrow("UTC midnights");
		expect(() => parseManifest({ ...manifestJson(), day_epoch: "2014-01-01T12:00:00Z" })).toThrow("UTC midnight");
	});

	test("month edges clamp to the end of shorter months", () => {
		expect(monthsBefore("2026-03-31T00:00:00Z", 1)).toBe("2026-02-28T00:00:00Z");
		expect(monthsBefore("2026-12-13T00:00:00Z", 60)).toBe("2021-12-13T00:00:00Z");
	});
});

// Golden files written by the Rust encoder (edda-galaxy/src/explorer_tests.rs).
// Regenerate them only for a deliberate format change.
interface GoldenRecord { address: string; x: number; y: number; z: number; day: number; flags: number }
interface GoldenCell { index: number; mean_y: number; std_y: number; systems: number; populated: number; ages: number[] }
interface GoldenTile {
	file: string; kind: "leaf" | "aggregate"; level: number; x: number; z: number; systems: string; truncated: boolean;
	child_mask: number; records?: GoldenRecord[]; cells?: GoldenCell[];
}
const golden = join(import.meta.dir, "../../../fixtures/explorer");
const expected = JSON.parse(readFileSync(join(golden, "golden-v1.json"), "utf8")) as {
	format: number; tiles: GoldenTile[]; manifest: Record<string, unknown>;
};

describe("Rust encoder conformance", () => {
	test("decodes every golden tile to the values the encoder wrote", () => {
		expect(expected.format).toBe(1);
		expect(expected.tiles.map(tile => tile.file).sort()).toEqual(["aggregate-v1.bin", "leaf-truncated-v1.bin", "leaf-v1.bin"]);
		for (const want of expected.tiles) {
			const bytes = readFileSync(join(golden, want.file));
			const tile = decodeTile(bytes, { level: want.level, x: want.x, z: want.z });
			expect(tile.kind).toBe(want.kind);
			expect(tile.systems).toBe(BigInt(want.systems));
			expect(tile.truncated).toBe(want.truncated);
			expect(tile.childMask).toBe(want.child_mask);
			if (tile.kind === "leaf") {
				const records = want.records!;
				expect(tile.count).toBe(records.length);
				expect([...tile.addresses].map(String)).toEqual(records.map(r => r.address));
				expect([...tile.positions]).toEqual(records.flatMap(r => [r.x, r.y, r.z]));
				expect([...tile.seenDays]).toEqual(records.map(r => r.day));
				expect([...tile.systemFlags]).toEqual(records.map(r => r.flags));
				// The test encoder produces the same bytes.
				const synthetic = records.map(r => ({ address: BigInt(r.address), x: r.x, y: r.y, z: r.z, seenDay: r.day, flags: r.flags }));
				expect(new Uint8Array(encodeLeaf(tile, synthetic, { systems: tile.systems }))).toEqual(new Uint8Array(bytes));
			} else {
				const cells = want.cells!;
				expect(tile.count).toBe(cells.length);
				expect([...tile.cells]).toEqual(cells.map(c => c.index));
				expect([...tile.meanY]).toEqual(cells.map(c => c.mean_y));
				expect([...tile.stdY]).toEqual(cells.map(c => c.std_y));
				expect([...tile.counts]).toEqual(cells.map(c => c.systems));
				expect([...tile.populated]).toEqual(cells.map(c => c.populated));
				for (let b = 0; b < 13; b++)
					expect([...tile.ages.subarray(b * tile.count, (b + 1) * tile.count)]).toEqual(cells.map(c => c.ages[b]));
				const synthetic = cells.map(c => ({ index: c.index, meanY: c.mean_y, stdY: c.std_y, systems: c.systems, populated: c.populated, ages: c.ages }));
				expect(new Uint8Array(encodeAggregate(tile, tile.childMask, synthetic))).toEqual(new Uint8Array(bytes));
			}
		}
	});

	test("parses the Rust manifest and agrees on the month edges", () => {
		const parsed = parseManifest(expected.manifest);
		expect(parsed.ageEdges).toEqual(parsed.ageMonths.map(m => monthsBefore(fixtureMidnight, m)));
		expect(parsed).toMatchObject({ grid: 64, maxLevel: 13, leafCap: 4096, dayEpoch: "2014-01-01T00:00:00Z", systems: "0" });
		expect(parsed.root).toEqual({ x0: -65536, z0: -32768, edgeLy: 131072 });
	});
});
