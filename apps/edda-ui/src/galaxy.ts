import { SQL } from "bun";
import { existsSync } from "node:fs";
import { open } from "node:fs/promises";
import { homedir } from "node:os";
import { join, resolve } from "node:path";
import { dashboardSource, performanceReport, portNumber, type DatabaseConfig } from "./config";
import { densityFeed, densityPath } from "./density";
import { eddnStatusFeed, eddnStatusPath, eddnStatusReader } from "./eddn-status";
import { explorerFeeds, explorerReader, type ExplorerReader } from "./explorer";
import { checkpointFeed } from "./imports";

export function findPassword(source: string, target: readonly string[]): string | undefined {
	for (const line of source.split(/\r?\n/)) {
		if (!line || line.startsWith("#")) continue;
		// Split on unescaped colons, preserving empty fields and escaped wildcards.
		const raw = [""];
		for (let i = 0; i < line.length; i++) {
			const char = line[i];
			if (char === "\\" && i + 1 < line.length) raw[raw.length - 1] += char + line[++i];
			else if (char === ":") raw.push("");
			else raw[raw.length - 1] += char;
		}
		const unescape = (field: string) => field.replace(/\\(.)/g, "$1");
		// Like libpq, ignore fields after the password.
		if (raw.length >= 5 && target.every((value, i) => raw[i] === "*" || unescape(raw[i]) === value)) {
			return unescape(raw[4]);
		}
	}
}

export async function pgpass(path: string, target: readonly string[]) {
	try {
		const file = await open(path);
		try {
			const stat = await file.stat();
			if (stat.isFile() && (stat.mode & 0o077) === 0) return findPassword(await file.readFile("utf8"), target);
		} finally {
			await file.close();
		}
	} catch {
		// An absent or unreadable passfile supplies no password.
	}
}

export function databaseAddress(config: DatabaseConfig, env = process.env) {
	let port = config.port ?? 5432;
	if (config.port === undefined && env.PGPORT !== undefined) {
		try { port = portNumber(env.PGPORT); } catch { /* SQLx uses its default on invalid PGPORT. */ }
	}
	const host = config.host ?? (env.PGHOSTADDR || env.PGHOST ||
		["/var/run/postgresql", "/private/tmp", "/tmp"].find(dir => existsSync(join(dir, `.s.PGSQL.${port}`))) || "localhost");
	return { host, port };
}

function tlsMode(mode: string | undefined): "disable" | "allow" | "prefer" | "require" | "verify-ca" | "verify-full" {
	switch (mode) {
		case "disable":
		case "allow":
		case "require":
		case "verify-ca":
		case "verify-full":
			return mode;
		default:
			return "prefer";
	}
}

async function connect(config: DatabaseConfig) {
	const { host, port } = databaseAddress(config);
	const socket = host.startsWith("/");
	const passfile = process.env.PGPASSFILE ?? join(homedir(), ".pgpass");
	const password = await pgpass(passfile, [host, String(port), config.name, config.user])
		?? (socket ? await pgpass(passfile, ["localhost", String(port), config.name, config.user]) : undefined);
	// An explicit URL and password callback prevent Bun from taking credentials
	// from DATABASE_URL or PGPASSWORD.
	return new SQL({
		url: "postgres://localhost/",
		connection: { application_name: "edda-ui-dashboard", search_path: "pg_catalog,pg_temp", lock_timeout: 1000 },
		hostname: socket ? "localhost" : host,
		path: socket ? host : undefined,
		port,
		database: config.name,
		username: config.user,
		password: () => password ?? "",
		tls: tlsMode(process.env.PGSSLMODE),
		max: 2,
		connectionTimeout: 3,
	});
}

interface SnapshotFeed { file: string; table: string; key: string; parameters?: (string | number | null)[] }
const feeds: Record<string, SnapshotFeed> = {
	"/v1/dashboard/galaxy/imports": { file: "progress.sql", table: "edda_galaxy.import_progress", key: "imports" },
	"/v1/dashboard/galaxy/write-timing": { file: "write_timing.sql", table: "edda_galaxy.write_timing", key: "phases" },
	"/v1/dashboard/galaxy/coverage": { file: "snapshots.sql", table: "edda_galaxy.coverage_snapshot", key: "snapshots" },
	// The document `edda-galaxy-sync performance report` prints: 24 hours, 30 entries, every rule and statement.
	"/v1/dashboard/galaxy/query-performance": {
		file: performanceReport, table: "edda_galaxy.query_collector_status", key: "report", parameters: [24, 30, null, null],
	},
};
/** The login lacks a grant, which no retry will fix. */
const insufficientPrivilege = (error: unknown) => error instanceof SQL.PostgresError && error.errno === "42501";
const now = () => Math.floor(Date.now() / 1000);

export async function galaxy(database?: DatabaseConfig, syncDir?: string, scanTimeoutMs?: number, explorer?: ExplorerReader) {
	const pool = database && await connect(database);
	const local = syncDir && checkpointFeed(syncDir, undefined, scanTimeoutMs);
	const native = new Map<string, (query: URLSearchParams) => Promise<{ body: string; status?: number }>>();
	native.set(densityPath, densityFeed(pool || undefined));
	native.set(eddnStatusPath, eddnStatusFeed(pool ? eddnStatusReader(pool) : undefined));
	for (const [path, feed] of Object.entries(feeds)) {
		const sql = (await Bun.file(resolve(dashboardSource, "galaxy", feed.file)).text()).trim();
		// Cast at the wire boundary so Bun never decodes JSONB numbers as doubles.
		const progress = feed.key === "imports";
		const query = `SELECT snapshot.payload::text AS payload FROM (${sql}) AS snapshot(payload)`;
		let busy = false;
		let cache: { expires: number; body: string; fallback: boolean } | undefined;
		const snapshot = async () => {
			if (!pool) return { body: '{"status":"not_configured"}', fallback: true };
			if (busy) return { body: '{"status":"busy"}', fallback: false };
			if (cache && cache.expires > performance.now()) return cache;
			busy = true;
			let timer: ReturnType<typeof setTimeout> | undefined;
			let activeQuery: { cancel(): unknown } | undefined;
			let expired = false;
			const read = pool.begin(async tx => {
				await tx`SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY`;
				await tx`SET LOCAL statement_timeout = '5s'`;
				const sampledAt = now();
				const metadata = progress
					? tx`SELECT to_regclass(${feed.table}) IS NOT NULL AS exists,
						pg_database_size(current_database())::text AS size`
					: tx`SELECT to_regclass(${feed.table}) IS NOT NULL AS exists`;
				activeQuery = metadata;
				const [{ exists, size }] = await metadata;
				const bytes = progress ? `,"database_bytes":${size}` : "";
				if (expired) throw new Error("snapshot expired");
				if (!exists) return {
					body: `{"status":"migration_required","sampled_at_unix":${sampledAt}${bytes}}`,
					fallback: true,
				};
				let maintenance = "";
				let parameters = feed.parameters ?? [];
				if (progress) {
					parameters = [null];
					const statusAccess = tx`SELECT has_table_privilege(to_regclass('edda_galaxy.maintenance_status'), 'SELECT') AS readable`;
					activeQuery = statusAccess;
					const [{ readable }] = await statusAccess;
					if (expired) throw new Error("snapshot expired");
					if (readable) {
						const status = tx`SELECT (to_jsonb(s) - 'singleton')::text AS payload
							FROM edda_galaxy.maintenance_status s WHERE singleton`;
						activeQuery = status;
						const [row] = await status;
						if (row) {
							maintenance = `,"maintenance":${row.payload}`;
							// The shared query classifies imports from the same status row.
							parameters = [row.payload];
						}
					}
				}
				if (expired) throw new Error("snapshot expired");
				const pending = tx.unsafe(query, parameters);
				activeQuery = pending;
				const rows: { payload: string }[] = await pending;
				const payload = progress ? `[${rows.map(row => row.payload).join(",")}]` : rows[0].payload;
				return {
					body: `{"status":"available","${feed.key}":${payload}${maintenance},"sampled_at_unix":${sampledAt}${bytes}}`,
					fallback: progress && rows.length === 0,
				};
			});
			try {
				const result = await Promise.race([read, new Promise<never>((_, reject) => {
					timer = setTimeout(() => {
						expired = true;
						reject(new Error("snapshot expired"));
						activeQuery?.cancel();
					}, 8000);
				})]);
				cache = { expires: performance.now() + 20_000, ...result };
			} catch (error) {
				// The other feeds match the Rust API, which has no such status.
				const status = feed.key === "report" && insufficientPrivilege(error) ? "permission_required" : "unavailable";
				cache = { expires: performance.now() + 20_000, fallback: false, body: `{"status":"${status}","sampled_at_unix":${now()}}` };
			} finally {
				clearTimeout(timer);
				busy = false;
			}
			return cache;
		};
		native.set(path, async () => {
			const { body, fallback } = await snapshot();
			if (progress && local && fallback) return { body: `${body.slice(0, -1)},"local":${await local()}}` };
			return { body };
		});
	}
	return { native, explorer: explorerFeeds(explorer ?? (pool ? explorerReader(pool) : undefined)), close: () => pool?.close() };
}
