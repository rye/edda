import { expect, test } from "bun:test";
import type { EddnStatusFeed } from "../src/next/feeds";
import { iso, type EddnDays } from "../src/next/timeline-data";
import { eddnLane, gapMarks } from "../src/next/timeline-eddn";
import { capture, gap, liveFeed, liveWorker, now } from "./eddn-timeline-fixtures";

const hour = 3_600_000;
const none: EddnDays = { days: [] };
const observed = (...dates: string[]): EddnDays => ({ days: dates.map(date => ({ at: Date.parse(date), count: 5n })) });
const lane = (feed?: EddnStatusFeed, days = none, at = now, error?: string) => {
	const { note, segments, gaps } = eddnLane(feed, error, days, at);
	const bounds = ({ start, end }: { start?: number; end: number }) => [start === undefined ? null : iso(start), iso(end)];
	const of = (status: string) => segments.filter(segment => segment.status === status);
	return {
		note, all: segments, live: of("captured").map(bounds)[0], pieces: of("captured")[0]?.pieces?.map(([start, end]) => [iso(start), iso(end)]),
		unknown: of("unknown").map(bounds)[0], runs: of("observed").map(bounds), raw: gaps,
		gaps: gaps.map(entry => [...bounds(entry), entry.open ? "open" : "closed", entry.cause]),
		details: (status: string) => Object.fromEntries(of(status)[0]?.details ?? []),
	};
};

test("recorded history runs from its start to Now, less its gaps", () => {
	const result = lane(liveFeed([liveWorker({ capture: capture(-60, [gap(-20, 3600, "capture_stop"), gap(-5, 20, "reconnect")]) })]));
	expect(result.note).toBe("EDDN capture current");
	expect(result.live).toEqual(["2026-12-11T00:00:00Z", "2026-12-13T12:00:00Z"]);
	// A short gap does not split the bar.
	expect(result.pieces).toEqual([["2026-12-11T00:00:00Z", "2026-12-12T16:00:00Z"], ["2026-12-12T17:00:00Z", "2026-12-13T12:00:00Z"]]);
	expect(result.gaps).toEqual([
		["2026-12-12T16:00:00Z", "2026-12-12T17:00:00Z", "closed", "listener stopped"],
		["2026-12-13T07:00:00Z", "2026-12-13T07:00:20Z", "closed", "connection lost"],
	]);
	expect(result.unknown).toBeUndefined();
	expect(result.details("captured")).toMatchObject({
		Span: "2026-12-11T00:00:00Z → now", Gaps: "2, 60 minutes in all", Earlier: "No capture record before 2026-12-11T00:00:00Z",
	});
});

test("truncated history says that older gaps were left out", () => {
	const result = lane(liveFeed([liveWorker({ capture: capture(-60, [], true) })]));
	expect(result.details("captured").Earlier).toBe("No capture record before 2026-12-11T00:00:00Z; older history was left out");
});

test("a worker without history shows the time since the listener connected", () => {
	const result = lane(liveFeed([liveWorker({ capture: null })]));
	expect(result.live).toEqual(["2026-12-13T10:00:00Z", "2026-12-13T12:00:00Z"]);
	expect(result.gaps).toEqual([]);
	expect(result.details("captured")).toMatchObject({
		"Connected since": "2026-12-13T10:00:00Z", Earlier: "Earlier capture history is not reported",
	});
});

test("capture that stopped leaves an open gap from the last saved message", () => {
	// A listener that died uncleanly has recorded nothing yet.
	for (const history of [capture(-60), null]) {
		const result = lane(liveFeed([liveWorker({ saved: 3600, capture: history })]));
		expect(result.note).toBe("No EDDN capture for 60 minutes");
		expect(result.live?.[1]).toBe("2026-12-13T11:00:00Z");
		expect(result.gaps).toEqual([["2026-12-13T11:00:00Z", "2026-12-13T12:00:00Z", "open", "not recorded"]]);
		expect(result.unknown).toBeUndefined();
	}
	// A recorded open gap gives the cause, and is not drawn twice.
	const open = lane(liveFeed([liveWorker({ saved: 3 * 3600 + 5, capture: capture(-60, [gap(-3, null, "capture_failed")]) })]));
	expect(open.gaps).toEqual([["2026-12-13T08:59:55Z", "2026-12-13T12:00:00Z", "open", "listener failed"]]);
	// The limit is 120 seconds.
	expect(lane(liveFeed([liveWorker({ saved: 120 })])).gaps).toEqual([]);
	expect(lane(liveFeed([liveWorker({ saved: 121 })])).gaps).toHaveLength(1);
	// A listener that connected and saved nothing has a gap since then.
	const silent = lane(liveFeed([liveWorker({ saved: null, capture: null })]));
	expect(silent.live).toBeUndefined();
	expect(silent.gaps[0]?.[0]).toBe("2026-12-13T10:00:00Z");
	expect(lane(liveFeed([liveWorker({ saved: null, capture: null, connected: -30 })]))).toMatchObject({ note: "EDDN listener just connected", gaps: [] });
});

test("a brief open gap does not call capture stopped", () => {
	const result = lane(liveFeed([liveWorker({ saved: 25, capture: capture(-60, [gap(-20 / 3600, null, "reconnect")]) })]));
	expect(result.note).toBe("EDDN capture current");
	expect(result.gaps).toEqual([["2026-12-13T11:59:40Z", "2026-12-13T12:00:00Z", "open", "connection lost"]]);
});

test("a stale report makes the time since unknown, not a gap", () => {
	const stale = { reported: 7200, saved: 7205 };
	const result = lane(liveFeed([liveWorker(stale)]));
	expect(result.note).toBe("EDDN worker last reported 2 hours ago");
	expect(result.live?.[1]).toBe("2026-12-13T09:59:55Z");
	expect(result.unknown).toEqual(["2026-12-13T09:59:55Z", "2026-12-13T12:00:00Z"]);
	expect(result.gaps).toEqual([]);
	// A gap that was open at that report is known only up to it.
	const open = lane(liveFeed([liveWorker({ ...stale, capture: capture(-60, [gap(-3, null, "reconnect")]) })]));
	expect(open.gaps).toEqual([["2026-12-13T09:00:00Z", "2026-12-13T10:00:00Z", "open", "connection lost"]]);
	expect(open.unknown).toEqual(["2026-12-13T10:00:00Z", "2026-12-13T12:00:00Z"]);
	// A report ages between polls.
	const feed = liveFeed([liveWorker()]);
	expect(lane(feed, none, now + 85_000).unknown).toBeUndefined();
	expect(lane(feed, none, now + 86_000).unknown?.[0]).toBe("2026-12-13T11:59:54Z");
});

test("without a worker status the time after the last known day is unknown, with a reason", () => {
	for (const [status, reason] of [
		["no_worker_status", "No EDDN worker has reported to this database"],
		["migration_required", "The database has no EDDN worker status table"],
		["not_configured", "This dashboard has no database"],
	]) {
		const result = lane({ status });
		expect(result.note).toBe("No EDDN worker status");
		expect(result.unknown).toEqual([null, "2026-12-13T12:00:00Z"]);
		expect(result.details("unknown").Reason).toBe(reason);
		expect(lane({ status }, observed("2026-12-10")).unknown).toEqual(["2026-12-11T00:00:00Z", "2026-12-13T12:00:00Z"]);
	}
	expect(lane({ status: "unavailable" }).note).toBe("EDDN worker status unavailable");
	expect(lane(undefined, none, now, "Feed unavailable.").note).toBe("EDDN worker status unavailable");
	expect(lane(liveFeed([{ ...liveWorker(), listener: null }])).note).toBe("No EDDN listener report");
	// Nothing is claimed before the first response.
	expect(lane()).toMatchObject({ note: "EDDN worker status loading", all: [] });
});

test("snapshot days stay outside the capture record and never cover a gap", () => {
	const days = observed("2026-12-07", "2026-12-08", "2026-12-10", "2026-12-11", "2026-12-12", "2026-12-13");
	// The record begins at noon on the 11th, and the 12th has a gap.
	const result = lane(liveFeed([liveWorker({ capture: capture(-48, [gap(-30, 7200, "capture_stop")]) })]), days);
	expect(result.runs).toEqual([["2026-12-07T00:00:00Z", "2026-12-09T00:00:00Z"], ["2026-12-10T00:00:00Z", "2026-12-11T12:00:00Z"]]);
	for (const run of result.all.filter(segment => segment.status === "observed")) {
		for (const entry of result.raw) expect(run.end <= entry.start || run.start! >= entry.end).toBe(true);
		expect(run.end).toBeLessThanOrEqual(now - 48 * hour);
	}
	// After a stale report, only days that began later say anything.
	const stale = lane(liveFeed([liveWorker({ reported: 60 * 3600, saved: 60 * 3600, capture: capture(-72) })]), days);
	expect(stale.runs.at(-1)).toEqual(["2026-12-11T00:00:00Z", "2026-12-13T12:00:00Z"]);
	// A day counts only up to the snapshot that reported it.
	const snapshot = { ...observed("2026-12-13"), snapshotAt: now - 3 * hour };
	expect(lane({ status: "no_worker_status" }, snapshot).runs).toEqual([["2026-12-13T00:00:00Z", "2026-12-13T09:00:00Z"]]);
});

test("the worker is chosen by its state, not by which row is newest", () => {
	const current = liveWorker({ host: "worker-b", reported: 14, saved: 20 });
	const quiet = liveWorker({ host: "worker-a", reported: 1, saved: 900 });
	const gone = liveWorker({ host: "worker-0", reported: 9000, saved: 9000 });
	const named = (...workers: (typeof current)[]) => lane(liveFeed(workers)).details("captured").Worker;
	expect(named(quiet, current, gone)).toBe("worker-b:/spool");
	expect(named(gone, quiet)).toBe("worker-a:/spool");
	const twin = { ...current, host: "worker-c", sample_age_seconds: 2 };
	expect([named(twin, current), named(current, twin)]).toEqual(["worker-b:/spool", "worker-b:/spool"]);
	expect(named(current)).toBeUndefined();
});

test("a listener clock ahead of the database never draws past Now", () => {
	const slight = lane(liveFeed([liveWorker({ saved: -20 })]));
	expect([slight.note, slight.live?.[1]]).toEqual(["EDDN capture current", "2026-12-13T12:00:00Z"]);
	// Further ahead, the last save says nothing, so neither capture nor a gap is claimed.
	const far = lane(liveFeed([liveWorker({ saved: -31, capture: capture(-60, [gap(-20, 3600, "reconnect")]) })]));
	expect(far.live?.[1]).toBe("2026-12-12T17:00:00Z");
	expect(far.unknown).toEqual(["2026-12-12T17:00:00Z", "2026-12-13T12:00:00Z"]);
	expect(far.gaps).toHaveLength(1);
});

test("gaps too narrow to tell apart share one mark", () => {
	const { raw } = lane(liveFeed([liveWorker({ capture: capture(-60, [
		gap(-50, 7200, "capture_stop"), gap(-40, 10, "reconnect"), gap(-39.9, 20, "reconnect"), gap(-39.8, 30, "capture_start"),
		gap(-20, 300, "capture_failed"), gap(-19.9, 15, "reconnect"),
	]) })]));
	// Ten pixels an hour.
	const marks = gapMarks(raw, at => (at - now) / hour * 10);
	expect(marks.map(mark => [mark.label, mark.outage, mark.gaps.length])).toEqual([
		["EDDN capture gap", true, 1], ["3 short EDDN capture gaps", false, 3], ["2 EDDN capture gaps", true, 2],
	]);
	expect(Object.fromEntries(marks[1].details)).toMatchObject({
		"Total length": "60 seconds", Longest: "30 seconds", Causes: "connection lost (2), listener restarted (1)",
	});
	// Closer in, each has its own mark.
	expect(gapMarks(raw, at => (at - now) / hour * 1000)).toHaveLength(6);
	const many = Array.from({ length: 32 }, (_, index) => gap(-32 + index, 10, "reconnect"));
	const crowded = gapMarks(lane(liveFeed([liveWorker({ capture: capture(-60, many) })])).raw, at => (at - now) / hour * 2);
	expect(crowded.every(mark => mark.right - mark.left <= 24)).toBe(true);
	expect(crowded.length).toBeLessThan(8);
});
