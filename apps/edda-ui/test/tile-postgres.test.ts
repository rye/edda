import { afterAll, beforeAll, describe, expect, test } from "bun:test";
import { SQL } from "bun";
import { randomBytes } from "node:crypto";
import { closeSync, openSync } from "node:fs";
import { access, mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { explorerFeeds, explorerReader } from "../src/explorer";
import { parseExact } from "../src/next/feeds";
import { parseExplorerFeed } from "../src/next/explorer/tile-format";

// A disposable cluster on a private Unix socket, with no TCP listener.
const pg = (name: string) => process.env.EDDA_UI_PG_BIN ? join(process.env.EDDA_UI_PG_BIN, name) : name;
const available = ["initdb", "postgres"].every(name => Bun.which(pg(name)) !== null);
const migration = resolve(import.meta.dir, "../../../migrations/0057_galaxy_explorer_tile.sql");
const user = "edda_fixture_user";
const port = 54_329;
const env = { PATH: process.env.PATH ?? "", LC_ALL: "C", TZ: "UTC" };
let directory: string;
let postgres: ReturnType<typeof Bun.spawn> | undefined;
let pool: SQL;

function logged(command: string[], log: string) {
	const fd = openSync(log, "w", 0o600);
	try {
		return Bun.spawn(command, { cwd: directory, env, stdin: "ignore", stdout: fd, stderr: fd });
	} finally {
		closeSync(fd);
	}
}

const connect = (database: string, max = 2) => new SQL({
	url: "postgres://localhost/", path: directory, port, database, username: user,
	password: () => "", tls: "disable", max, connectionTimeout: 2,
});

async function manifest() {
	return (await explorerFeeds(explorerReader(pool)).manifest(false)).text();
}

describe.skipIf(!available)("explorer feeds on an isolated PostgreSQL (needs initdb and postgres on PATH or EDDA_UI_PG_BIN)", () => {
	beforeAll(async () => {
		directory = await mkdtemp(join(tmpdir(), "edda-ui-pg-"));
		const cluster = join(directory, "cluster");
		const init = logged([pg("initdb"), "-A", "trust", "--no-locale", "-E", "UTF8", "-U", user, "-D", cluster], join(directory, "init.log"));
		if (await init.exited !== 0) throw new Error("fixture initdb failed");
		postgres = logged([pg("postgres"), "-D", cluster, "-p", String(port), "-k", directory, "-c", "listen_addresses=",
			"-c", "timezone=UTC", "-c", "fsync=off"], join(directory, "postgres.log"));
		const admin = connect("postgres", 1);
		try {
			for (let attempt = 0; ; attempt++) {
				if (postgres.exitCode !== null) throw new Error(`fixture exited early (status ${postgres.exitCode})`);
				try {
					await access(join(directory, `.s.PGSQL.${port}`));
					await admin`SELECT 1`;
					break;
				} catch (error) {
					if (attempt > 200) throw error;
					await Bun.sleep(50);
				}
			}
			await admin.unsafe("CREATE DATABASE edda_test_ui_explorer");
		} finally {
			await admin.close();
		}
		pool = connect("edda_test_ui_explorer");
	}, 30_000);

	afterAll(async () => {
		try { await pool?.close(); } finally {
			if (postgres && postgres.exitCode === null) {
				postgres.kill("SIGINT");
				const timer = setTimeout(() => postgres!.kill("SIGKILL"), 5000);
				try { await postgres.exited; } finally { clearTimeout(timer); }
			}
			if (directory) await rm(directory, { recursive: true, force: true });
		}
	});

	test("reports the migration, build and newest ready generation, and round-trips tiles", async () => {
		const feeds = () => explorerFeeds(explorerReader(pool));
		expect(await manifest()).toBe('{"status":"migration_required"}');
		await pool.unsafe("CREATE SCHEMA edda_galaxy");
		expect(await manifest()).toBe('{"status":"migration_required"}');
		expect((await feeds().tile("1/0/0/0", false)).status).toBe(404);
		await pool.file(migration);
		expect(await manifest()).toBe('{"status":"not_built"}');
		expect((await feeds().tile("1/0/0/0", false)).status).toBe(404);

		await pool`INSERT INTO edda_galaxy.explorer_generation (generation, started_at, completed_at, format, status, manifest) VALUES
			(3, '2026-11-01 00:00:00+00', '2026-11-01 01:00:00+00', 1, 'ready', '{"older":true}'),
			(9007199254740993, '2026-12-01 00:00:00.25+00', '2026-12-01 02:30:00+00', 2, 'ready',
				'{"systems":"47000000","big":9007199254740993,"y":{"min":-5000.5}}'),
			(9007199254740994, '2026-12-02 00:00:00+00', NULL, 2, 'building', '{}')`;
		const body = await manifest();
		expect(body).toBe('{"status":"available","generation":"9007199254740993","format":2,' +
			'"started_at":"2026-12-01T00:00:00.250000Z","completed_at":"2026-12-01T02:30:00.000000Z",' +
			'"manifest":{"y": {"min": -5000.5}, "big": 9007199254740993, "systems": "47000000"}}');
		expect(JSON.parse(body).generation).toBe("9007199254740993");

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

		// A read blocked behind a lock ends at the statement timeout.
		const locker = connect("edda_test_ui_explorer", 1);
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
		// The statements edda-galaxy-sync explorer-tiles build issues to start, publish and prune.
		await pool.unsafe("CREATE DATABASE edda_test_ui_explorer_swap");
		const swap = connect("edda_test_ui_explorer_swap");
		try {
			await swap.unsafe("CREATE SCHEMA edda_galaxy");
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
