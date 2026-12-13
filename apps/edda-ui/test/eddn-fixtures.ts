import type { EddnStatusFeed, EddnWorker } from "../src/next/feeds";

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
	host?: string;
	root?: string;
	started?: number;
	listenerStarted?: number;
}

export function worker({ at = 0, ack = 1_000_000, pending = 10, sampleAge = 5, savedAge = 6, drops = 0, spool,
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
		...spool === undefined ? {} : { outcomes: { spool } },
		sample_age_seconds: sampleAge, last_durable_age_seconds: savedAge,
	};
}

export const statusFeed = (workers: EddnWorker[], received_at_ms = origin * 1000): EddnStatusFeed =>
	({ status: "available", sampled_at_unix: origin, workers, received_at_ms });
