import { afterEach, beforeEach, expect, jest, test } from "bun:test";
import { Window } from "happy-dom";
import { act } from "react";
import type { Root } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { BackfillView } from "../src/next/backend/backfill";
import { CoverageTimeline } from "../src/next/coverage-timeline";
import type { CoverageFeed, EddnStatusFeed, ImportFeed, ImportProgress } from "../src/next/feeds";
import { buildTimeline, due, iso, nextCutoff, placeLabels, textWidth, viewRange } from "../src/next/timeline-data";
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
		.toEqual([["First observation", "2026-11-28T00:00:00.000000Z"], ["Last observation", "2026-12-04T23:00:00.000000Z"]]);
	expect(eddnDays.snapshotAt).toBe(Date.parse("2026-12-05T09:00:00Z"));
});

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
	expect(timeline.segments.find(segment => segment.id === "full:full-a")!.label).toBe("Full dump stopped at 40.00%");
	expect(timeline.gaps.map(gap => [iso(gap.start), iso(gap.end), gap.label])).toEqual([
		["2026-11-20T21:59:00Z", "2026-11-25T21:59:00Z", "Accepted gap"],
		["2026-11-26T21:59:00Z", "2026-12-11T21:59:00Z", "Unaccepted gap"],
		["1970-01-01T00:00:00Z", "2026-10-21T22:00:00Z", "Accepted gap"],
	]);
	expect(timeline.covered && [iso(timeline.covered.start!), iso(timeline.covered.end)])
		.toEqual(["2026-12-11T21:59:00Z", "2026-12-12T21:59:00Z"]);
	expect(iso(timeline.next!)).toBe("2026-12-13T22:00:00Z");
	// The epoch sentinel of a bootstrap gap never stretches the axis.
	expect(timeline.extent!.map(iso)).toEqual(["2026-10-21T22:00:00Z", "2026-12-13T22:00:00Z"]);
});

const fullDump = { artifact: "full-a", cutoff: "2026-12-11T22:00:00Z", observed_data_cutoff: "2026-12-11T21:59:00Z" };

test("a full dump and a later day cover everything before the day's end", () => {
	const { chain_state } = imports.maintenance!;
	const generations = [
		generation("full-a", "full", true, "2026-12-11T22:00:00Z", null, "2026-12-11T21:59:00Z"),
		generation("day-2", "day", true, "2026-12-12T22:00:00Z", "2026-12-11T21:59:00Z", "2026-12-12T21:59:00Z"),
	];
	// Earlier workers still report the gaps from before the full dump.
	for (const gaps of [[], chain_state!.chain!.gaps]) {
		const anchored: ImportFeed = { ...imports, maintenance: { ...imports.maintenance!, chain_state: {
			...chain_state!, generations, chain: { ...chain_state!.chain!, anchor: fullDump, baseline_status: "anchored", gaps },
		} } };
		const { covered, gaps: shown, extent } = buildTimeline(anchored, coverage);
		const end = Date.parse("2026-12-12T21:59:00Z");
		expect(covered).toEqual({ start: undefined, end, pieces: [[-Infinity, end]] });
		expect(shown).toEqual([]);
		expect(extent![1]).toBe(Date.parse("2026-12-13T22:00:00Z"));
		const html = renderToStaticMarkup(<CoverageTimeline imports={anchored} coverage={coverage} />);
		expect(html).toContain('aria-label="Covered through 2026-12-12T21:59:00Z"');
		// The band begins where the plot does.
		expect(html).toMatch(/class="timeline-covered"[^>]*><rect x="96"/);
	}
});

test("gaps after a full dump are all that is missing before the covered end", () => {
	const at = (day: number) => `2026-12-${day}T21:59:00Z`;
	const until = at(25);
	const show = (anchor: number | undefined, since: number, ...gaps: [number, number][]) => {
		const { chain_state } = imports.maintenance!;
		const chain = {
			anchor: anchor === undefined ? null : { artifact: "full-a", cutoff: `2026-12-${anchor}T22:00:00Z`, observed_data_cutoff: at(anchor) },
			// What the worker reports with a gap after the full dump.
			baseline_status: "unanchored", continuous_since: at(since), covered_until: until,
			gaps: gaps.map(([from, until]) => ({ from: at(from), until: at(until) })),
		};
		const feed: ImportFeed = { ...imports, maintenance: { ...imports.maintenance!, chain_state: {
			...chain_state!, generations: [], accepted_gaps: [{ start: at(11), end: at(12), accepted_by_operator: true }], chain,
		} } };
		const { covered, gaps: shown } = buildTimeline(feed);
		const day = (at: number) => at === -Infinity ? null : new Date(at).getUTCDate();
		return {
			start: covered!.start === undefined ? null : day(covered!.start), pieces: covered!.pieces.map(piece => piece.map(day)),
			gaps: shown.map(gap => [day(gap.start), day(gap.end)]), html: renderToStaticMarkup(<CoverageTimeline imports={feed} />),
		};
	};
	// The gap begins where the full dump ends.
	const one = show(20, 22, [20, 22]);
	expect(one).toMatchObject({ start: null, pieces: [[null, 20], [22, 25]], gaps: [[20, 22]] });
	expect(one.html).toContain('aria-label="Covered through 2026-12-25T21:59:00Z but the gaps"');
	expect(one.html.match(/class="timeline-covered".*?<\/g>/)![0].match(/<rect/g)).toHaveLength(2);
	// A dated dump lies between the full dump and the gap.
	expect(show(18, 22, [20, 22])).toMatchObject({ start: null, pieces: [[null, 20], [22, 25]], gaps: [[20, 22]] });
	expect(show(15, 24, [15, 17], [18, 19], [21, 24])).toMatchObject({
		start: null, pieces: [[null, 15], [17, 18], [19, 21], [24, 25]], gaps: [[15, 17], [18, 19], [21, 24]],
	});
	// An earlier worker lists a gap that the full dump fills in part.
	expect(show(20, 22, [10, 14], [19, 22])).toMatchObject({ start: null, pieces: [[null, 20], [22, 25]], gaps: [[20, 22]] });
	// Without a full dump, nothing is known from before the last gap.
	const none = show(undefined, 22, [20, 22]);
	expect(none).toMatchObject({ start: 22, pieces: [[22, 25]], gaps: [[20, 22], [11, 12]] });
	expect(none.html).toContain('aria-label="Covered 2026-12-22T21:59:00Z to 2026-12-25T21:59:00Z"');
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

test("a crowded label slides only as far as it may", () => {
	const next = { id: "next", text: "Next", x: 600, priority: 0 };
	const label = { id: "gap", text: "Unaccepted gap", x: 590, priority: 1 };
	expect(placeLabels([next, label], 2, 638).has("gap")).toBe(false);
	const x = placeLabels([next, { ...label, slide: 60 }], 2, 638).get("gap")!;
	expect(x + textWidth(label.text) / 2).toBeLessThanOrEqual(600 - textWidth("Next") / 2 - 6);
	expect(label.x - x).toBeLessThanOrEqual(60);
	expect(placeLabels([next, { ...label, slide: 20 }], 2, 638).has("gap")).toBe(false);
});

test("labels beneath the plot never overlap and stay inside the chart", () => {
	const labels = [
		{ id: "accepted", text: "Accepted gap", x: 600, priority: 2 },
		{ id: "unaccepted-a", text: "Unaccepted gap", x: 540, priority: 0 },
		{ id: "unaccepted-b", text: "Unaccepted gap", x: 565, priority: 0 },
		{ id: "next", text: "Next", x: 636, priority: 1 },
		{ id: "left", text: "Accepted gap", x: 0, priority: 2 },
	];
	const placed = placeLabels(labels, 2, 638);
	// The first unaccepted gap wins its spot; the crowded labels after it are dropped.
	expect([...placed.keys()].sort()).toEqual(["left", "next", "unaccepted-a"]);
	const spans = [...placed].map(([id, x]) => {
		const half = textWidth(labels.find(label => label.id === id)!.text) / 2;
		return [x - half, x + half];
	}).sort((a, b) => a[0] - b[0]);
	expect(spans[0][0]).toBeGreaterThanOrEqual(2);
	expect(spans.at(-1)![1]).toBeLessThanOrEqual(638);
	for (let index = 1; index < spans.length; index++) expect(spans[index][0]).toBeGreaterThan(spans[index - 1][1]);
	// A label wider than the chart is left out rather than clipped.
	expect(placeLabels([{ id: "wide", text: "Unaccepted gap", x: 10, priority: 0 }], 0, 40).size).toBe(0);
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

test("renders one chart with lanes, labeled gaps, hover details, legend toggles and zoom", async () => {
	await act(async () => root.render(<CoverageTimeline imports={imports} coverage={coverage} />));
	expect(all("svg[aria-label='Coverage timeline']").map(svg => svg.getAttribute("role"))).toEqual(["group"]);
	// Items stay exposed to assistive technology: each is a named, focusable graphic.
	for (const item of all("g.timeline-segment, g.timeline-gap, g.timeline-covered, g.timeline-next, g.timeline-now")) {
		expect([item.getAttribute("role"), item.getAttribute("tabindex")]).toEqual(["img", "0"]);
		expect(item.getAttribute("aria-label")).toBeTruthy();
	}
	expect(all("g.timeline-lane").map(lane => lane.getAttribute("data-lane")))
		.toEqual(["full", "month", "week", "day", "eddn-live", "eddn-archive"]);
	const segment = (lane: string) => all(`g.timeline-segment[data-lane="${lane}"]`)
		.map(element => [element.getAttribute("data-start"), element.getAttribute("data-end"), element.getAttribute("data-status")]);
	expect(segment("full")).toEqual([["", "2026-11-01T22:00:00Z", "stopped"]]);
	expect(segment("month")).toEqual([
		["2026-10-21T22:00:00Z", "2026-11-20T21:59:00Z", "complete"],
		["2026-10-22T22:00:00Z", "2026-11-21T22:00:00Z", "superseded"],
	]);
	expect(segment("day")).toEqual([
		["2026-11-25T21:59:00Z", "2026-11-26T21:59:00Z", "complete"],
		["2026-12-11T21:59:00Z", "2026-12-12T21:59:00Z", "complete"],
	]);
	const accepted = all("g.timeline-gap.accepted");
	expect(accepted.map(gap => [gap.getAttribute("data-start"), gap.getAttribute("data-end")])).toContainEqual(
		["2026-11-20T21:59:00Z", "2026-11-25T21:59:00Z"]);
	const unaccepted = all("g.timeline-gap.unaccepted");
	expect(unaccepted).toHaveLength(1);
	expect(unaccepted[0].textContent).toBe("Unaccepted gap");
	expect(unaccepted[0].getAttribute("data-end")).toBe("2026-12-11T21:59:00Z");
	expect(all("g.timeline-covered")[0].getAttribute("data-start")).toBe("2026-12-11T21:59:00Z");
	expect(all("g.timeline-next")[0].getAttribute("data-at")).toBe("2026-12-13T22:00:00Z");

	const readout = () => mount.querySelector("[aria-label='Timeline details']")!.textContent;
	expect(readout()).toContain("Hover or focus");
	await act(async () => (mount.querySelector('g.timeline-segment[data-lane="full"]') as unknown as HTMLElement).focus());
	expect(readout()).toContain("Full dump stopped at 40.00%");
	expect(readout()).toContain("Artifact full-a");
	expect(readout()).toContain("Ordinal 40,300,000");

	await click(button("1-day"));
	expect(all('g.timeline-segment[data-lane="day"]')).toHaveLength(0);
	expect(all("g.timeline-lane").map(lane => lane.getAttribute("data-lane"))).not.toContain("day");
	expect(window.localStorage.getItem("edda-coverage-timeline-hidden")).toBe('["day"]');
	await click(button("Gaps"));
	expect(all("g.timeline-gap")).toHaveLength(0);
	await click(button("1-day"));
	await click(button("Gaps"));

	await click(button("7 days"));
	expect(button("7 days").getAttribute("aria-pressed")).toBe("true");
	expect(all('g.timeline-segment[data-lane="month"]')).toHaveLength(0);
	expect(segment("day")).toEqual([["2026-12-11T21:59:00Z", "2026-12-12T21:59:00Z", "complete"]]);
	expect(all("g.timeline-gap.unaccepted")).toHaveLength(1);
	expect(window.localStorage.getItem("edda-coverage-timeline-zoom")).toBe('"7d"');
	expect(mount.querySelector(".table-frame")!.textContent).toContain("Unaccepted");
});

const render = (eddn?: EddnStatusFeed, extra: { imports?: ImportFeed; eddnError?: string } = {}) => act(async () =>
	root.render(<CoverageTimeline imports={extra.imports ?? imports} coverage={coverage} eddn={eddn} eddnError={extra.eddnError} />));
const attribute = (selector: string, name: string) => mount.querySelector(selector)?.getAttribute(name);
const caption = () => mount.querySelector(".coverage-timeline .caption")!.textContent;
const table = () => all(".table-frame tbody tr").map(row => [...row.children].map(cell => cell.textContent));
const focus = (selector: string) => act(async () => (mount.querySelector(selector) as unknown as HTMLElement).focus());
const details = () => mount.querySelector("[aria-label='Timeline details']")!.textContent;

test("the live lane reaches Now, with its gaps and Now in the details and the table", async () => {
	window.localStorage.setItem("edda-coverage-timeline-zoom", '"7d"');
	const at = Date.now();
	await render(liveFeed([liveWorker({ capture: capture(-60, [gap(-20, 3600, "capture_stop"), gap(-5, 20, "reconnect")]) })], now, at));
	expect(caption()).toBe("Spansh chain from the maintenance status · EDDN capture current");
	expect(attribute("g.timeline-now", "data-at")).toBe("2026-12-13T12:00:00Z");
	expect(attribute('[data-status="captured"]', "data-end")).toBe("2026-12-13T12:00:00Z");
	// The stop splits the bar. The reconnect is a tick beneath it.
	expect(all('[data-status="captured"] .bar')).toHaveLength(2);
	expect([all(".capture-gap .outage").length, all(".capture-gap .notch").length]).toEqual([1, 1]);
	expect(all(".capture-gap").every(mark => mark.closest(".timeline-gap") === null)).toBe(true);
	// Now sits above every lane.
	const svg = mount.querySelector("svg[aria-label='Coverage timeline']")!;
	expect(svg.lastElementChild!.getAttribute("class")).toContain("timeline-now-line");
	expect(table()).toContainEqual(["EDDN live", "2026-12-11T00:00:00Z", "2026-12-13T12:00:00Z", "Captured", "2.5 days"]);
	expect(table()).toContainEqual(["EDDN capture gap", "2026-12-12T16:00:00Z", "2026-12-12T17:00:00Z", "Closed", "60 minutes, listener stopped"]);
	expect(table()).toContainEqual(["Now", "2026-12-13T12:00:00Z", "—", "Database clock", "EDDN capture current"]);
	expect(table()).toContainEqual(["Next expected", "2026-12-13T22:00:00Z", "—", "Expected", "Due in 10 hours"]);
	await focus(".capture-gap.short");
	expect(details()).toContain("Cause connection lost");
	await focus(".timeline-next");
	expect(details()).toContain("Due in 10 hours");
	await focus(".timeline-now");
	expect(details()).toContain("Time 2026-12-13T12:00:00Z");

	await click(button("Gaps"));
	expect(all(".capture-gap, .timeline-gap")).toHaveLength(0);
	await click(button("Now"));
	expect(all(".timeline-now, .timeline-now-line, .timeline-future")).toHaveLength(0);
	expect(window.localStorage.getItem("edda-coverage-timeline-hidden")).toBe('["gaps","now"]');
});

test("Now follows the database's clock when the dashboard's is behind", async () => {
	const feed = { ...liveFeed([liveWorker({ capture: capture(-60, [gap(-1 / 60, null, "reconnect")]) })], now, Date.now()), sampled_at_unix: now / 1000 - 300 };
	await render(feed);
	expect(attribute("g.timeline-now", "data-at")).toBe("2026-12-13T12:00:00Z");
	expect(attribute(".capture-gap", "data-start")).toBe("2026-12-13T11:59:00Z");
	// Without a worker only the dashboard's clock is left.
	await render({ status: "no_worker_status", sampled_at_unix: now / 1000 - 300, received_at_ms: Date.now() });
	expect(attribute("g.timeline-now", "data-at")).toBe("2026-12-13T11:55:00Z");
	expect(table().at(-2)).toContain("Dashboard server clock");
});

test("time without a record is quiet, with one label and few keyboard stops", async () => {
	window.localStorage.setItem("edda-coverage-timeline-zoom", '"30d"');
	await render(liveFeed([liveWorker({ capture: capture(-60, [], true) })], now, Date.now()));
	const spans = all('[data-status="unknown"]');
	expect(spans.map(span => [span.getAttribute("data-start"), span.getAttribute("data-end")])).toEqual([
		["", "2026-12-01T00:00:00Z"], ["2026-12-03T00:00:00Z", "2026-12-05T00:00:00Z"], ["2026-12-06T00:00:00Z", "2026-12-11T00:00:00Z"],
	]);
	expect(spans.map(span => span.textContent).filter(Boolean)).toEqual(["Unknown"]);
	expect(all(".timeline-frame text").filter(text => text.textContent?.includes("nknown"))).toHaveLength(1);
	expect(table().filter(row => row[3] === "Unknown").map(row => row[4])).toEqual(Array(3).fill("No capture record for this time; older history was left out"));
	// A sliver stays hoverable but is not a keyboard stop.
	await click(button("90 days"));
	expect(all('[data-status="unknown"]').map(span => span.getAttribute("tabindex"))).toEqual(["0", "-1", "0"]);
});

test("a bar just begun and a gap from an old report stay truthful at their edges", async () => {
	await render(liveFeed([liveWorker({ capture: capture(-1 / 60) })], now, Date.now()));
	const line = Number(mount.querySelector(".timeline-now-line")!.getAttribute("d")!.split(" ")[1]);
	const bar = mount.querySelector('[data-status="captured"] .bar')!;
	expect(Number(bar.getAttribute("x")) + Number(bar.getAttribute("width"))).toBeLessThanOrEqual(line + 1e-6);

	await render(liveFeed([liveWorker({ reported: 7200, saved: 7205, capture: capture(-60, [gap(-8, null, "reconnect")]) })], now, Date.now()));
	expect(attribute(".capture-gap", "aria-label")).toBe("EDDN capture gap: 2026-12-13T04:00:00Z to still open at the last report, 2026-12-13T10:00:00Z");
	expect(table()).toContainEqual(["EDDN capture gap", "2026-12-13T04:00:00Z", "2026-12-13T10:00:00Z", "Open at the last report", "6 hours, connection lost"]);
});

test("Now and Next both keep their labels when they nearly coincide", async () => {
	for (const minutes of [-30, -1, 1, 30]) {
		const at = Date.parse("2026-12-13T22:00:00Z") + minutes * 60_000;
		await render(liveFeed([liveWorker({ at })], at, Date.now()));
		for (const zoom of ["All", "90 days", "30 days", "7 days"]) {
			await click(button(zoom));
			expect(mount.querySelector(".timeline-now text")?.textContent).toBe("Now");
			expect(mount.querySelector(".timeline-next text")?.textContent).toBe("Next");
			const line = (selector: string) => Number(mount.querySelector(selector)!.getAttribute("d")!.split(" ")[1]);
			const apart = line(".timeline-next path") - line(".timeline-now-line");
			expect(Math.abs(apart)).toBeGreaterThanOrEqual(5 - 1e-6);
			expect(apart > 0).toBe(minutes < 0);
		}
	}
	expect(table()).toContainEqual(["Next expected", "2026-12-13T22:00:00Z", "—", "Expected", "Overdue by 30 minutes"]);
});

test("an earlier stored layer list still applies and leaves Now visible", async () => {
	window.localStorage.setItem("edda-coverage-timeline-hidden", '["day","next"]');
	await render(liveFeed([liveWorker()], now, Date.now()));
	expect(all("g.timeline-lane").map(lane => lane.getAttribute("data-lane"))).not.toContain("day");
	expect(all("g.timeline-next")).toHaveLength(0);
	expect(button("Now").getAttribute("aria-pressed")).toBe("true");
	expect(all("g.timeline-now")).toHaveLength(1);
});

test("without a worker status the live lane keeps its row and says why", async () => {
	for (const [feed, note] of [
		[{ status: "no_worker_status", sampled_at_unix: now / 1000 }, "No EDDN worker status"],
		[{ status: "migration_required", sampled_at_unix: now / 1000 }, "No EDDN worker status"],
		[undefined, "EDDN worker status unavailable"],
	] as const) {
		await render(feed, { eddnError: feed ? undefined : "Feed unavailable." });
		expect(caption()).toContain(note);
		expect(all('g.timeline-lane[data-lane="eddn-live"]')).toHaveLength(1);
		expect(all('[data-status="captured"], .capture-gap')).toHaveLength(0);
		expect(attribute('[data-status="unknown"]:not(.faint)', "data-start")).toBe("2026-12-06T00:00:00Z");
		await focus('[data-status="unknown"]:not(.faint)');
		expect(details()).toContain("Reason");
	}
	await render();
	expect(caption()).toContain("EDDN worker status loading");
	expect(all('[data-status="unknown"]')).toHaveLength(0);
});

test("Now advances on the database's clock without a request, pauses while hidden and is not announced", async () => {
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
	try {
		await render(liveFeed([liveWorker()], now, viewer));
		const at = () => attribute("g.timeline-now", "data-at");
		expect(at()).toBe("2026-12-13T12:00:00Z");
		await focus(".timeline-now");
		const announced = mount.querySelector('[aria-live="polite"]')!;
		const spoken = announced.textContent;
		expect(spoken).toContain("Now. Time 2026-12-13T12:00:00Z");
		await advance(30_000);
		expect(at()).toBe("2026-12-13T12:00:30Z");
		// The bar's end moves along, and the visible details follow without being announced.
		expect(attribute('[data-status="captured"]', "data-end")).toBe("2026-12-13T12:00:30Z");
		expect(details()).toContain("Time 2026-12-13T12:00:30Z");
		expect(announced.textContent).toBe(spoken);
		expect(mount.querySelector("[aria-label='Timeline details']")!.closest("[aria-live]")).toBeNull();

		await change("hidden");
		await advance(60_000);
		expect(at()).toBe("2026-12-13T12:00:30Z");
		await change("visible");
		expect(at()).toBe("2026-12-13T12:01:30Z");
		// Until the refetch lands, the page only says that it is checking.
		expect(caption()).toContain("Checking EDDN worker status");
		expect(attribute('[data-status="captured"]', "data-end")).toBe("2026-12-13T11:59:54Z");
		// After 10 seconds without a response it says how old the last one is.
		await advance(10_010);
		expect(caption()).toContain("EDDN status last received 100 seconds ago");
		expect(attribute('[data-status="unknown"]:not(.faint)', "data-end")).toBe("2026-12-13T12:01:40Z");
		// The next response sets the clock again.
		await render(liveFeed([liveWorker({ at: now + 300_000 })], now + 300_000, viewer + 100_010));
		expect(at()).toBe("2026-12-13T12:05:00Z");
		expect(attribute('[data-status="captured"]', "data-end")).toBe("2026-12-13T12:05:00Z");
		// While requests fail the data is kept, but it no longer counts as current after 30 seconds.
		await advance(29_000);
		await render(liveFeed([liveWorker({ at: now + 300_000 })], now + 300_000, viewer + 100_010), { eddnError: "Feed unavailable." });
		expect(caption()).toContain("EDDN capture current");
		await advance(1_010);
		expect(caption()).toContain("EDDN status last received 30 seconds ago");
		expect(attribute('[data-status="captured"]', "data-end")).toBe("2026-12-13T12:04:54Z");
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
	expect(superseded.textContent).toContain("2026-11-01 00:00:00 UTC → 2026-11-22 03:00:00 UTC");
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
