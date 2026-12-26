import { Fragment, useEffect, useMemo, useRef, useState } from "react";
import { FEED_STALE_SECONDS, observe, RESUME_WAIT_MS } from "./eddn-health";
import type { CoverageFeed, EddnStatusFeed, ImportFeed } from "./feeds";
import {
	buildTimeline, due, duration, extentOf, iso, layers, lanes, placeLabels, statusLabel, textWidth, timeTicks, viewRange, zooms,
	type LayerId, type Segment, type ZoomId,
} from "./timeline-data";
import { databaseTime, eddnLane, gapEnd, gapMarks, OUTAGE_MS, type Clock } from "./timeline-eddn";

const layerKey = "edda-coverage-timeline-hidden";
const zoomKey = "edda-coverage-timeline-zoom";
const gutter = 96, right = 14, axisTop = 22, laneHeight = 28, axisBottom = 36;
// Complete spans fill the upper track; spans that add no coverage take a thin lower track,
// so overlapping generations in one lane stay visible.
const tracks = { complete: [4, 12], partial: [19, 6] } as const;

interface Item { label: string; details: [string, string][] }

/** How often Now moves between polls. */
const tickMs = 30_000;
/** A longer pause between ticks means that the computer slept. */
const pauseMs = tickMs + 10_000;

/**
 * The database's clock, carried forward from the last response, so a wrong clock
 * in the browser or on the dashboard's host does not move Now. Without a worker
 * to date the response, it is the dashboard server's. Undefined until a feed arrives.
 */
function useServerClock(eddn?: EddnStatusFeed, ...others: (ImportFeed | CoverageFeed | undefined)[]): Clock & { basis: string } | undefined {
	const [{ tick, resumed }, setClock] = useState(() => ({ tick: Date.now(), resumed: 0 }));
	const [advance] = useState(() => (shown?: boolean) => {
		if (document.visibilityState === "hidden") return;
		setClock(({ tick: before, resumed }) => {
			const tick = Date.now();
			return { tick, resumed: shown || tick - before > pauseMs ? tick : resumed };
		});
	});
	useEffect(() => {
		let timer: ReturnType<typeof setInterval> | undefined;
		const start = () => {
			clearInterval(timer);
			if (document.visibilityState !== "hidden") timer = setInterval(() => advance(), tickMs);
		};
		const change = () => {
			start();
			advance(true);
		};
		start();
		document.addEventListener("visibilitychange", change);
		return () => {
			clearInterval(timer);
			document.removeEventListener("visibilitychange", change);
		};
	}, [advance]);
	const sampled = [eddn, ...others].map(feed => Number(feed?.sampled_at_unix)).find(Number.isFinite);
	// Only the EDDN feed records its arrival. Another sample arrived when it was first seen here.
	const seen = useMemo(() => Date.now(), [sampled]);
	const received = Number.isFinite(Number(eddn?.sampled_at_unix)) ? eddn!.received_at_ms ?? seen : seen;
	// What an old response or an unanswered resume means changes then, not at the next tick.
	useEffect(() => {
		const next = Math.min(...[received + FEED_STALE_SECONDS * 1000, resumed + RESUME_WAIT_MS].filter(at => at >= tick));
		if (!Number.isFinite(next)) return;
		const timer = setTimeout(() => advance(), Math.max(0, next - Date.now()) + 1);
		return () => clearTimeout(timer);
	}, [advance, received, resumed, tick]);
	return useMemo(() => {
		const database = databaseTime(eddn);
		const answered = database ?? (sampled === undefined ? undefined : sampled * 1000);
		if (answered === undefined) return;
		const elapsed = Math.max(0, tick - received);
		return {
			now: Math.round(answered + elapsed), elapsed: elapsed / 1000, resumed: tick - resumed < RESUME_WAIT_MS,
			basis: database === undefined ? "Dashboard server clock" : "Database clock",
		};
	}, [eddn, sampled, received, tick, resumed]);
}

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
const isLayers = (value: unknown): value is LayerId[] =>
	Array.isArray(value) && value.every(id => layers.some(layer => layer.id === id));

/**
 * Spansh and EDDN coverage on one time axis: a lane per source family, the
 * chain's covered band, gaps, the current time and the next expected cutoff.
 */
export function CoverageTimeline({ imports, coverage, eddn, eddnError }: {
	imports?: ImportFeed; coverage?: CoverageFeed; eddn?: EddnStatusFeed; eddnError?: string;
}) {
	const clock = useServerClock(eddn, imports, coverage);
	const now = clock?.now;
	const timeline = useMemo(() => buildTimeline(imports, coverage), [imports, coverage]);
	const live = useMemo(() => eddnLane({ feed: eddn, error: eddnError, days: timeline.eddnDays, clock, history: observe(eddn?.workers) }),
		[eddn, eddnError, timeline, clock]);
	const segments = useMemo(() => lanes.flatMap(lane => [...timeline.segments, ...live.segments].filter(segment => segment.lane === lane.id)),
		[timeline, live]);
	const [hidden, setHidden] = useState(() => new Set(load<LayerId[]>(layerKey, [], isLayers)));
	const [zoom, setZoom] = useState<ZoomId>(() => load<ZoomId>(zoomKey, "all", isZoom));
	const [active, setActive] = useState<string>();
	// Spoken once, on hover or focus. The visible details change as Now moves.
	const [spoken, setSpoken] = useState("");
	const frame = useRef<HTMLDivElement>(null);
	const [width, setWidth] = useState(640);
	useEffect(() => {
		if (!frame.current || typeof ResizeObserver === "undefined") return;
		const observer = new ResizeObserver(([entry]) => setWidth(Math.max(240, Math.round(entry.contentRect.width))));
		observer.observe(frame.current);
		return () => observer.disconnect();
	}, []);

	const present = new Set<LayerId>(["eddn-live", ...segments.map(segment => segment.lane)]);
	if (timeline.covered) present.add("covered");
	if (timeline.gaps.length || live.gaps.length) present.add("gaps");
	if (now !== undefined) present.add("now");
	if (timeline.next !== undefined) present.add("next");
	// Spansh lanes and the live EDDN lane always have a row, so an absent source is visible.
	const rows = lanes.filter(lane => !hidden.has(lane.id) && (lane.spansh || present.has(lane.id)));
	const height = axisTop + rows.length * laneHeight + axisBottom;
	const extent = extentOf([
		...live.segments.filter(segment => segment.status !== "unknown"), ...live.gaps, ...(timeline.extent ?? []).map(end => ({ end })),
	]);
	const range = now === undefined ? undefined : viewRange(extent, zoom, now, timeline.next);
	const x = (at: number) => range ? gutter + (width - gutter - right) * (at - range[0]) / (range[1] - range[0]) : gutter;
	const clamp = (at: number) => Math.max(gutter, Math.min(width - right, x(at)));
	const laneY = (lane: string) => axisTop + rows.findIndex(row => row.id === lane) * laneHeight;
	const plotBottom = axisTop + rows.length * laneHeight;
	const spanshBottom = axisTop + rows.filter(row => row.spansh).length * laneHeight;
	const visible = (start: number, end: number) => range !== undefined && end >= range[0] && start <= range[1];

	const shown = (id: LayerId) => !hidden.has(id) && present.has(id);
	const captureMarks = shown("gaps") && shown("eddn-live")
		? gapMarks(live.gaps.filter(gap => visible(gap.start, gap.end)), clamp) : [];
	const items = new Map<string, Item>([...segments, ...timeline.gaps, ...captureMarks].map(item => [item.id, item]));
	if (timeline.covered) items.set("covered", {
		label: "Covered band",
		details: timeline.covered.start === undefined
			? [["Covers", `Everything before the end${timeline.covered.pieces.length > 1 ? " but the gaps" : ""}`], ["Covered until", iso(timeline.covered.end)], ["Basis", "Complete full dump"]]
			: [["Continuous since", iso(timeline.covered.start)], ["Covered until", iso(timeline.covered.end)],
				["Length", duration(timeline.covered.end - timeline.covered.start)]],
	});
	if (now !== undefined) items.set("now", {
		label: "Now",
		details: [["Time", iso(now)], ["Basis", clock!.basis], ["Source", live.note]],
	});
	if (timeline.next !== undefined) items.set("next", {
		label: "Next expected generation",
		details: [["Nominal cutoff", iso(timeline.next)], ...(now === undefined ? [] : [due(timeline.next, now)]),
			["Basis", "Daily Spansh cutoff at 22:00 UTC after the covered end"]],
	});
	const current = active ? items.get(active) : undefined;
	function activate(id: string) {
		const item = items.get(id);
		setActive(id);
		setSpoken(item ? `${item.label}. ${item.details.map(detail => detail.join(" ")).join(". ")}` : "");
	}
	// Each item is a named, focusable graphic inside the chart group.
	const inspect = (id: string, stop = true) => ({
		role: "img",
		tabIndex: stop ? 0 : -1,
		onPointerEnter: () => activate(id),
		onFocus: () => activate(id),
	});

	function toggle(id: LayerId) {
		const next = new Set(hidden);
		if (next.has(id)) next.delete(id);
		else next.add(id);
		setHidden(next);
		save(layerKey, [...next]);
	}

	const ticks = range ? timeTicks(range, width - gutter - right) : [];
	const tickLabels = placeLabels(ticks.map(tick => ({ id: String(tick.at), text: tick.label, x: x(tick.at), priority: 0 })), 2, width - 2);
	const visibleGaps = shown("gaps") && spanshBottom > axisTop ? timeline.gaps.filter(gap => visible(gap.start, gap.end)) : [];
	const showNext = shown("next") && timeline.next !== undefined && visible(timeline.next, timeline.next);
	const coveredStart = timeline.covered?.start ?? -Infinity;
	const nowX = now === undefined ? 0 : x(now);
	// Close to Now, the next marker is drawn just beside its line.
	const nextAt = x(timeline.next ?? 0);
	const nextX = !shown("now") || now === undefined || Math.abs(nextAt - nowX) >= 5 ? nextAt
		: nowX + (timeline.next! < now ? -5 : 5);
	const half = (text: string) => textWidth(text) / 2;
	// Now and the covered band are labeled above the lanes, and Now keeps its place.
	const topLabels = placeLabels([
		...(shown("now") ? [{ id: "now", text: "Now", x: nowX, priority: 0 }] : []),
		...(shown("covered") && timeline.covered && visible(coveredStart, timeline.covered.end)
			? [{ id: "covered", text: "Covered", x: clamp(timeline.covered.end) - half("Covered"), priority: 1, slide: 2 * half("Covered") }] : []),
	], 2, width - 2);
	// One unknown span is labeled: the widest current one, else the widest without a record.
	const spanWidth = (segment: Segment) => clamp(segment.end) - clamp(segment.start ?? -Infinity);
	const unknown = shown("eddn-live") ? segments.filter(segment => segment.status === "unknown" && visible(segment.start ?? -Infinity, segment.end))
		.sort((a, b) => Number(a.faint ?? false) - Number(b.faint ?? false) || spanWidth(b) - spanWidth(a))[0] : undefined;
	const unknownWidth = unknown ? spanWidth(unknown) : 0;
	const unknownText = unknown && [...(unknown.faint ? [] : [`Unknown: ${live.note}`]), "Unknown"].find(text => textWidth(text) + 12 <= unknownWidth);
	// Gap and marker labels share one row beneath the plot. The next marker comes first, because gaps can slide.
	const markerLabels = placeLabels([
		...visibleGaps.map(gap => ({
			id: gap.id, text: gap.label, x: (clamp(gap.start) + clamp(gap.end)) / 2, priority: gap.accepted ? 3 : 1,
			slide: half(gap.label) + 8,
		})),
		...(showNext ? [{ id: "next", text: "Next", x: nextX, priority: 0, slide: half("Next") + 2 }] : []),
		...captureMarks.filter(mark => mark.outage && (mark.right - mark.left >= 8 || mark.gaps.at(-1)!.open)).map(mark => ({
			id: mark.id, text: "EDDN capture gap", x: (mark.left + mark.right) / 2,
			priority: mark.gaps.at(-1)!.open ? 1.5 : 2, slide: half("EDDN capture gap") + 8,
		})),
		...(unknown && !unknown.faint && !unknownText ? [{
			id: unknown.id, text: "EDDN unknown", x: clamp(unknown.end) - unknownWidth / 2, priority: 2, slide: half("EDDN unknown") + 8,
		}] : []),
	], 2, width - 2);
	const liveY = laneY("eddn-live");
	return <section className="panel coverage-timeline" aria-labelledby="coverage-timeline-heading">
		<h2 id="coverage-timeline-heading">Coverage timeline</h2>
		<p className="caption">
			{timeline.chainSource === "maintenance" ? "Spansh chain from the maintenance status"
				: timeline.chainSource === "snapshot" ? "Spansh chain from the latest coverage snapshot" : "No Spansh chain reported"}
			{timeline.truncated ? " · Older generations omitted" : ""}
			{` · ${live.note}`}
		</p>
		<div className="controls" role="group" aria-label="Timeline zoom">
			{zooms.map(entry => <button key={entry.id} type="button" aria-pressed={zoom === entry.id} onClick={() => {
				setZoom(entry.id);
				save(zoomKey, entry.id);
			}}>{entry.label}</button>)}
		</div>
		<div className="plot-frame timeline-frame" ref={frame} onPointerLeave={() => {
			setActive(undefined);
			setSpoken("");
		}}>
			<svg role="group" aria-label="Coverage timeline" viewBox={`0 0 ${width} ${height}`} style={{ height }}>
				<defs>
					<pattern id="timeline-hatch" width="6" height="6" patternUnits="userSpaceOnUse" patternTransform="rotate(45)">
						<path d="M 0 0 V 6" />
					</pattern>
				</defs>
				{shown("now") && range && <rect className="timeline-future" x={nowX} y={axisTop - 4} width={Math.max(0, width - right - nowX)}
					height={plotBottom - axisTop + 4} />}
				{ticks.map(tick => <g key={tick.at} className="timeline-tick">
					<path className="guide" d={`M ${x(tick.at)} ${axisTop - 4} V ${plotBottom}`} />
					{tickLabels.has(String(tick.at)) && <text x={tickLabels.get(String(tick.at))} y={height - 5} textAnchor="middle">{tick.label}</text>}
				</g>)}
				{shown("covered") && timeline.covered && visible(coveredStart, timeline.covered.end) && <g
					className="timeline-covered" data-start={timeline.covered.start === undefined ? "" : iso(timeline.covered.start)} data-end={iso(timeline.covered.end)}
					aria-label={`Covered ${timeline.covered.start === undefined ? "through" : `${iso(timeline.covered.start)} to`} ${iso(timeline.covered.end)}${timeline.covered.pieces.length > 1 ? " but the gaps" : ""}`} {...inspect("covered")}>
					{timeline.covered.pieces.filter(piece => visible(...piece)).map(([start, end]) => <Fragment key={start}>
						<rect x={clamp(start)} y={axisTop - 4} width={Math.max(2, clamp(end) - clamp(start))} height={plotBottom - axisTop + 4} />
						<path d={`M ${clamp(start)} ${axisTop - 6} H ${clamp(end)}`} />
					</Fragment>)}
					{topLabels.has("covered") && <text x={topLabels.get("covered")} y={axisTop - 9} textAnchor="middle">Covered</text>}
				</g>}
				{rows.map(lane => <g key={lane.id} className="timeline-lane" data-lane={lane.id}>
					<path className="guide" d={`M ${gutter} ${laneY(lane.id) + laneHeight / 2} H ${width - right}`} />
					<text className="lane-label" x={gutter - 8} y={laneY(lane.id) + laneHeight / 2} textAnchor="end" dominantBaseline="middle">
						{lane.label}
					</text>
				</g>)}
				{/* Now's hit area lies beneath the marks beside it. Its line is drawn last, above the lanes. */}
				{shown("now") && now !== undefined && <g className={`timeline-now${active === "now" ? " active" : ""}`}
					data-at={iso(now)} aria-label={`Now, ${iso(now).slice(0, 16)}Z`} {...inspect("now")}>
					<rect className="hit" x={nowX - 12} y="0" width="24" height={axisTop - 2} />
					<rect className="hit" x={nowX - 5} y={axisTop - 2} width="10" height={plotBottom - axisTop + 6} />
					{topLabels.has("now") && <text x={topLabels.get("now")} y={axisTop - 9} textAnchor="middle">Now</text>}
				</g>}
				{/* Chain gaps shade the Spansh lanes, beneath the segments so both stay inspectable. */}
				{visibleGaps.map(gap => {
					const start = clamp(gap.start), end = clamp(gap.end);
					return <g key={gap.id} className={`timeline-gap ${gap.accepted ? "accepted" : "unaccepted"}${active === gap.id ? " active" : ""}`}
						data-start={iso(Math.max(0, gap.start))} data-end={iso(gap.end)} data-accepted={gap.accepted}
						aria-label={`${gap.label}: ${iso(Math.max(0, gap.start))} to ${iso(gap.end)}`} {...inspect(gap.id)}>
						<rect x={start} y={axisTop} width={Math.max(4, end - start)} height={Math.max(laneHeight, spanshBottom - axisTop)} />
						{markerLabels.has(gap.id) && <text x={markerLabels.get(gap.id)} y={plotBottom + 13} textAnchor="middle">{gap.label}</text>}
					</g>;
				})}
				{segments.filter(segment => rows.some(row => row.id === segment.lane)
					&& visible(segment.start ?? -Infinity, segment.end)).map(segment => {
					const lane = rows.find(row => row.id === segment.lane)!;
					const top = laneY(segment.lane);
					const start = segment.start === undefined ? gutter : clamp(segment.start);
					const end = clamp(segment.end);
					// Snapshot days in the live lane are less certain than its capture record.
					const full = segment.status === "complete" || segment.status === "captured" || (segment.status === "unknown" && !segment.faint)
						|| segment.lane === "eddn-archive";
					// The live lane never reaches past Now, however narrow the mark.
					const leftmost = (at: number, narrowest: number) => segment.lane === "eddn-live" ? Math.min(clamp(at), nowX - narrowest) : clamp(at);
					const hit = leftmost(segment.start ?? -Infinity, 8);
					const track = full ? tracks.complete : tracks.partial;
					return <g key={segment.id} className={`timeline-segment ${lane.tone} status-${segment.status}${segment.faint ? " faint" : ""}${active === segment.id ? " active" : ""}`}
						data-lane={segment.lane} data-status={segment.status} data-start={segment.start === undefined ? "" : iso(segment.start)}
						data-end={iso(segment.end)} aria-label={`${segment.label}: ${segment.start === undefined ? "through" : `${iso(segment.start)} to`} ${iso(segment.end)}`}
						{/* Slivers without a record are in the table, not in the tab order. */
							...inspect(segment.id, !segment.faint || end - start >= 24)}>
						<rect className="hit" x={hit} y={top} width={Math.max(8, end - hit)} height={laneHeight} />
						{(segment.pieces ?? [[segment.start ?? -Infinity, segment.end]]).filter(piece => visible(...piece)).map(piece => {
							const from = leftmost(piece[0], 3);
							const drawn = Math.max(3, clamp(piece[1]) - from);
							return <rect key={piece[0]} className={`bar${drawn < 8 ? " narrow" : ""}`} x={from} y={top + track[0]}
								width={drawn} height={track[1]} rx={track[1] / 3} />;
						})}
						{segment === unknown && unknownText && <text x={(start + end) / 2} y={top + laneHeight / 2 - 3.5}
							textAnchor="middle" dominantBaseline="middle">{unknownText}</text>}
						{segment.lane === "full" && <path className="cutoff" d={`M ${end} ${top + 2} V ${top + laneHeight - 2}`} />}
					</g>;
				})}
				{showNext && timeline.next !== undefined && <g
					className={`timeline-next${active === "next" ? " active" : ""}`} data-at={iso(timeline.next)}
					aria-label={`Next expected generation ${iso(timeline.next)}`} {...inspect("next")}>
					<rect className="hit" x={nextX - 5} y={axisTop - 4} width="10" height={plotBottom - axisTop + 16} />
					<path d={`M ${nextX} ${axisTop - 4} V ${plotBottom + 4}`} />
					{markerLabels.has("next") && <text x={markerLabels.get("next")} y={plotBottom + 13} textAnchor="middle">Next</text>}
				</g>}
				{unknown && markerLabels.has(unknown.id) && <text x={markerLabels.get(unknown.id)} y={plotBottom + 13} textAnchor="middle">EDDN unknown</text>}
				{/* EDDN capture gaps stay in their lane. Short ones are ticks beneath the bar. */}
				{captureMarks.map(mark => {
					// A narrow mark beside Now ends before its line.
					const left = (at: number, narrowest: number) => Math.min(clamp(at), nowX - 1 - narrowest);
					const hit = left(mark.gaps[0].start, mark.outage ? 4 : 2) - 3;
					const span = `${iso(mark.gaps[0].start)} to ${gapEnd(mark.gaps.at(-1)!)}`;
					return <g key={mark.id} className={`capture-gap ${mark.outage ? "outage" : "short"}${active === mark.id ? " active" : ""}`}
						data-count={mark.gaps.length} data-start={iso(mark.gaps[0].start)} data-end={iso(mark.gaps.at(-1)!.end)}
						aria-label={`${mark.label}: ${span}`} {...inspect(mark.id)}>
						<rect className="hit" x={hit} y={liveY} width={Math.max(10, mark.right + 3 - hit)} height={laneHeight} />
						{mark.gaps.map(gap => {
							const outage = gap.end - gap.start >= OUTAGE_MS, narrowest = outage ? 4 : 2;
							const from = left(gap.start, narrowest);
							return <rect key={gap.id} className={outage ? "outage" : "notch"} x={from} y={liveY + (outage ? 3 : 19)}
								width={Math.max(narrowest, clamp(gap.end) - from)} height={outage ? 14 : 6} />;
						})}
						{markerLabels.has(mark.id) && <text x={markerLabels.get(mark.id)} y={plotBottom + 13} textAnchor="middle">EDDN capture gap</text>}
					</g>;
				})}
				{shown("now") && range && <path className={`timeline-now-line${active === "now" ? " active" : ""}`} aria-hidden="true"
					d={`M ${nowX} ${axisTop - 6} V ${plotBottom + 2}`} />}
			</svg>
			{!range && <p className="empty">No coverage reported</p>}
		</div>
		<div className="readout" role="region" aria-label="Timeline details" tabIndex={0}>
			{current ? <>
				<p>{current.label}</p>
				<ul>{current.details.map(([label, value]) => <li key={label}>{label} {value}</li>)}</ul>
			</> : <p>Hover or focus a segment, gap or marker for details.</p>}
		</div>
		<p className="visually-hidden" aria-live="polite">{spoken}</p>
		<section className="timeline-layers" aria-label="Timeline layers">
			<h3>Layers</h3>
			<div className="timeline-legend">
				{layers.map(layer => {
					const lane = lanes.find(entry => entry.id === layer.id);
					return <button key={layer.id} type="button" disabled={!present.has(layer.id) && !lane?.spansh}
						aria-pressed={!hidden.has(layer.id)} onClick={() => toggle(layer.id)}
						className={`timeline-key ${lane?.tone ?? `key-${layer.id}`}`}>
						<svg viewBox="0 0 16 10" aria-hidden="true"><rect x="1" y="1" width="14" height="8" rx="3" /></svg>
						{layer.label}
					</button>;
				})}
			</div>
		</section>
		<details>
			<summary>Timeline data</summary>
			<div className="table-frame" tabIndex={0} role="region" aria-label="Timeline data table">
				<table>
					<thead><tr><th scope="col">Lane</th><th scope="col">Start (UTC)</th><th scope="col">End (UTC)</th><th scope="col">Status</th><th scope="col">Detail</th></tr></thead>
					<tbody>
						{segments.map(segment => <tr key={segment.id}>
							<th scope="row">{lanes.find(lane => lane.id === segment.lane)?.label}</th>
							<td>{segment.start === undefined ? "—" : iso(segment.start)}</td><td>{iso(segment.end)}</td>
							<td>{statusLabel(segment.status)}</td><td>{segment.details[0]?.[1]}</td>
						</tr>)}
						{timeline.gaps.map(gap => <tr key={gap.id}>
							<th scope="row">{gap.label}</th><td>{gap.start <= 0 ? "—" : iso(gap.start)}</td><td>{iso(gap.end)}</td>
							<td>{gap.accepted ? "Accepted" : "Unaccepted"}</td><td>{duration(gap.end - Math.max(0, gap.start))}</td>
						</tr>)}
						{live.gaps.map(gap => <tr key={gap.id}>
							<th scope="row">EDDN capture gap</th><td>{iso(gap.start)}</td><td>{gap.open === "now" ? "—" : iso(gap.end)}</td>
							<td>{gap.open === "now" ? "Open" : gap.open ? "Open at the last report" : "Closed"}</td><td>{duration(gap.end - gap.start)}, {gap.cause}</td>
						</tr>)}
						{now !== undefined && <tr>
							<th scope="row">Now</th><td>{iso(now)}</td><td>—</td><td>{clock!.basis}</td><td>{live.note}</td>
						</tr>}
						{timeline.next !== undefined && <tr>
							<th scope="row">Next expected</th><td>{iso(timeline.next)}</td><td>—</td><td>Expected</td>
							<td>{now === undefined ? "—" : due(timeline.next, now).join(" ")}</td>
						</tr>}
					</tbody>
				</table>
			</div>
		</details>
	</section>;
}
