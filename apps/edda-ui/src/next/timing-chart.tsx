import { useEffect, useMemo, useRef, useState } from "react";
import { axis, latency, nearest, series } from "./chart-data";
import { number, time, type SeriesField, type TimingPoint } from "./feeds";

const height = 170;
const left = 70, top = 12, bottom = height - 26;
const shortTime = (at: number) => new Date(at * 1000).toISOString().slice(11, 16);

export interface TimingSeries {
	id: string;
	label: string;
	points: TimingPoint[];
	field: SeriesField;
	/** Color classes: `hue-N`, plus `marked` and `source-*` secondary encodings. */
	tone: string;
	family?: string;
}

export function seriesClass(tone: string, field: SeriesField) {
	return `series ${tone} ${field}`;
}

export function TimingChart({ title, series: visible, times, metric, logarithmic = false, hasPhases = true, families }: {
	title: string; series: TimingSeries[]; times: number[]; metric: "latency" | "throughput"; logarithmic?: boolean;
	hasPhases?: boolean;
	families?: string[];
}) {
	const [cursor, setCursor] = useState<number>();
	const props = { times, metric, logarithmic, hasPhases, cursor, setCursor };
	const plots = useMemo(() => (families ?? []).map(family => ({
		family, lines: visible.filter(line => line.family === family),
	})), [families, visible]);
	if (!plots.length) return <TimingPlot {...props} title={title} visible={visible} showTime />;

	const bottomPlot = plots.findLastIndex(plot => plot.lines.length > 0);
	return <section aria-label={title}>
		{plots.map(({ family, lines }, index) => lines.length
			? <TimingPlot key={family} {...props} title={family} label={`${title}: ${family}`} visible={lines} showTime={index === bottomPlot} />
			: <figure key={family} className="timing-chart" data-metric={metric}><figcaption>{family}</figcaption></figure>)}
		{!visible.length && <p className="caption">No series selected</p>}
	</section>;
}

function TimingPlot({ title, label = title, visible, times, metric, logarithmic, hasPhases, cursor, setCursor, showTime }: {
	title: string; label?: string; visible: TimingSeries[]; times: number[]; metric: "latency" | "throughput";
	logarithmic: boolean; hasPhases: boolean; cursor?: number; setCursor: (at?: number) => void; showTime: boolean;
}) {
	const [announcement, setAnnouncement] = useState("");
	const frame = useRef<HTMLDivElement>(null);
	const [width, setWidth] = useState(320);
	useEffect(() => {
		if (!frame.current || typeof ResizeObserver === "undefined") return;
		const observer = new ResizeObserver(([entry]) => setWidth(Math.max(200, Math.round(entry.contentRect.width))));
		observer.observe(frame.current);
		return () => observer.disconnect();
	}, []);
	const right = width - 14;
	const lines = useMemo(() => visible.map(line => ({
		...line, ...series(line.points, times, line.field),
	})), [visible, times]);
	const quantities = lines.flatMap(line => line.segments.flatMap(segment => segment.map(point => point.value)));
	const yAxis = axis(quantities, logarithmic);
	const isLatency = metric === "latency";
	const format = isLatency ? latency : number;
	const first = times[0] ?? 0, last = times.at(-1) ?? first;
	const x = (at: number) => first === last ? (left + right) / 2 : left + (right - left) * (at - first) / (last - first);
	const y = (value: number) => bottom - (bottom - top) * yAxis.position(value);
	const index = nearest(times, cursor ?? last);
	const at = times[index];
	const readings = (selected: number) => selected < 0 ? [] : lines
		.map(({ id, label, values }) => ({ id, label, value: values[selected] }))
		.sort((a, b) => (b.value ?? -1) - (a.value ?? -1));
	const valueLabel = (value: number | null) => value === null ? "unavailable" : format(value);
	const readout = readings(index);

	return <figure className="timing-chart" data-metric={metric}>
		<figcaption>{title}</figcaption>
		<div className="plot-frame" ref={frame}>
			<svg role="img" aria-label={label}
				tabIndex={0} aria-description="Use the arrow keys to inspect time windows."
				onKeyDown={event => {
					if (!times.length) return;
					const offsets: Record<string, number> = { ArrowLeft: index - 1, ArrowRight: index + 1, Home: 0, End: times.length - 1 };
					if (!Object.hasOwn(offsets, event.key)) return;
					event.preventDefault();
					const selected = Math.max(0, Math.min(times.length - 1, offsets[event.key]));
					setCursor(times[selected]);
					setAnnouncement([time(times[selected]), ...readings(selected).map(
						line => `${line.label} ${valueLabel(line.value)}`,
					)].join(" · "));
				}}
				onPointerMove={event => {
					const svg = event.currentTarget;
					const matrix = svg.getScreenCTM();
					if (!matrix || !times.length) return;
					const point = new DOMPoint(event.clientX, event.clientY).matrixTransform(matrix.inverse());
					const relative = (point.x - left) / (right - left);
					setCursor(times[nearest(times, first + relative * (last - first))]);
				}}
				onPointerLeave={() => setCursor(undefined)}>
				{yAxis.ticks.map(tick => <g key={tick}>
					<path className="guide" d={`M ${left} ${y(tick)} H ${right}`} />
					<text x={left - 9} y={y(tick)} textAnchor="end" dominantBaseline="middle">{format(tick)}</text>
				</g>)}
				{showTime && (times.length <= 1 ? times : [first, last]).map(tick =>
					<text key={tick} x={x(tick)} y={height - 8} textAnchor={first === last ? "middle" : tick === first ? "start" : "end"}>
						{shortTime(tick)} UTC
					</text>)}
				{lines.map(line => <g key={line.id} className={seriesClass(line.tone, line.field)}>
					{line.segments.map(segment => segment.length === 1
						? <circle key={segment[0].at} cx={x(segment[0].at)} cy={y(segment[0].value)} r="3" />
						: <path key={segment[0].at} d={segment.map(({ at, value }, j) => {
							if (!j) return `M ${x(at)} ${y(value)}`;
							// Step-before: window_end closes each window, so its value spans the preceding interval.
							return isLatency && line.field !== "max_micros" ? `V ${y(value)} H ${x(at)}` : `L ${x(at)} ${y(value)}`;
						}).join(" ")} />)}
					{line.tone.includes("marked") && line.segments.flatMap(segment => segment.length === 1 ? [] : segment.map(point =>
						<circle key={`m${point.at}`} className="marker" cx={x(point.at)} cy={y(point.value)} r="2.5" />))}
				</g>)}
				{cursor !== undefined && index >= 0 && <path className="cursor" d={`M ${x(at)} ${top} V ${bottom}`} />}
			</svg>
			{!quantities.length && <p className="empty">{lines.length || !hasPhases ? "No samples" : "No series selected"}</p>}
		</div>
		<div className="readout" role="region" aria-label={`${label} values`} tabIndex={0}>
			<p>{index < 0 ? "No samples" : time(at)}</p>
			<ul>{readout.map(line => <li key={line.id}>{line.label} {valueLabel(line.value)}</li>)}</ul>
		</div>
		<span className="chart-announcement" aria-live="polite">{announcement}</span>
	</figure>;
}
