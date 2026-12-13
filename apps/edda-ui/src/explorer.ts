import type { SQL } from "bun";
import { json, secured } from "./http";

export const explorerPath = "/v1/dashboard/galaxy/explorer";
export const explorerTilesPrefix = `${explorerPath}/tiles/`;
export const maxExplorerLevel = 13;
export const maxQueuedTiles = 16;
const maxGeneration = (1n << 63n) - 1n;
const responseTimeoutMs = 2000;
const manifestCacheMs = 5000;
const immutable = "private, max-age=31536000, immutable";
const notConfigured = '{"status":"not_configured"}';
const migrationRequired = '{"status":"migration_required"}';
const notBuilt = '{"status":"not_built"}';
const unavailable = '{"status":"unavailable"}';

export type ExplorerGeneration = {
	generation: string;
	format: number;
	started_at: string;
	completed_at: string | null;
	/** The stored JSON text, passed through without re-encoding its numbers. */
	manifest: string;
};

export type ExplorerTile = { generation: string; level: number; x: number; z: number };

export interface ExplorerReader {
	/** The newest ready generation, "migration_required" without the tables, or undefined if none is ready. */
	generation(): Promise<ExplorerGeneration | "migration_required" | undefined>;
	/** The stored payload, or true when `head` and the row exists; undefined when absent. */
	tile(tile: ExplorerTile, head: boolean): Promise<Uint8Array<ArrayBuffer> | true | undefined>;
}

const utc = (column: string) => `to_char(${column} AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS.US"Z"')`;
const generationSql = `SELECT generation::text AS generation, format, ${utc("started_at")} AS started_at,
	${utc("completed_at")} AS completed_at, manifest::text AS manifest
	FROM edda_galaxy.explorer_generation WHERE status = 'ready' ORDER BY generation DESC LIMIT 1`;

export function explorerReader(pool: SQL): ExplorerReader {
	// One round trip sets the timeout for the transaction and checks the migration.
	const prepare = (tx: SQL, table: string) => tx`SELECT set_config('statement_timeout', '750ms', true),
		to_regclass(${table}) IS NOT NULL AS exists`.then(([row]) => row.exists as boolean);
	return {
		generation: () => pool.begin("read only", async tx => {
			if (!await prepare(tx, "edda_galaxy.explorer_generation")) return "migration_required" as const;
			const [row] = await tx.unsafe(generationSql);
			return row as ExplorerGeneration | undefined;
		}),
		tile: ({ generation, level, x, z }, head) => pool.begin("read only", async tx => {
			if (!await prepare(tx, "edda_galaxy.explorer_tile")) return undefined;
			// Only a published generation is immutable: a build may still rewrite
			// its own tiles. HEAD is answered without reading the payload.
			const [row] = head
				? await tx`SELECT true AS found FROM edda_galaxy.explorer_tile t
					JOIN edda_galaxy.explorer_generation g ON g.generation = t.generation AND g.status = 'ready'
					WHERE t.generation = ${generation}::bigint AND t.level = ${level}::smallint
						AND t.x = ${x}::integer AND t.z = ${z}::integer`
				: await tx`SELECT t.payload FROM edda_galaxy.explorer_tile t
					JOIN edda_galaxy.explorer_generation g ON g.generation = t.generation AND g.status = 'ready'
					WHERE t.generation = ${generation}::bigint AND t.level = ${level}::smallint
						AND t.x = ${x}::integer AND t.z = ${z}::integer`;
			if (!row) return undefined;
			return head ? true as const : row.payload as Uint8Array<ArrayBuffer>;
		}),
	};
}

export function explorerTile(path: string): ExplorerTile | string {
	const parts = path.split("/");
	if (parts.length !== 4) return "Expected tiles/{generation}/{level}/{x}/{z}.";
	const [generation, levelText, xText, zText] = parts;
	if (!/^[1-9]\d{0,18}$/.test(generation) || BigInt(generation) > maxGeneration) {
		return "generation must be a decimal integer from 1 to 9223372036854775807.";
	}
	if (!/^(?:0|[1-9]\d?)$/.test(levelText) || Number(levelText) > maxExplorerLevel) {
		return `level must be a decimal integer from 0 to ${maxExplorerLevel}.`;
	}
	const level = Number(levelText);
	const [x, z] = [xText, zText].map(value => /^(?:0|[1-9]\d{0,4})$/.test(value) ? Number(value) : NaN);
	if (!(x < 2 ** level && z < 2 ** level)) return `x and z must be decimal integers from 0 to ${2 ** level - 1} at level ${level}.`;
	return { generation, level, x, z };
}

/** Resolves to `fallback` when the work fails or outlasts the response deadline. */
export function deadline<T>(work: Promise<T>, fallback: T) {
	let timer: ReturnType<typeof setTimeout> | undefined;
	return Promise.race([work.catch(() => fallback), new Promise<T>(resolve => {
		timer = setTimeout(() => resolve(fallback), responseTimeoutMs);
	})]).finally(() => clearTimeout(timer));
}

function manifestBody(row: ExplorerGeneration | "migration_required" | undefined) {
	if (row === "migration_required") return migrationRequired;
	if (!row) return notBuilt;
	const { generation, format, started_at, completed_at } = row;
	const fields = JSON.stringify({ status: "available", generation: String(generation), format, started_at, completed_at });
	return `${fields.slice(0, -1)},"manifest":${row.manifest}}`;
}

const tileError = (status: number, error: string, retry = false) =>
	secured(JSON.stringify({ error }), status, { "content-type": "application/json", ...retry ? { "retry-after": "1" } : {} });

export function explorerFeeds(reader?: ExplorerReader) {
	let cached: { body: string; expires: number } | undefined;
	let pending: Promise<string> | undefined;
	let queued = 0;
	async function manifest() {
		if (!reader) return notConfigured;
		if (cached && performance.now() < cached.expires) return cached.body;
		if (pending) return pending;
		const work = reader.generation().then(manifestBody);
		const read = deadline(work, unavailable);
		// Keep later requests on this read until PostgreSQL has finished,
		// even if the response deadline expired while waiting for a connection.
		pending = read;
		void work.catch(() => {}).finally(() => { pending = undefined; });
		const body = await read;
		cached = { body, expires: performance.now() + manifestCacheMs };
		return body;
	}
	async function tile(path: string, head: boolean) {
		const key = explorerTile(path);
		if (typeof key === "string") return tileError(400, key);
		if (!reader) return tileError(404, "not_found");
		if (queued >= maxQueuedTiles) return tileError(503, "busy", true);
		queued++;
		const work = reader.tile(key, head);
		void work.catch(() => {}).finally(() => { queued--; });
		const result = await deadline<Uint8Array<ArrayBuffer> | true | undefined | null>(work, null);
		if (result === null) return tileError(503, "unavailable", true);
		if (result === undefined) return tileError(404, "not_found");
		const headers = { "content-type": "application/octet-stream", "content-encoding": "gzip" };
		return secured(result === true ? null : result, 200, headers, immutable);
	}
	return { manifest: async (head: boolean) => json(head ? "" : await manifest()), tile };
}
