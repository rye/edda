import type { EddnOutcomeKind, EddnOutcomes, EddnStatusFeed, EddnWorker } from "../src/next/feeds";

/** Synthetic time origin, in seconds. */
export const origin = Date.parse("2026-01-01T00:00:00Z") / 1000;
const iso = (seconds: number) => new Date(seconds * 1000).toISOString();

export interface WorkerState {
	/** Seconds after `origin` at which the worker reported. */
	at?: number;
	ack?: number;
	pending?: number;
	sampleAge?: number;
	savedAge?: number | null;
	drops?: number;
	spool?: object | null;
	/** The whole column. Absent, the column holds only `spool`, or does not exist. */
	outcomes?: unknown;
	host?: string;
	root?: string;
	started?: number;
	listenerStarted?: number;
}

export function worker({ at = 0, ack = 1_000_000, pending = 10, sampleAge = 5, savedAge = 6, drops = 0, spool, outcomes,
	host = "worker-a", root = "/spool", started = -86_400, listenerStarted = -86_400 }: WorkerState = {}): EddnWorker {
	return {
		host, root, scope_hash: "scope", ack: String(ack), captured_through: String(ack + pending), pending: String(pending),
		started_at: iso(origin + started), updated_at: iso(origin + at),
		listener: {
			endpoint: "tcp://eddn.example:9500", started_at: iso(origin + listenerStarted),
			last_durable_at: savedAge === null ? null : iso(origin + at + sampleAge - savedAge),
			channel_depth_bytes: 2048, channel_byte_limit: 67_108_864, channel_high_water_bytes: 1_048_576,
			channel_dropped_messages: drops, max_receive_to_durable_ms: 640, last_batch_records: 12,
		},
		...outcomes !== undefined ? { outcomes: outcomes as EddnOutcomes } : spool === undefined ? {} : { outcomes: { spool } },
		sample_age_seconds: sampleAge, last_durable_age_seconds: savedAge,
	};
}

export const statusFeed = (workers: EddnWorker[], received_at_ms = origin * 1000): EddnStatusFeed =>
	({ status: "available", sampled_at_unix: origin, workers, received_at_ms });

export const kind = (extra: Partial<EddnOutcomeKind> = {}): EddnOutcomeKind => ({
	schema: "codexentry/1", event: null, classification: "unsupported_schema", reason: null,
	messages: 100, held: 100, last_sequence: 1_000_000, last_at: "2026-01-01T00:00:00Z", ...extra,
});

/** The `outcomes` column of a worker with most messages handled and some of each other group. */
export const outcomes = ({ counts, ...extra }: Partial<EddnOutcomes> = {}): EddnOutcomes => ({
	version: 1, tracked_from: 500_001, untracked: 0, held: 5012, held_bytes: 12_582_912,
	counts: {
		applied: 700_000, duplicate: 90_000, ignored: 200_000, test_message: 40, unsupported_schema: 3000, unsupported_event: 1500,
		deferred_unlocated_or_ambiguous: 500, ignored_outside_scope: 4948, rejected: 12, ...counts,
	},
	kinds: [
		kind({ messages: 3000, held: 3000 }),
		kind({ schema: "journal/1", event: "CodexEntry", classification: "unsupported_event", messages: 1500, held: 1500 }),
		kind({ schema: "commodity/3", classification: "deferred_unlocated_or_ambiguous", messages: 500, held: 500 }),
		kind({ schema: "journal/1", event: "Scan", classification: "rejected", messages: 12, held: 12 }),
		kind({ schema: "journal/1", event: "FSDJump", classification: "applied", messages: 600_000, held: 0 }),
		kind({ schema: "commodity/3", classification: "ignored", reason: "older_observation", messages: 200_000, held: 0 }),
	],
	spool: { bytes: 450, quota_bytes: 1000, file_bytes: 4096, oldest_sequence: 900_000, oldest_at: "2025-12-31T00:00:00Z" },
	...extra,
});

/** Counts for messages that were all handled. */
export const handledOnly = { unsupported_schema: 0, unsupported_event: 0, deferred_unlocated_or_ambiguous: 0, rejected: 0 };
