import { CAPTURE_STALE_SECONDS, CLOCK_AHEAD_SECONDS, WORKER_STALE_SECONDS, workerKey } from "./eddn-health";
import type { EddnListener, EddnStatusFeed, EddnWorker } from "./feeds";
import { day, duration, iso, minute, parse, type EddnDays, type Segment } from "./timeline-data";

/** Shorter capture gaps are ticks, so a routine reconnect does not look like an outage. */
export const OUTAGE_MS = minute;

export interface CaptureGap {
	id: string;
	start: number;
	end: number;
	/** Not closed by the last report. `end` is then the current time, or the time of a stale report. */
	open: boolean;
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

const causes: Record<string, string> = {
	capture_start: "listener restarted", capture_stop: "listener stopped", capture_failed: "listener failed",
	reconnect: "connection lost", capture_loss: "messages dropped on receive",
};

function captureGap(start: number, end: number, cause: string, open?: "now" | "reported"): CaptureGap {
	return {
		id: `capture-gap:${start}`, start, end, open: open !== undefined, cause,
		details: [
			["Gap", `${iso(start)} → ${open === "now" ? "still open" : open ? "still open at the last report" : iso(end)}`],
			["Length", `${duration(end - start)}${open ? " so far" : ""}`], ["Cause", cause],
		],
	};
}

function unknown(reason: string, end: number, start?: number): Segment {
	return {
		id: "eddn-unknown", lane: "eddn-live", start, end, status: "unknown", label: "EDDN capture unknown",
		details: [["Reason", reason], ["Unknown", start === undefined ? `Through ${iso(end)}` : `${iso(start)} → ${iso(end)}`]],
	};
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
		label: `EDDN observations on ${run.days} ${run.days === 1 ? "day" : "days"}`,
		details: [
			["Days", String(run.days)], ["Observations", run.count.toLocaleString()],
			["Span", `${iso(run.start)} → ${iso(run.end)}`],
			["Basis", "UTC days with observations in the store snapshot; gaps within a day are not known"],
			...(index === 0 && firstSeen ? [["Capture start", firstSeen] as [string, string]] : []),
		],
	}));
}

/** Why there is no listener report, as a caption and a reason. */
function missing(feed?: EddnStatusFeed, error?: string): [string, string] | undefined {
	switch (feed?.status) {
		case "available":
			if (feed.workers?.length) return ["No EDDN listener report", "The EDDN worker reports no listener"];
		// falls through
		case "no_worker_status": return ["No EDDN worker status", "No EDDN worker has reported to this database"];
		case "migration_required": return ["No EDDN worker status", "The database has no EDDN worker status table"];
		case "not_configured": return ["No EDDN worker status", "This dashboard has no database"];
	}
	return feed || error ? ["EDDN worker status unavailable", "The EDDN status feed is not answering"] : undefined;
}

/** Seconds since the last saved message, or undefined without a usable time. `elapsed` is the age of the response. */
function saveAge({ listener, last_durable_age_seconds: age }: EddnWorker, elapsed: number) {
	return parse(listener?.last_durable_at) !== undefined && typeof age === "number" && age >= -CLOCK_AHEAD_SECONDS
		? Math.max(0, age + elapsed) : undefined;
}

/**
 * The worker the lane describes: one that reports recent saves, else one that
 * still reports, else the last to report. The key breaks ties, because the row
 * updated most recently alternates while several workers run.
 */
function chooseWorker(workers: readonly EddnWorker[], elapsed: number) {
	const ranked = workers.map(worker => {
		const age = saveAge(worker, elapsed);
		const fresh = worker.sample_age_seconds + elapsed <= WORKER_STALE_SECONDS;
		const rank = !fresh ? 2 : age !== undefined && age <= CAPTURE_STALE_SECONDS ? 0 : 1;
		return { worker, rank, silent: fresh ? 0 : worker.sample_age_seconds, key: workerKey(worker) };
	});
	return ranked.sort((a, b) => a.rank - b.rank || a.silent - b.silent || (a.key < b.key ? -1 : 1))[0]?.worker;
}

/** The recorded history: when it begins, its closed gaps and the gap still open at the report. */
function recorded({ capture }: EddnListener, now: number) {
	const first = parse(capture?.since);
	if (first === undefined) return { closed: [] };
	const since = Math.min(now, first);
	const gaps = (capture?.gaps ?? []).flatMap(gap => {
		const [start, end] = [parse(gap.from), parse(gap.until)];
		if (start === undefined || start > now || (gap.until && end === undefined)) return [];
		return [{ start, end: end && Math.min(now, Math.max(start, end)), cause: causes[gap.cause] ?? gap.cause.replaceAll("_", " ") }];
	}).sort((a, b) => a.start - b.start);
	const open = gaps.find(gap => gap.end === undefined);
	return {
		since, open,
		closed: gaps.filter((gap): gap is typeof gap & { end: number } => gap.end !== undefined && (!open || gap.start < open.start)),
	};
}

/**
 * The "EDDN live" lane at `now`, the server's clock in milliseconds: the span one
 * worker's listener captured, its gaps, the time nothing is known about, and older
 * days with observations from a store snapshot.
 */
export function eddnLane(feed: EddnStatusFeed | undefined, error: string | undefined, days: EddnDays, now: number | undefined): EddnLane {
	// Ages were measured when the response was sent, which is when `sampled_at_unix` was current.
	const elapsed = Math.max(0, (now ?? 0) / 1000 - Number(feed?.sampled_at_unix ?? (now ?? 0) / 1000));
	const worker = feed?.status === "available" ? chooseWorker(feed.workers ?? [], elapsed) : undefined;
	const listener = worker?.listener;
	if (now === undefined || !worker || !listener) {
		const [note, reason] = missing(feed, error) ?? ["EDDN worker status loading"];
		if (now === undefined) return { note, segments: [], gaps: [] };
		const runs = dayRuns(days, now);
		const last = runs.at(-1)?.end;
		return { note, gaps: [], segments: reason && (last ?? 0) < now ? [...runs, unknown(reason, now, last)] : runs };
	}

	const silent = worker.sample_age_seconds + elapsed;
	const { since, open, closed } = recorded(listener, now);
	const connected = parse(listener.started_at);
	const age = saveAge(worker, elapsed);
	const skewed = age === undefined && parse(listener.last_durable_at) !== undefined;
	const durable = age === undefined ? undefined : Math.min(now, parse(listener.last_durable_at)!);
	// The end of a gap is a saved message too, and may be newer than the listener's counters.
	const saves = [durable, since, ...closed.map(gap => gap.end)].filter(at => at !== undefined);
	const last = saves.length ? Math.max(...saves) : undefined;
	const start = since ?? connected ?? last;
	const gaps = closed.map(gap => captureGap(gap.start, gap.end, gap.cause));
	const segments: Segment[] = [];
	let end = last;
	let note = "EDDN capture current";
	/** The end of what the worker's report establishes. */
	let known = now;
	if (silent > WORKER_STALE_SECONDS) {
		note = `EDDN worker last reported ${duration(silent * 1000)} ago`;
		if (open) {
			end = open.start;
			known = Math.max(open.start, now - silent * 1000);
			gaps.push(captureGap(open.start, known, open.cause, "reported"));
		} else known = last ?? now;
		segments.push(unknown(`The EDDN worker last reported ${duration(silent * 1000)} ago`, now, open || last !== undefined ? known : undefined));
	} else if (!open && (skewed || (last === undefined && connected === undefined))) {
		note = "EDDN capture time not known";
		known = last ?? now;
		segments.push(unknown(skewed ? "The listener's last save time is ahead of the database clock"
			: "The listener has not reported when it last saved a message", now, last));
	} else {
		// A listener that died uncleanly leaves no event, so only the last save shows that capture stopped.
		const quiet = last === undefined ? (now - connected!) / 1000 : last === durable ? age! : (now - last) / 1000;
		const stopped = open || quiet > CAPTURE_STALE_SECONDS
			? Math.min(open?.start ?? now, quiet > CAPTURE_STALE_SECONDS ? last ?? connected! : now) : undefined;
		if (stopped !== undefined) {
			end = stopped;
			gaps.push(captureGap(stopped, now, open?.cause ?? "not recorded", "now"));
			if (now - stopped >= OUTAGE_MS) note = `No EDDN capture for ${duration(now - stopped)}`;
		} else if (last === undefined) note = "EDDN listener just connected";
		else end = now;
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
			id: "eddn-live", lane: "eddn-live", start, end, pieces, status: "captured", label: "EDDN live capture",
			details: [
				["Captured", duration(end - start - lost)],
				["Span", `${iso(start)} → ${end === now ? "now" : iso(end)}`],
				...(durable === undefined ? [] : [["Last saved message", iso(durable)] as [string, string]]),
				...(since === undefined ? [
					...(connected === undefined ? [] : [["Connected since", iso(connected)]]),
					["Gaps", "Not reported by this worker"], ["Earlier", "Earlier capture history is not reported"],
				] as [string, string][] : [
					["Gaps", gaps.length ? `${gaps.length}, ${duration(gaps.reduce((sum, gap) => sum + gap.end - gap.start, 0))} in all` : "None recorded"],
					["Earlier", `No capture record before ${iso(since)}${listener.capture?.truncated ? "; older history was left out" : ""}`],
				] as [string, string][]),
				...(feed!.workers!.length > 1 ? [["Worker", `${worker.host}:${worker.root}`] as [string, string]] : []),
			],
		});
	}
	const starts = [...segments, ...gaps].map(item => item.start).filter(at => at !== undefined);
	const runs = dayRuns(days, now, starts.length ? [Math.min(...starts), known] : undefined);
	return { note, gaps, segments: [...runs, ...segments] };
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
			return { id: first.id, gaps, left, right, outage, label: outage ? "EDDN capture gap" : "Short EDDN capture gap", details: first.details };
		}
		const counts = new Map<string, number>();
		for (const { cause } of gaps) counts.set(cause, (counts.get(cause) ?? 0) + 1);
		return {
			id: first.id, gaps, left, right, outage, label: `${gaps.length} ${outage ? "" : "short "}EDDN capture gaps`,
			details: [
				["Total length", duration(lengths.reduce((sum, length) => sum + length, 0))], ["Longest", duration(Math.max(...lengths))],
				["Between", `${iso(first.start)} → ${final.open ? "still open" : iso(final.end)}`],
				["Causes", [...counts].map(([cause, count]) => `${cause} (${count})`).join(", ")],
			],
		};
	});
}
