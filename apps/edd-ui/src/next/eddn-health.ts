import type { CaptureSnapshot } from "./capture-status";
import { number, statusLabel, type EddnStatusFeed, type EddnWorker, type Numeric } from "./feeds";

// README.md, "EDDN health", documents these thresholds. Keep them in step.

/** A worker reports at each checkpoint and at least every 15 s. The Rust API uses the same limit. */
export const WORKER_STALE_SECONDS = 90;
/** How long the last response stands in while the feed fails. Polls are 5 s apart. */
export const FEED_STALE_SECONDS = 30;
/** How long a resumed page waits for a current response before it says the state is unknown. */
export const RESUME_WAIT_MS = 10_000;
/** A listener clock further ahead of the database's than this gives no usable age. */
export const CLOCK_AHEAD_SECONDS = 30;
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
	/** A restart of the worker begins a new trend. A listener only reconnecting does not. */
	run: string;
	/** When this page first saw the current `captured`. */
	since: number;
	/** `captured` was seen to rise, so a message was saved after this time. */
	savedAfter?: number;
	/** The earliest start seen for a listener that has never saved a message. Each reconnect reports a later one. */
	silentSince?: number;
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
	/** The page was just resumed and is waiting for a current response. */
	checking?: boolean;
	worker?: EddnWorker;
	/** The figures describe the last report, not the present. */
	stale?: boolean;
	sampleAge?: number;
	/** Absent when the listener's clock cannot give it and this page has seen no change. */
	savedAge?: number;
	/** Set when the age comes from the message count instead of the listener's clock. */
	savedBound?: "under" | "over";
	/** Seconds between the last saved message and the worker's report. */
	savedBeforeReport?: number;
	/** `age` estimates how many seconds of traffic the pending messages hold. */
	backlog?: { pending: bigint; age: number; trend?: Trend };
	drops?: bigint;
	/** Messages lost while this page watched, and for how many seconds it did. */
	recentDrops?: { count: bigint; seconds: number };
	spool?: { bytes: Numeric; quota: Numeric; usage: number };
	/** Workers with a current report, including this one. */
	live?: number;
	/** The remaining workers. Only live ones have a verdict. */
	others?: { worker: EddnWorker; sampleAge?: number; verdict?: Verdict; reason: string; notes: string[] }[];
}

export const workerKey = ({ host, root }: Pick<EddnWorker, "host" | "root">) => JSON.stringify([host, root]);

/** A whole number from a published value, which is a string when it is large. */
export function whole(value: unknown) {
	return (typeof value === "string" || typeof value === "number") && /^\d+$/.test(String(value)) ? BigInt(value) : undefined;
}

function sampleOf(worker: EddnWorker, last?: Sample): Sample | undefined {
	const [at, captured, ack] = [Date.parse(worker.updated_at) / 1000, whole(worker.captured_through), whole(worker.ack)];
	if (!Number.isFinite(at) || captured === undefined || ack === undefined) return;
	const follows = last && at >= last.at && captured >= last.captured ? last : undefined;
	const rose = follows && captured > follows.captured;
	const silent = worker.listener && worker.listener.last_durable_at == null;
	const started = Date.parse(worker.listener?.started_at ?? "") / 1000;
	return {
		at, captured, ack, drops: whole(worker.listener?.channel_dropped_messages), run: worker.started_at,
		since: follows && !rose ? follows.since : at,
		// A rise across a long gap does not say when the message was saved.
		savedAfter: rose ? at - follows.at <= CAPTURE_STALE_SECONDS ? follows.at : undefined : follows?.savedAfter,
		silentSince: silent ? Math.min(at, Number.isFinite(started) ? started : at, (!rose && follows?.silentSince) || at) : undefined,
	};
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
		const last = samples.at(-1);
		const sample = sampleOf(worker, last);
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

// Kept outside the components so the trend survives a change of section or page.
let observed: History = new Map();

/** Remembers the workers of a response for this page. Repeating a response changes nothing. */
export function observe(workers: readonly EddnWorker[] = []): History {
	if (workers.length) observed = remember(observed, workers);
	return observed;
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
			return unknown("The database has no EDDN worker status table. Run eddington galaxy migrate.");
		case "available":
		case "no_worker_status":
			return unknown("No EDDN worker has reported to this database. Check that the worker is running and uses this database.");
	}
	if (!feed && !error) return unknown("Waiting for the first status report.");
	return unknown("The status feed is not answering, so the capture state is not known. Check the database and that the dashboard login can read edda_galaxy.eddn_worker_status.");
}

const severity: Verdict[] = ["not-capturing", "behind", "unknown", "healthy"];
const maintenance = "EDDN normally delivers many each second, so capture may have stopped; game server maintenance also quiets EDDN.";

/** Whether new messages are being saved, from the listener's clock and the rise of the message count. */
function savingOf(worker: EddnWorker, sample: Sample, sampleAge: number, elapsed: number) {
	const present = sample.at + sampleAge;
	const never = sample.silentSince !== undefined && sample.savedAfter === undefined;
	const reported = usableAge(worker.last_durable_age_seconds);
	const age = reported === undefined ? undefined : reported + elapsed;
	const unchanged = sample.at - sample.since;
	const proven = sample.savedAfter === undefined ? undefined : present - sample.savedAfter;
	if (never) {
		const silence = present - sample.silentSince!;
		return { saving: silence > CAPTURE_STALE_SECONDS ? false : undefined, silence };
	}
	// A count that has not moved outweighs a clock that claims a recent message.
	if (unchanged > CAPTURE_STALE_SECONDS) {
		return age !== undefined && age >= unchanged ? { saving: false, age } : { saving: false, age: unchanged + sampleAge, bound: "over" as const };
	}
	if (age !== undefined && age <= CAPTURE_STALE_SECONDS) return { saving: true, age };
	// A count that rose outweighs a clock that claims otherwise.
	if (proven !== undefined && (age === undefined || proven <= CAPTURE_STALE_SECONDS)) return { saving: true, age: proven, bound: "under" as const };
	return { saving: age === undefined ? undefined : false, age };
}

/** The listener's age for its last saved message, unless its clock is too far ahead to say. */
function usableAge(age: unknown) {
	return typeof age === "number" && Number.isFinite(age) && age >= -CLOCK_AHEAD_SECONDS ? Math.max(0, age) : undefined;
}

type Judged = Assessment & { saving?: boolean };

function judge(worker: EddnWorker, samples: readonly Sample[], elapsed: number, error?: string): Judged {
	const listener = worker.listener ?? undefined;
	// Ages keep counting between polls, from when this browser got the response.
	const sampleAge = Number.isFinite(worker.sample_age_seconds ?? NaN) ? worker.sample_age_seconds + elapsed : undefined;
	const last = samples.at(-1) ?? sampleOf(worker);
	const [captured, ack] = [whole(worker.captured_through), whole(worker.ack)];
	const backlog = captured === undefined || ack === undefined || captured < ack ? undefined : backlogOf(samples, captured - ack);
	const [bytes, quota] = [worker.outcomes?.spool?.bytes, worker.outcomes?.spool?.quota_bytes];
	const usage = bytes != null && quota != null && Number(quota) > 0 ? Number(bytes) / Number(quota) : NaN;
	const saved = usableAge(worker.last_durable_age_seconds);
	const capture = listener && last && sampleAge !== undefined ? savingOf(worker, last, sampleAge, elapsed) : undefined;
	const first = samples[0];
	const facts = {
		worker, backlog, drops: whole(listener?.channel_dropped_messages), sampleAge,
		stale: elapsed > FEED_STALE_SECONDS || sampleAge === undefined || sampleAge > WORKER_STALE_SECONDS,
		savedAge: capture?.age, savedBound: capture?.bound,
		savedBeforeReport: saved === undefined || sampleAge === undefined ? undefined : Math.max(0, saved - worker.sample_age_seconds),
		recentDrops: first?.drops !== undefined && last?.drops !== undefined && last !== first
			? { count: last.drops - first.drops, seconds: last.at - first.at } : undefined,
		spool: Number.isFinite(usage) ? { bytes: bytes!, quota: quota!, usage } : undefined,
		saving: capture?.saving,
	};
	const { recentDrops, spool } = facts;
	const result = (verdict: Verdict, reason: string, notes: string[] = []): Judged => ({ ...facts, verdict, reason, notes });

	// 1. Without a current report nothing else can be judged.
	if (elapsed > FEED_STALE_SECONDS) {
		return result("unknown", `This page last received a status ${duration(elapsed)} ago, so the capture state is not known.${error ? ` ${statusLabel("unavailable")}; check the dashboard server and its database.` : ""}`);
	}
	if (sampleAge === undefined) return result("unknown", "The worker's report has no usable time, so the capture state is not known.");
	if (sampleAge > WORKER_STALE_SECONDS) {
		return result("unknown", `The worker last reported ${duration(sampleAge)} ago, so the capture state is not known. It may have stopped.`);
	}
	if (!listener) return result("unknown", "The worker is reporting but has no listener report. Check that the EDDN listener is running and uses the worker's spool.");
	if (!backlog || !capture) return result("unknown", "The worker's report has no usable message counts.");

	// 2. New messages are not being saved.
	if (spool && spool.usage >= SPOOL_FULL) {
		return result("not-capturing", `The spool is full (${percent(spool.usage)} of its quota), so new messages cannot be saved.`);
	}
	if (capture.saving === false) {
		// The spool refuses a batch that would pass its quota, so it stops short of 100%.
		const cause = spool && spool.usage >= SPOOL_CRITICAL
			? `The spool is ${percent(spool.usage)} full, which is the likely cause: it refuses messages that would exceed its quota.` : maintenance;
		return result("not-capturing", capture.silence === undefined
			? `No message has been saved for ${capture.bound === "over" ? "over " : ""}${duration(capture.age!)}. ${cause}`
			: `The listener has not saved any message in the ${duration(capture.silence)} since it was first seen connected. ${cause}`);
	}

	// 3. Messages are being lost, or processing is well behind live traffic.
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
		faults.push(`${waiting} waiting. The backlog is shrinking but needs about ${duration(clears)} to clear.`);
	}
	if (spool && spool.usage >= SPOOL_CRITICAL) {
		faults.push(`The spool is ${percent(spool.usage)} full, and capture stops when it is full.`);
	}
	if (faults.length) return result("behind", faults[0], faults.slice(1));

	const notes = spool && spool.usage >= SPOOL_WARNING
		? [`Warning: the spool is ${percent(spool.usage)} full. Normal usage is 40–50%, and capture stops when it is full.`] : [];
	if (capture.saving === undefined) {
		return result("unknown", capture.silence === undefined
			? "The listener's clock does not match the database's, so this page is checking whether messages are still being saved."
			: "The listener has just connected and has not saved a message yet.", notes);
	}
	if (large && clears === undefined) {
		return result("unknown", `Measuring whether the backlog is draining: ${waiting} waiting.`, notes);
	}
	// 4. Everything else.
	return result("healthy", large ? `Catching up: ${waiting} waiting, done in about ${duration(clears!)}.`
		: "Messages are being saved, and the worker is keeping up.", notes);
}

/**
 * Judges every live worker and returns the one with the worst verdict, or the
 * most recently updated worker when none is live. Ties go by worker key, so the
 * choice does not follow whichever reported last. `history` holds the samples
 * this page has seen, `now` is the browser clock in milliseconds, and `capture`
 * is the status of capture hosted by the Rust API, if any, as of
 * `captureReceivedAt`. `resumed` says the page was just shown again.
 */
export function assess(history: History, { feed, error, capture, captureReceivedAt, resumed, now }: {
	feed?: EddnStatusFeed; error?: string; capture?: CaptureSnapshot | null; captureReceivedAt?: number; resumed?: boolean; now: number;
}): Assessment {
	const workers = feed?.status === "available" ? feed.workers ?? [] : [];
	const elapsed = Math.max(0, (now - (feed?.received_at_ms ?? now)) / 1000);
	const judged = workers.map(worker => ({ key: workerKey(worker), result: judge(worker, history.get(workerKey(worker)) ?? [], elapsed, error) }));
	const live = judged.filter(({ result }) => !result.stale).sort((a, b) =>
		severity.indexOf(a.result.verdict) - severity.indexOf(b.result.verdict) || (a.key < b.key ? -1 : 1));
	const chosen = live[0] ?? judged[0];
	const checking = !error && (feed ? Boolean(chosen && resumed) && elapsed > FEED_STALE_SECONDS : true);
	let result: Assessment = chosen ? {
		...chosen.result, live: live.length,
		others: judged.filter(other => other !== chosen).map(({ result: { worker, sampleAge, stale, verdict, reason, notes } }) =>
			({ worker: worker!, sampleAge, verdict: stale ? undefined : verdict, reason, notes })),
	} : withoutWorker(feed, error);
	if (checking) result = { ...result, verdict: "unknown", checking, reason: feed ? "Waiting for a current status report." : result.reason, notes: [] };

	// A failure this server last reported a while ago says nothing about now.
	if (!capture?.failed || now - (captureReceivedAt ?? now) > FEED_STALE_SECONDS * 1000) return result;
	const failure = `Capture on this server failed${capture.last_error ? `: ${capture.last_error}` : " and is waiting to retry"}.`;
	// Messages that are still being saved outweigh it: capture may run elsewhere or have resumed.
	if (live.some(({ result }) => result.saving)) return { ...result, notes: [...result.notes, failure] };
	return { ...result, checking: undefined, verdict: "not-capturing", reason: failure, notes: [result.reason, ...result.notes] };
}
