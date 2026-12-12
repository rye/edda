import { useEffect, useMemo, useRef, useState } from "react";
import { axis, bucketResolution, latency, nearest, series, seriesNames, windows } from "./chart-data";
import { number, time, type SeriesField, type TimingPoint } from "./feeds";

const height = 170;
const left = 70, top = 12, bottom = height - 26;
const shortTime = (at: number) => new Date(at * 1000).toISOString().slice(11, 16);
const classFor = (index: number) => `series series-${index}`;

export function TimingLegend({ fields }: { fields: readonly SeriesField[] }) {
	return <ul className="legend" aria-label="Latency series">{fields.map((field, i) => <li key={field} className={classFor(i)}>
		<svg viewBox="0 0 24 8" aria-hidden="true"><path d="M 0 4 H 24" /></svg>
		<span>{seriesNames[field]}</span>
	</li>)}</ul>;
}

export function TimingChart({ title, points, fields, logarithmic = false }: {
	title: string; points: TimingPoint[]; fields: readonly SeriesField[]; logarithmic?: boolean;
}) {
	const [cursor, setCursor] = useState<number>();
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
	const times = useMemo(() => windows(points), [points]);
	const lines = useMemo(() => fields.map(field => series(points, times, field)), [fields, points, times]);
	const quantities = lines.flatMap(line => line.segments.flatMap(segment => segment.map(point => point.value)));
	const yAxis = axis(quantities, logarithmic);
	const isLatency = fields[0] !== "rows_per_second";
	const format = isLatency ? latency : number;
	const first = times[0] ?? 0, last = times.at(-1) ?? first;
	const x = (at: number) => first === last ? (left + right) / 2 : left + (right - left) * (at - first) / (last - first);
	const y = (value: number) => bottom - (bottom - top) * yAxis.position(value);
	const index = nearest(times, cursor ?? last);
	const at = times[index];
	const describe = (selected: number) => selected < 0 ? "No samples" : [time(times[selected]), ...lines.map(line => {
		const value = line.values[selected];
		return `${seriesNames[line.field]} ${value === null ? "unavailable" : format(value)}`;
	}), ...(isLatency ? [bucketResolution] : [])].join(" · ");
	const readout = describe(index);

	return <figure className="timing-chart" data-chart={title} data-metric={isLatency ? "latency" : "throughput"}>
		<figcaption>{title}</figcaption>
		<div className="plot-frame" ref={frame}>
			<svg role="img" aria-label={`${title} ${isLatency ? "latency" : "throughput"}`}
				tabIndex={0} aria-description="Use the arrow keys to inspect time windows."
				onKeyDown={event => {
					if (!times.length) return;
					const offsets: Record<string, number> = { ArrowLeft: index - 1, ArrowRight: index + 1, Home: 0, End: times.length - 1 };
					if (!Object.hasOwn(offsets, event.key)) return;
					event.preventDefault();
					const selected = Math.max(0, Math.min(times.length - 1, offsets[event.key]));
					setCursor(times[selected]);
					setAnnouncement(describe(selected));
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
				{(first === last ? [first] : [first, last]).filter(Boolean).map(tick =>
					<text key={tick} x={x(tick)} y={height - 8} textAnchor={first === last ? "middle" : tick === first ? "start" : "end"}>
						{shortTime(tick)} UTC
					</text>)}
				{lines.map((line, i) => <g key={line.field} className={classFor(i)}>
					{line.segments.map(segment => segment.length === 1
						? <circle key={segment[0].at} cx={x(segment[0].at)} cy={y(segment[0].value)} r="3" />
						: <path key={segment[0].at} d={segment.map(({ at, value }, j) => {
							if (!j) return `M ${x(at)} ${y(value)}`;
							return isLatency && line.field !== "max_micros" ? `H ${x(at)} V ${y(value)}` : `L ${x(at)} ${y(value)}`;
						}).join(" ")} />)}
				</g>)}
				{cursor !== undefined && index >= 0 && <path className="cursor" d={`M ${x(at)} ${top} V ${bottom}`} />}
			</svg>
			{!quantities.length && <p className="empty">No samples</p>}
		</div>
		<p className="readout" title={readout}>{readout}</p>
		<span className="chart-announcement" aria-live="polite">{announcement}</span>
	</figure>;
}
