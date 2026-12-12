import { afterAll, beforeAll, describe, expect, test } from "bun:test";
import { openSync, closeSync } from "node:fs";
import { access, mkdtemp, rm, writeFile } from "node:fs/promises";
import { join, resolve } from "node:path";
import { dashboardSource } from "../src/config";
import { start } from "../src/server";

const enabled = process.env.EDDA_UI_PARITY === "1";
const repo = resolve(import.meta.dir, "../../..");
const database = { name: "edda_fixture", user: "edda_fixture_user", host: "127.0.0.1", port: 0 };
const feeds = ["/v1/dashboard/galaxy/write-timing", "/v1/dashboard/galaxy/coverage"];
const token = "synthetic-parity-reader-token";
const headers = { authorization: `Bearer ${token}` };
const fixtureEnv = { PATH: process.env.PATH ?? "", LC_ALL: "C", TZ: "UTC" };
let directory: string;
let postgres: ReturnType<typeof Bun.spawn>;
let rust: ReturnType<typeof Bun.spawn>;
let ui: Awaited<ReturnType<typeof start>>;
let upstream: URL;
const fixturePorts: number[] = [];
const pgEnvironment = ["PGHOSTADDR", "PGHOST", "PGPORT", "PGPASSFILE", "PGSSLMODE"] as const;
const originalPgEnvironment = new Map(pgEnvironment.map(key => [key, process.env[key]]));

function pg(name: string) {
	return process.env.EDDA_UI_PG_BIN ? join(process.env.EDDA_UI_PG_BIN, name) : name;
}

function logged(command: string[], log: string) {
	const fd = openSync(log, "w", 0o600);
	try {
		return Bun.spawn(command, { cwd: directory, env: fixtureEnv, stdin: "ignore", stdout: fd, stderr: fd });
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
	const proc = Bun.spawn([pg("psql"), "-X", "--no-password", "-qAt", "-v", "ON_ERROR_STOP=1",
		"-h", database.host, "-p", String(database.port), "-U", database.user, ...args],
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
	const value = JSON.parse(text, (_key: string, value: unknown, context?: { source?: string }) =>
		typeof value === "number" ? { "$numeric": context!.source } : value);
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
			CARGO_BUILD_JOBS: "4",
			RUSTUP_HOME: process.env.RUSTUP_HOME,
			CARGO_HOME: process.env.CARGO_HOME,
			RUSTC_WRAPPER: "",
		};
		const build = Bun.spawn(["cargo", "build", "--locked", "-p", "edda-ingest-api", "--bin", "edda-ingest-api"],
			{ cwd: repo, env, stdout: "inherit", stderr: "inherit" });
		if (await build.exited !== 0) throw new Error("isolated Rust API build failed");
		const cluster = join(directory, "cluster");
		const init = logged([pg("initdb"), "-A", "trust", "--no-locale", "-E", "UTF8", "-U", database.user, "-D", cluster],
			join(directory, "init.log"));
		if (await init.exited !== 0) throw new Error("fixture initdb failed");
		do {
			const temporary = Bun.serve({ hostname: "127.0.0.1", port: 0, fetch: () => new Response() });
			database.port = temporary.port!;
			await temporary.stop(true);
		} while (database.port === 55432);
		fixturePorts.push(database.port);
		process.env.PGPORT = String(database.port);
		postgres = logged([pg("postgres"), "-D", cluster, "-h", "127.0.0.1", "-p", String(database.port),
			"-k", directory, "-c", "timezone=UTC"], join(directory, "postgres.log"));
		await waitFor(async () => {
			await access(join(directory, `.s.PGSQL.${database.port}`));
			return psql("-d", "postgres", "-c", "SELECT 1");
		}, postgres);
		await psql("-d", "postgres", "-c", "CREATE DATABASE edda_fixture");
		const collector = join(directory, "collector.token");
		const reader = join(directory, "reader.token");
		await writeFile(collector, "synthetic-parity-collector-token", { mode: 0o600 });
		await writeFile(reader, token, { mode: 0o600 });
		const log = join(directory, "rust.log");
		rust = logged([join(repo, "target/debug/edda-ingest-api"), "--no-config", "--bind", "127.0.0.1:0",
			"--data-dir", join(directory, "data"), "--collector-id", "fixture", "--token-file", collector, "--reader-token-file", reader,
			"--dashboard-database", database.name, "--dashboard-maintenance-user", database.user,
			"--dashboard-database-host", database.host, "--dashboard-database-port", String(database.port)], log);
		const address = await waitFor(async () =>
			/listening on (127\.0\.0\.1:\d+)/.exec(await Bun.file(log).text())?.[1], rust);
		upstream = new URL(`http://${address}`);
		fixturePorts.push(Number(upstream.port));
		await waitFor(async () => (await fetch(new URL("/health/ready", upstream), { signal: AbortSignal.timeout(100) })).ok || undefined, rust);
		const config = {
			database, upstream, hostname: "127.0.0.1", port: 0,
			dashboardDir: dashboardSource, trustedDevices: false, readerTokenFile: reader,
		};
		const empty = await start(config);
		fixturePorts.push(empty.server.port!);
		try {
			for (const path of feeds) {
				const response = await fetch(new URL(path, empty.server.url), { headers });
				expect((await response.json()).status).toBe("migration_required");
			}
		} finally {
			await empty.close();
		}
		const apply = (...args: string[]) => psql("-d", database.name, ...args);
		await apply("-c", "CREATE SCHEMA edda_galaxy", "-f", join(repo, "migrations/0044_galaxy_import_progress.sql"),
			"-f", join(repo, "migrations/0045_galaxy_write_timing.sql"));
		await apply("-c", `
			INSERT INTO edda_galaxy.write_timing
			SELECT finish - interval '1 minute', finish, 'fixture', 'source', 'import', 'stage',
				5, 17, 9007199254740993, 9007199254740993, 2, 4, 0,
				array_fill(0::bigint, ARRAY[31]) || 5::bigint
			FROM (SELECT date_trunc('minute', now()) - interval '5 minutes' AS finish) AS bounds;
			INSERT INTO edda_galaxy.coverage_snapshot (kind, root, source, ordinal, observed_at, complete, data)
			VALUES ('import', 'fixture', 'synthetic', 9007199254740993, '2026-01-01 UTC', true,
				'{"bigint":9007199254740993,"numeric":12345678901234567890.1234567890}');
		`);
		ui = await start(config);
		fixturePorts.push(ui.server.port!);
	}, 240_000);

	afterAll(async () => {
		for (const [key, value] of originalPgEnvironment) {
			if (value === undefined) delete process.env[key];
			else process.env[key] = value;
		}
		try { await ui?.close(); } finally {
			try { await stop(rust); } finally {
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
			expect(JSON.parse(actual).sampled_at_unix).toBeGreaterThan(0);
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

	test("serves the legacy shell and proxies Rust-only imports", async () => {
		const [shell, rustShell] = await Promise.all([
			fetch(new URL("/dashboard", ui.server.url)),
			fetch(new URL("/dashboard", upstream)),
		]);
		expect(await shell.text()).toBe(await rustShell.text());
		const imports = await fetch(new URL("/v1/dashboard/galaxy/imports", ui.server.url), { headers });
		const rustImports = await fetch(new URL("/v1/dashboard/galaxy/imports", upstream), { headers });
		expect(imports.status).toBe(200);
		expect(canonical(await imports.text())).toBe(canonical(await rustImports.text()));
	});
});
