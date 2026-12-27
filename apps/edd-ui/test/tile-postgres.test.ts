import { afterAll, beforeAll, describe, expect, test } from "bun:test";
import type { SQL } from "bun";
import { randomBytes } from "node:crypto";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { explorerFeeds, explorerReader } from "../src/explorer";
import { parseExact } from "../src/next/feeds";
import { parseExplorerFeed } from "../src/next/explorer/tile-format";
import { postgresAvailable, startCluster } from "./postgres-cluster";

const migration = resolve(import.meta.dir, "../../../migrations/0085_galaxy_operations.sql");
let cluster: Awaited<ReturnType<typeof startCluster>> | undefined;
let connect: Awaited<ReturnType<typeof startCluster>>["connect"];
let pool: SQL;

async function manifest() {
	return (await explorerFeeds(explorerReader(pool)).manifest(false)).text();
}

describe.skipIf(!postgresAvailable)("explorer feeds on an isolated PostgreSQL (needs initdb and postgres on PATH or EDDINGTON_UI_PG_BIN)", () => {
	beforeAll(async () => {
		cluster = await startCluster("edd_test_ui_explorer");
		({ connect } = cluster);
		pool = connect("edd_test_ui_explorer");
	}, 30_000);

	afterAll(async () => {
		try { await pool?.close(); } finally { await cluster?.close(); }
	});

	test("reports the migration, build and newest ready generation, and round-trips tiles", async () => {
		const feeds = () => explorerFeeds(explorerReader(pool));
		expect(await manifest()).toBe('{"status":"migration_required"}');
		expect((await feeds().tile("1/0/0/0", false)).status).toBe(404);
		await pool.file(migration);
		expect(await manifest()).toBe('{"status":"not_built"}');
		expect((await feeds().tile("1/0/0/0", false)).status).toBe(404);

		await pool`INSERT INTO edda_galaxy.explorer_generation (generation, started_at, completed_at, format, status, manifest) VALUES
			(9, '2026-10-01 00:00:00+00', NULL, 1, 'ready', '{}'),
			(10, '2026-11-01 00:00:00+00', '2026-11-01 01:00:00+00', 1, 'ready', '{"older":true}'),
			(9007199254740993, '2026-12-01 00:00:00.25+00', '2026-12-01 02:30:00+00', 2, 'ready',
				'{"systems":"47000000","big":9007199254740993,"y":{"min":-5000.5}}'),
			(9007199254740994, '2026-12-02 00:00:00+00', NULL, 2, 'building', '{}')`;
		const reader = feeds();
		const choices = new URLSearchParams("formats=1,2");
		expect(JSON.parse(await manifest()).generation).toBe("10");
		const body = await (await reader.manifest(false, choices)).text();
		expect(body).toBe('{"status":"available","generation":"9007199254740993","format":2,' +
			'"started_at":"2026-12-01T00:00:00.250000Z","completed_at":"2026-12-01T02:30:00.000000Z",' +
			'"manifest":{"y": {"min": -5000.5}, "big": 9007199254740993, "systems": "47000000"}}');
		expect(JSON.parse(body).generation).toBe("9007199254740993");
		await pool`INSERT INTO edda_galaxy.explorer_generation (generation, started_at, completed_at, format, status, manifest) VALUES
			(9007199254740996, '2026-12-03 00:00:00+00', '2026-12-03 01:00:00+00', 3, 'ready', '{}')`;
		const newest = async (formats: string) => JSON.parse(await (await feeds().manifest(false, new URLSearchParams({ formats }))).text()).generation;
		expect([await newest("1,2"), await newest("1,2,3")]).toEqual(["9007199254740993", "9007199254740996"]);
		await pool`DELETE FROM edda_galaxy.explorer_generation WHERE generation = 9007199254740996`;

		const large = Bun.gzipSync(randomBytes(64 * 1024));
		const small = Bun.gzipSync(new Uint8Array([1, 2, 3]));
		expect(large.length).toBeGreaterThan(8192);
		await pool`INSERT INTO edda_galaxy.explorer_tile (generation, systems, x, z, level, kind, payload) VALUES
			(9007199254740993, 5, 8191, 0, 13, 2, ${large}),
			(9007199254740993, 9, 0, 0, 0, 1, ${small}),
			(9007199254740994, 9, 0, 0, 0, 1, ${small})`;
		for (const [path, bytes] of [["9007199254740993/13/8191/0", large], ["9007199254740993/0/0/0", small]] as const) {
			const response = await feeds().tile(path, false);
			expect(response.status).toBe(200);
			expect(response.headers.get("content-encoding")).toBe("gzip");
			expect(response.headers.get("cache-control")).toBe("private, max-age=31536000, immutable");
			expect(Buffer.from(await response.arrayBuffer())).toEqual(Buffer.from(bytes));
			const head = await feeds().tile(path, true);
			expect(head.status).toBe(200);
			expect(await head.text()).toBe("");
		}
		// A tile of a generation that is still building is not served.
		for (const path of ["9007199254740993/13/8191/1", "9007199254740994/0/0/0", "9223372036854775807/0/0/0"]) {
			for (const head of [false, true]) {
				const response = await feeds().tile(path, head);
				expect(response.status).toBe(404);
				expect(response.headers.get("cache-control")).toBe("no-store");
			}
		}

		// Withdrawal changes discovery only. Fresh caches see the rollback,
		// while an open tab can still load immutable bytes from its old URL.
		await pool`UPDATE edda_galaxy.explorer_generation SET manifest = manifest || '{"withdrawn":true}'::jsonb
			WHERE generation IN (10, 9007199254740993)`;
		expect(JSON.parse(await manifest()).generation).toBe("9");
		expect(JSON.parse(await (await feeds().manifest(false, choices)).text()).generation).toBe("9");
		expect(JSON.parse(await (await reader.manifest(false, choices)).text()).generation).toBe("9007199254740993");
		for (const head of [true, false]) {
			const response = await feeds().tile("9007199254740993/0/0/0", head);
			expect(response.status).toBe(200);
			if (!head) expect(Buffer.from(await response.arrayBuffer())).toEqual(Buffer.from(small));
		}

		// A read blocked behind a lock ends at the statement timeout.
		const locker = connect("edd_test_ui_explorer", 1);
		try {
			let unlock!: () => void;
			const held = new Promise<void>(resolve => { unlock = resolve; });
			let locked!: () => void;
			const ready = new Promise<void>(resolve => { locked = resolve; });
			const transaction = locker.begin(async tx => {
				await tx`LOCK TABLE edda_galaxy.explorer_tile IN ACCESS EXCLUSIVE MODE`;
				locked();
				await held;
			});
			await ready;
			const started = performance.now();
			const response = await feeds().tile("9007199254740993/0/0/0", false);
			const elapsed = performance.now() - started;
			unlock();
			await transaction;
			expect(response.status).toBe(503);
			expect(response.headers.get("retry-after")).toBe("1");
			expect(elapsed).toBeGreaterThan(700);
			expect(elapsed).toBeLessThan(1900);
		} finally {
			await locker.close();
		}
	});
	test("serves the builder's manifest and switches when a new generation is published", async () => {
		// The statements eddington galaxy explorer-tiles build issues to start, publish and prune.
		await pool.unsafe("CREATE DATABASE edd_test_ui_explorer_swap");
		const swap = connect("edd_test_ui_explorer_swap");
		try {
			await swap.file(migration);
			const golden = JSON.parse(readFileSync(resolve(import.meta.dir, "../../../fixtures/explorer/golden-v1.json"), "utf8"));
			const built = JSON.stringify({ ...golden.manifest, systems: "5043", tiles: { aggregate: 3, leaf: 9 }, payload_bytes: "4096" });
			const start = () => swap`INSERT INTO edda_galaxy.explorer_generation (generation, started_at, format, status)
				SELECT coalesce(max(generation), 0) + 1, transaction_timestamp(), 1, 'building' FROM edda_galaxy.explorer_generation
				RETURNING generation::text AS generation`.then(([row]) => row.generation as string);
			const publish = (generation: string) => swap`UPDATE edda_galaxy.explorer_generation
				SET status = 'ready', completed_at = clock_timestamp(), manifest = ${built}::text::jsonb
				WHERE generation = ${generation}::bigint AND status = 'building'`;
			const feed = async () => parseExplorerFeed(parseExact(await (await explorerFeeds(explorerReader(swap)).manifest(false)).text()));

			const first = await start();
			expect(await feed()).toEqual({ status: "not_built" });
			await publish(first);
			const shown = await feed();
			if (shown.status !== "available") throw new Error("not available");
			expect(shown.generation).toBe(first);
			expect(shown.manifest).toMatchObject({ systems: "5043", payloadBytes: "4096", tiles: { aggregate: 3, leaf: 9 }, leafCap: 4096 });
			expect(shown.manifest.ageEdges).toEqual(golden.manifest.age_edges);

			// While the next generation builds, readers keep the published one.
			const second = await start();
			expect(await feed()).toMatchObject({ status: "available", generation: first });
			await publish(second);
			expect(await feed()).toMatchObject({ status: "available", generation: second });
			await swap`DELETE FROM edda_galaxy.explorer_generation WHERE generation = ${first}::bigint`;
			expect(await feed()).toMatchObject({ status: "available", generation: second });
		} finally {
			await swap.close();
		}
	});
});
