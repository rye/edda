import { areaY, defineChart, lineY, type ChartScene, type ChartTheme } from "@tanstack/charts";
import { crosshair } from "@tanstack/charts/crosshair";
import { scaleLinear } from "@tanstack/charts/scales/linear";
import { scaleUtc } from "@tanstack/charts/scales/time";
import { renderChartSvg } from "@tanstack/charts/svg";
import { tooltip } from "@tanstack/charts/tooltip";
import { Chart as LibraryChart, type ChartProps } from "@tanstack/react-charts/tooltip";
import { useCallback, useMemo, useState, useSyncExternalStore, type CSSProperties } from "react";
import styles from "./chart.module.css";
import { classes } from "./classes";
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
	/** Its place in the palette, from 1. It must not change when other series are hidden. After the eighth, the colors repeat with dashes. */
	color: number;
}
interface Point { time: Date; value: number | null; series: string }
interface Tag { id: string; y: number; text: string }
interface Box { x: number; y: number; width: number; height: number }

const compact = new Intl.NumberFormat("en", { notation: "compact", maximumFractionDigits: 1 });
const colors = 8;
const color = (series: Pick<Series, "color">) => `var(--series-${(series.color - 1) % colors + 1})`;
const tinted = (series?: Pick<Series, "color">) => ({ "--series": series ? color(series) : undefined }) as CSSProperties;
/** What shows the color of a series elsewhere, such as in a table that is the legend. */
export const seriesStyle = tinted;
const tagHeight = 22;

const phone = "(width < 48rem)";
const usePhone = () => useSyncExternalStore(changed => {
	const query = window.matchMedia(phone);
	query.addEventListener("change", changed);
	return () => query.removeEventListener("change", changed);
}, () => window.matchMedia(phone).matches);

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

/**
 * Values over time. Each line ends in a tag with its last value, the legend turns lines off,
 * and a table below holds every value. One chart has one unit.
 */
export function LineChart({
	label, series, format = value => compact.format(value), height = 300, area = false, zero = false, steps = false,
	named = false, from, until, since, sinceLabel, hidden: chosen, emphasis,
}: {
	label: string; series: readonly Series[]; format?: (value: number) => string; height?: number;
	/** Fills below the line. Only for a single series. */
	area?: boolean;
	/** Each value holds until the next one, as in a history that has only the changes. Add a last point for today. */
	steps?: boolean;
	/** Starts the axis at zero. */
	zero?: boolean;
	/** The tags name their lines too, where there is room. */
	named?: boolean;
	/** Where the time axis starts and ends, in milliseconds. Without them, it fits the points. */
	from?: number;
	/** Nobody has reported anything after this. The lines go on with dots, up to their last points. */
	until?: number;
	/** Nothing is known before this. With `from`, the empty part says so in the words of `sinceLabel`. */
	since?: number; sinceLabel?: string;
	/** The series that are off, if a legend elsewhere decides that. The chart then has none. */
	hidden?: ReadonlySet<string>;
	/** The series to bring out. */
	emphasis?: string;
}) {
	const [own, setHidden] = useState<ReadonlySet<string>>(new Set());
	const [tags, setTags] = useState<Tag[]>([]);
	const [box, setBox] = useState<Box>();
	const names = !usePhone() && named;
	const hidden = chosen ?? own;
	const drawn = useMemo(() => series.filter(({ id }) => !hidden.has(id)), [series, hidden]);
	const widest = Math.max(4, ...series.map(({ points }) => format(points.findLast(([, value]) => value !== null)?.[1] ?? 0).length));
	const to = Math.max(...series.map(({ points }) => points.at(-1)?.[0] ?? 0));
	const definition = useMemo(() => {
		const lines = drawn.map(one => ({ one, rows: one.points.map(([time, value]): Point => ({ time: new Date(time), value, series: one.id })) }));
		const look = (one: Series) => ({
			x: "time", y: "value", z: "series", stroke: color(one), strokeWidth: emphasis === one.id ? 3 : 2, strokeOpacity: emphasis === undefined || emphasis === one.id ? 1 : .22,
			...steps && { curve: stepped },
		} as const);
		return defineChart({
			marks: [
				...area && lines.length === 1 ? lines.map(({ one, rows }) => areaY(rows, { id: "area", x: "time", y: "value", fill: color(one), fillOpacity: .14, ...steps && { curve: stepped } })) : [],
				...lines.map(({ one, rows }) => lineY(until === undefined ? rows : rows.filter(({ time }) => time.getTime() <= until),
					{ ...look(one), id: one.id, ...one.color > colors && { strokeDasharray: "9 4" } })),
				...until === undefined ? [] : lines.map(({ one, rows }) => lineY(rows.filter(({ time }) => time.getTime() >= until), { ...look(one), id: `${one.id} since`, strokeDasharray: "1.5 5" })),
				crosshair({ x: true, y: false }),
			],
			scales: {
				x: from === undefined ? { scale: scaleUtc } : { scale: scaleUtc().domain([new Date(from), new Date(to)]) },
				y: { scale: scaleLinear, nice: true, grid: true, ...zero && { zero: true }, axis: { ticks: { format: (value: unknown) => format(Number(value)).replace(/\.0+(?=\D|$)/, "") } } },
			},
			margin: { right: widest * 7.5 + (names ? 172 : 22) },
			theme: chartTheme, focus: "group-x", maxFocusDistance: Number.POSITIVE_INFINITY, tooltip,
		});
	}, [drawn, area, zero, steps, widest, format, from, until, to, names, emphasis]);
	const byId = useMemo(() => new Map(series.map(one => [one.id, one])), [series]);
	const placeTags = useCallback(({ scene }: { scene: ChartScene<Point> }) => {
		const last = new Map(scene.points.filter(({ datum, markId }) => datum?.value != null && markId !== "area").map(point => [point.datum.series, point]));
		// A line that ends before the others has no last value to name.
		const next = spread([...last].filter(([id]) => byId.get(id)?.points.at(-1)?.[1] != null).map(([id, { y, datum }]) => ({ id, y, text: format(datum.value!) })), scene.chart.y + scene.chart.height);
		setTags(before => JSON.stringify(before) === JSON.stringify(next) ? before : next);
		const { x, y, width, height } = scene.chart;
		setBox(before => before && before.x === x && before.width === width && before.height === height ? before : { x, y, width, height });
	}, [format, byId]);
	const blank = box && from !== undefined && since !== undefined && to > from ? Math.min(1, (since - from) / (to - from)) : 0;
	return <div className={styles.chart}>
		{series.length > 1 && !chosen && <div className={styles.legend} role="group" aria-label={`Lines of ${label}`}>
			{series.map(one => <button key={one.id} type="button" style={tinted(one)} aria-pressed={!hidden.has(one.id)} onClick={() => setHidden(before => {
				const next = new Set(before);
				if (!next.delete(one.id)) next.add(one.id);
				return next;
			})}>{one.label}</button>)}
		</div>}
		<div className={styles.plot}>
			<LibraryChart definition={definition as never} renderSvg={renderSvg as never} ariaLabel={label} height={height} onRender={placeTags as never}
				renderTooltipBody={({ points }) => {
					const rows = [...new Map((points as readonly { datum: Point }[]).map(({ datum }) => [datum.series, datum])).values()];
					return <div className={styles.tip}><strong>{rows[0] && exactTime(rows[0].time.getTime())}</strong>
						{rows.sort((a, b) => (b.value ?? -1) - (a.value ?? -1)).map(row => <span key={row.series} style={tinted(byId.get(row.series))}><i />{byId.get(row.series)?.label}
							<b>{row.value === null ? "Unknown" : format(row.value)}</b></span>)}</div>;
				}} />
			{box && blank > .02 && <span className={styles.blank} style={{ left: box.x, top: box.y, width: blank * box.width, height: box.height }}>{blank > .18 && <span>{sinceLabel}</span>}</span>}
			{tags.map(({ id, y, text }) => <span key={id} className={classes(styles.tag, emphasis !== undefined && emphasis !== id && styles.dim)} aria-hidden="true"
				style={{ top: y, ...names && box ? { left: box.x + box.width + 8 } : { right: 0 }, ...tinted(byId.get(id)) }}>{names && <span>{byId.get(id)?.label}</span>}{text}</span>)}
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
