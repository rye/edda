import { useEffect, useMemo, useRef, useState } from "react";
import type { CoverageFeed, ImportFeed } from "./feeds";
import {
	buildTimeline, duration, iso, layers, lanes, placeLabels, statusLabel, textWidth, timeTicks, viewRange, zooms,
	type Gap, type LayerId, type Segment, type ZoomId,
} from "./timeline-data";

const layerKey = "edda-coverage-timeline-hidden";
const zoomKey = "edda-coverage-timeline-zoom";
const gutter = 96, right = 14, axisTop = 22, laneHeight = 28, axisBottom = 36;
// Complete spans fill the upper track; spans that add no coverage take a thin lower track,
// so overlapping generations in one lane stay visible.
const tracks = { complete: [4, 12], partial: [19, 6] } as const;

type Item = { kind: "segment"; value: Segment } | { kind: "gap"; value: Gap } | { kind: "covered" | "next"; label: string; details: [string, string][] };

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

function itemLabel(item: Item) {
	return item.kind === "segment" || item.kind === "gap" ? item.value.label : item.label;
}

function itemDetails(item: Item) {
	return item.kind === "segment" || item.kind === "gap" ? item.value.details : item.details;
}

/**
 * Spansh and EDDN coverage on one time axis: a lane per source family, the
 * chain's covered band, accepted and unaccepted gaps and the next expected cutoff.
 */
export function CoverageTimeline({ imports, coverage }: { imports?: ImportFeed; coverage?: CoverageFeed }) {
	const sampled = Number(imports?.sampled_at_unix ?? coverage?.sampled_at_unix);
	const now = Number.isFinite(sampled) ? sampled * 1000 : undefined;
	const timeline = useMemo(() => buildTimeline(imports, coverage, now), [imports, coverage, now]);
	const [hidden, setHidden] = useState(() => new Set(load<LayerId[]>(layerKey, [], isLayers)));
	const [zoom, setZoom] = useState<ZoomId>(() => load<ZoomId>(zoomKey, "all", isZoom));
	const [active, setActive] = useState<string>();
	const frame = useRef<HTMLDivElement>(null);
	const [width, setWidth] = useState(640);
	useEffect(() => {
		if (!frame.current || typeof ResizeObserver === "undefined") return;
		const observer = new ResizeObserver(([entry]) => setWidth(Math.max(320, Math.round(entry.contentRect.width))));
		observer.observe(frame.current);
		return () => observer.disconnect();
	}, []);

	const present = new Set<LayerId>(timeline.segments.map(segment => segment.lane));
	if (timeline.covered) present.add("covered");
	if (timeline.gaps.length) present.add("gaps");
	if (timeline.next !== undefined) present.add("next");
	// Spansh lanes always have a row; EDDN lanes appear when a store snapshot reports them.
	const rows = lanes.filter(lane => !hidden.has(lane.id) && (lane.spansh || present.has(lane.id)));
	const height = axisTop + rows.length * laneHeight + axisBottom;
	const range = timeline.extent && viewRange(timeline.extent, zoom);
	const x = (at: number) => range ? gutter + (width - gutter - right) * (at - range[0]) / (range[1] - range[0]) : gutter;
	const clamp = (at: number) => Math.max(gutter, Math.min(width - right, x(at)));
	const laneY = (lane: string) => axisTop + rows.findIndex(row => row.id === lane) * laneHeight;
	const plotBottom = axisTop + rows.length * laneHeight;
	const spanshBottom = axisTop + rows.filter(row => row.spansh).length * laneHeight;
	const visible = (start: number, end: number) => range !== undefined && end >= range[0] && start <= range[1];

	const items = new Map<string, Item>();
	for (const segment of timeline.segments) items.set(segment.id, { kind: "segment", value: segment });
	for (const gap of timeline.gaps) items.set(gap.id, { kind: "gap", value: gap });
	if (timeline.covered) items.set("covered", {
		kind: "covered", label: "Covered band",
		details: [["Continuous since", iso(timeline.covered.start)], ["Covered until", iso(timeline.covered.end)],
			["Length", duration(timeline.covered.end - timeline.covered.start)]],
	});
	if (timeline.next !== undefined) items.set("next", {
		kind: "next", label: "Next expected generation",
		details: [["Nominal cutoff", iso(timeline.next)], ["Basis", "Daily Spansh cutoff at 22:00 UTC after the covered end"]],
	});
	const current = active ? items.get(active) : undefined;
	// Each item is a named, focusable graphic inside the chart group.
	const inspect = (id: string) => ({
		role: "img",
		tabIndex: 0,
		onPointerEnter: () => setActive(id),
		onFocus: () => setActive(id),
	});

	function toggle(id: LayerId) {
		const next = new Set(hidden);
		if (next.has(id)) next.delete(id);
		else next.add(id);
		setHidden(next);
		save(layerKey, [...next]);
	}

	const shown = (id: LayerId) => !hidden.has(id) && present.has(id);
	const ticks = range ? timeTicks(range, width - gutter - right) : [];
	const tickLabels = placeLabels(ticks.map(tick => ({ id: String(tick.at), text: tick.label, x: x(tick.at), priority: 0 })), 2, width - 2);
	const visibleGaps = shown("gaps") ? timeline.gaps.filter(gap => visible(gap.start, gap.end)) : [];
	const showNext = shown("next") && timeline.next !== undefined && visible(timeline.next, timeline.next);
	// Gap and marker labels share one row beneath the plot: unaccepted gaps win, then the next marker.
	const markerLabels = placeLabels([
		...visibleGaps.map(gap => ({
			id: gap.id, text: gap.label, x: (clamp(gap.start) + clamp(gap.end)) / 2, priority: gap.accepted ? 2 : 0,
		})),
		...(showNext ? [{ id: "next", text: "Next", x: x(timeline.next!) - 3 - textWidth("Next") / 2, priority: 1 }] : []),
	], 2, width - 2);
	return <section className="panel coverage-timeline" aria-labelledby="coverage-timeline-heading">
		<h2 id="coverage-timeline-heading">Coverage timeline</h2>
		<p className="caption">
			{timeline.chainSource === "maintenance" ? "Spansh chain from the maintenance status"
				: timeline.chainSource === "snapshot" ? "Spansh chain from the latest coverage snapshot" : "No Spansh chain reported"}
			{timeline.truncated ? " · Older generations omitted" : ""}
		</p>
		<div className="controls" role="group" aria-label="Timeline zoom">
			{zooms.map(entry => <button key={entry.id} type="button" aria-pressed={zoom === entry.id} onClick={() => {
				setZoom(entry.id);
				save(zoomKey, entry.id);
			}}>{entry.label}</button>)}
		</div>
		<div className="plot-frame timeline-frame" ref={frame} onPointerLeave={() => setActive(undefined)}>
			<svg role="group" aria-label="Coverage timeline" viewBox={`0 0 ${width} ${height}`} style={{ height }}>
				<defs>
					<pattern id="timeline-hatch" width="6" height="6" patternUnits="userSpaceOnUse" patternTransform="rotate(45)">
						<path d="M 0 0 V 6" />
					</pattern>
				</defs>
				{ticks.map(tick => <g key={tick.at} className="timeline-tick">
					<path className="guide" d={`M ${x(tick.at)} ${axisTop - 4} V ${plotBottom}`} />
					{tickLabels.has(String(tick.at)) && <text x={tickLabels.get(String(tick.at))} y={height - 5} textAnchor="middle">{tick.label}</text>}
				</g>)}
				{shown("covered") && timeline.covered && visible(timeline.covered.start, timeline.covered.end) && <g
					className="timeline-covered" data-start={iso(timeline.covered.start)} data-end={iso(timeline.covered.end)}
					aria-label={`Covered ${iso(timeline.covered.start)} to ${iso(timeline.covered.end)}`} {...inspect("covered")}>
					<rect x={clamp(timeline.covered.start)} y={axisTop - 4}
						width={Math.max(2, clamp(timeline.covered.end) - clamp(timeline.covered.start))} height={plotBottom - axisTop + 4} />
					<path d={`M ${clamp(timeline.covered.start)} ${axisTop - 6} H ${clamp(timeline.covered.end)}`} />
					<text x={clamp(timeline.covered.end)} y={axisTop - 9} textAnchor="end">Covered</text>
				</g>}
				{rows.map(lane => <g key={lane.id} className="timeline-lane" data-lane={lane.id}>
					<path className="guide" d={`M ${gutter} ${laneY(lane.id) + laneHeight / 2} H ${width - right}`} />
					<text className="lane-label" x={gutter - 8} y={laneY(lane.id) + laneHeight / 2} textAnchor="end" dominantBaseline="middle">
						{lane.label}
					</text>
				</g>)}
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
				{timeline.segments.filter(segment => rows.some(row => row.id === segment.lane)
					&& visible(segment.start ?? -Infinity, segment.end)).map(segment => {
					const lane = rows.find(row => row.id === segment.lane)!;
					const top = laneY(segment.lane);
					const start = segment.start === undefined ? gutter : clamp(segment.start);
					const end = clamp(segment.end);
					const track = segment.status === "complete" || segment.status === "observed" ? tracks.complete : tracks.partial;
					return <g key={segment.id} className={`timeline-segment ${lane.tone} status-${segment.status}${active === segment.id ? " active" : ""}`}
						data-lane={segment.lane} data-status={segment.status} data-start={segment.start === undefined ? "" : iso(segment.start)}
						data-end={iso(segment.end)} aria-label={`${segment.label}: ${segment.start === undefined ? "through" : `${iso(segment.start)} to`} ${iso(segment.end)}`}
						{...inspect(segment.id)}>
						<rect className="hit" x={start} y={top} width={Math.max(8, end - start)} height={laneHeight} />
						<rect className="bar" x={start} y={top + track[0]} width={Math.max(3, end - start)} height={track[1]} rx={track[1] / 3} />
						{segment.lane === "full" && <path className="cutoff" d={`M ${end} ${top + 2} V ${top + laneHeight - 2}`} />}
					</g>;
				})}
				{showNext && timeline.next !== undefined && <g
					className={`timeline-next${active === "next" ? " active" : ""}`} data-at={iso(timeline.next)}
					aria-label={`Next expected generation ${iso(timeline.next)}`} {...inspect("next")}>
					<rect className="hit" x={x(timeline.next) - 5} y={axisTop - 4} width="10" height={plotBottom - axisTop + 16} />
					<path d={`M ${x(timeline.next)} ${axisTop - 4} V ${plotBottom + 4}`} />
					{markerLabels.has("next") && <text x={markerLabels.get("next")} y={plotBottom + 13} textAnchor="middle">Next</text>}
				</g>}
			</svg>
			{!timeline.extent && <p className="empty">No coverage reported</p>}
		</div>
		<div className="readout" role="region" aria-label="Timeline details" aria-live="polite" tabIndex={0}>
			{current ? <>
				<p>{itemLabel(current)}</p>
				<ul>{itemDetails(current).map(([label, value]) => <li key={label}>{label} {value}</li>)}</ul>
			</> : <p>Hover or focus a segment, gap or marker for details.</p>}
		</div>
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
						{timeline.segments.map(segment => <tr key={segment.id}>
							<th scope="row">{lanes.find(lane => lane.id === segment.lane)?.label}</th>
							<td>{segment.start === undefined ? "—" : iso(segment.start)}</td><td>{iso(segment.end)}</td>
							<td>{statusLabel(segment.status)}</td><td>{segment.details[0]?.[1]}</td>
						</tr>)}
						{timeline.gaps.map(gap => <tr key={gap.id}>
							<th scope="row">{gap.label}</th><td>{gap.start <= 0 ? "—" : iso(gap.start)}</td><td>{iso(gap.end)}</td>
							<td>{gap.accepted ? "Accepted" : "Unaccepted"}</td><td>{duration(gap.end - Math.max(0, gap.start))}</td>
						</tr>)}
					</tbody>
				</table>
			</div>
		</details>
	</section>;
}
