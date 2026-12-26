import { day, minute, parse, timeName } from "./coverage-days";
import { assess, CAPTURE_STALE_SECONDS, FEED_STALE_SECONDS, WORKER_STALE_SECONDS, workerKey, type History } from "./eddn-health";
import type { EddnListener, EddnStatusFeed, EddnWorker } from "./feeds";
import { duration, type EddnDays, type Segment } from "./timeline-data";

/** Shorter capture gaps are ticks, so a routine reconnect does not look like an outage. */
export const OUTAGE_MS = minute;

export interface CaptureGap {
	id: string;
	start: number;
	end: number;
	/** Not closed by the last report. `end` is then the current time, or the time of a report that is no longer current. */
	open?: "now" | "reported";
	/** In plain words. */
	cause: string;
	details: [string, string][];
}
export interface EddnLane {
	/** The source's state, for the caption. */
	note: string;
	segments: Segment[];
	gaps: CaptureGap[];
}

/** The current time, and how it is known. */
export interface Clock {
	/** The database's clock in milliseconds. */
	now: number;
	/** Seconds since the EDDN status response arrived. */
	elapsed: number;
	/** The page was just shown again and a current response is still expected. */
	resumed?: boolean;
}

/** The database's clock when it answered, in milliseconds. The dashboard host's clock can differ. */
export function databaseTime(feed?: EddnStatusFeed) {
	return (feed?.workers ?? []).map(worker => Date.parse(worker.updated_at) + worker.sample_age_seconds * 1000).find(Number.isFinite);
}

const causes: Record<string, string> = {
	capture_start: "listener restarted", capture_stop: "listener stopped", capture_failed: "listener failed",
	reconnect: "connection lost", capture_loss: "messages dropped on receive",
};

/** Where a gap ends, in words. */
export const gapEnd = ({ open, end }: Pick<CaptureGap, "open" | "end">) =>
	open === "now" ? "still open" : open ? `still open at the last report, ${timeName(end)}` : timeName(end);

function captureGap(start: number, end: number, cause: string, open?: CaptureGap["open"]): CaptureGap {
	const length = duration(end - start);
	return {
		id: `capture-gap:${start}`, start, end, open, cause,
		details: [
			["Missing", `${timeName(start)} to ${gapEnd({ open, end })}`],
			["Length", open === "now" ? `${length} so far` : open ? `${length} at the last report` : length], ["Cause", cause],
		],
	};
}

function unknown(reason: string, end: number, start?: number, faint?: boolean): Segment {
	return {
		id: `eddn-unknown:${start ?? "start"}`, lane: "eddn-live", start, end, status: "unknown", faint, label: "No record",
		details: [["Reason", reason], ["Unknown", start === undefined ? `Everything before ${timeName(end)}` : `${timeName(start)} to ${timeName(end)}`]],
	};
}

/**
 * The time up to `now` that `evidence` does not cover, open-ended before the first
 * of it. From `known` on, `reason` says why; before that there is no record.
 */
function unknownSpans(evidence: { start?: number; end: number }[], now: number, known: number, reason?: string, truncated?: boolean): Segment[] {
	const spans: Segment[] = [];
	const add = (start: number | undefined, end: number) => {
		if (start !== undefined && end <= start) return;
		const current = reason !== undefined && (start ?? -Infinity) >= known;
		if (reason !== undefined && !current && known < end) {
			add(start, known);
			return add(known, end);
		}
		spans.push(current ? unknown(reason, end, start)
			: unknown(`No capture record for this time${truncated ? "; older history was left out" : ""}`, end, start, true));
	};
	let from: number | undefined;
	for (const { start, end } of [...evidence].sort((a, b) => a.start! - b.start!)) {
		if (from === undefined || start! > from) add(from, start!);
		from = Math.max(from ?? -Infinity, end);
	}
	add(from, now);
	return spans;
}

/**
 * Runs of consecutive UTC days with observations, outside the capture record
 * [from, to]. A day reaches past `from` only up to it. A day that began before
 * `to` says nothing certain about the time after it, so it is left out.
 */
function dayRuns({ days, firstSeen, snapshotAt }: EddnDays, now: number, record?: [number, number]): Segment[] {
	const runs: { start: number; end: number; days: number; count: bigint }[] = [];
	for (const { at, count } of days) {
		if (at >= now || (record && at >= record[0] && at < record[1])) continue;
		const last = runs.at(-1);
		let end = Math.min(at + day, now, snapshotAt !== undefined && snapshotAt > at ? snapshotAt : Infinity);
		if (record && at < record[0]) end = Math.min(end, record[0]);
		if (last?.end === at) {
			last.end = end;
			last.days++;
			last.count += count;
		} else runs.push({ start: at, end, days: 1, count });
	}
	return runs.map((run, index) => ({
		id: `eddn-days:${run.start}`, lane: "eddn-live", start: run.start, end: run.end, status: "observed",
		label: "Live messages",
		details: [
			["Days", String(run.days)], ["Observations", run.count.toLocaleString()],
			["Span", `${timeName(run.start)} to ${timeName(run.end)}`],
			["Basis", "UTC days with observations in the store snapshot; gaps within a day are not known"],
			...(index === 0 && firstSeen ? [["Capture start", firstSeen] as [string, string]] : []),
		],
	}));
}

const inOrder = (segments: Segment[]) => segments.sort((a, b) => (a.start ?? -Infinity) - (b.start ?? -Infinity));

/** Why there is no listener report, as a caption and a reason. */
function missing(feed?: EddnStatusFeed, error?: string): [string, string] | undefined {
	switch (feed?.status) {
		case "available":
			if (feed.workers?.length) return ["The live feed worker reports no listener", "The live feed worker reports no listener"];
		// falls through
		case "no_worker_status": return ["No live feed worker has reported", "No live feed worker has reported to this database"];
		case "migration_required": return ["The live feed is unknown", "The database has no table for the live feed worker"];
		case "not_configured": return ["The live feed is unknown", "This dashboard has no database"];
	}
	return feed || error ? ["The live feed is unknown", "The status of the live feed cannot be read"] : undefined;
}

/**
 * The worker the lane describes: one that saved a message recently, else one that
 * still reports, else the last to report, and one without a listener report only
 * if there is no other. States are those at the time of the response, so the
 * choice does not change until the next one. The key breaks ties, because the
 * row updated most recently alternates while several workers run.
 */
function chooseWorker(workers: readonly EddnWorker[], history: History) {
	const ranked = workers.map(worker => {
		// The health card's evidence: the listener's clock, and whether the message count rose.
		const { savedAge, savedBound } = assess(history, { feed: { status: "available", workers: [worker], received_at_ms: 0 }, now: 0 });
		const fresh = worker.sample_age_seconds <= WORKER_STALE_SECONDS;
		const rank = !worker.listener ? 3 : !fresh ? 2 : savedAge !== undefined && savedAge <= CAPTURE_STALE_SECONDS ? 0 : 1;
		return { worker, savedAge, savedBound, rank, silent: fresh ? 0 : worker.sample_age_seconds, key: workerKey(worker) };
	});
	return ranked.sort((a, b) => a.rank - b.rank || a.silent - b.silent || (a.key < b.key ? -1 : 1))[0];
}

/** The recorded history: when it begins, its closed gaps and the gap still open at the report. */
function recorded({ capture }: EddnListener, now: number) {
	const first = parse(capture?.since);
	if (first === undefined) return { closed: [] };
	const since = Math.min(now, first);
	const gaps = (capture?.gaps ?? []).flatMap(gap => {
		const [start, end] = [parse(gap.from), parse(gap.until)];
		if (start === undefined || (gap.until && end === undefined)) return [];
		// The listener's clock can be ahead, which never moves a gap past Now or hides it.
		return [{ start: Math.min(now, start), end: end && Math.min(now, Math.max(start, end)), cause: causes[gap.cause] ?? gap.cause.replaceAll("_", " ") }];
	}).sort((a, b) => a.start - b.start);
	const open = gaps.find(gap => gap.end === undefined);
	return {
		since, open,
		closed: gaps.filter((gap): gap is typeof gap & { end: number } => gap.end !== undefined && (!open || gap.start < open.start)),
	};
}

/**
 * The "EDDN live" lane: the span one worker's listener captured, its gaps, older
 * days with observations from a store snapshot, and the time nothing is known
 * about. `history` is what this page has observed of the workers.
 */
export function eddnLane({ feed, error, days, clock, history = new Map() }: {
	feed?: EddnStatusFeed; error?: string; days: EddnDays; clock?: Clock; history?: History;
}): EddnLane {
	const chosen = feed?.status === "available" ? chooseWorker(feed.workers ?? [], history) : undefined;
	const listener = chosen?.worker.listener;
	// An old response says nothing about the time since, whatever it reported.
	const old = clock && feed?.received_at_ms !== undefined && clock.elapsed > FEED_STALE_SECONDS
		? clock.resumed && !error ? ["Checking the live feed", "Waiting for a current status report"]
			: [`The status of the live feed is from ${duration(clock.elapsed * 1000)} ago`, `This page last received a status ${duration(clock.elapsed * 1000)} ago`]
		: undefined;
	if (!clock || !chosen || !listener) {
		const [note, reason] = old ?? missing(feed, error) ?? ["Reading the live feed"];
		if (!clock) return { note, segments: [], gaps: [] };
		const runs = dayRuns(days, clock.now);
		return { note, gaps: [], segments: reason ? inOrder([...runs, ...unknownSpans(runs, clock.now, runs.at(-1)?.end ?? -Infinity, reason)]) : runs };
	}

	const { now, elapsed } = clock;
	const { worker, savedBound } = chosen;
	const silent = worker.sample_age_seconds + elapsed;
	const { since, open, closed } = recorded(listener, now);
	const connected = parse(listener.started_at);
	const reported = parse(listener.last_durable_at);
	const savedAge = chosen.savedAge === undefined ? undefined : chosen.savedAge + elapsed;
	// The message count dates the last save when the listener's clock cannot.
	const saved = savedAge === undefined ? undefined : Math.min(now, savedBound || reported === undefined ? Math.round(now - savedAge * 1000) : reported);
	// The end of a gap is a saved message too, and may be newer than the listener's counters.
	const saves = [saved, since, ...closed.map(gap => gap.end)].filter(at => at !== undefined);
	const last = saves.length ? Math.max(...saves) : undefined;
	const start = since ?? connected ?? last;
	const gaps = closed.map(gap => captureGap(gap.start, gap.end, gap.cause));
	const segments: Segment[] = [];
	let end = last;
	let note = "Live messages arrive now";
	/** Why nothing is known from `known` on. */
	let reason: string | undefined;
	let known: number | undefined = now;
	if (old || silent > WORKER_STALE_SECONDS) {
		[note, reason] = old ?? [`The live feed worker last reported ${duration(silent * 1000)} ago`, `The live feed worker last reported ${duration(silent * 1000)} ago`];
		if (open) {
			end = open.start;
			const reportedAt = Math.max(open.start, Math.min(now, parse(worker.updated_at) ?? open.start));
			known = reportedAt;
			gaps.push(captureGap(open.start, reportedAt, open.cause, "reported"));
		} else known = last;
	} else if (!open && saved === undefined && (last !== undefined || reported !== undefined || connected === undefined)) {
		// The last receipt on record may be long past, so the time since is not a gap.
		note = "The time of the last live message is not known";
		known = last;
		reason = (worker.last_durable_age_seconds ?? 0) < 0 ? "The listener's last save time is ahead of the database clock"
			: "The listener has not reported a usable time for its last saved message";
	} else {
		// A listener that died uncleanly leaves no event, so only the last save shows that capture stopped.
		// With a recorded open gap and no usable save time, the record alone says when it stopped.
		const quiet = last === undefined ? (now - connected!) / 1000 : saved === undefined ? 0 : last === saved ? savedAge! : (now - last) / 1000;
		const stopped = open || quiet > CAPTURE_STALE_SECONDS
			? Math.min(open?.start ?? now, quiet > CAPTURE_STALE_SECONDS ? last ?? connected! : now) : undefined;
		if (stopped !== undefined) {
			end = stopped;
			gaps.push(captureGap(stopped, now, open?.cause ?? "not recorded", "now"));
			if (now - stopped >= OUTAGE_MS) note = `No live messages for ${duration(now - stopped)}`;
		} else if (last === undefined) {
			note = "The live feed has just connected";
			known = connected!;
			reason = "The listener has just connected and has not saved a message yet";
		} else end = now;
	}

	if (start !== undefined && end !== undefined && end > start) {
		const pieces: [number, number][] = [];
		let from = start, lost = 0;
		for (const gap of gaps) {
			lost += Math.max(0, Math.min(gap.end, end) - Math.max(gap.start, start));
			if (gap.end - gap.start < OUTAGE_MS) continue;
			if (gap.start > from) pieces.push([from, Math.min(gap.start, end)]);
			from = Math.max(from, gap.end);
		}
		if (from < end) pieces.push([from, end]);
		segments.unshift({
			id: "eddn-live", lane: "eddn-live", start, end, pieces, status: "captured", label: "Live messages",
			details: [
				["Captured", duration(end - start - lost)],
				["Span", `${timeName(start)} to ${end === now ? "now" : timeName(end)}`],
				...(saved === undefined ? [] : [["Last saved message", savedBound ? `${savedBound === "under" ? "After" : "Before"} ${timeName(saved)}, from the message count` : timeName(saved)] as [string, string]]),
				...(since === undefined ? [
					...(connected === undefined ? [] : [["Connected since", timeName(connected)]]),
					["Gaps", "Not reported by this worker"], ["Earlier", "Earlier capture history is not reported"],
				] as [string, string][] : [
					["Gaps", gaps.length ? `${gaps.length}, ${duration(gaps.reduce((sum, gap) => sum + gap.end - gap.start, 0))} in all` : "None recorded"],
					["Earlier", `No capture record before ${timeName(since)}${listener.capture?.truncated ? "; older history was left out" : ""}`],
				] as [string, string][]),
				...(feed!.workers!.length > 1 ? [["Worker", `${worker.host}:${worker.root}`] as [string, string]] : []),
			],
		});
	}
	const evidence = [...segments, ...gaps];
	const runs = dayRuns(days, now, evidence.length ? [Math.min(...evidence.map(item => item.start!)), Math.max(...evidence.map(item => item.end))] : undefined);
	const unknowns = unknownSpans([...runs, ...evidence], now, known ?? runs.at(-1)?.end ?? -Infinity, reason, listener.capture?.truncated);
	return { note, gaps, segments: inOrder([...runs, ...segments, ...unknowns]) };
}

/** One focusable mark: a gap, or several whose marks would touch. */
export interface GapMark {
	id: string;
	gaps: CaptureGap[];
	/** Pixels, from the first gap's start to the last one's end. */
	left: number;
	right: number;
	outage: boolean;
	label: string;
	details: [string, string][];
}

const wideMark = 8, nearMarks = 6, longestGroup = 24;

/** Groups gaps too narrow to tell apart at this scale. `x` maps a time to a pixel within the plot. */
export function gapMarks(gaps: CaptureGap[], x: (at: number) => number): GapMark[] {
	const groups: { gaps: CaptureGap[]; left: number; right: number; wide: boolean }[] = [];
	for (const gap of gaps) {
		const [left, right] = [x(gap.start), x(gap.end)];
		const wide = right - left >= wideMark;
		const last = groups.at(-1);
		if (last && !wide && !last.wide && left - last.right < nearMarks && right - last.left <= longestGroup) {
			last.gaps.push(gap);
			last.right = Math.max(last.right, right);
		} else groups.push({ gaps: [gap], left, right, wide });
	}
	return groups.map(({ gaps, left, right }) => {
		const lengths = gaps.map(gap => gap.end - gap.start);
		const outage = lengths.some(length => length >= OUTAGE_MS);
		const [first, final] = [gaps[0], gaps.at(-1)!];
		if (gaps.length === 1) {
			return { id: first.id, gaps, left, right, outage, label: outage ? "No live messages" : "Short break in live messages", details: first.details };
		}
		const counts = new Map<string, number>();
		for (const { cause } of gaps) counts.set(cause, (counts.get(cause) ?? 0) + 1);
		return {
			id: first.id, gaps, left, right, outage, label: `${gaps.length} ${outage ? "" : "short "}breaks in live messages`,
			details: [
				["Total length", duration(lengths.reduce((sum, length) => sum + length, 0))], ["Longest", duration(Math.max(...lengths))],
				["Between", `${timeName(first.start)} to ${gapEnd(final)}`],
				["Causes", [...counts].map(([cause, count]) => `${cause} (${count})`).join(", ")],
			],
		};
	});
}
