import { afterEach, beforeEach, expect, jest, test } from "bun:test";
import { Window } from "happy-dom";
import { act } from "react";
import type { Root } from "react-dom/client";
import { BackfillView } from "../src/next/backend/backfill";
import { barsOf, CoverageTimeline, summary } from "../src/next/coverage-timeline";
import type { CoverageFeed, EddnStatusFeed, ImportFeed, ImportProgress } from "../src/next/feeds";
import { useServerClock } from "../src/next/server-clock";
import { buildTimeline, due, iso, nextCutoff, viewRange } from "../src/next/timeline-data";
import { eddnLane } from "../src/next/timeline-eddn";
import { capture, gap, liveFeed, liveWorker } from "./eddn-timeline-fixtures";

const now = Date.parse("2026-12-13T12:00:00Z");
const progress = (source: string, classification: ImportProgress["classification"], observed_at: string,
	extra: Partial<ImportProgress["latest"]> = {}): ImportProgress => ({
	root: "/synthetic/root", scope_hash: "scope", source, classification, first_observed_at: "2026-11-01T00:00:00+00:00",
	latest: { observed_at, ordinal: 100, complete: classification === "complete", ...extra },
});
const generation = (artifact: string, kind: string, complete: boolean, nominal_cutoff: string,
	window_start: string | null = null, effective_cutoff: string | null = null) =>
	({ artifact, kind, complete, nominal_cutoff, window_start, effective_cutoff, observed_data_cutoff: effective_cutoff });

const imports: ImportFeed = {
	status: "available", sampled_at_unix: now / 1000,
	imports: [
		progress("full-a", "stopped", "2026-12-01T00:00:00+00:00", { source_position: 40, source_total: 100, ordinal: "40300000" }),
		progress("month-a", "complete", "2026-11-21T03:00:00+00:00"),
		progress("month-b", "superseded", "2026-11-22T03:00:00+00:00"),
		progress("day-2", "complete", "2026-12-13T01:00:00+00:00"),
		progress("live-day", "active", "2026-12-13T11:59:00+00:00"),
	],
	maintenance: {
		phase: "idle", tier: "day", etag: '"day-2"', last_modified: null, bytes: 1, ordinal: 1, next_poll: null,
		last_error: null, lease_holder: null,
		chain_state: {
			scope_hash: "scope",
			chain: {
				baseline_status: "baseline incomplete",
				continuous_since: "2026-12-11T21:59:00Z", covered_until: "2026-12-12T21:59:00Z",
				gaps: [
					{ from: "2026-11-20T21:59:00Z", until: "2026-11-25T21:59:00Z" },
					{ from: "2026-11-26T21:59:00Z", until: "2026-12-11T21:59:00Z" },
				],
			},
			accepted_gaps: [
				{ start: "1970-01-01T00:00:00Z", end: "2026-10-21T22:00:00Z", accepted_by_operator: true },
				{ start: "2026-11-20T21:59:00Z", end: "2026-11-25T21:59:00Z", accepted_by_operator: true },
			],
			generations: [
				generation("full-a", "full", false, "2026-11-01T22:00:00Z"),
				generation("month-a", "month", true, "2026-11-20T22:00:00Z", "2026-10-21T22:00:00Z", "2026-11-20T21:59:00Z"),
				generation("month-b", "month", false, "2026-11-21T22:00:00Z"),
				generation("day-1", "day", true, "2026-11-26T22:00:00Z", "2026-11-25T21:59:00Z", "2026-11-26T21:59:00Z"),
				generation("day-2", "day", true, "2026-12-12T22:00:00Z", "2026-12-11T21:59:00Z", "2026-12-12T21:59:00Z"),
			],
		},
	},
};
const coverage: CoverageFeed = {
	status: "available", sampled_at_unix: now / 1000,
	snapshots: { store: { observed_at: "2026-12-13T00:00:00Z", complete: true, data: {
		schema: 2,
		evidence: {
			sources: [
				{ label: "EDDN live", observations: 15, first_seen: "2026-12-01T00:10:00.000000Z", last_seen: "2026-12-05T08:00:00.000000Z" },
				{ label: "EDDN archives", observations: 9, first_seen: "2026-11-28T00:00:00.000000Z", last_seen: "2026-12-04T23:00:00.000000Z" },
			],
			eddn_days: [["2026-12-01", 5], ["2026-12-02", 7], ["2026-12-05", 3]],
		},
	} } },
};

test("archives without a count and days that end before the snapshot", () => {
	const later = structuredClone(coverage);
	const store = later.snapshots!.store!;
	const [live, archives] = store.data.evidence!.sources!;
	delete archives.observations;
	store.data.schema = 3;
	store.data.evidence = { ...store.data.evidence, sources: [live, archives], days_until: "2026-12-05T09:00:00.000000Z" };
	const { segments, eddnDays } = buildTimeline(imports, later);
	expect(segments.find(segment => segment.id === "eddn-archive")!.details)
		.toEqual([["First", "Nov 28, 00:00 UTC"], ["Last", "Dec 4, 23:00 UTC"]]);
	expect(eddnDays.snapshotAt).toBe(Date.parse("2026-12-05T09:00:00Z"));
});

const nobody: ReturnType<typeof eddnLane> = { note: "", segments: [], gaps: [] };
/** The bars of a chart whose plot is 800 pixels wide. */
const bars = (timeline: ReturnType<typeof buildTimeline>, live = nobody, range: [number, number] = viewRange(timeline.extent, "all", now, timeline.next)) =>
	barsOf(timeline, live, range, now, at => 800 * (at - range[0]) / (range[1] - range[0]));

test("builds lanes, gaps, the covered band and the next cutoff from a synthetic feed", () => {
	// Another scope's import of the chain's month artifact never colors the chain.
	const other = { ...progress("month-b", "active", "2026-12-13T11:59:00+00:00"), scope_hash: "other" };
	const timeline = buildTimeline({ ...imports, imports: [...imports.imports!, other] }, coverage);
	expect(timeline.chainSource).toBe("maintenance");
	const bounds = Object.fromEntries(timeline.segments.map(segment =>
		[segment.id, [segment.start === undefined ? null : iso(segment.start), iso(segment.end), segment.status]]));
	expect(bounds).toEqual({
		"full:full-a": [null, "2026-11-01T22:00:00Z", "stopped"],
		"month:month-a": ["2026-10-21T22:00:00Z", "2026-11-20T21:59:00Z", "complete"],
		"month:month-b": ["2026-10-22T22:00:00Z", "2026-11-21T22:00:00Z", "superseded"],
		"day:day-1": ["2026-11-25T21:59:00Z", "2026-11-26T21:59:00Z", "complete"],
		"day:day-2": ["2026-12-11T21:59:00Z", "2026-12-12T21:59:00Z", "complete"],
		"eddn-archive": ["2026-11-28T00:00:00Z", "2026-12-04T23:00:00Z", "observed"],
	});
	expect(timeline.segments.find(segment => segment.id === "full:full-a")!.details).toContainEqual(["State", "Stopped before its end, 40.0% done"]);
	expect(timeline.gaps.map(gap => [iso(gap.start), iso(gap.end), gap.label])).toEqual([
		["2026-11-20T21:59:00Z", "2026-11-25T21:59:00Z", "Missing, accepted"],
		["2026-11-26T21:59:00Z", "2026-12-11T21:59:00Z", "Missing"],
		["1970-01-01T00:00:00Z", "2026-10-21T22:00:00Z", "Missing, accepted"],
	]);
	// Every import counts, also those before a gap.
	expect(timeline.covered!.pieces.map(({ start, end }) => [iso(start!), iso(end)])).toEqual([
		["2026-10-21T22:00:00Z", "2026-11-20T21:59:00Z"], ["2026-11-25T21:59:00Z", "2026-11-26T21:59:00Z"], ["2026-12-11T21:59:00Z", "2026-12-12T21:59:00Z"],
	]);
	expect(summary(timeline)).toBe("Covered from Oct 22 to Dec 12, except Nov 21 to 25 and 27 to Dec 11. Nothing before Oct 22 has been imported.");
	expect(iso(timeline.next!)).toBe("2026-12-13T22:00:00Z");
	// The epoch sentinel of a bootstrap gap never stretches the axis.
	expect(timeline.extent!.map(iso)).toEqual(["2026-10-21T22:00:00Z", "2026-12-13T22:00:00Z"]);
});

test("a full dump and a later day cover everything before the day's end", () => {
	const { chain_state } = imports.maintenance!;
	const generations = [
		generation("full-a", "full", true, "2026-12-11T22:00:00Z", null, "2026-12-11T21:59:00Z"),
		generation("day-2", "day", true, "2026-12-12T22:00:00Z", "2026-12-11T21:59:00Z", "2026-12-12T21:59:00Z"),
	];
	// Earlier workers still report the gaps from before the full dump.
	for (const gaps of [[], chain_state!.chain!.gaps]) {
		const anchored: ImportFeed = { ...imports, maintenance: { ...imports.maintenance!, chain_state: {
			...chain_state!, generations, chain: { ...chain_state!.chain!, baseline_status: "anchored", gaps },
		} } };
		const { covered, gaps: shown, extent } = buildTimeline(anchored, coverage);
		expect(covered).toEqual({ start: undefined, end: Date.parse("2026-12-12T21:59:00Z"), pieces: [{ start: undefined, end: Date.parse("2026-12-12T21:59:00Z") }] });
		expect(shown).toEqual([]);
		expect(extent![1]).toBe(Date.parse("2026-12-13T22:00:00Z"));
		const timeline = buildTimeline(anchored, coverage);
		expect(summary(timeline)).toBe("Covered without a break, from the very beginning to Dec 12.");
		// The bar begins where the plot does, whatever the range.
		const range: [number, number] = [now - 7 * 86_400_000, now + 86_400_000];
		expect(bars(timeline, undefined, range).filter(({ row }) => row === "covered").map(({ look, start }) => [look, start])).toEqual([["covered", range[0]]]);
	}
});

test("gaps after a full dump are all that is missing before the covered end", () => {
	const at = (day: number) => `2026-12-${day}T21:59:00Z`;
	const show = (anchor: number | undefined, since: number, ...gaps: [number, number][]) => {
		const { chain_state } = imports.maintenance!;
		const chain = {
			anchor: anchor === undefined ? null : { artifact: "full-a", cutoff: `2026-12-${anchor}T22:00:00Z`, observed_data_cutoff: at(anchor) },
			// What the worker reports with a gap after the full dump.
			baseline_status: "unanchored", continuous_since: at(since), covered_until: at(25), gaps: gaps.map(([from, until]) => ({ from: at(from), until: at(until) })),
		};
		const { covered, gaps: shown } = buildTimeline({ ...imports, maintenance: { ...imports.maintenance!, chain_state: { ...chain_state!, generations: [], accepted_gaps: [], chain } } });
		const day = (at?: number) => at === undefined ? null : new Date(at).getUTCDate();
		return { pieces: covered!.pieces.map(({ start, end }) => [day(start), day(end)]), gaps: shown.map(gap => [day(gap.start), day(gap.end)]) };
	};
	// The gap begins where the full dump ends, or after a dated dump.
	for (const full of [20, 18]) expect(show(full, 22, [20, 22])).toEqual({ pieces: [[null, 20], [22, 25]], gaps: [[20, 22]] });
	expect(show(15, 24, [15, 17], [18, 19], [21, 24])).toEqual({ pieces: [[null, 15], [17, 18], [19, 21], [24, 25]], gaps: [[15, 17], [18, 19], [21, 24]] });
	// An earlier worker lists a gap that the full dump fills in part.
	expect(show(20, 22, [10, 14], [19, 22])).toEqual({ pieces: [[null, 20], [22, 25]], gaps: [[20, 22]] });
	// Without a full dump, nothing is known from before the last gap.
	expect(show(undefined, 22, [20, 22])).toEqual({ pieces: [[22, 25]], gaps: [[20, 22]] });
});

test("falls back to the store snapshot chain and to the latest generations", () => {
	const { chain_state } = imports.maintenance!;
	const snapshot: CoverageFeed = { ...coverage, snapshots: { store: { ...coverage.snapshots!.store!, data: {
		...coverage.snapshots!.store!.data,
		spansh_coverage: { chain: chain_state!.chain!, latest_generations: chain_state!.generations!.slice(-1) },
	} } } };
	const timeline = buildTimeline(undefined, snapshot);
	expect(timeline.chainSource).toBe("snapshot");
	expect(timeline.segments.filter(segment => segment.lane === "day").map(segment => segment.id)).toEqual(["day:day-2"]);
	// Without accepted gaps every chain gap is unaccepted.
	expect(timeline.gaps.every(gap => !gap.accepted)).toBe(true);
	expect(buildTimeline(undefined, undefined)).toMatchObject({ segments: [], gaps: [], extent: undefined });
	// A truncated recent list still shows the newest full dump and month through latest_generations.
	const truncated: ImportFeed = { ...imports, maintenance: { ...imports.maintenance!, chain_state: {
		...chain_state!, generations: chain_state!.generations!.slice(-2), generations_truncated: true,
		latest_generations: [chain_state!.generations![0], chain_state!.generations![2], chain_state!.generations![4]],
	} } };
	const recent = buildTimeline(truncated, coverage);
	expect(recent.truncated).toBe(true);
	expect(recent.segments.filter(segment => !segment.lane.startsWith("eddn")).map(segment => segment.id))
		.toEqual(["full:full-a", "month:month-b", "day:day-1", "day:day-2"]);
});

test("the next cutoff is the first 22:00 UTC beyond the join tolerance", () => {
	expect(iso(nextCutoff(Date.parse("2026-12-12T21:59:00Z")))).toBe("2026-12-13T22:00:00Z");
	expect(iso(nextCutoff(Date.parse("2026-12-12T21:30:00Z")))).toBe("2026-12-12T22:00:00Z");
	expect(iso(nextCutoff(Date.parse("2026-12-12T03:00:00Z")))).toBe("2026-12-12T22:00:00Z");
});

test("each zoom shows its days before Now and ends after the later of Now and Next", () => {
	const day = 86_400_000;
	const extent: [number, number] = [now - 50 * day, now - day];
	for (const [zoom, days] of [["7d", 7], ["30d", 30], ["90d", 90]] as const) {
		const [start, end] = viewRange(extent, zoom, now, now + day / 2);
		expect([zoom, start]).toEqual([zoom, now - days * day]);
		expect(end).toBe(now + day / 2 + days * day * .03);
		// An overdue cutoff leaves Now as the latest time.
		expect(viewRange(extent, zoom, now, now - day)).toEqual([start, now + days * day * .03]);
	}
	const [start, end] = viewRange(extent, "all", now, now + day / 2);
	expect(start).toBeLessThan(extent[0] - day);
	expect(end).toBeGreaterThan(now + day / 2);
	// Without data the chart still has a past to show.
	expect(viewRange(undefined, "all", now)[0]).toBeLessThan(now - 7 * day);
	expect(due(now + 3.2 * 3_600_000, now)).toEqual(["Due", "in 3.2 hours"]);
	expect(due(now - 2.5 * day, now)).toEqual(["Overdue", "by 2.5 days"]);
});

let window: Window;
let root: Root;
let mount: HTMLDivElement;
let previous: Record<string, PropertyDescriptor | undefined>;

beforeEach(async () => {
	window = new Window({ url: "http://fixture.test", settings: { disableJavaScriptEvaluation: true } });
	const settings = { window, document: window.document, IS_REACT_ACT_ENVIRONMENT: true };
	previous = Object.fromEntries(Object.keys(settings).map(key => [key, Object.getOwnPropertyDescriptor(globalThis, key)]));
	for (const [key, value] of Object.entries(settings)) {
		Object.defineProperty(globalThis, key, { value, writable: true, configurable: true });
	}
	const { createRoot } = await import("react-dom/client");
	mount = document.createElement("div");
	document.body.append(mount);
	root = createRoot(mount);
});

afterEach(async () => {
	await act(async () => root.unmount());
	for (const [key, descriptor] of Object.entries(previous)) {
		if (descriptor) Object.defineProperty(globalThis, key, descriptor);
		else Reflect.deleteProperty(globalThis, key);
	}
	await window.happyDOM.close();
});

const all = (selector: string) => [...mount.querySelectorAll(selector)];
const button = (text: string) => all("button").find(element => element.textContent?.startsWith(text)) as HTMLButtonElement;
const click = (element: HTMLElement) => act(async () => element.click());

test("the bars say what is covered, what is missing and what each source has", () => {
	const all = bars(buildTimeline(imports, coverage));
	const of = (row: string) => all.filter(bar => bar.row === row).map(({ look, title, end }) => [look, title, iso(Math.round(end / 60_000) * 60_000)]);
	expect(of("covered").map(([look]) => look).sort()).toEqual(["accepted", "accepted", "covered", "covered", "covered", "missing"]);
	expect(of("full")).toEqual([["partial", "Full import", "2026-11-01T22:00:00Z"]]);
	expect(of("month")).toEqual([["done", "30-day import", "2026-11-20T21:59:00Z"], ["partial", "30-day import", "2026-11-21T22:00:00Z"]]);
	expect(of("day").map(([look]) => look)).toEqual(["done", "done"]);
	expect(all.find(bar => bar.row === "full")!.details).toEqual([["Covers", "From the beginning to Nov 1, 22:00 UTC"], ["State", "Stopped before its end, 40.0% done"], ["File", "full-a"]]);
	// Even a day in a year is wide enough to see, and nothing leaves the range.
	const year: [number, number] = [now - 365 * 86_400_000, now + 86_400_000];
	for (const { start, end } of bars(buildTimeline(imports, coverage), undefined, year)) {
		expect((end - start) / (year[1] - year[0]) * 800).toBeGreaterThanOrEqual(3 - 1e-6);
		expect(start >= year[0] && end <= year[1]).toBe(true);
	}
	const week: [number, number] = [now - 7 * 86_400_000, now + 86_400_000];
	expect(new Set(bars(buildTimeline(imports, coverage), undefined, week).map(({ row }) => row))).toEqual(new Set(["covered", "day"]));
});

test("live messages end at Now, with their breaks", () => {
	const timeline = buildTimeline(imports, coverage);
	const live = (worker: Parameters<typeof liveWorker>[0]) => bars(timeline, eddnLane({ feed: liveFeed([liveWorker(worker)]), days: timeline.eddnDays, clock: { now, elapsed: 0 } }))
		.filter(bar => bar.row === "eddn-live");
	const usual = live({ capture: capture(-60, [gap(-20, 3600, "capture_stop"), gap(-5, 20, "reconnect")]) });
	expect(usual.filter(({ look }) => look === "done")).toHaveLength(2);
	expect(usual.filter(({ look }) => look === "break").map(({ details }) => details.find(([name]) => name === "Cause")![1])).toEqual(["listener stopped", "connection lost"]);
	// However narrow, nothing is drawn after now.
	for (const one of [usual, live({ capture: capture(-1 / 60) }), live({ capture: capture(-60, [gap(-1 / 60, null, "reconnect")]) })]) {
		expect(Math.max(...one.map(({ end }) => end))).toBe(now);
	}
	expect(live({ capture: capture(-60, [], true) }).filter(({ look }) => look === "unknown").map(({ title }) => title)).toEqual(Array(3).fill("No record"));
});

function Timeline(props: Omit<Parameters<typeof CoverageTimeline>[0], "clock">) {
	return <CoverageTimeline {...props} clock={useServerClock(props.eddn, props.imports, props.coverage)} />;
}
const render = (eddn?: EddnStatusFeed, extra: { imports?: ImportFeed; eddnError?: string } = {}) => act(async () =>
	root.render(<Timeline imports={extra.imports ?? imports} coverage={coverage} eddn={eddn} eddnError={extra.eddnError} />));
const note = () => mount.querySelector("section header p")!.textContent;
const table = () => all("tbody tr").map(row => [...row.children].map(cell => cell.textContent));
const openTable = () => act(async () => {
	const details = mount.querySelector("details")!;
	details.open = true;
	details.dispatchEvent(new window.Event("toggle") as unknown as Event);
});
/** The names of the rows, from the chart's axis. */
const rows = () => ["Covered", "Full import", "30-day imports", "7-day imports", "1-day imports", "Live messages", "EDDN archives"]
	.filter(name => all("svg text").some(text => text.textContent === name));

test("one chart shows every source, hides those that are turned off, and remembers it", async () => {
	// "now" and "gaps" were layers of an earlier version.
	window.localStorage.setItem("edda-coverage-timeline-hidden", '["week","now","gaps"]');
	await render();
	expect(all("svg[role=img], [role=img][aria-label='Coverage timeline'], [aria-label='Coverage timeline']").length).toBeGreaterThan(0);
	expect(button("7-day imports").getAttribute("aria-pressed")).toBe("false");
	expect(rows()).toEqual(["Covered", "Full import", "30-day imports", "1-day imports", "Live messages", "EDDN archives"]);
	await click(button("1-day imports"));
	expect(rows()).not.toContain("1-day imports");
	// What is covered always stays, whatever is hidden.
	expect(rows()).toContain("Covered");
	expect(window.localStorage.getItem("edda-coverage-timeline-hidden")).toBe('["week","day"]');
	await click(button("7 days"));
	expect(button("7 days").getAttribute("aria-pressed")).toBe("true");
	expect(window.localStorage.getItem("edda-coverage-timeline-zoom")).toBe('"7d"');
	expect(note()).toStartWith("Covered from Oct 22 to Dec 12, except Nov 21 to 25");
});

test("the table has everything, with exact times", async () => {
	await render(liveFeed([liveWorker({ capture: capture(-60, [gap(-20, 3600, "capture_stop"), gap(-5, 20, "reconnect")]) })], now, Date.now()));
	expect(note()).toEndWith("Live messages arrive now.");
	expect(all("table")).toHaveLength(0);
	await openTable();
	expect(table()).toContainEqual(["Covered", "Dec 11, 2026, 21:59", "Dec 12, 2026, 21:59", "Covered", "–"]);
	expect(table()).toContainEqual(["Missing", "Nov 26, 2026, 21:59", "Dec 11, 2026, 21:59", "Missing", "15 days"]);
	expect(table()).toContainEqual(["Full import", "The beginning", "Nov 1, 2026, 22:00", "Stopped before its end", "full-a"]);
	expect(table()).toContainEqual(["Live messages", "Dec 11, 2026, 00:00", "Dec 13, 2026, 12:00", "Captured", "2.5 days"]);
	expect(table()).toContainEqual(["No live messages", "Dec 12, 2026, 16:00", "Dec 12, 2026, 17:00", "Over", "60 minutes, listener stopped"]);
	expect(table()).toContainEqual(["Next dump", "Dec 12, 2026, 22:00", "Dec 13, 2026, 22:00", "Expected", "Due in 10 hours"]);
	expect(mount.textContent).toContain("Now is Dec 13, 2026, 12:00 UTC, by the database clock.");
	await render(liveFeed([liveWorker({ reported: 7200, saved: 7205, capture: capture(-60, [gap(-8, null, "reconnect")]) })], now, Date.now()));
	expect(table()).toContainEqual(["No live messages", "Dec 13, 2026, 04:00", "Dec 13, 2026, 10:00", "Open at the last report", "6 hours, connection lost"]);
});

test("Now follows the database's clock when the dashboard's is behind", async () => {
	await render({ ...liveFeed([liveWorker()], now, Date.now()), sampled_at_unix: now / 1000 - 300 });
	await openTable();
	expect(mount.textContent).toContain("Now is Dec 13, 2026, 12:00 UTC, by the database clock.");
	// Without a worker only the dashboard's clock is left.
	await render({ status: "no_worker_status", sampled_at_unix: now / 1000 - 300, received_at_ms: Date.now() });
	expect(mount.textContent).toContain("Now is Dec 13, 2026, 11:55 UTC, by the dashboard server clock.");
});

test("without a worker status the live row stays and the note says why", async () => {
	for (const [feed, text] of [
		[{ status: "no_worker_status", sampled_at_unix: now / 1000 }, "No live feed worker has reported"],
		[{ status: "migration_required", sampled_at_unix: now / 1000 }, "The live feed is unknown"],
		[undefined, "The live feed is unknown"],
	] as const) {
		await render(feed, { eddnError: feed ? undefined : "Feed unavailable." });
		expect(note()).toEndWith(`${text}.`);
		expect(rows()).toContain("Live messages");
	}
	await render();
	expect(note()).toContain("Reading the live feed");
});

test("Now advances on the database's clock without a request, and pauses while hidden", async () => {
	// The viewer's clock is three hours ahead of the server's.
	const viewer = now + 3 * 3_600_000;
	jest.useFakeTimers({ now: viewer });
	let visibility = "visible";
	Object.defineProperty(window.document, "visibilityState", { get: () => visibility, configurable: true });
	const advance = (ms: number) => act(async () => { jest.advanceTimersByTime(ms); });
	const change = (state: string) => act(async () => {
		visibility = state;
		window.document.dispatchEvent(new window.Event("visibilitychange"));
	});
	const shown: (string | undefined)[] = [];
	const Clock = ({ eddn }: { eddn: EddnStatusFeed }) => {
		const clock = useServerClock(eddn);
		shown.push(clock && iso(clock.now));
		return <Timeline imports={imports} coverage={coverage} eddn={eddn} />;
	};
	const show = (at: number, received: number) => act(async () => root.render(<Clock eddn={liveFeed([liveWorker({ at })], at, received)} />));
	try {
		await show(now, viewer);
		expect(shown.at(-1)).toBe("2026-12-13T12:00:00Z");
		await advance(30_000);
		expect(shown.at(-1)).toBe("2026-12-13T12:00:30Z");
		await change("hidden");
		await advance(60_000);
		expect(shown.at(-1)).toBe("2026-12-13T12:00:30Z");
		await change("visible");
		expect(shown.at(-1)).toBe("2026-12-13T12:01:30Z");
		// Until the refetch lands, the page only says that it is checking.
		expect(note()).toContain("Checking the live feed");
		// After 10 seconds without a response it says how old the last one is.
		await advance(10_010);
		expect(note()).toContain("The status of the live feed is from 100 seconds ago");
		// The next response sets the clock again.
		await show(now + 300_000, viewer + 100_010);
		expect(shown.at(-1)).toBe("2026-12-13T12:05:00Z");
		expect(note()).toContain("Live messages arrive now");
		// The data is kept, but no longer counts as current after 30 seconds.
		await advance(30_010);
		expect(note()).toContain("The status of the live feed is from 30 seconds ago");
	} finally {
		jest.useRealTimers();
	}
});

test("Backfill shows active imports and puts finished ones behind a counted toggle", async () => {
	await act(async () => root.render(<BackfillView imports={imports} />));
	const cards = () => all("[data-import]").map(card => card.getAttribute("data-classification"));
	expect(cards()).toEqual(["active"]);
	const toggle = button("Show finished imports");
	expect(toggle.textContent).toBe("Show finished imports (4)");
	expect(toggle.getAttribute("aria-pressed")).toBe("false");
	await click(toggle);
	expect(cards()).toEqual(["active", "complete", "stopped", "complete", "superseded"]);
	expect(button("Hide finished imports").textContent).toBe("Hide finished imports (4)");
	expect(window.localStorage.getItem("edda-backfill-show-finished")).toBe("true");
	const superseded = mount.querySelector('[data-classification="superseded"]')!;
	expect(superseded.textContent).toContain("Superseded");
	expect([...superseded.querySelectorAll("time")].map(({ dateTime }) => dateTime)).toEqual(["2026-11-01T00:00:00.000Z", "2026-11-22T03:00:00.000Z"]);
	// The toggle survives a remount.
	await act(async () => root.render(<BackfillView key="again" imports={imports} />));
	expect(cards()).toHaveLength(5);
});

test("Backfill keeps unclassified imports from older feeds visible", async () => {
	const older = { ...imports, imports: imports.imports!.map(({ classification: _, ...item }) => item) };
	await act(async () => root.render(<BackfillView imports={older} />));
	expect(all("[data-import]")).toHaveLength(5);
	expect(button("Show finished imports").disabled).toBe(true);
});
