import { areaY, defineChart, lineY, type ChartScene, type ChartTheme } from "@tanstack/charts";
import { crosshair } from "@tanstack/charts/crosshair";
import { scaleLinear } from "@tanstack/charts/scales/linear";
import { scaleUtc } from "@tanstack/charts/scales/time";
import { renderChartSvg } from "@tanstack/charts/svg";
import { tooltip } from "@tanstack/charts/tooltip";
import { Chart as LibraryChart, type ChartProps } from "@tanstack/react-charts/tooltip";
import { useCallback, useMemo, useState, type CSSProperties } from "react";
import styles from "./chart.module.css";
import { exactTime } from "./time";

/** Colors of the dashboard, for every chart definition. */
export const chartTheme: ChartTheme = {
	foreground: "var(--text)", muted: "var(--muted)", grid: "var(--line)", background: "transparent",
	palette: Array.from({ length: 8 }, (_, index) => `var(--series-${index + 1})`),
};

/** The library writes one inline style, which the content security policy blocks. The style sheet has it instead. */
const renderSvg: typeof renderChartSvg = (scene, options) => renderChartSvg(scene, options).replace(/^(<svg [^>]*?) style="[^"]*"/, "$1");

/** Any TanStack chart, in the dashboard's look. Memoize the definition, and give it `chartTheme`. */
export const Chart = <Row, >(props: ChartProps<Row>) => <div className={styles.plot}><LibraryChart renderSvg={renderSvg} {...props} /></div>;

export interface Series {
	id: string;
	label: string;
	/** Milliseconds since 1970 with a value, in order. Null is unknown, and leaves a gap. */
	points: readonly (readonly [time: number, value: number | null])[];
	/** Its place in the palette, from 1. It must not change when other series are hidden. */
	color: number;
}
interface Point { time: Date; value: number | null; series: string }
interface Tag { id: string; y: number; text: string }

const compact = new Intl.NumberFormat("en", { notation: "compact", maximumFractionDigits: 1 });
const color = (series: Series) => `var(--series-${series.color})`;
const tinted = (series?: Series) => ({ "--series": series ? color(series) : undefined }) as CSSProperties;
const tagHeight = 22;

type Pixels = readonly (readonly [x: number, y: number])[];
const stairs = (points: Pixels) => points.map(([x, y], index) => index ? `H${x}V${y}` : `${x},${y}`).join("");
const stepped = {
	line: (points: Pixels) => points.length ? `M${stairs(points)}` : "",
	/** Back along the bottom, which is flat. */
	area: (top: Pixels, bottom: Pixels) => top.length ? `M${stairs(top)}L${bottom.toReversed().map(point => point.join(",")).join("L")}Z` : "",
};

/** Moves tags down until none covers another, and then back up into the plot. */
export function spread(tags: Tag[], bottom: number) {
	const placed = tags.toSorted((a, b) => a.y - b.y).map(tag => ({ ...tag }));
	placed.forEach((tag, index) => { if (index) tag.y = Math.max(tag.y, placed[index - 1].y + tagHeight); });
	for (let index = placed.length - 1, limit = bottom; index >= 0; index--, limit -= tagHeight) placed[index].y = Math.min(placed[index].y, limit);
	return placed;
}

/** The series of a chart, each with a switch. Changes belong to the caller, so that a page can remember them. */
export const Legend = ({ label, series, hidden, onToggle }: {
	label: string; series: readonly Pick<Series, "id" | "label" | "color">[]; hidden: ReadonlySet<string>; onToggle: (id: string) => void;
}) => <div className={styles.legend} role="group" aria-label={label}>
	{series.map(({ id, label, color }) => <button key={id} type="button" style={{ "--series": `var(--series-${color})` } as CSSProperties}
		aria-pressed={!hidden.has(id)} onClick={() => onToggle(id)}>{label}</button>)}
</div>;

/** The same set with one more or one less. */
export function toggled(set: ReadonlySet<string>, id: string) {
	const next = new Set(set);
	if (!next.delete(id)) next.add(id);
	return next;
}

/**
 * Values over time. Each line ends in a tag with its last value, the legend turns lines off,
 * and a table below holds every value. One chart has one unit.
 */
export function LineChart({ label, series, format = value => compact.format(value), height = 300, area = false, zero = false, steps = false }: {
	label: string; series: readonly Series[]; format?: (value: number) => string; height?: number;
	/** Fills below the line. Only for a single series. */
	area?: boolean;
	/** Each value holds until the next one, as in a history that has only the changes. Add a last point for today. */
	steps?: boolean;
	/** Starts the axis at zero. */
	zero?: boolean;
}) {
	const [hidden, setHidden] = useState<ReadonlySet<string>>(new Set());
	const [tags, setTags] = useState<Tag[]>([]);
	const drawn = useMemo(() => series.filter(({ id }) => !hidden.has(id)), [series, hidden]);
	const widest = Math.max(4, ...series.map(({ points }) => format(points.findLast(([, value]) => value !== null)?.[1] ?? 0).length));
	const definition = useMemo(() => {
		const lines = drawn.map(one => ({ one, rows: one.points.map(([time, value]): Point => ({ time: new Date(time), value, series: one.id })) }));
		return defineChart({
			marks: [
				...area && lines.length === 1 ? lines.map(({ one, rows }) => areaY(rows, { id: "area", x: "time", y: "value", fill: color(one), fillOpacity: .14, ...steps && { curve: stepped } })) : [],
				...lines.map(({ one, rows }) => lineY(rows, { id: one.id, x: "time", y: "value", z: "series", stroke: color(one), strokeWidth: 2, ...steps && { curve: stepped } })),
				crosshair({ x: true, y: false }),
			],
			scales: {
				x: { scale: scaleUtc },
				y: { scale: scaleLinear, nice: true, grid: true, ...zero && { zero: true }, axis: { ticks: { format: (value: unknown) => format(Number(value)) } } },
			},
			margin: { right: widest * 7.5 + 22 },
			theme: chartTheme, focus: "group-x", maxFocusDistance: Number.POSITIVE_INFINITY, tooltip,
		});
	}, [drawn, area, zero, steps, widest, format]);
	const placeTags = useCallback(({ scene }: { scene: ChartScene<Point> }) => {
		const last = new Map(scene.points.filter(({ datum, markId }) => datum?.value != null && markId !== "area").map(point => [point.datum.series, point]));
		const next = spread([...last].map(([id, { y, datum }]) => ({ id, y, text: format(datum.value!) })), scene.chart.y + scene.chart.height);
		setTags(before => JSON.stringify(before) === JSON.stringify(next) ? before : next);
	}, [format]);
	const byId = useMemo(() => new Map(series.map(one => [one.id, one])), [series]);
	return <div className={styles.chart}>
		{series.length > 1 && <Legend label={`Lines of ${label}`} series={series} hidden={hidden} onToggle={id => setHidden(before => toggled(before, id))} />}
		<div className={styles.plot}>
			<LibraryChart definition={definition as never} renderSvg={renderSvg as never} ariaLabel={label} height={height} onRender={placeTags as never}
				renderTooltipBody={({ points }) => {
					const rows = [...new Map((points as readonly { datum: Point }[]).map(({ datum }) => [datum.series, datum])).values()];
					return <div className={styles.tip}><strong>{rows[0] && exactTime(rows[0].time.getTime())}</strong>
						{rows.map(row => <span key={row.series} style={tinted(byId.get(row.series))}><i />{byId.get(row.series)?.label}
							<b>{row.value === null ? "Unknown" : format(row.value)}</b></span>)}</div>;
				}} />
			{tags.map(({ id, y, text }) => <span key={id} className={styles.tag} style={{ top: y, ...tinted(byId.get(id)) }} aria-hidden="true">{text}</span>)}
		</div>
		<Values label={label} series={series} format={format} />
	</div>;
}

/** The same values as text. */
function Values({ label, series, format }: { label: string; series: readonly Series[]; format: (value: number) => string }) {
	const [open, setOpen] = useState(false);
	const times = open ? [...new Set(series.flatMap(({ points }) => points.map(([time]) => time)))].sort((a, b) => b - a) : [];
	const values = open ? series.map(({ points }) => new Map(points)) : [];
	return <details onToggle={event => setOpen(event.currentTarget.open)}>
		<summary>Show as a table</summary>
		{open && <div className={styles.values}><table aria-label={label}>
			<thead><tr><th scope="col">Time</th>{series.map(({ id, label }) => <th key={id} scope="col">{label}</th>)}</tr></thead>
			<tbody>{times.map(time => <tr key={time}><th scope="row">{exactTime(time)}</th>{values.map((value, index) => {
				const at = value.get(time);
				return <td key={series[index].id}>{at == null ? "Unknown" : format(at)}</td>;
			})}</tr>)}</tbody>
		</table></div>}
	</details>;
}
