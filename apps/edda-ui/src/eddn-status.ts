import type { SQL } from "bun";
import { deadline } from "./explorer";

export const eddnStatusPath = "/v1/dashboard/galaxy/eddn-status";
const reuseMs = 2000;
const notConfigured = '{"status":"not_configured"}';

/** One worker row, with ages measured by the database clock. */
export interface EddnWorkerRow {
	/** The stored row as JSON text, passed through without re-encoding its numbers. */
	payload: string;
	sample_age_seconds: number;
	last_durable_at: string | null;
	now_unix: number;
}

/** Newest rows first, or "migration_required" without the table. */
export type EddnStatusReader = () => Promise<EddnWorkerRow[] | "migration_required">;

// Columns and listener keys added later pass through `to_jsonb`. Casting the
// result to text keeps Bun from decoding its numbers as doubles.
const workerSql = `SELECT (to_jsonb(s) || jsonb_build_object('ack', s.ack::text, 'captured_through', s.captured_through::text,
		'pending', (s.captured_through - s.ack)::text))::text AS payload,
	extract(epoch FROM clock_timestamp() - s.updated_at)::float8 AS sample_age_seconds,
	s.listener->>'last_durable_at' AS last_durable_at,
	extract(epoch FROM clock_timestamp())::float8 AS now_unix
	FROM edda_galaxy.eddn_worker_status s ORDER BY s.updated_at DESC, s.host, s.root LIMIT 8`;

export function eddnStatusReader(pool: SQL): EddnStatusReader {
	return () => pool.begin("read only", async tx => {
		const [{ exists }] = await tx`SELECT set_config('statement_timeout', '750ms', true),
			to_regclass('edda_galaxy.eddn_worker_status') IS NOT NULL AS exists`;
		if (!exists) return "migration_required" as const;
		return [...await tx.unsafe(workerSql)] as EddnWorkerRow[];
	});
}

/** Seconds from the listener's own timestamp to the database clock, or null when it is not one. */
export function durableAge({ last_durable_at: at, now_unix: now }: Pick<EddnWorkerRow, "last_durable_at" | "now_unix">) {
	if (!at || !/^\d{4}-\d\d-\d\d[T ]\d\d:\d\d:\d\d(?:\.\d+)?(?:Z|[+-]\d\d:?\d\d)$/.test(at)) return null;
	const age = now - Date.parse(at) / 1000;
	return Number.isFinite(age) ? age : null;
}

function statusBody(rows: EddnWorkerRow[] | "migration_required", sampledAt: number, elapsed: number) {
	const sampled = `"sampled_at_unix":${sampledAt}`;
	if (rows === "migration_required") return `{"status":"migration_required",${sampled}}`;
	if (!rows.length) return `{"status":"no_worker_status",${sampled}}`;
	// A worker clock ahead of the database must not report a negative age.
	const advance = (age: number) => Math.max(0, age + elapsed).toFixed(3);
	const workers = rows.map(row => {
		const durable = durableAge(row);
		return `${row.payload.slice(0, -1)},"sample_age_seconds":${advance(row.sample_age_seconds)},`
			+ `"last_durable_age_seconds":${durable === null ? "null" : advance(durable)}}`;
	});
	return `{"status":"available",${sampled},"workers":[${workers.join(",")}]}`;
}

export function eddnStatusFeed(read?: EddnStatusReader) {
	type Body = (at: number) => string;
	let cached: { body: Body; expires: number } | undefined;
	let pending: Promise<Body> | undefined;
	const sample = async () => {
		if (cached && performance.now() < cached.expires) return cached.body;
		if (pending) return pending;
		const work = read!().then((rows): Body => {
			const [received, sampledAt] = [performance.now(), Math.floor(Date.now() / 1000)];
			return at => statusBody(rows, sampledAt, (at - received) / 1000);
		});
		const failedAt = Math.floor(Date.now() / 1000);
		const result = deadline<Body>(work, () => `{"status":"unavailable","sampled_at_unix":${failedAt}}`);
		// Keep later requests on this read until PostgreSQL has finished, even if
		// the response deadline expired while waiting for a connection.
		pending = result;
		void work.catch(() => {}).finally(() => { pending = undefined; });
		const body = await result;
		cached = { body, expires: performance.now() + reuseMs };
		return body;
	};
	return async () => ({ body: read ? (await sample())(performance.now()) : notConfigured });
}
