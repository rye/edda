import { useEffect, useMemo, useRef, useState } from "react";
import { axis, latency, nearest, series, seriesNames, windows } from "./chart-data";
import { number, time, type SeriesField, type TimingPoint } from "./feeds";

const height = 170;
const left = 70, top = 12, bottom = height - 26;
const shortTime = (at: number) => new Date(at * 1000).toISOString().slice(11, 16);
const classFor = (index: number) => `series series-${index}`;

export function TimingChart({ title, points, fields, logarithmic = false }: {
	title: string; points: TimingPoint[]; fields: readonly SeriesField[]; logarithmic?: boolean;
}) {
	const [cursor, setCursor] = useState<number>();
	const frame = useRef<HTMLDivElement>(null);
	const [width, setWidth] = useState(620);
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
	const format = fields[0] === "rows_per_second" ? number : latency;
	const first = times[0] ?? 0, last = times.at(-1) ?? first;
	const x = (at: number) => first === last ? (left + right) / 2 : left + (right - left) * (at - first) / (last - first);
	const y = (value: number) => bottom - (bottom - top) * yAxis.position(value);
	const index = nearest(times, cursor ?? last);
	const at = times[index];
	const readout = index < 0 ? "No samples" : [time(at), ...lines.map(line => {
		const value = line.values[index];
		return `${seriesNames[line.field]} ${value === null ? "unavailable" : format(value)}`;
	})].join(" · ");

	return <figure className="timing-chart" data-chart={title}>
		<figcaption>{title}</figcaption>
		<ul className="legend">{lines.map((line, i) => <li key={line.field} className={classFor(i)}>
			<svg viewBox="0 0 24 8" aria-hidden="true"><path d="M 0 4 H 24" /></svg>
			<span title={!line.segments.length ? `${seriesNames[line.field]} unavailable` : undefined}>
				{seriesNames[line.field]}{!line.segments.length && " · unavailable"}
			</span>
		</li>)}</ul>
		<div className="plot-frame" ref={frame}>
			<svg viewBox={`0 0 ${width} ${height}`} role="img" aria-label={title}
				tabIndex={0} aria-description="Use the arrow keys to inspect time windows."
				onKeyDown={event => {
					if (!times.length) return;
					const offsets: Record<string, number> = { ArrowLeft: index - 1, ArrowRight: index + 1, Home: 0, End: times.length - 1 };
					if (!Object.hasOwn(offsets, event.key)) return;
					event.preventDefault();
					setCursor(times[Math.max(0, Math.min(times.length - 1, offsets[event.key]))]);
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
						: <path key={segment[0].at} d={segment.map(({ at, value }, j) =>
							`${j ? "L" : "M"} ${x(at)} ${y(value)}`).join(" ")} />)}
				</g>)}
				{cursor !== undefined && index >= 0 && <path className="cursor" d={`M ${x(at)} ${top} V ${bottom}`} />}
			</svg>
			{!quantities.length && <p className="empty">No samples</p>}
		</div>
		<p className="readout" aria-live="polite" title={readout}>{readout}</p>
	</figure>;
}
