import { afterEach, beforeEach, expect, test } from "bun:test";
import { Window } from "happy-dom";
import { act } from "react";
import type { Root } from "react-dom/client";
import { BackfillView } from "../src/next/backend/backfill";
import { CoverageTimeline } from "../src/next/coverage-timeline";
import type { CoverageFeed, ImportFeed, ImportProgress } from "../src/next/feeds";
import { buildTimeline, iso, nextCutoff, placeLabels, textWidth, viewRange } from "../src/next/timeline-data";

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

test("builds lanes, gaps, the covered band and the next cutoff from a synthetic feed", () => {
	// Another scope's import of the chain's month artifact never colors the chain.
	const other = { ...progress("month-b", "active", "2026-12-13T11:59:00+00:00"), scope_hash: "other" };
	const timeline = buildTimeline({ ...imports, imports: [...imports.imports!, other] }, coverage, now);
	expect(timeline.chainSource).toBe("maintenance");
	const bounds = Object.fromEntries(timeline.segments.map(segment =>
		[segment.id, [segment.start === undefined ? null : iso(segment.start), iso(segment.end), segment.status]]));
	expect(bounds).toEqual({
		"full:full-a": [null, "2026-11-01T22:00:00Z", "stopped"],
		"month:month-a": ["2026-10-21T22:00:00Z", "2026-11-20T21:59:00Z", "complete"],
		"month:month-b": ["2026-10-22T22:00:00Z", "2026-11-21T22:00:00Z", "superseded"],
		"day:day-1": ["2026-11-25T21:59:00Z", "2026-11-26T21:59:00Z", "complete"],
		"day:day-2": ["2026-12-11T21:59:00Z", "2026-12-12T21:59:00Z", "complete"],
		[`eddn-live:${Date.parse("2026-12-01T00:00:00Z")}`]: ["2026-12-01T00:00:00Z", "2026-12-03T00:00:00Z", "observed"],
		[`eddn-live:${Date.parse("2026-12-05T00:00:00Z")}`]: ["2026-12-05T00:00:00Z", "2026-12-06T00:00:00Z", "observed"],
		"eddn-archive": ["2026-11-28T00:00:00Z", "2026-12-04T23:00:00Z", "observed"],
	});
	expect(timeline.segments.find(segment => segment.id === "full:full-a")!.label).toBe("Full dump stopped at 40.00%");
	expect(timeline.segments[5].details).toContainEqual(["Capture start", "2026-12-01T00:10:00.000000Z"]);
	expect(timeline.gaps.map(gap => [iso(gap.start), iso(gap.end), gap.label])).toEqual([
		["2026-11-20T21:59:00Z", "2026-11-25T21:59:00Z", "Accepted gap"],
		["2026-11-26T21:59:00Z", "2026-12-11T21:59:00Z", "Unaccepted gap"],
		["1970-01-01T00:00:00Z", "2026-10-21T22:00:00Z", "Accepted gap"],
	]);
	expect(timeline.covered && [iso(timeline.covered.start), iso(timeline.covered.end)])
		.toEqual(["2026-12-11T21:59:00Z", "2026-12-12T21:59:00Z"]);
	expect(iso(timeline.next!)).toBe("2026-12-13T22:00:00Z");
	// The epoch sentinel of a bootstrap gap never stretches the axis.
	expect(timeline.extent!.map(iso)).toEqual(["2026-10-21T22:00:00Z", "2026-12-13T22:00:00Z"]);
	const [start, end] = viewRange(timeline.extent!, "7d");
	expect(end - start).toBe(7 * 86_400_000);
});

test("falls back to the store snapshot chain and to the latest generations", () => {
	const { chain_state } = imports.maintenance!;
	const snapshot: CoverageFeed = { ...coverage, snapshots: { store: { ...coverage.snapshots!.store!, data: {
		...coverage.snapshots!.store!.data,
		spansh_coverage: { chain: chain_state!.chain!, latest_generations: chain_state!.generations!.slice(-1) },
	} } } };
	const timeline = buildTimeline(undefined, snapshot, now);
	expect(timeline.chainSource).toBe("snapshot");
	expect(timeline.segments.filter(segment => segment.lane === "day").map(segment => segment.id)).toEqual(["day:day-2"]);
	// Without accepted gaps every chain gap is unaccepted.
	expect(timeline.gaps.every(gap => !gap.accepted)).toBe(true);
	expect(buildTimeline(undefined, undefined, now)).toMatchObject({ segments: [], gaps: [], extent: undefined });
	// A truncated recent list still shows the newest full dump and month through latest_generations.
	const truncated: ImportFeed = { ...imports, maintenance: { ...imports.maintenance!, chain_state: {
		...chain_state!, generations: chain_state!.generations!.slice(-2), generations_truncated: true,
		latest_generations: [chain_state!.generations![0], chain_state!.generations![2], chain_state!.generations![4]],
	} } };
	const recent = buildTimeline(truncated, coverage, now);
	expect(recent.truncated).toBe(true);
	expect(recent.segments.filter(segment => !segment.lane.startsWith("eddn")).map(segment => segment.id))
		.toEqual(["full:full-a", "month:month-b", "day:day-1", "day:day-2"]);
});

test("the next cutoff is the first 22:00 UTC beyond the join tolerance", () => {
	expect(iso(nextCutoff(Date.parse("2026-12-12T21:59:00Z")))).toBe("2026-12-13T22:00:00Z");
	expect(iso(nextCutoff(Date.parse("2026-12-12T21:30:00Z")))).toBe("2026-12-12T22:00:00Z");
	expect(iso(nextCutoff(Date.parse("2026-12-12T03:00:00Z")))).toBe("2026-12-12T22:00:00Z");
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
	for (const item of all("g.timeline-segment, g.timeline-gap, g.timeline-covered, g.timeline-next")) {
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
	expect(superseded.textContent).toContain("2026-11-01T00:00:00+00:00 → 2026-11-22T03:00:00+00:00");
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
