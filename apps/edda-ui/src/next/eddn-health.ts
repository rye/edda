import type { CaptureSnapshot } from "./capture-status";
import { number, statusLabel, type EddnStatusFeed, type EddnWorker, type Numeric } from "./feeds";

// README.md, "EDDN health", documents these thresholds. Keep them in step.

/** A worker reports at each checkpoint and at least every 15 s. The Rust API uses the same limit. */
export const WORKER_STALE_SECONDS = 90;
/** How long the last response stands in while the feed fails. Polls are 5 s apart. */
export const FEED_STALE_SECONDS = 30;
/** EDDN normally delivers many messages each second. */
export const CAPTURE_STALE_SECONDS = 120;
/** A backlog estimated at less than this is healthy whatever its direction. */
export const BACKLOG_SECONDS = 60;
/** A larger backlog is healthy only while it would clear within this time. */
export const CLEAR_SECONDS = 30 * 60;
/** The normal live rate, in messages per second, until a usable rate is measured. */
export const NORMAL_RATE = 25;
/** A measured arrival rate below this says little about normal traffic, so `NORMAL_RATE` is used. */
export const MIN_MEASURED_RATE = 5;
/** Samples further apart than this, up to `TREND_WINDOW_SECONDS`, give a trend. */
export const TREND_MIN_SECONDS = 20;
export const TREND_WINDOW_SECONDS = 120;
/**
 * A net change below this share of the arrival rate is steady. A backlog of
 * `BACKLOG_SECONDS` shrinking this slowly would take longer than `CLEAR_SECONDS`.
 */
export const STEADY_SHARE = 0.02;
/** Spool usage as a share of its quota. Normal usage is 40–50%. */
export const SPOOL_WARNING = 0.7;
export const SPOOL_CRITICAL = 0.9;
export const SPOOL_FULL = 1;

export type Verdict = "healthy" | "behind" | "not-capturing" | "unknown";
export const verdictLabels: Record<Verdict, string> = {
	healthy: "Healthy", behind: "Falling behind", "not-capturing": "Not capturing", unknown: "Unknown",
};

/** One published worker state, as remembered for the trend. */
export interface Sample {
	at: number;
	captured: bigint;
	ack: bigint;
	drops?: bigint;
	/** A restart of the worker or listener begins a new trend. */
	run: string;
}
export type History = ReadonlyMap<string, readonly Sample[]>;

export interface Trend {
	direction: "growing" | "draining" | "steady";
	/** Messages per second. */
	arrival: number;
	processing: number;
	/** Seconds until the backlog clears at this rate, while draining. */
	clears?: number;
}

export interface Assessment {
	verdict: Verdict;
	/** One sentence, or two when the second says what to check. */
	reason: string;
	/** Further sentences that do not change the verdict. */
	notes: string[];
	worker?: EddnWorker;
	sampleAge?: number;
	savedAge?: number;
	/** `age` estimates how many seconds of traffic the pending messages hold. */
	backlog?: { pending: bigint; age: number; trend?: Trend };
	drops?: bigint;
	/** Messages lost while this page watched, and for how many seconds it did. */
	recentDrops?: { count: bigint; seconds: number };
	spool?: { bytes: Numeric; quota: Numeric; usage: number };
}

export const workerKey = ({ host, root }: Pick<EddnWorker, "host" | "root">) => JSON.stringify([host, root]);

function whole(value: unknown) {
	return /^\d+$/.test(String(value ?? "")) ? BigInt(String(value)) : undefined;
}

function sampleOf(worker: EddnWorker): Sample | undefined {
	const [at, captured, ack] = [Date.parse(worker.updated_at) / 1000, whole(worker.captured_through), whole(worker.ack)];
	if (!Number.isFinite(at) || captured === undefined || ack === undefined) return;
	return { at, captured, ack, drops: whole(worker.listener?.channel_dropped_messages),
		run: JSON.stringify([worker.started_at, worker.listener?.started_at ?? null]) };
}

/**
 * Adds each worker's state to its own history and drops workers that no longer
 * report. Returns the same history when nothing is new, so a poll that repeats
 * a sample, or a repeated render, has no effect.
 */
export function remember(history: History, workers: readonly EddnWorker[]): History {
	const next = new Map<string, readonly Sample[]>();
	let changed = history.size !== workers.length;
	for (const worker of workers) {
		const key = workerKey(worker);
		const samples = history.get(key) ?? [];
		const sample = sampleOf(worker);
		const last = samples.at(-1);
		if (!sample || (last && last.at === sample.at && last.run === sample.run)) {
			next.set(key, samples);
			changed ||= !history.has(key);
			continue;
		}
		const restarted = last && (last.run !== sample.run || sample.at < last.at
			|| sample.captured < last.captured || sample.ack < last.ack || (sample.drops ?? 0n) < (last.drops ?? 0n));
		next.set(key, restarted ? [sample]
			: [...samples.filter(({ at }) => sample.at - at <= TREND_WINDOW_SECONDS), sample]);
		changed = true;
	}
	return changed ? next : history;
}

function measure(samples: readonly Sample[]) {
	const [first, last] = [samples[0], samples.at(-1)];
	const seconds = first && last ? last.at - first.at : 0;
	if (!first || !last || seconds < TREND_MIN_SECONDS) return;
	return { arrival: Number(last.captured - first.captured) / seconds, processing: Number(last.ack - first.ack) / seconds };
}

function backlogOf(samples: readonly Sample[], pending: bigint) {
	const rates = measure(samples);
	const rate = rates && rates.arrival >= MIN_MEASURED_RATE ? rates.arrival : NORMAL_RATE;
	const age = Number(pending) / rate;
	if (!rates) return { pending, age };
	const net = rates.arrival - rates.processing;
	const direction = Math.abs(net) < rate * STEADY_SHARE ? "steady" as const : net > 0 ? "growing" as const : "draining" as const;
	return { pending, age, trend: { ...rates, direction, ...direction === "draining" ? { clears: Number(pending) / -net } : {} } };
}

export function duration(seconds: number) {
	const [value, unit] = seconds < 120 ? [seconds, "second"] : seconds < 7200 ? [seconds / 60, "minute"]
		: seconds < 172_800 ? [seconds / 3600, "hour"] : [seconds / 86_400, "day"];
	const count = Math.round(value);
	return `${count.toLocaleString()} ${unit}${count === 1 ? "" : "s"}`;
}

export const messages = (count: bigint) => `${number(count.toString())} ${count === 1n ? "message" : "messages"}`;
/** Rounds down, so 89.9% never reads as 90%. */
export const percent = (share: number) => `${Math.floor(share * 100 + 1e-9).toLocaleString()}%`;

const unknown = (reason: string): Assessment => ({ verdict: "unknown", reason, notes: [] });

function withoutWorker(feed: EddnStatusFeed | undefined, error?: string): Assessment {
	switch (feed?.status) {
		case "not_configured":
			return unknown("This dashboard has no database, so it cannot read the worker's status. Configure the dashboard database to see it.");
		case "migration_required":
			return unknown("The database has no EDDN worker status table. Apply migration 0058.");
		case "available":
		case "no_worker_status":
			return unknown("No EDDN worker has reported to this database. Check that the worker is running and uses this database.");
	}
	if (!feed && !error) return unknown("Waiting for the first status report.");
	return unknown("The status feed is not answering, so the capture state is not known. Check the database and that the dashboard login can read edda_galaxy.eddn_worker_status.");
}

/**
 * Judges the most recently updated worker. `history` holds the samples this
 * page has seen, `now` is the browser clock in milliseconds, and `capture` is
 * the status of capture hosted by the Rust API, if any.
 */
export function assess(history: History, { feed, error, capture, now }: {
	feed?: EddnStatusFeed; error?: string; capture?: CaptureSnapshot | null; now: number;
}): Assessment {
	const worker = feed?.status === "available" ? feed.workers?.[0] : undefined;
	const failure = capture?.failed ? `Capture on this server failed${capture.last_error ? `: ${capture.last_error}` : " and is waiting to retry"}` : undefined;
	if (!worker) {
		const result = withoutWorker(feed, error);
		return failure ? { verdict: "not-capturing", reason: `${failure}.`, notes: [result.reason] } : result;
	}

	// Ages keep counting between polls, from when this browser got the response.
	const elapsed = Math.max(0, (now - (feed?.received_at_ms ?? now)) / 1000);
	const aged = (age: unknown) => typeof age === "number" && Number.isFinite(age) ? age + elapsed : undefined;
	const listener = worker.listener ?? undefined;
	const samples = history.get(workerKey(worker)) ?? [];
	const [captured, ack] = [whole(worker.captured_through), whole(worker.ack)];
	const backlog = captured === undefined || ack === undefined || captured < ack ? undefined : backlogOf(samples, captured - ack);
	const [bytes, quota] = [worker.outcomes?.spool?.bytes, worker.outcomes?.spool?.quota_bytes];
	const usage = bytes != null && quota != null && Number(quota) > 0 ? Number(bytes) / Number(quota) : NaN;
	const drops = whole(listener?.channel_dropped_messages);
	const [first, last] = [samples[0], samples.at(-1)];
	const facts = {
		worker, backlog, drops, sampleAge: aged(worker.sample_age_seconds), savedAge: aged(worker.last_durable_age_seconds),
		recentDrops: first?.drops !== undefined && last?.drops !== undefined && last !== first
			? { count: last.drops - first.drops, seconds: last.at - first.at } : undefined,
		spool: Number.isFinite(usage) ? { bytes: bytes!, quota: quota!, usage } : undefined,
	};
	const { sampleAge, savedAge, recentDrops, spool } = facts;
	const result = (verdict: Verdict, reason: string, notes: string[] = []): Assessment => ({ ...facts, verdict, reason, notes });
	// 1. A failure reported by this server needs no other evidence.
	const cannotTell = (reason: string) => failure ? result("not-capturing", `${failure}.`, [reason]) : result("unknown", reason);

	// 2. Without a current report nothing else can be judged.
	if (elapsed > FEED_STALE_SECONDS) {
		return cannotTell(`This page last received a status ${duration(elapsed)} ago, so the capture state is not known.${error ? ` ${statusLabel("unavailable")}; check the dashboard server and its database.` : ""}`);
	}
	if (sampleAge === undefined) return cannotTell("The worker's report has no usable time, so the capture state is not known.");
	if (sampleAge > WORKER_STALE_SECONDS) {
		return cannotTell(`The worker last reported ${duration(sampleAge)} ago, so the capture state is not known. It may have stopped.`);
	}
	if (!listener) return cannotTell("The worker is reporting but has no listener report. Check that the EDDN listener is running and uses the worker's spool.");
	if (!backlog) return cannotTell("The worker's report has no usable message counts.");

	// 3. New messages are not being saved.
	if (failure) return result("not-capturing", `${failure}.`);
	if (spool && spool.usage >= SPOOL_FULL) {
		return result("not-capturing", `The spool is full (${percent(spool.usage)} of its quota), so new messages cannot be saved.`);
	}
	const maintenance = "EDDN normally delivers many each second, so capture may have stopped; game server maintenance also quiets EDDN.";
	if (savedAge === undefined) {
		// A new listener has nothing to report until its first message.
		const listening = Date.parse(listener.started_at ?? "") / 1000;
		const reported = Date.parse(worker.updated_at) / 1000;
		const running = reported + sampleAge - listening;
		if (!Number.isFinite(running)) return cannotTell("The listener has not reported when it last saved a message.");
		if (running <= CAPTURE_STALE_SECONDS) return cannotTell("The listener has just started and has not saved a message yet.");
		return result("not-capturing", `The listener started ${duration(running)} ago and has not saved a message. ${maintenance}`);
	}
	if (savedAge > CAPTURE_STALE_SECONDS) {
		return result("not-capturing", `No message has been saved for ${duration(savedAge)}. ${maintenance}`);
	}

	// 4. Messages are being lost, or will be.
	const { pending, age, trend } = backlog;
	const large = age >= BACKLOG_SECONDS;
	const waiting = `${messages(pending)} (about ${duration(age)})`;
	const clears = trend?.clears;
	const faults: string[] = [];
	if (recentDrops && recentDrops.count > 0n) {
		faults.push(`${messages(recentDrops.count)} ${recentDrops.count === 1n ? "was" : "were"} lost before being saved in the last ${duration(recentDrops.seconds)}.`);
	}
	if (large && trend && clears === undefined) {
		faults.push(`${waiting} waiting, and the backlog is ${trend.direction === "growing" ? "growing" : "not shrinking"}.`);
	} else if (large && clears !== undefined && clears > CLEAR_SECONDS) {
		faults.push(`${waiting} waiting, and at this rate the backlog needs about ${duration(clears)} to clear.`);
	}
	if (spool && spool.usage >= SPOOL_CRITICAL) {
		faults.push(`The spool is ${percent(spool.usage)} full, and capture stops when it is full.`);
	}
	if (faults.length) return result("behind", faults[0], faults.slice(1));

	const notes = spool && spool.usage >= SPOOL_WARNING
		? [`Warning: the spool is ${percent(spool.usage)} full. Normal usage is 40–50%, and capture stops when it is full.`] : [];
	if (large && clears === undefined) {
		return result("unknown", `Measuring whether the backlog is draining: ${waiting} waiting.`, notes);
	}
	// 5. Everything else.
	return result("healthy", large ? `Catching up: ${waiting} waiting, done in about ${duration(clears!)}.`
		: "Messages are being saved, and the worker is keeping up.", notes);
}
