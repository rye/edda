import { expect, test } from "bun:test";
import { remember, type History } from "../src/next/eddn-health";
import type { EddnStatusFeed } from "../src/next/feeds";
import { iso, type EddnDays } from "../src/next/timeline-data";
import { databaseTime, eddnLane, gapMarks } from "../src/next/timeline-eddn";
import { capture, gap, liveFeed, liveWorker, now } from "./eddn-timeline-fixtures";

const hour = 3_600_000;
const none: EddnDays = { days: [] };
const observed = (...dates: string[]): EddnDays => ({ days: dates.map(date => ({ at: Date.parse(date), count: 5n })) });
/** `at` is the current time. Responses arrived at `now`. */
const lane = (feed?: EddnStatusFeed, days = none, at = now, { error, resumed, history }: { error?: string; resumed?: boolean; history?: History } = {}) => {
	const { note, segments, gaps } = eddnLane({ feed, error, days, history, clock: { now: at, elapsed: (at - now) / 1000, resumed } });
	const bounds = ({ start, end }: { start?: number; end: number }) => [start === undefined ? null : iso(start), iso(end)];
	const of = (status: string) => segments.filter(segment => segment.status === status);
	return {
		note, all: segments, live: of("captured").map(bounds)[0], pieces: of("captured")[0]?.pieces?.map(([start, end]) => [iso(start), iso(end)]),
		unknown: segments.filter(segment => segment.status === "unknown" && !segment.faint).map(bounds)[0],
		unrecorded: segments.filter(segment => segment.faint).map(bounds), runs: of("observed").map(bounds), raw: gaps,
		gaps: gaps.map(entry => [...bounds(entry), entry.open ?? "closed", entry.cause]),
		details: (status: string) => Object.fromEntries(of(status)[0]?.details ?? []),
	};
};

test("recorded history runs from its start to Now, less its gaps", () => {
	const result = lane(liveFeed([liveWorker({ capture: capture(-60, [gap(-20, 3600, "capture_stop"), gap(-5, 20, "reconnect")]) })]));
	expect(result.note).toBe("Live messages arrive now");
	expect(result.live).toEqual(["2026-12-11T00:00:00Z", "2026-12-13T12:00:00Z"]);
	// A short gap does not split the bar.
	expect(result.pieces).toEqual([["2026-12-11T00:00:00Z", "2026-12-12T16:00:00Z"], ["2026-12-12T17:00:00Z", "2026-12-13T12:00:00Z"]]);
	expect(result.gaps).toEqual([
		["2026-12-12T16:00:00Z", "2026-12-12T17:00:00Z", "closed", "listener stopped"],
		["2026-12-13T07:00:00Z", "2026-12-13T07:00:20Z", "closed", "connection lost"],
	]);
	expect(result.unknown).toBeUndefined();
	expect(result.details("captured")).toMatchObject({
		Span: "Dec 11, 00:00 UTC to now", Gaps: "2, 60 minutes in all", Earlier: "No capture record before Dec 11, 00:00 UTC",
	});
});

test("truncated history says that older gaps were left out", () => {
	const result = lane(liveFeed([liveWorker({ capture: capture(-60, [], true) })]));
	expect(result.details("captured").Earlier).toBe("No capture record before Dec 11, 00:00 UTC; older history was left out");
});

test("a worker without history shows the time since the listener connected", () => {
	const result = lane(liveFeed([liveWorker({ capture: null })]));
	expect(result.live).toEqual(["2026-12-13T10:00:00Z", "2026-12-13T12:00:00Z"]);
	expect(result.gaps).toEqual([]);
	expect(result.details("captured")).toMatchObject({
		"Connected since": "Dec 13, 10:00 UTC", Earlier: "Earlier capture history is not reported",
	});
});

test("capture that stopped leaves an open gap from the last saved message", () => {
	// A listener that died uncleanly has recorded nothing yet.
	for (const history of [capture(-60), null]) {
		const result = lane(liveFeed([liveWorker({ saved: 3600, capture: history })]));
		expect(result.note).toBe("No live messages for 60 minutes");
		expect(result.live?.[1]).toBe("2026-12-13T11:00:00Z");
		expect(result.gaps).toEqual([["2026-12-13T11:00:00Z", "2026-12-13T12:00:00Z", "now", "not recorded"]]);
		expect(result.unknown).toBeUndefined();
	}
	// A recorded open gap gives the cause, and is not drawn twice.
	const open = lane(liveFeed([liveWorker({ saved: 3 * 3600 + 5, capture: capture(-60, [gap(-3, null, "capture_failed")]) })]));
	expect(open.gaps).toEqual([["2026-12-13T08:59:55Z", "2026-12-13T12:00:00Z", "now", "listener failed"]]);
	// The limit is 120 seconds.
	expect(lane(liveFeed([liveWorker({ saved: 120 })])).gaps).toEqual([]);
	expect(lane(liveFeed([liveWorker({ saved: 121 })])).gaps).toHaveLength(1);
	// A listener that connected and saved nothing has a gap since then.
	const silent = lane(liveFeed([liveWorker({ saved: null, capture: null })]));
	expect(silent.live).toBeUndefined();
	expect(silent.gaps[0]?.[0]).toBe("2026-12-13T10:00:00Z");
	expect(lane(liveFeed([liveWorker({ saved: null, capture: null, connected: -30 })]))).toMatchObject({ note: "The live feed has just connected", gaps: [] });
});

test("a brief open gap does not call capture stopped", () => {
	const result = lane(liveFeed([liveWorker({ saved: 25, capture: capture(-60, [gap(-20 / 3600, null, "reconnect")]) })]));
	expect(result.note).toBe("Live messages arrive now");
	expect(result.gaps).toEqual([["2026-12-13T11:59:40Z", "2026-12-13T12:00:00Z", "now", "connection lost"]]);
});

test("a stale report makes the time since unknown, not a gap", () => {
	const stale = { reported: 7200, saved: 7205 };
	const result = lane(liveFeed([liveWorker(stale)]));
	expect(result.note).toBe("The live feed worker last reported 2 hours ago");
	expect(result.live?.[1]).toBe("2026-12-13T09:59:55Z");
	expect(result.unknown).toEqual(["2026-12-13T09:59:55Z", "2026-12-13T12:00:00Z"]);
	expect(result.gaps).toEqual([]);
	// A gap that was open at that report is known only up to it.
	const open = lane(liveFeed([liveWorker({ ...stale, capture: capture(-60, [gap(-3, null, "reconnect")]) })]));
	expect(open.gaps).toEqual([["2026-12-13T09:00:00Z", "2026-12-13T10:00:00Z", "reported", "connection lost"]]);
	expect(open.unknown).toEqual(["2026-12-13T10:00:00Z", "2026-12-13T12:00:00Z"]);
	expect(Object.fromEntries(open.raw[0].details)).toMatchObject({
		Missing: "Dec 13, 09:00 UTC to still open at the last report, Dec 13, 10:00 UTC", Length: "60 minutes at the last report",
	});
	expect(Object.fromEntries(gapMarks([...open.raw, ...open.raw], () => 0)[0].details).Between).toEndWith("still open at the last report, Dec 13, 10:00 UTC");
	// The limit is 90 seconds.
	expect(lane(liveFeed([liveWorker({ reported: 90, saved: 95 })])).unknown).toBeUndefined();
	expect(lane(liveFeed([liveWorker({ reported: 91, saved: 95 })])).unknown?.[0]).toBe("2026-12-13T11:58:25Z");
});

test("without a worker status the time after the last known day is unknown, with a reason", () => {
	for (const [status, reason] of [
		["no_worker_status", "No live feed worker has reported to this database"],
		["migration_required", "The database has no table for the live feed worker"],
		["not_configured", "This dashboard has no database"],
	]) {
		const result = lane({ status });
		expect(result.note).toBe(status === "no_worker_status" ? "No live feed worker has reported" : "The live feed is unknown");
		expect(result.unknown).toEqual([null, "2026-12-13T12:00:00Z"]);
		expect(result.details("unknown").Reason).toBe(reason);
		expect(result.unrecorded).toEqual([]);
		expect(lane({ status }, observed("2026-12-10")).unknown).toEqual(["2026-12-11T00:00:00Z", "2026-12-13T12:00:00Z"]);
	}
	expect(lane({ status: "unavailable" }).note).toBe("The live feed is unknown");
	expect(lane(undefined, none, now, { error: "Feed unavailable." }).note).toBe("The live feed is unknown");
	expect(lane(liveFeed([{ ...liveWorker(), listener: null }])).note).toBe("The live feed worker reports no listener");
	// Nothing is claimed before the first response.
	expect(lane()).toMatchObject({ note: "Reading the live feed", all: [] });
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
	// A worker without a listener report comes last, and time does not change the choice.
	expect(named({ ...liveWorker(), host: "worker-9", listener: null }, gone)).toBe("worker-0:/spool");
	const aging = liveWorker({ host: "worker-a", reported: 80, saved: 110 });
	const feed = liveFeed([aging, current]);
	for (const seconds of [0, 15, 60]) expect(lane(feed, none, now + seconds * 1000).details("captured").Worker).toBe("worker-a:/spool");
});

test("a listener clock ahead of the database never draws past Now", () => {
	const slight = lane(liveFeed([liveWorker({ saved: -20 })]));
	expect([slight.note, slight.live?.[1]]).toEqual(["Live messages arrive now", "2026-12-13T12:00:00Z"]);
	// Further ahead, the last save says nothing, so neither capture nor a gap is claimed.
	const far = lane(liveFeed([liveWorker({ saved: -31, capture: capture(-60, [gap(-20, 3600, "reconnect")]) })]));
	expect(far.live?.[1]).toBe("2026-12-12T17:00:00Z");
	expect(far.unknown).toEqual(["2026-12-12T17:00:00Z", "2026-12-13T12:00:00Z"]);
	expect(far.gaps).toHaveLength(1);
});

test("an old response claims neither capture nor a worker that stopped", () => {
	const feed = liveFeed([liveWorker({ capture: capture(-60, [gap(-20, 3600, "capture_stop")]) })]);
	expect(lane(feed, none, now + 30_000)).toMatchObject({ note: "Live messages arrive now", unknown: undefined });
	for (const error of [undefined, "Feed unavailable."]) {
		const result = lane(feed, none, now + 600_000, { error });
		expect(result.note).toBe("The status of the live feed is from 10 minutes ago");
		expect(result.details("unknown").Reason).toBe("No capture record for this time");
		expect(result.all.find(segment => segment.status === "unknown" && !segment.faint)?.details[0]).toEqual(["Reason", "This page last received a status 10 minutes ago"]);
		expect(result.live?.[1]).toBe("2026-12-13T11:59:54Z");
		expect(result.unknown).toEqual(["2026-12-13T11:59:54Z", "2026-12-13T12:10:00Z"]);
		expect(result.gaps).toHaveLength(1);
	}
	// The same goes for a capture stop and for a missing worker.
	expect(lane(liveFeed([liveWorker({ saved: 3600 })]), none, now + 600_000)).toMatchObject({ gaps: [], unknown: ["2026-12-13T11:00:00Z", "2026-12-13T12:10:00Z"] });
	expect(lane({ status: "no_worker_status", received_at_ms: now }, none, now + 600_000).note).toBe("The status of the live feed is from 10 minutes ago");
	// A page shown again waits for a response before it says so, unless one failed.
	expect(lane(feed, none, now + 600_000, { resumed: true })).toMatchObject({ note: "Checking the live feed", live: ["2026-12-11T00:00:00Z", "2026-12-13T11:59:54Z"] });
	expect(lane(feed, none, now + 600_000, { resumed: true, error: "Feed unavailable." }).note).toBe("The status of the live feed is from 10 minutes ago");
	expect(lane(feed, none, now + 20_000, { resumed: true }).note).toBe("Live messages arrive now");
});

test("time without a record is unknown on both sides of each snapshot run", () => {
	const days = observed("2026-12-05", "2026-12-07", "2026-12-08");
	const result = lane(liveFeed([liveWorker({ capture: capture(-48, [], true) })]), days);
	expect(result.unrecorded).toEqual([
		[null, "2026-12-05T00:00:00Z"], ["2026-12-06T00:00:00Z", "2026-12-07T00:00:00Z"], ["2026-12-09T00:00:00Z", "2026-12-11T12:00:00Z"],
	]);
	expect(result.details("unknown").Reason).toBe("No capture record for this time; older history was left out");
	expect(new Set(result.all.map(segment => segment.id)).size).toBe(result.all.length);
	// Without a worker, only the time after the last day has another reason.
	const missing = lane({ status: "no_worker_status" }, days);
	expect(missing.unrecorded).toEqual([[null, "2026-12-05T00:00:00Z"], ["2026-12-06T00:00:00Z", "2026-12-07T00:00:00Z"]]);
	expect(missing.unknown?.[0]).toBe("2026-12-09T00:00:00Z");
	// Every instant up to Now is accounted for once.
	for (const { all, raw } of [result, missing, lane(liveFeed([liveWorker({ reported: 90_000, saved: 90_000, capture: capture(-48, [gap(-30, null, "reconnect")]) })]), days)]) {
		let at = -Infinity;
		for (const { start, end } of [...all, ...raw].sort((a, b) => (a.start ?? -Infinity) - (b.start ?? -Infinity))) {
			expect(start ?? -Infinity).toBe(at);
			at = end;
		}
		expect(at).toBe(now);
	}
});

test("history without a usable last save is unknown after the last receipt, not a gap", () => {
	const result = lane(liveFeed([liveWorker({ saved: null, capture: capture(-60, [gap(-20, 3600, "reconnect")]) })]));
	expect(result.live).toEqual(["2026-12-11T00:00:00Z", "2026-12-12T17:00:00Z"]);
	expect(result.unknown).toEqual(["2026-12-12T17:00:00Z", "2026-12-13T12:00:00Z"]);
	expect(result.gaps).toHaveLength(1);
	// A recorded open gap still counts, from its own start.
	const open = lane(liveFeed([liveWorker({ saved: null, capture: capture(-60, [gap(-2, null, "reconnect")]) })]));
	expect(open.gaps).toEqual([["2026-12-13T10:00:00Z", "2026-12-13T12:00:00Z", "now", "connection lost"]]);
	expect(open.live?.[1]).toBe("2026-12-13T10:00:00Z");
});

test("a rising message count outweighs a listener clock that is behind", () => {
	const [before, after] = [-20, 0].map(seconds => liveWorker({ at: now + seconds * 1000, saved: 600 }));
	expect(lane(liveFeed([after])).gaps).toHaveLength(1);
	const history = remember(remember(new Map(), [before]), [after]);
	const result = lane(liveFeed([after]), none, now, { history });
	expect([result.note, result.gaps, result.live?.[1]]).toEqual(["Live messages arrive now", [], "2026-12-13T12:00:00Z"]);
	expect(result.details("captured")["Last saved message"]).toBe("After Dec 13, 11:59 UTC, from the message count");
});

test("the response is dated by the database, and a gap that starts after it is kept", () => {
	expect(databaseTime({ ...liveFeed([liveWorker()]), sampled_at_unix: now / 1000 - 300 })).toBe(now);
	expect(databaseTime({ status: "no_worker_status", sampled_at_unix: now / 1000 })).toBeUndefined();
	const result = lane(liveFeed([liveWorker({ saved: 1, capture: capture(-60, [gap(10 / 3600, null, "reconnect")]) })]));
	expect(result.gaps).toEqual([["2026-12-13T12:00:00Z", "2026-12-13T12:00:00Z", "now", "connection lost"]]);
	expect(gapMarks(result.raw, () => 0)).toHaveLength(1);
});

test("gaps too narrow to tell apart share one mark", () => {
	const { raw } = lane(liveFeed([liveWorker({ capture: capture(-60, [
		gap(-50, 7200, "capture_stop"), gap(-40, 10, "reconnect"), gap(-39.9, 20, "reconnect"), gap(-39.8, 30, "capture_start"),
		gap(-20, 300, "capture_failed"), gap(-19.9, 15, "reconnect"),
	]) })]));
	// Ten pixels an hour.
	const marks = gapMarks(raw, at => (at - now) / hour * 10);
	expect(marks.map(mark => [mark.label, mark.outage, mark.gaps.length])).toEqual([
		["No live messages", true, 1], ["3 short breaks in live messages", false, 3], ["2 breaks in live messages", true, 2],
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
