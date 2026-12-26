import { defineChart, rect, ruleX, text } from "@tanstack/charts";
import { scaleBand } from "@tanstack/charts/scales/band";
import { scaleUtc } from "@tanstack/charts/scales/time";
import { tooltip } from "@tanstack/charts/tooltip";
import { useMemo, useState } from "react";
import { day, dayName, dayNames, daysIn, lastCutoff } from "./coverage-days";
import styles from "./coverage-timeline.module.css";
import { observe } from "./eddn-health";
import type { CoverageFeed, EddnStatusFeed, ImportFeed } from "./feeds";
import type { ServerClock } from "./server-clock";
import { buildTimeline, due, duration, extentOf, lanes, reach, statusLabel, viewRange, zooms, type Timeline, type ZoomId } from "./timeline-data";
import { eddnLane, gapMarks, type EddnLane } from "./timeline-eddn";
import { Chip, Empty, Panel, Table, type Column } from "./ui";
import { Chart, chartTheme, Legend, toggled } from "./ui/chart";

const hiddenKey = "edda-coverage-timeline-hidden", zoomKey = "edda-coverage-timeline-zoom";

/** The browser remembers the view, if it may. */
function load<T>(key: string, fallback: T, valid: (value: unknown) => value is T): T {
	try {
		const stored: unknown = JSON.parse(window.localStorage.getItem(key) ?? "null");
		return valid(stored) ? stored : fallback;
	} catch {
		return fallback;
	}
}
function save(key: string, value: unknown) {
	try {
		window.localStorage.setItem(key, JSON.stringify(value));
	} catch {
		// The current view keeps its settings when storage is blocked.
	}
}
const isZoom = (value: unknown): value is ZoomId => zooms.some(zoom => zoom.id === value);
const isList = (value: unknown): value is string[] => Array.isArray(value) && value.every(id => typeof id === "string");

type Look = "covered" | "missing" | "accepted" | "done" | "partial" | "unknown" | "break";
export interface Bar {
	id: string;
	/** `covered`, or the ID of a lane. */
	row: string;
	look: Look;
	start: number;
	end: number;
	/** It goes on to the left of the range: from the beginning, or only from an earlier time. */
	open?: "beginning" | "earlier";
	title: string;
	details: [string, string][];
}

/** The bars within a range of time. `x` gives the pixel of a time, and widens what would be too narrow to see. */
export function barsOf(timeline: Timeline, live: EddnLane, [from, until]: [number, number], now: number, x: (at: number) => number): Bar[] {
	const scale = (until - from) / Math.max(1, x(until) - x(from));
	const bars: Bar[] = [];
	function add(bar: Omit<Bar, "start" | "end" | "open">, start: number | undefined, end: number, narrowest = 3) {
		if (end < from || (start ?? -Infinity) > until) return;
		// Nothing was received after now, however narrow the bar.
		const last = bar.row.startsWith("eddn") ? Math.min(until, now) : until;
		const right = Math.min(last, Math.max(end, (start ?? -Infinity) + narrowest * scale));
		bars.push({ ...bar, ...(start === undefined || start < from) && bar.look !== "unknown" && { open: start === undefined ? "beginning" : "earlier" }, end: right, start: Math.max(from, Math.min(start ?? from, right - narrowest * scale)) });
	}
	for (const { start, end } of timeline.covered?.pieces ?? []) {
		add({ id: `covered:${end}`, row: "covered", look: "covered", title: "Covered",
			details: [["Covers", reach(start, end)]] }, start, end);
	}
	for (const { id, start, end, accepted, label, details } of timeline.gaps) add({ id, row: "covered", look: accepted ? "accepted" : "missing", title: label, details }, start <= 0 ? undefined : start, end, 4);
	for (const segment of [...timeline.segments, ...live.segments]) {
		const { id, lane, status, label, details, start, end } = segment;
		const look: Look = status === "unknown" ? "unknown" : status === "complete" || status === "captured" || lane === "eddn-archive" ? "done" : "partial";
		(segment.pieces ?? [[start, end] as const]).forEach(([start, end], index) => add({ id: `${id}:${index}`, row: lane, look, title: label, details }, start, end));
	}
	const marks = gapMarks(live.gaps.filter(gap => gap.end >= from && gap.start <= until), at => x(Math.max(from, Math.min(until, at))));
	for (const { id, gaps, label, details, outage } of marks) {
		const [first, last] = [gaps[0], gaps.at(-1)!];
		if (outage || gaps.length > 1) add({ id, row: "eddn-live", look: "break", title: label, details }, first.start, last.end, 4);
		else add({ id, row: "eddn-live", look: "break", title: label, details }, first.start, last.end, 2);
	}
	return bars;
}

/** What the chart shows, for someone who does not want to read it. */
export function summary({ covered, gaps, chainSource }: Timeline) {
	if (!covered?.pieces.length) return chainSource ? "Nothing has been imported yet." : "What is covered is unknown.";
	const until = dayName(covered.end), days = (gone: Timeline["gaps"]) => daysIn(gone.map(({ start, end }) => [start, end]));
	const [{ start }] = covered.pieces;
	const from = start === undefined ? "from the very beginning" : `from ${dayName(start + day)}`;
	const between = gaps.filter(gap => gap.start > (start ?? 0) && gap.end <= covered.end);
	const after = days(gaps.filter(gap => gap.end > covered.end));
	return [`Covered ${between.length ? "" : "without a break, "}${from} to ${until}${between.length ? `, except ${dayNames(days(between))}` : ""}.`,
		...start === undefined ? [] : [`Nothing before ${dayName(start + day)} has been imported.`],
		...after.length ? [`${dayNames(after)} ${after.length === 1 ? "is" : "are"} missing.`] : []].join(" ");
}

const height = 34;
/** How wide the fading end of a bar is that goes on to the left. */
const fade = 30;
const gradient = (color: string) => `coverage-fade-${color}`;
const opacity = { covered: 1, done: 1, partial: .28, missing: .3, accepted: .25, unknown: .18, break: 1 } as const;
const fills = { covered: "var(--ok)", missing: "var(--danger)", accepted: "var(--muted)", unknown: "var(--line-strong)", break: "var(--danger)" } as const;

/** One row says what is covered in all. The rows below it say which imports and messages it is from. */
export function CoverageTimeline({ imports, coverage, eddn, eddnError, clock }: {
	imports?: ImportFeed; coverage?: CoverageFeed; eddn?: EddnStatusFeed; eddnError?: string; clock?: ServerClock;
}) {
	const now = clock?.now;
	const cutoff = now === undefined ? undefined : lastCutoff(now);
	const timeline = useMemo(() => buildTimeline(imports, coverage, cutoff), [imports, coverage, cutoff]);
	const live = useMemo(() => eddnLane({ feed: eddn, error: eddnError, days: timeline.eddnDays, clock, history: observe(eddn?.workers) }), [eddn, eddnError, timeline, clock]);
	const [hidden, setHidden] = useState<ReadonlySet<string>>(() => new Set(load(hiddenKey, [], isList).filter(id => lanes.some(lane => lane.id === id))));
	const [zoom, setZoom] = useState<ZoomId>(() => load<ZoomId>(zoomKey, "all", isZoom));
	const present = lanes.filter(({ id, spansh }) => spansh || id === "eddn-live" || timeline.segments.some(segment => segment.lane === id));
	const rows = present.filter(({ id }) => !hidden.has(id));
	const rowIds = rows.map(({ id }) => id).join();
	const definition = useMemo(() => {
		if (now === undefined) return;
		const lanesShown = lanes.filter(({ id }) => rowIds.split(",").includes(id));
		const extent = extentOf([...live.segments.filter(segment => segment.status !== "unknown"), ...live.gaps, ...(timeline.extent ?? []).map(end => ({ end }))]);
		const range = viewRange(extent, zoom, now, timeline.next);
		const ids = ["covered", ...lanesShown.map(({ id }) => id)];
		return defineChart({
			theme: chartTheme, tooltip: { use: tooltip, anchor: "pointer" }, maxFocusDistance: 14,
			chart: ({ width }) => {
				const small = width < 560;
				const margin = { left: small ? 66 : 116, right: small ? 12 : 20, top: 26, bottom: 30 };
				const plot = width - margin.left - margin.right;
				const x = (at: number) => margin.left + plot * (at - range[0]) / (range[1] - range[0]);
				const all = barsOf(timeline, live, range, now, x).filter(({ row }) => ids.includes(row));
				const bars = all.map(bar => bar.open ? { ...bar, start: fades(bar) } : bar);
				const heads = all.flatMap(bar => bar.open ? [{ ...bar, id: `${bar.id}:head`, end: fades(bar) + 2 * (range[1] - range[0]) / plot }] : []);
				function fades({ start, end }: Bar) {
					return Math.min((start + end) / 2, start + fade * (range[1] - range[0]) / plot);
				}
				const options = { x1: (bar: Bar) => new Date(bar.start), x2: (bar: Bar) => new Date(bar.end), y: "row", key: "id", radius: (bar: Bar) => bar.open ? 0 : 2 } as const;
				const of = (look: Look, row?: string) => bars.filter(bar => bar.look === look && (!row || bar.row === row));
				const wide = (bar: Bar, pixels: number) => x(bar.end) - x(bar.start) >= pixels;
				const complete = !timeline.gaps.length;
				const words = [
					...of("covered").filter(bar => wide(bar, 90)).slice(0, 1).map(bar => ({ ...bar, dark: true, words: bar.open !== "beginning" ? "Covered"
						: complete && wide(bar, 330) ? "Everything is covered, from the beginning" : wide(bar, 210) ? "Covered from the beginning" : "Covered" })),
					...of("done", "full").filter(bar => bar.open === "beginning" && wide(bar, 150)).map(bar => ({ ...bar, words: "From the beginning", dark: true })),
					...of("missing").filter(bar => wide(bar, 62)).map(bar => ({ ...bar, words: "Missing", dark: false })),
					...of("unknown").filter(bar => wide(bar, 80)).map(bar => ({ ...bar, words: "No record", dark: false })),
				];
				const empty = lanesShown.filter(({ id }) => !bars.some(bar => bar.row === id));
				const marks = [{ at: now, words: "Now", next: false }, ...timeline.next === undefined ? [] : [{ at: timeline.next, words: "Next dump", next: true }]]
					.sort((a, b) => a.at - b.at);
				// Side by side, the two labels would cover each other. The next dump is also named above the chart.
				const labels = marks.length > 1 && x(marks[1].at) - x(marks[0].at) < 90 ? marks.filter(({ next }) => !next) : marks;
				return {
					marks: [
						...[...new Set(heads.map(({ look, row }) => `${look} ${row}`))].map(kind => {
							const [look, row] = kind.split(" ") as [Look, string];
							const color = look === "done" || look === "partial" ? lanes.find(({ id }) => id === row)!.color : look;
							return rect(heads.filter(bar => bar.look === look && bar.row === row), { ...options, id: `head-${look}-${row}`, fill: `url(#${gradient(String(color))})`, fillOpacity: opacity[look],
								inset: look === "partial" ? 3 : 0 });
						}),
						rect(of("covered"), { ...options, id: "covered", fill: fills.covered }),
						rect(of("missing"), { ...options, id: "missing", fill: fills.missing, fillOpacity: opacity.missing, stroke: fills.missing, strokeWidth: 2 }),
						rect(of("accepted"), { ...options, id: "accepted", fill: fills.accepted, fillOpacity: opacity.accepted, stroke: fills.accepted }),
						...lanesShown.flatMap(({ id, color }) => [
							rect(of("unknown", id), { ...options, id: `${id}-unknown`, fill: fills.unknown, fillOpacity: opacity.unknown, stroke: fills.unknown, inset: 6 }),
							rect(of("partial", id), { ...options, id: `${id}-partial`, fill: `var(--series-${color})`, fillOpacity: opacity.partial, stroke: `var(--series-${color})`, inset: 3 }),
							rect(of("done", id).filter(({ open }) => open), { ...options, id: `${id}-open`, fill: `var(--series-${color})` }),
							rect(of("done", id).filter(({ open }) => !open), { ...options, id, fill: `var(--series-${color})`, stroke: "var(--panel)" }),
							rect(of("break", id), { ...options, id: `${id}-break`, fill: fills.break, stroke: "var(--panel)" }),
						]),
						text(words, { id: "words", x: bar => new Date(bar.start), y: "row", text: "words", key: "id", anchor: "start", dx: 10, fontSize: 13, fontWeight: 700, fill: bar => bar.dark ? "var(--background)" : bar.look === "unknown" ? "var(--muted)" : "var(--text)" }),
						text(empty, { id: "empty", x: () => new Date(range[0]), y: "id", text: ({ id }) => timeline.segments.some(({ lane }) => lane === id) ? "None in this time" : timeline.chainSource ? "None yet" : "Unknown", key: "id", anchor: "start", dx: 8, fontSize: 12, fill: "var(--muted)" }),
						ruleX(marks.filter(({ next }) => next), { id: "next", x: ({ at }) => new Date(at), stroke: "var(--muted)", strokeDasharray: "4 4" }),
						ruleX(marks.filter(({ next }) => !next), { id: "now", x: ({ at }) => new Date(at), stroke: "var(--text)", strokeWidth: 2 }),
						text(labels, { id: "marks", x: ({ at }) => new Date(at), y: () => "covered", text: "words", key: "words", dy: -height / 2 - 8, fontSize: 12, fontWeight: 600,
							anchor: "middle", fill: ({ next }) => next ? "var(--muted)" : "var(--text)" }),
					],
					scales: {
						x: { scale: scaleUtc().domain([new Date(range[0]), new Date(range[1])]), grid: true, axis: { ticks: { count: Math.max(2, Math.floor(plot / 110)) }, tickLabels: { fontSize: 12 } } },
						y: { scale: scaleBand().domain(ids).paddingInner(.24).paddingOuter(.12), axis: { line: false, tickLabels: { fontSize: small ? 12 : 13 }, ticks: { line: false, format: (id: string) => {
							const lane = lanes.find(lane => lane.id === id);
							return lane ? small ? lane.short : lane.label : "Covered";
						} } } },
					},
					margin,
				} as never;
			},
		});
	}, [timeline, live, now, zoom, rowIds]);
	const text_ = summary(timeline);
	return <Panel title="Where it comes from" note={`${text_} ${live.note}.`} actions={<div className={styles.zoom} role="group" aria-label="Time to show">
		{zooms.map(({ id, label }) => <Chip key={id} pressed={zoom === id} onClick={() => { setZoom(id); save(zoomKey, id); }}>{label}</Chip>)}</div>}>
		<div className={styles.timeline}>
			<Legend label="Sources to show" series={present} hidden={hidden} onToggle={id => setHidden(before => {
				const next = toggled(before, id);
				save(hiddenKey, [...next]);
				return next;
			})} />
			<Gradients />
			{definition ? <Chart definition={definition as never} height={56 + height * (rows.length + 1)} ariaLabel="Coverage timeline" ariaDescription={text_}
				renderTooltipBody={(({ points }: { points: readonly { datum: Bar }[] }) => points[0]?.datum.details && <Tip bar={points[0].datum} />) as never} />
				: <Empty title="No coverage reported">The chart appears when the server answers.</Empty>}
			<Data timeline={timeline} live={live} clock={clock} />
		</div>
	</Panel>;
}

/** For the ends of the bars that go on to the left. */
const Gradients = () => <svg className={styles.gradients} width="0" height="0" aria-hidden="true"><defs>
	{[...Object.entries(fills), ...lanes.map(({ color }) => [String(color), `var(--series-${color})`])].map(([name, color]) => <linearGradient key={name} id={gradient(name)}>
		<stop offset="0" stopColor={color} stopOpacity="0" /><stop offset="1" stopColor={color} /></linearGradient>)}
</defs></svg>;

const Tip = ({ bar: { title, details } }: { bar: Bar }) => <div className={styles.tip}><strong>{title}</strong>
	<dl>{details.filter(([label]) => label !== "File").map(([label, value]) => <div key={label}><dt>{label}</dt><dd>{value}</dd></div>)}</dl></div>;

interface Row { id: string; what: string; from?: number; until: number | string; state: string; detail?: string }
/** "Dec 13, 2026, 22:00". Browsers do not agree on a format with a time. */
const exact = (at: number) => `${dayName(at)}, ${new Date(at).getUTCFullYear()}, ${new Date(at).toISOString().slice(11, 16)}`;
const columns: Column<Row>[] = [
	{ id: "what", label: "What", value: row => row.what },
	{ id: "from", label: "From (UTC)", value: row => row.from ?? 0, cell: row => row.from === undefined ? "The beginning" : exact(row.from) },
	{ id: "until", label: "Until (UTC)", value: row => row.until, cell: row => typeof row.until === "string" ? row.until : exact(row.until) },
	{ id: "state", label: "State", value: row => row.state },
	{ id: "detail", label: "More", cell: row => row.detail ?? "–", wrap: true },
];

/** The same as text, with what is too narrow to point at. */
function Data({ timeline, live, clock }: { timeline: Timeline; live: EddnLane; clock?: ServerClock }) {
	const [open, setOpen] = useState(false);
	const rows = (): Row[] => [
		...(timeline.covered?.pieces ?? []).map(({ start, end }): Row => ({ id: `covered:${end}`, what: "Covered", from: start, until: end, state: "Covered" })),
		...timeline.gaps.map(({ id, start, end, accepted }): Row => ({ id, what: "Missing", from: start <= 0 ? undefined : start, until: end, state: accepted ? "Accepted" : "Missing", detail: start <= 0 ? undefined : duration(end - start) })),
		...lanes.flatMap(({ id, label }) => [...timeline.segments, ...live.segments].filter(({ lane }) => lane === id).map((segment): Row => ({
			id: segment.id, what: label, from: segment.start, until: segment.end, state: statusLabel(segment.status), detail: segment.details.find(([name]) => ["File", "Reason", "Captured", "Observations"].includes(name))?.[1],
		}))),
		...live.gaps.map((gap): Row => ({ id: gap.id, what: "No live messages", from: gap.start, until: gap.open === "now" ? "Still open" : gap.end,
			state: gap.open === "now" ? "Open" : gap.open ? "Open at the last report" : "Over", detail: `${duration(gap.end - gap.start)}, ${gap.cause}` })),
		...timeline.next === undefined ? [] : [{ id: "next", what: "Next dump", from: timeline.next - day, until: timeline.next, state: "Expected", detail: clock && due(timeline.next, clock.now).join(" ") }],
	];
	return <details onToggle={event => setOpen(event.currentTarget.open)}>
		<summary>Show as a table</summary>
		{open && <>
			<Table label="Coverage timeline" columns={columns} rows={rows()} rowKey={row => row.id} />
			<p className={styles.basis}>{clock && `Now is ${exact(clock.now)} UTC, by the ${clock.basis.toLowerCase()}. `}
				{timeline.chainSource === "snapshot" && "The imports are from the latest snapshot, because the worker has not reported. "}{timeline.truncated && "Older imports are left out."}</p>
		</>}
	</details>;
}
