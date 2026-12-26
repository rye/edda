import { areaY, defineChart, dot, lineY, type ChartScene, type ChartTheme } from "@tanstack/charts";
import { crosshair } from "@tanstack/charts/crosshair";
import { scaleLinear } from "@tanstack/charts/scales/linear";
import { scaleUtc } from "@tanstack/charts/scales/time";
import { renderChartSvg } from "@tanstack/charts/svg";
import { tooltip } from "@tanstack/charts/tooltip";
import { Chart as LibraryChart, type ChartProps } from "@tanstack/react-charts/tooltip";
import { useCallback, useMemo, useState, type CSSProperties } from "react";
import styles from "./chart.module.css";
import { isUnknown } from "./classes";
import { Empty } from "./states";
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
	/** Milliseconds since 1970 with a value, in order. Null is unknown, and leaves a gap. A time without a point has no sample. */
	points: readonly (readonly [time: number, value: number | null])[];
	/** Its place in the palette, from 1. It must not change when other series are hidden. After 8 the colors repeat with dashed lines. */
	color: number;
}
interface Point { key: string; time: Date; value: number | null; series: string }
interface Tag { id: string; y: number; text: string }

const compact = new Intl.NumberFormat("en", { notation: "compact", maximumFractionDigits: 1 });
const color = (series: Series) => `var(--series-${(series.color - 1) % 8 + 1})`;
/** The second cue for series that share a color. */
const dashes = [undefined, "7 4", "2 4"];
const dash = (series: Series) => dashes[Math.floor((series.color - 1) / 8) % dashes.length];
const swatch = (series: Series) => {
	const pattern = dash(series)?.split(" ").map(Number);
	return pattern ? `repeating-linear-gradient(90deg, ${color(series)} 0 ${pattern[0] / 2}px, transparent 0 ${(pattern[0] + pattern[1]) / 2}px)` : color(series);
};
const tinted = (series?: Series) => (series ? { "--series": color(series), "--swatch": swatch(series) } : {}) as CSSProperties;
const known = (value: number | null | undefined) => isUnknown(value) ? null : value!;

/** The value at a time: null if it is unknown, and undefined without a sample. With `steps`, a value holds until the next one. */
export function valueAt({ points }: Series, time: number, steps = false) {
	const point = steps ? points.findLast(([at]) => at <= time) : points.find(([at]) => at === time);
	return point && known(point[1]);
}
const reading = (value: number | null | undefined, format: (value: number) => string) => value === undefined ? "No sample" : value === null ? "Unknown" : format(value);
const tagHeight = 22;

type Pixels = readonly (readonly [x: number, y: number])[];
const stairs = (points: Pixels) => points.map(([x, y], index) => index ? `H${x}V${y}` : `${x},${y}`).join("");
const stepped = {
	line: (points: Pixels) => points.length ? `M${stairs(points)}` : "",
	/** Back along the bottom, which is flat. */
	area: (top: Pixels, bottom: Pixels) => top.length ? `M${stairs(top)}L${bottom.toReversed().map(point => point.join(",")).join("L")}Z` : "",
};

/** Moves tags down until none covers another, and then back up into the plot. Shows none if they do not all fit. */
export function spread(tags: Tag[], bottom: number, top = 0) {
	if ((tags.length - 1) * tagHeight > bottom - top) return [];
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
	const filled = drawn.some(({ points }) => points.some(([, value]) => known(value) !== null));
	// A line that ends in an unknown value has no current one to show.
	const ends = useMemo(() => new Map(drawn.flatMap(({ id, points }) => {
		const value = known(points.at(-1)?.[1]);
		return value === null ? [] : [[id, value] as const];
	})), [drawn]);
	const widest = Math.max(4, ...series.map(({ points }) => format(known(points.at(-1)?.[1]) ?? 0).length));
	const definition = useMemo(() => {
		const lines = drawn.map(one => ({ one, rows: one.points.flatMap(([time, value], index): Point[] => {
			const row = { key: `${one.id} ${time}`, time: new Date(time), value: known(value), series: one.id };
			const before = known(one.points[index - 1]?.[1]);
			// A step holds its value until the time from which it is unknown.
			return steps && row.value === null && before !== null ? [{ ...row, key: `${row.key} before`, value: before }, row] : [row];
		}) }));
		return defineChart({
			marks: [
				...area && lines.length === 1 ? lines.map(({ one, rows }) => areaY(rows, { id: "area", key: "key", x: "time", y: "value", fill: color(one), fillOpacity: .14, ...steps && { curve: stepped } })) : [],
				...lines.map(({ one, rows }) => lineY(rows, { id: one.id, key: "key", x: "time", y: "value", z: "series", stroke: color(one), strokeWidth: 2, strokeDasharray: dash(one), ...steps && { curve: stepped } })),
				// A value without neighbors makes no line.
				...lines.map(({ one, rows }) => dot(rows.filter(({ value }, index) => value !== null && (rows[index - 1]?.value ?? null) === null && (rows[index + 1]?.value ?? null) === null),
					{ id: `${one.id} alone`, key: "key", x: "time", y: "value", z: "series", r: 4, fill: color(one), stroke: "none" })),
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
		const last = new Map(scene.points.filter(({ datum, markId }) => datum?.value != null && markId !== "area" && ends.has(datum.series)).map(point => [point.datum.series, point]));
		const next = spread([...last].map(([id, { y, datum }]) => ({ id, y, text: format(datum.value!) })), scene.chart.y + scene.chart.height, scene.chart.y);
		setTags(before => JSON.stringify(before) === JSON.stringify(next) ? before : next);
	}, [format, ends]);
	const byId = useMemo(() => new Map(series.map(one => [one.id, one])), [series]);
	return <div className={styles.chart}>
		{series.length > 1 && <Legend label={`Lines of ${label}`} series={series} hidden={hidden} onToggle={id => setHidden(before => toggled(before, id))} />}
		{filled ? <div className={styles.plot}>
			<LibraryChart definition={definition as never} renderSvg={renderSvg as never} ariaLabel={label} height={height} onRender={placeTags as never}
				renderTooltipBody={({ points }) => {
					const time = (points as readonly { datum: Point }[])[0]?.datum.time.getTime();
					if (time === undefined) return null;
					return <div className={styles.tip}><strong>{exactTime(time)}</strong>
						{drawn.map(one => [one, valueAt(one, time, steps)] as const).filter(([, value]) => value !== undefined).map(([one, value]) =>
							<span key={one.id} style={tinted(one)}><i />{one.label}<b>{reading(value, format)}</b></span>)}</div>;
				}} />
			{tags.map(({ id, y, text }) => <span key={id} className={styles.tag} style={{ top: y, ...tinted(byId.get(id)) }} aria-hidden="true">{text}</span>)}
		</div> : <div className={styles.nothing} style={{ minHeight: height }}>{series.length > 0 && !drawn.length
			? <Empty title="Every line is hidden" icon="activity">Choose one above to see it.</Empty> : <Empty title="No values yet" icon="activity" />}</div>}
		{series.some(({ points }) => points.length > 0) && <Values label={label} series={series} format={format} steps={steps} />}
	</div>;
}

/** The same values as text. */
function Values({ label, series, format, steps }: { label: string; series: readonly Series[]; format: (value: number) => string; steps: boolean }) {
	const [open, setOpen] = useState(false);
	const times = open ? [...new Set(series.flatMap(({ points }) => points.map(([time]) => time)))].sort((a, b) => b - a) : [];
	return <details onToggle={event => setOpen(event.currentTarget.open)}>
		<summary>Show as a table</summary>
		{open && <div className={styles.values}><table aria-label={label}>
			<thead><tr><th scope="col">Time</th>{series.map(({ id, label }) => <th key={id} scope="col">{label}</th>)}</tr></thead>
			<tbody>{times.map(time => <tr key={time}><th scope="row">{exactTime(time)}</th>{series.map(one => <td key={one.id}>{reading(valueAt(one, time, steps), format)}</td>)}</tr>)}</tbody>
		</table></div>}
	</details>;
}
