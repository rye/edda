import { afterAll, beforeAll, describe, expect, test } from "bun:test";
import { openSync, closeSync } from "node:fs";
import { access, mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { join, resolve } from "node:path";
import { dashboardSource } from "../src/config";
import { start } from "../src/server";

const enabled = process.env.EDDA_UI_PARITY === "1";
const background = process.env.EDDA_UI_FIXTURE_BACKGROUND === "1";
const buildTimeout = background ? 30 * 60_000 : 4 * 60_000;
const repo = resolve(import.meta.dir, "../../..");
const database = { name: "edda_test_ui_parity", user: "edda_fixture_user", host: "127.0.0.1", port: 0 };
const imports = "/v1/dashboard/galaxy/imports";
const feeds = ["/v1/dashboard/galaxy/write-timing", "/v1/dashboard/galaxy/coverage", imports];
const token = "synthetic-parity-reader-token";
const headers = { authorization: `Bearer ${token}` };
const fixtureEnv = { PATH: process.env.PATH ?? "", LC_ALL: "C", TZ: "UTC" };
let directory: string;
let postgres: ReturnType<typeof Bun.spawn>;
let rust: ReturnType<typeof Bun.spawn>;
let localRust: ReturnType<typeof Bun.spawn>;
let syncDir: string;
let ui: Awaited<ReturnType<typeof start>>;
let upstream: URL;
let localBase: URL;
let readerFile: string;
const fixturePorts: number[] = [];
const pgEnvironment = ["PGHOSTADDR", "PGHOST", "PGPORT", "PGPASSFILE", "PGSSLMODE"] as const;
const originalPgEnvironment = new Map(pgEnvironment.map(key => [key, process.env[key]]));

function pg(name: string) {
	return process.env.EDDA_UI_PG_BIN ? join(process.env.EDDA_UI_PG_BIN, name) : name;
}

function fixtureCommand(command: string[]) {
	return background
		? ["nice", "-n", "15", "taskpolicy", "-b", ...command] : command;
}

function logged(command: string[], log: string) {
	const fd = openSync(log, "w", 0o600);
	try {
		return Bun.spawn(fixtureCommand(command), { cwd: directory, env: fixtureEnv, stdin: "ignore", stdout: fd, stderr: fd });
	} finally {
		closeSync(fd);
	}
}

async function waitFor<T>(fn: () => Promise<T | undefined>, proc: ReturnType<typeof Bun.spawn>) {
	for (let attempt = 0; attempt < 120; attempt++) {
		if (proc.exitCode !== null) throw new Error(`fixture exited early (status ${proc.exitCode})`);
		try {
			const result = await fn();
			if (result !== undefined) return result;
		} catch { /* Wait for fixture readiness. */ }
		await Bun.sleep(50);
	}
	throw new Error("fixture did not become ready");
}

async function psql(...args: string[]) {
	const proc = Bun.spawn(fixtureCommand([pg("psql"), "-X", "--no-password", "-qAt", "-v", "ON_ERROR_STOP=1",
		"-h", database.host, "-p", String(database.port), "-U", database.user, ...args]),
	{ env: fixtureEnv, stdout: "pipe", stderr: "ignore" });
	const output = await new Response(proc.stdout).text();
	if (await proc.exited !== 0) throw new Error("fixture SQL failed");
	return output.trim();
}

async function stop(proc: ReturnType<typeof Bun.spawn> | undefined) {
	if (!proc || proc.exitCode !== null) return;
	proc.kill("SIGINT");
	const timer = setTimeout(() => proc.kill("SIGKILL"), 2000);
	try { await proc.exited; } finally { clearTimeout(timer); }
}

// Replace numeric primitives with their original JSON source before sorting object
// keys. Comparing the resulting bytes preserves integers and decimal scale.
function canonical(text: string) {
	const value = JSON.parse(text, (key: string, value: unknown, context?: { source?: string }) =>
		typeof value === "number" && key !== "items_per_second" ? { "$numeric": context!.source } : value);
	// Each server records its own request time. Checkpoint mtime and all other fields must match.
	delete value.sampled_at_unix;
	return JSON.stringify(value, (_key, value) => {
		if (value && typeof value === "object" && !Array.isArray(value)) {
			return Object.fromEntries(Object.keys(value).sort().map(key => [key, value[key]]));
		}
		return value;
	});
}

describe.skipIf(!enabled)("throwaway Postgres and Rust API parity (set EDDA_UI_PARITY=1 to run)", () => {
	beforeAll(async () => {
		directory = await mkdtemp("/tmp/edda-ui-pg-");
		delete process.env.PGHOSTADDR;
		process.env.PGHOST = directory;
		process.env.PGPASSFILE = join(directory, "pgpass");
		process.env.PGSSLMODE = "disable";
		const env = {
			...fixtureEnv,
			CARGO_TARGET_DIR: join(repo, "target"),
			CARGO_BUILD_BUILD_DIR: join(repo, "target/build-dir"),
			CARGO_BUILD_JOBS: process.env.CARGO_BUILD_JOBS ?? "2",
			CARGO_PROFILE_DEV_DEBUG: process.env.CARGO_PROFILE_DEV_DEBUG,
			CARGO_INCREMENTAL: process.env.CARGO_INCREMENTAL,
			RUSTUP_HOME: process.env.RUSTUP_HOME,
			CARGO_HOME: process.env.CARGO_HOME,
			RUSTC_WRAPPER: "",
		};
		const build = Bun.spawn(fixtureCommand(["cargo", "build", "--locked", "-p", "edda-ingest-api", "--bin", "edda-ingest-api"]),
			{ cwd: repo, env, stdout: "inherit", stderr: "inherit", signal: AbortSignal.timeout(buildTimeout) });
		if (await build.exited !== 0) throw new Error("isolated Rust API build failed");
		const cluster = join(directory, "cluster");
		const init = logged([pg("initdb"), "-A", "trust", "--no-locale", "-E", "UTF8", "-U", database.user, "-D", cluster],
			join(directory, "init.log"));
		if (await init.exited !== 0) throw new Error("fixture initdb failed");
		do {
			const temporary = Bun.serve({ hostname: "127.0.0.1", port: 0, fetch: () => new Response() });
			database.port = temporary.port!;
			await temporary.stop(true);
		} while ([5432, 55432, 8733, 8740].includes(database.port));
		fixturePorts.push(database.port);
		process.env.PGPORT = String(database.port);
		postgres = logged([pg("postgres"), "-D", cluster, "-h", "127.0.0.1", "-p", String(database.port),
			"-k", directory, "-c", "timezone=UTC"], join(directory, "postgres.log"));
		await waitFor(async () => {
			await access(join(directory, `.s.PGSQL.${database.port}`));
			return psql("-d", "postgres", "-c", "SELECT 1");
		}, postgres);
		await psql("-d", "postgres", "-c", "CREATE DATABASE edda_test_ui_parity");
		const collector = join(directory, "collector.token");
		const reader = readerFile = join(directory, "reader.token");
		await writeFile(collector, "synthetic-parity-collector-token", { mode: 0o600 });
		await writeFile(reader, token, { mode: 0o600 });
		syncDir = join(directory, "sync");
		await mkdir(join(syncDir, "imports"), { recursive: true });
		await writeFile(join(syncDir, "imports", "fixture.json"),
			'{"ordinal":18446744073709551615,"complete":false,"selected":5}');
		await writeFile(join(syncDir, "imports", "séquence.json"), '[10,2,null,null,false,null,"fixture"]');
		await writeFile(join(syncDir, "imports", "duplicate.json"), '{"ordinal":1,"ordinal":2}');
		async function launch(label: string, options: string[]) {
			const log = join(directory, `${label}.log`);
			const proc = logged([join(repo, "target/debug/edda-ingest-api"), "--no-config", "--bind", "127.0.0.1:0",
				"--data-dir", join(directory, label), "--collector-id", "fixture",
				"--token-file", collector, "--reader-token-file", reader, "--dashboard-sync-dir", syncDir, ...options], log);
			if (label === "rust") rust = proc;
			else localRust = proc;
			const address = await waitFor(async () =>
				/listening on (127\.0\.0\.1:\d+)/.exec(await Bun.file(log).text())?.[1], proc);
			const base = new URL(`http://${address}`);
			fixturePorts.push(Number(base.port));
			await waitFor(async () => (await fetch(new URL("/health/ready", base), { signal: AbortSignal.timeout(100) })).ok || undefined, proc);
			return base;
		}
		upstream = await launch("rust", ["--dashboard-database", database.name, "--dashboard-maintenance-user", database.user,
			"--dashboard-database-host", database.host, "--dashboard-database-port", String(database.port)]);
		const config = {
			database, upstream, hostname: "127.0.0.1", port: 0,
			dashboardDir: dashboardSource, dashboardSyncDir: syncDir, trustedDevices: false, readerTokenFile: reader,
			// Keep the comparison independent of runner load; the timeout itself is unit-tested.
			scanTimeoutMs: 60_000,
		};
		const empty = await start(config);
		fixturePorts.push(empty.server.port!);
		try {
			for (const path of feeds) {
				const response = await fetch(new URL(path, empty.server.url), { headers });
				const body = await response.json();
				expect(body.status).toBe("migration_required");
				if (path === imports) {
					expect(body.database_bytes).toBeGreaterThan(0);
					expect(body.local.imports).toContainEqual(expect.objectContaining({ name: "fixture.json", status: "available" }));
				}
			}
		} finally {
			await empty.close();
		}
		const apply = (...args: string[]) => psql("-d", database.name, ...args);
		await apply("-c", "CREATE SCHEMA edda_galaxy", "-f", join(repo, "migrations/0044_galaxy_import_progress.sql"),
			"-f", join(repo, "migrations/0045_galaxy_write_timing.sql"),
			"-f", join(repo, "migrations/0052_galaxy_maintenance.sql"));
		await apply("-c", `
			INSERT INTO edda_galaxy.import_progress
				(root, scope_hash, observed_at, source, ordinal, selected, outside, deferred,
					complete, source_position, source_total, database_bytes)
			VALUES ('fixture', 'scope', date_trunc('minute', now()) - interval '2 minutes',
					'synthetic', 9007199254740993, 2, 3, 0, false, 100, 1000, 4567),
				('fixture', 'scope', date_trunc('minute', now()) - interval '1 minute',
					'synthetic', 9007199254741593, 202, 403, 0, false, 400, 1000, 5678);
			-- One older source per remaining classification.
			INSERT INTO edda_galaxy.import_progress
				(root, scope_hash, observed_at, source, ordinal, selected, outside, deferred, complete)
			VALUES ('fixture', 'scope', now() - interval '2 days', 'finished', 10, 1, 0, 0, false),
				('fixture', 'scope', now() - interval '1 day', 'finished', 20, 2, 0, 0, true),
				('fixture', 'scope', now() - interval '1 day', 'abandoned', 5, 1, 0, 0, false),
				('fixture', 'scope', now() - interval '1 day', 'halted', 5, 1, 0, 0, false);
			INSERT INTO edda_galaxy.maintenance_status (phase, tier, etag, ordinal, chain_state)
			VALUES ('idle', 'month', '"fixture"', 9007199254740993, jsonb_build_object(
				'scope_hash', 'scope', 'chain', jsonb_build_object('covered_until', now() - interval '12 hours'),
				'generations', jsonb_build_array(jsonb_build_object('artifact', 'abandoned', 'kind', 'month',
					'complete', false, 'nominal_cutoff', now() - interval '2 days'))));
			INSERT INTO edda_galaxy.write_timing
			SELECT finish - interval '1 minute', finish, 'fixture', 'source', 'import', 'stage',
				100, 17, 9007199254740993, 9007199254740993, 3, 15, 0,
				ARRAY[0,0,50,40,5,4,1]::bigint[] || array_fill(0::bigint, ARRAY[25])
			FROM (SELECT date_trunc('minute', now()) - interval '5 minutes' AS finish) AS bounds;
			INSERT INTO edda_galaxy.coverage_snapshot (kind, root, source, ordinal, observed_at, complete, data)
			VALUES ('import', 'fixture', 'synthetic', 9007199254740993, '2026-01-01 UTC', true,
				'{"bigint":9007199254740993,"numeric":12345678901234567890.1234567890}');
		`);
		localBase = await launch("local-rust", []);
		ui = await start(config);
		fixturePorts.push(ui.server.port!);
	}, buildTimeout + 60_000);

	afterAll(async () => {
		for (const [key, value] of originalPgEnvironment) {
			if (value === undefined) delete process.env[key];
			else process.env[key] = value;
		}
		try { await ui?.close(); } finally {
			try { await Promise.all([stop(rust), stop(localRust)]); } finally {
				try { await stop(postgres); } finally {
					if (directory) await rm(directory, { recursive: true, force: true });
				}
			}
		}
		// Only report fixture ports, which are bound explicitly to loopback.
		const listeners = Bun.which("lsof");
		if (listeners && fixturePorts.length) {
			const check = Bun.spawnSync([listeners, "-nP", "-sTCP:LISTEN",
				...fixturePorts.flatMap(port => [`-iTCP:${port}`])], { stderr: "ignore" });
			expect(check.stdout.toString()).toBe("");
		}
	});

	for (const path of feeds) {
		test(`matches Rust with exact numeric JSON for ${path}`, async () => {
			const [native, original] = await Promise.all([ui.server.url, upstream].map(base =>
				fetch(new URL(path, base), { headers })));
			expect(native.status).toBe(200);
			expect(original.status).toBe(200);
			for (const name of ["cache-control", "content-security-policy", "x-content-type-options", "referrer-policy"]) {
				expect(native.headers.get(name)).toBe(original.headers.get(name));
			}
			const [actual, expected] = await Promise.all([native.text(), original.text()]);
			expect(actual).toContain("9007199254740993");
			const payload = JSON.parse(actual);
			expect(payload.sampled_at_unix).toBeGreaterThan(0);
			if (path === imports) {
				expect(payload.status).toBe("available");
				expect(payload.database_bytes).toBeGreaterThan(0);
				expect(payload.imports[0].latest.items_per_second).toBe(10);
				expect(Object.fromEntries(payload.imports.map((row: { source: string; classification: string }) =>
					[row.source, row.classification]))).toEqual({
					synthetic: "active", finished: "complete", abandoned: "superseded", halted: "stopped",
				});
				expect(payload.maintenance.phase).toBe("idle");
				expect(payload.local).toBeUndefined();
			}
			if (path.endsWith("/write-timing")) {
				for (const point of [payload.phases[0].latest, payload.phases[0].trend[0]]) {
					expect(point).toMatchObject({ p50_micros: 3, p90_micros: 7, p95_micros: 15, p99_micros: 31 });
				}
			}
			expect(canonical(actual)).toBe(canonical(expected));
			const again = await fetch(new URL(path, ui.server.url), { headers });
			expect(await again.text()).toBe(actual);
			expect(await psql("-d", database.name, "-c",
				"SELECT DISTINCT application_name FROM pg_stat_activity WHERE application_name='edda-ui-dashboard'"))
				.toBe("edda-ui-dashboard");
		});
	}

	test("uses PGHOST and PGPORT for a local Unix socket when the UI database group omits them", async () => {
		const socketUi = await start({
			database: { name: database.name, user: database.user },
			hostname: "127.0.0.1", port: 0, dashboardDir: dashboardSource, trustedDevices: true,
		});
		fixturePorts.push(socketUi.server.port!);
		try {
			const response = await fetch(new URL(feeds[1], socketUi.server.url));
			expect(response.status).toBe(200);
			const payload = await response.text();
			expect(payload).toContain('"status":"available"');
			expect(payload).toContain("9007199254740993");
		} finally {
			await socketUi.close();
		}
	});

	test("serves the query performance report to a login that can read only its tables", async () => {
		const apply = (...args: string[]) => psql("-d", database.name, ...args);
		async function read() {
			// A new server each time, because a server reuses a result for 20 s.
			const reportUi = await start({
				database: { ...database, user: "edda_fixture_report" },
				hostname: "127.0.0.1", port: 0, dashboardDir: dashboardSource, trustedDevices: true,
			});
			fixturePorts.push(reportUi.server.port!);
			try {
				return await (await fetch(new URL("/v1/dashboard/galaxy/query-performance", reportUi.server.url))).text();
			} finally {
				await reportUi.close();
			}
		}
		await apply("-c", "CREATE ROLE edda_fixture_report LOGIN");
		expect(JSON.parse(await read()).status).toBe("permission_required");
		await apply("-c", "GRANT USAGE ON SCHEMA edda_galaxy TO edda_fixture_report");
		expect(JSON.parse(await read()).status).toBe("migration_required");
		await apply("-f", join(repo, "migrations/0060_galaxy_query_performance.sql"));
		expect(JSON.parse(await read()).status).toBe("permission_required");
		await apply("-c", `
			GRANT SELECT ON edda_galaxy.query_statement, edda_galaxy.query_component, edda_galaxy.query_window,
				edda_galaxy.query_window_summary, edda_galaxy.query_finding, edda_galaxy.query_collector_status
				TO edda_fixture_report;
		`);
		expect(JSON.parse(await read())).toMatchObject({
			status: "available", report: { hours: 24, windows: 0, collector: { state: "never_ran" }, findings: [], statements: [] },
		});
		await apply("-c", `
			INSERT INTO edda_galaxy.query_statement (query_id, first_seen, last_seen, text)
			VALUES (-9007199254740993, now(), now(), 'SELECT ?');
			INSERT INTO edda_galaxy.query_window (window_start, window_end, query_id, calls, total_ms, rows, shared_hit_blocks,
				shared_read_blocks, read_ms, temp_read_blocks, temp_written_blocks, wal_bytes, running_samples, lock_wait_samples, toplevel)
			VALUES (now() - interval '5 minutes', now(), -9007199254740993, 9007199254740993, 10, 0, 0, 0, 0, 0, 1, 0, 0, 0, true);
		`);
		const body = await read();
		expect(body).toContain('"calls": 9007199254740993');
		expect(JSON.parse(body).report.statements).toEqual([expect.objectContaining({
			query_id: "-9007199254740993", text: "SELECT ?", temp_written_bytes: 8192, components: [], ad_hoc: true,
		})]);
	});

	test("serves the Rust legacy shell with one external Bun bridge added", async () => {
		const [shell, rustShell] = await Promise.all([
			fetch(new URL("/dashboard", ui.server.url)),
			fetch(new URL("/dashboard", upstream)),
		]);
		const bridge = '<script src="/next/legacy-bridge.js" defer></script>';
		const actual = await shell.text();
		expect(actual.split(bridge)).toHaveLength(2);
		expect(actual.replace(bridge, "")).toBe(await rustShell.text());
	});

	test("proxies capture status with the same reader authorization as Rust", async () => {
		const path = "/v1/dashboard/eddn/capture";
		for (const base of [ui.server.url, upstream]) {
			const anonymous = await fetch(new URL(path, base));
			expect(anonymous.status).toBe(401);
			const response = await fetch(new URL(path, base), { headers });
			expect(response.status).toBe(200);
			expect(response.headers.get("cache-control")).toBe("no-store");
			expect(await response.json()).toBeNull();
		}
	});

	test("matches Rust for a local scan with no configured database", async () => {
		const localUi = await start({
			hostname: "127.0.0.1", port: 0, dashboardDir: dashboardSource, dashboardSyncDir: syncDir,
			readerTokenFile: readerFile, trustedDevices: false,
		});
		fixturePorts.push(localUi.server.port!);
		async function poll() {
			const responses = await Promise.all([localUi.server.url, localBase].map(base =>
				fetch(new URL(imports, base), { headers })));
			for (const response of responses) expect(response.status).toBe(200);
			const [actual, expected] = await Promise.all(responses.map(response => response.text()));
			expect(canonical(actual)).toBe(canonical(expected));
			return actual;
		}
		try {
			const actual = await poll();
			expect(actual).toContain("18446744073709551615");
			const local = JSON.parse(actual).local;
			expect(local.imports).toContainEqual(expect.objectContaining({ name: "fixture.json", items_per_second: null }));
			expect(local.imports).toContainEqual(expect.objectContaining({ name: "duplicate.json", status: "unavailable" }));
			await writeFile(join(syncDir, "imports", "séquence.json"), '[5,1,null,null,false,null,"fixture"]');
			const second = JSON.parse(await poll()).local.imports;
			expect(second).toContainEqual(expect.objectContaining({ name: "fixture.json", items_per_second: 0, restarted: false }));
			expect(second).toContainEqual(expect.objectContaining({ name: "séquence.json", items_per_second: null, restarted: true }));
		} finally {
			await localUi.close();
		}
	});
});
