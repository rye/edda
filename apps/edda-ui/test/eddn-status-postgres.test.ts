import { afterAll, beforeAll, describe, expect, test } from "bun:test";
import type { SQL } from "bun";
import { resolve } from "node:path";
import { eddnStatusFeed, eddnStatusReader } from "../src/eddn-status";
import { parseExact, type EddnStatusFeed } from "../src/next/feeds";
import { postgresAvailable, startCluster } from "./postgres-cluster";

const database = "edda_test_ui_eddn";
const migration = resolve(import.meta.dir, "../../../migrations/0058_galaxy_eddn_worker_status.sql");
let cluster: Awaited<ReturnType<typeof startCluster>> | undefined;
let pool: SQL;

// A new feed for each read, so no result is reused.
const body = async (from = pool) => (await eddnStatusFeed(eddnStatusReader(from))()).body;
const read = async (from = pool) => parseExact<EddnStatusFeed>(await body(from));

describe.skipIf(!postgresAvailable)("EDDN status on an isolated PostgreSQL (needs initdb and postgres on PATH or EDDA_UI_PG_BIN)", () => {
	beforeAll(async () => {
		cluster = await startCluster(database);
		pool = cluster.connect(database);
	}, 30_000);

	afterAll(async () => {
		try { await pool?.close(); } finally { await cluster?.close(); }
	});

	test("reports the migration, an empty table, workers with database ages, and refused or slow reads", async () => {
		expect((await read()).status).toBe("migration_required");
		await pool.unsafe("CREATE SCHEMA edda_galaxy");
		expect((await read()).status).toBe("migration_required");
		await pool.file(migration);
		expect((await read()).status).toBe("no_worker_status");

		// The listener's time is the worker's own text, so it can be malformed.
		await pool.unsafe(`INSERT INTO edda_galaxy.eddn_worker_status
			(host, root, scope_hash, ack, captured_through, listener, started_at, updated_at) VALUES
			('worker-a', '/spool', 'scope', 9007199254740993, 9007199254741003, jsonb_build_object(
				'channel_dropped_messages', 2, 'big', 9007199254740993,
				'last_durable_at', to_char((clock_timestamp() - interval '40 s') AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS.US"Z"')),
				clock_timestamp() - interval '1 h', clock_timestamp() - interval '30 s'),
			('worker-b', '/spool', 'scope', 1, 1, '{"last_durable_at":"not a time"}', clock_timestamp(), clock_timestamp() - interval '2 min'),
			('worker-c', '/spool', 'scope', 1, 4, NULL, clock_timestamp(), clock_timestamp() - interval '3 min')`);
		const text = await body();
		expect(text).toContain('"big": 9007199254740993');
		const { status, workers } = parseExact<EddnStatusFeed>(text);
		expect(status).toBe("available");
		expect(workers!.map(worker => [worker.host, worker.pending])).toEqual([["worker-a", "10"], ["worker-b", "0"], ["worker-c", "3"]]);
		const [live, malformed, silent] = workers!;
		expect(live).toMatchObject({ ack: "9007199254740993", captured_through: "9007199254741003", listener: { channel_dropped_messages: 2 } });
		expect(Number.isFinite(Date.parse(live.updated_at))).toBe(true);
		expect(live.sample_age_seconds).toBeGreaterThanOrEqual(30);
		expect(live.sample_age_seconds).toBeLessThan(35);
		expect(live.last_durable_age_seconds! - live.sample_age_seconds).toBeCloseTo(10, 0);
		expect(malformed.last_durable_age_seconds).toBeNull();
		expect(silent).toMatchObject({ listener: null, last_durable_age_seconds: null });

		// A column this server does not know passes through.
		await pool.unsafe(`ALTER TABLE edda_galaxy.eddn_worker_status ADD COLUMN outcomes jsonb;
			UPDATE edda_galaxy.eddn_worker_status SET outcomes = '{"spool":{"bytes":450,"quota_bytes":1000,"file_bytes":9007199254740993}}' WHERE host = 'worker-a'`);
		const extended = (await read()).workers!;
		expect(extended[0].outcomes).toEqual({ spool: { bytes: 450, quota_bytes: 1000, file_bytes: "9007199254740993" } });
		expect(extended[1].outcomes).toBeNull();

		// Only the eight newest rows are read.
		await pool.unsafe(`INSERT INTO edda_galaxy.eddn_worker_status (host, root, scope_hash, ack, captured_through, started_at, updated_at)
			SELECT 'extra-' || n, '/spool', 'scope', 0, 0, clock_timestamp(), clock_timestamp() - n * interval '1 day' FROM generate_series(1, 9) n`);
		expect((await read()).workers!.map(worker => worker.host))
			.toEqual(["worker-a", "worker-b", "worker-c", "extra-1", "extra-2", "extra-3", "extra-4", "extra-5"]);

		// The migration grants nobody access: a login needs USAGE and SELECT.
		await pool.unsafe("CREATE ROLE edda_fixture_reader LOGIN");
		const reader = cluster!.connect(database, 1, "edda_fixture_reader");
		try {
			expect((await read(reader)).status).toBe("unavailable");
			await pool.unsafe("GRANT USAGE ON SCHEMA edda_galaxy TO edda_fixture_reader");
			expect((await read(reader)).status).toBe("unavailable");
			await pool.unsafe("GRANT SELECT ON edda_galaxy.eddn_worker_status TO edda_fixture_reader");
			expect((await read(reader)).status).toBe("available");
		} finally {
			await reader.close();
		}

		// A read blocked behind a lock ends at the statement timeout.
		const locker = cluster!.connect(database, 1);
		try {
			const locked = Promise.withResolvers<void>();
			const release = Promise.withResolvers<void>();
			const transaction = locker.begin(async tx => {
				await tx`LOCK TABLE edda_galaxy.eddn_worker_status IN ACCESS EXCLUSIVE MODE`;
				locked.resolve();
				await release.promise;
			});
			await locked.promise;
			const started = performance.now();
			const { status } = await read();
			const elapsed = performance.now() - started;
			release.resolve();
			await transaction;
			expect(status).toBe("unavailable");
			expect(elapsed).toBeGreaterThan(700);
			expect(elapsed).toBeLessThan(1900);
		} finally {
			await locker.close();
		}
	});
});
