import { expect, test } from "bun:test";
import { explorerFeeds, type ExplorerReader } from "../src/explorer";
import { TileCache } from "../src/next/explorer/tile-cache";
import { heightEdges, parseExplorerFeed, TileFormatError } from "../src/next/explorer/tile-format";
import { buildPyramid, fixtureMidnight, manifestJson } from "./explorer-fixtures";

test("legacy, dual and format-specific manifest reads stay separate through withdrawal", async () => {
	const rows = [
		{ generation: "11", format: 2, withdrawn: false },
		{ generation: "10", format: 1, withdrawn: false },
		{ generation: "9", format: 1, withdrawn: false },
	];
	const reads: string[] = [];
	const reader: ExplorerReader = {
		async generation(formats) {
			reads.push(formats.join(","));
			const row = rows.find(r => !r.withdrawn && formats.includes(r.format));
			if (!row) return;
			return { ...row, started_at: fixtureMidnight, completed_at: null,
				manifest: JSON.stringify(manifestJson(row.format === 2 ? { height_edges_ly: heightEdges } : {})) };
		},
		async tile({ generation }, head) {
			if (rows.some(r => r.generation === generation)) return head || new Uint8Array([1, 2]);
		},
	};
	let feeds = explorerFeeds(reader);
	const read = async (query = "") => parseExplorerFeed(await (await feeds.manifest(false, new URLSearchParams(query))).json());
	const first = await Promise.all([read(), read("formats=1,2"), read("formats=2,1"), read("formats=1"), read("formats=2")]);
	expect(first.map(feed => feed.status === "available" && feed.generation)).toEqual(["10", "11", "11", "10", "11"]);
	expect(reads).toEqual(["1", "1,2", "2"]);
	for (const query of ["formats=", "formats=0", "formats=4", "formats=1&formats=2", "formats=1,1", "formats=1,2,3,4"])
		expect((await feeds.manifest(false, new URLSearchParams(query))).status).toBe(400);
	expect(await read("formats=3")).toEqual({ status: "not_built" });
	expect(await read("formats=3,1,2")).toMatchObject({ generation: "11" });
	expect(reads.slice(3)).toEqual(["3", "1,2,3"]);
	rows[0].withdrawn = true;
	expect(await read("formats=1,2")).toMatchObject({ generation: "11" });
	feeds = explorerFeeds(reader);
	expect(await read("formats=1,2")).toMatchObject({ generation: "10", format: 1 });
	expect(await read("formats=2")).toEqual({ status: "not_built" });
	rows[1].withdrawn = true;
	feeds = explorerFeeds(reader);
	expect(await read()).toMatchObject({ generation: "9" });
	expect(await read("formats=1,2")).toMatchObject({ generation: "9" });
	for (const head of [true, false]) expect((await feeds.tile("11/0/0/0", head)).status).toBe(200);
});

test("format 2 requires the exact ordered numeric edges", () => {
	for (const edges of [undefined, heightEdges.slice(1), [...heightEdges, 5000], heightEdges.toReversed(), heightEdges.map(String)]) {
		expect(() => parseExplorerFeed({ status: "available", format: 2, generation: "2", started_at: fixtureMidnight,
			manifest: manifestJson({ height_edges_ly: edges }) })).toThrow(TileFormatError);
	}
});

test("late generation responses cannot enter the new cache and wrong-format tiles do not retry", async () => {
	const root = "0/0/0";
	const bytes = (format: 1 | 2) => buildPyramid([], { format }).bytes.get(root)!;
	let resolve!: (data: ArrayBuffer) => void;
	const old = new TileCache("9", 1, () => new Promise(done => { resolve = done; }));
	old.want([root]);
	old.dispose();
	const current = new TileCache("10", 2, async path => {
		expect(path).toBe("/v1/dashboard/galaxy/explorer/tiles/10/0/0/0");
		return bytes(2);
	});
	const loaded = await current.load(root);
	resolve(bytes(1));
	await Bun.sleep(0);
	expect(old.lookup(root)).toBeUndefined();
	expect(current.lookup(root)).toBe(loaded);
	for (const format of [1, 2] as const) {
		const cache = new TileCache("10", format, async () => bytes(format === 1 ? 2 : 1));
		await expect(cache.load(root)).rejects.toThrow(TileFormatError);
		expect(cache.lookup(root)).toBeUndefined();
		cache.want([root]);
		expect(cache.pending).toBe(0);
		expect(cache.retryDelay([root])).toBeUndefined();
	}
});
