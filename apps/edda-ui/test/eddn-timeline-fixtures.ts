import type { EddnCaptureGap, EddnListener, EddnStatusFeed, EddnWorker } from "../src/next/feeds";

/** Synthetic current time on the server, in milliseconds. */
export const now = Date.parse("2026-12-13T12:00:00Z");
const hour = 3_600_000;
const iso = (at: number) => new Date(at).toISOString();

/** Starts `hours` from `now`; `seconds` is its length, or null while it is open. */
export const gap = (hours: number, seconds: number | null, cause: string): EddnCaptureGap =>
	({ from: iso(now + hours * hour), until: seconds === null ? null : iso(now + hours * hour + seconds * 1000), cause });
export const capture = (sinceHours: number, gaps: EddnCaptureGap[] = [], truncated = false): EddnListener["capture"] =>
	({ since: iso(now + sinceHours * hour), gaps, truncated });

/** A worker whose last report and last saved message are `reported` and `saved` seconds old at `at`. */
export function liveWorker({ at = now, reported = 5, saved = 6, connected = -2 * 3600, capture: history = capture(-60), host = "worker-a" }: {
	at?: number; reported?: number; saved?: number | null; connected?: number | null; capture?: EddnListener["capture"]; host?: string;
} = {}): EddnWorker {
	// The count rises with the report's time, as it does while capture runs.
	const captured = 10_000_000 + Math.round((at - now) / 1000 - reported) * 25;
	return {
		host, root: "/spool", ack: String(captured - 10), captured_through: String(captured), pending: "10",
		started_at: iso(at - 24 * hour), updated_at: iso(at - reported * 1000),
		listener: {
			started_at: connected === null ? null : iso(at + connected * 1000),
			last_durable_at: saved === null ? null : iso(at - saved * 1000),
			...(history ? { capture: history } : {}),
		},
		sample_age_seconds: reported, last_durable_age_seconds: saved,
	};
}

export const liveFeed = (workers: EddnWorker[], at = now, received_at_ms = at): EddnStatusFeed =>
	({ status: "available", sampled_at_unix: at / 1000, workers, received_at_ms });
