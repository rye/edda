import { useEffect, useId, useMemo, useState } from "react";
import {
	ageLabels, cellAt, colorScale, colorStorageKey, defaultColors, fullView, indexGrid, rampStops, readColors,
	type AgeFilter, type ColorSettings, type Scale,
} from "./density-map";
import { number, type CoverageData, type CoverageFeed, type DensityGrid, type Landmark, type Snapshot } from "./feeds";
import { FeedStatus, Metrics } from "./shared";
import { useDensityView, type ViewControl } from "./use-density-view";

const noLandmarks: Landmark[] = [];
type ColorProps = { colors: ColorSettings; setColors: (settings: ColorSettings) => void };

function Density({ data, colors, setColors }: { data?: CoverageData } & ColorProps) {
	const [layout, setLayout] = useState<"detail" | "galaxy">("detail");
	const [populated, setPopulated] = useState(false);
	const [edge, setEdge] = useState(0);
	const [direction, setDirection] = useState<AgeFilter["direction"]>("older");
	const filter = useMemo(() => ({ edge, direction }), [edge, direction]);
	const ageAvailable = Number(data?.schema) === 2;
	const grid = data?.[`${layout}_grid`] ? layout : data?.detail_grid ? "detail" : "galaxy";
	const map = data?.[`${grid}_grid`];
	return <figure className="density">
		<figcaption>System density <span>X/Z plane</span></figcaption>
		<div className="controls">
			<label>Grid <select value={grid} onChange={event => setLayout(event.target.value === "detail" ? "detail" : "galaxy")}>
				<option value="detail" disabled={!data?.detail_grid}>Detail grid</option>
				<option value="galaxy" disabled={!data?.galaxy_grid}>Galaxy-wide grid</option>
			</select></label>
			<label>Systems <select value={populated ? "populated" : "all"} onChange={event => setPopulated(event.target.value === "populated")}>
				<option value="all">All systems</option><option value="populated">Populated</option>
			</select></label>
		</div>
		{data && <>
			<div className="controls">
				<label>Last observed <select value={edge} disabled={!ageAvailable} onChange={event => setEdge(Number(event.target.value))}>
					<option value={0}>Any</option><option value={2}>7 days</option><option value={3}>30 days</option>
					<option value={4}>90 days</option><option value={5}>1 year</option><option value={6}>3 years</option>
				</select></label>
				<label>Age direction <select value={direction} disabled={!ageAvailable || edge === 0}
					onChange={event => setDirection(event.target.value === "newer" ? "newer" : "older")}>
					<option value="older">Older than</option><option value="newer">Newer than</option>
				</select></label>
			</div>
			{!ageAvailable && <p className="caption">Age data unavailable</p>}
		</>}
		{map ? <DensityMaps key={grid} map={map} landmarks={data?.landmarks ?? noLandmarks}
			filter={ageAvailable ? filter : undefined} populated={populated} colors={colors} setColors={setColors} /> :
			<div className="map-frame"><p className="empty">No density grid</p></div>}
	</figure>;
}

type MapProps = { map: DensityGrid; landmarks: Landmark[]; populated: boolean } & ColorProps;

function DensityMaps({ filter, ...props }: MapProps & { filter?: AgeFilter }) {
	const { map, colors, setColors, populated } = props;
	const [view, onViewChange] = useState(() => fullView(map));
	const control = { view, onViewChange };
	const mainView = useDensityView(map, control);
	const main = useMemo(() => indexGrid(map, populated), [map, populated]);
	const filtered = useMemo(() => filter ? indexGrid(map, false, filter) : undefined, [map, filter]);
	const scale = useMemo(() => colorScale(colors, Math.max(main.peak, filtered?.peak ?? 0)), [colors, main, filtered]);
	return <>
		<DensityOptions colors={colors} setColors={setColors} reset={mainView.reset} scale={scale} />
		<div className={filter ? "density-pair" : undefined}>
			<div className="density-primary">
				{filter && <h3>{populated ? "Populated systems" : "All systems"}</h3>}
				<DensityMap map={map} landmarks={props.landmarks} populated={populated} interaction={mainView}
					showAges={Boolean(filter)} rows={main.rows} scale={scale} />
			</div>
			{filtered && <div className="density-filtered">
				<h3>Filtered systems</h3>
				<FilteredDensityMap map={map} landmarks={props.landmarks} control={control}
					referenceSize={mainView.g.size} rows={filtered.rows} scale={scale} />
			</div>}
		</div>
	</>;
}

type DensityScale = ReturnType<typeof colorScale>;

type PlotProps = {
	map: DensityGrid; landmarks: Landmark[]; rows: ReturnType<typeof indexGrid>["rows"]; scale: DensityScale;
};

function FilteredDensityMap({ control, referenceSize, ...props }: PlotProps & { control: ViewControl; referenceSize: number }) {
	const interaction = useDensityView(props.map, control, referenceSize);
	return <DensityMap {...props} populated={false} filtered interaction={interaction} />;
}

function DensityMap({ map, landmarks, populated, interaction, filtered, showAges, rows, scale }:
	PlotProps & { populated: boolean; interaction: ReturnType<typeof useDensityView>; filtered?: boolean; showAges?: boolean }) {
	const { canvas, g, ratio, hover, focused, box, handlers } = interaction;
	const { size } = g;
	const help = useId();
	const marks = useMemo(() => landmarks.flatMap(mark => {
		const x = (Number(mark.x) - Number(map.origin_x)) / Number(map.cell_ly);
		const z = (Number(mark.z) - Number(map.origin_z)) / Number(map.cell_ly);
		return x >= 0 && x < Number(map.width) && z >= 0 && z < Number(map.height) ?
			[{ name: mark.name, x: Number(mark.x), z: Number(mark.z) }] : [];
	}), [landmarks, map]);
	const hit = hover ? cellAt(map, g, rows, hover, true, Boolean(filtered)) :
		focused ? cellAt(map, g, rows, { x: size / 2, y: size / 2 }, false, Boolean(filtered)) : undefined;
	const visible = useMemo(() => {
		const bounds = g.range({ x: 0, y: 0 }, { x: size, y: size });
		const cells = [];
		const ages = ageLabels.map(() => 0n);
		let total = 0n;
		let peak = 0n;
		for (let y = bounds.top; y < bounds.bottom; y++) {
			const row = rows.get(y);
			if (!row) continue;
			for (let x = bounds.left; x < bounds.right; x++) {
				const entry = row.get(x);
				if (!entry) continue;
				if (showAges) entry.cell[4]?.forEach((count, i) => { ages[i] += BigInt(count); });
				if (entry.count <= 0n) continue;
				const { count } = entry;
				total += count;
				if (count > peak) peak = count;
				cells.push({ x, y, count: Number(count) });
			}
		}
		return { cells, total, peak, ages };
	}, [g, size, rows, showAges]);

	useEffect(() => {
		const element = canvas.current!;
		const pixels = Math.round(size * ratio);
		if (element.width !== pixels || element.height !== pixels) element.width = element.height = pixels;
		const ctx = element.getContext("2d");
		if (!ctx) return;
		ctx.setTransform(pixels / size, 0, 0, pixels / size, 0, 0);
		ctx.clearRect(0, 0, size, size);
		const tokens = window.getComputedStyle(element);
		for (const { x, y, count } of visible.cells) {
			ctx.fillStyle = scale.color(count);
			const left = Math.round((g.left + x * g.step) * ratio) / ratio;
			const top = Math.round((g.top + y * g.step) * ratio) / ratio;
			const right = Math.round((g.left + (x + 1) * g.step) * ratio) / ratio;
			const bottom = Math.round((g.top + (y + 1) * g.step) * ratio) / ratio;
			ctx.fillRect(left, top, right - left, bottom - top);
		}
		ctx.lineWidth = 1;
		ctx.strokeStyle = tokens.getPropertyValue("--line").trim();
		ctx.strokeRect(g.left, g.top, g.width * g.step, g.height * g.step);
		ctx.font = "12px system-ui";
		ctx.lineWidth = 3;
		ctx.fillStyle = tokens.color;
		ctx.strokeStyle = tokens.getPropertyValue("--background").trim();
		for (const mark of marks) {
			const { x, y } = g.toPixel(mark);
			if (x < 0 || y < 0 || x > size || y > size) continue;
			const labelX = Math.max(2, Math.min(x + 6, size - ctx.measureText(mark.name).width - 4));
			const labelY = y < 18 ? y + 15 : y - 5;
			ctx.fillRect(x - 2, y - 2, 4, 4);
			ctx.strokeText(mark.name, labelX, labelY);
			ctx.fillText(mark.name, labelX, labelY);
		}
	}, [canvas, size, visible, g, marks, scale, ratio]);

	return <>
		<div className="map-frame">
			<canvas ref={canvas} tabIndex={0} role="application" aria-roledescription="map" aria-describedby={help}
				aria-label={`${filtered ? "Filtered" : populated ? "Populated" : "All"} systems per cell. X increases to the right and Z increases upward.`}
				{...handlers} />
			{box && <div className="density-selection" aria-hidden="true" style={{
				left: Math.min(box.start.x, box.end.x), top: Math.min(box.start.y, box.end.y),
				width: Math.abs(box.start.x - box.end.x), height: Math.abs(box.start.y - box.end.y),
			}} />}
		</div>
		<p id={help} className="readout">Scroll or pinch to zoom. Drag to pan. Shift-drag to zoom to a box. Keys +, −, arrows and 0. Escape cancels box selection.</p>
		<div aria-live="polite" aria-atomic="true">
			<p className="readout density-cell">{hit
				? `X ${number(hit.minX)} to ${number(hit.maxX)} ly · Z ${number(hit.minZ)} to ${number(hit.maxZ)} ly · ${number(hit.systems.toString())} systems${filtered ? "" : ` · ${number(hit.populated)} populated`}`
				: "Point to a cell or focus the map for counts."}</p>
			<p className="readout density-stats">{g.view.zoom.toFixed(2)}× · {visible.total.toLocaleString()} {populated ? "populated systems" : "systems"} in view · peak {visible.peak.toLocaleString()} per {number(map.cell_ly)} ly cell</p>
		</div>
		{showAges && <AgeDistribution counts={visible.ages} />}
		{!filtered && marks.length > 0 && <p className="caption" title={marks.map(mark => mark.name).join(", ")}>
			Landmarks · {marks.map(mark => mark.name).join(", ")}
		</p>}
	</>;
}

function DensityOptions({ colors, setColors, reset, scale }: ColorProps & { reset: () => void; scale: DensityScale }) {
	return <>
		<div className="controls">
			<label>Scale <select value={colors.scale} onChange={event => setColors({ ...colors, scale: event.target.value as Scale })}>
				<option value="log">Log</option><option value="sqrt">Square root</option><option value="linear">Linear</option>
			</select></label>
			<button type="button" onClick={reset}>Reset view</button>
		</div>
		<form className="controls density-clips" onSubmit={event => {
			event.preventDefault();
			const form = new FormData(event.currentTarget);
			const low = Number(form.get("low"));
			const high = form.get("high") === "" ? null : Number(form.get("high"));
			const input = event.currentTarget.elements.namedItem("high") as HTMLInputElement;
			input.setCustomValidity(high !== null && high <= low ? "Upper clip must exceed lower clip." : "");
			if (input.reportValidity()) setColors({ ...colors, low, high });
		}}>
			<label>Lower clip <input key={colors.low} name="low" type="number" min={0} max={Number.MAX_SAFE_INTEGER - 1}
				defaultValue={colors.low} required onInput={event => clearClipValidity(event.currentTarget.form)} /></label>
			<label>Upper clip <input key={colors.high ?? "auto"} name="high" type="number" min={1} max={Number.MAX_SAFE_INTEGER}
				placeholder="Auto" defaultValue={colors.high ?? ""} onInput={event => clearClipValidity(event.currentTarget.form)} /></label>
			<button type="submit">Apply clips</button>
		</form>
		<div className="density-colorbar">
			<p className="readout">Systems per cell</p>
			<div aria-hidden="true" className="density-ramp" style={{ background: `linear-gradient(to right, ${rampStops.join(", ")})` }} />
			<div className="density-ticks">{scale.ticks.map((tick, index) => <span key={tick}
				style={{ left: `${100 * scale.position(tick)}%`, transform: index === 0 ? undefined :
					index === scale.ticks.length - 1 ? "translateX(-100%)" : "translateX(-50%)" }}>{number(tick)}</span>)}</div>
		</div>
	</>;
}

function AgeDistribution({ counts }: { counts: bigint[] }) {
	const peak = Math.max(1, ...counts.map(Number));
	return <section className="density-ages" aria-label="Age distribution of all systems in view">
		<h3>Age distribution of all systems in view</h3>
		<ul>{counts.map((count, i) => <li key={ageLabels[i]}>
			<span>{ageLabels[i]}</span>
			<span className="age-track" aria-hidden="true">
				<span style={{ width: `${100 * Number(count) / peak}%`, background: rampStops[i === 7 ? 0 : 3] }} />
			</span>
			<span>{number(count.toString())}</span>
		</li>)}</ul>
	</section>;
}

function clearClipValidity(form: HTMLFormElement | null) {
	(form?.elements.namedItem("high") as HTMLInputElement | null)?.setCustomValidity("");
}

function SnapshotCard({ kind, snapshot, colors, setColors }: { kind: "import" | "store"; snapshot?: Snapshot } & ColorProps) {
	const data = [1, 2].includes(Number(snapshot?.data?.schema)) ? snapshot?.data : undefined;
	const gap = snapshot?.resumed_gap_ordinals;
	return <section className="panel" data-snapshot={kind}>
		<h2>{kind === "store" ? "Store snapshot" : "Import snapshot"}</h2>
		<p className="caption" title={snapshot?.source}>{snapshot ? [
			snapshot.source, snapshot.complete ? "Complete" : "Incomplete", snapshot.observed_at,
		].filter(Boolean).join(" · ") : "No snapshot"}</p>
		<Metrics values={[
			["Systems", number(data?.systems)], ["Populated", number(data?.populated)],
			["Population unknown", number(data?.population_unknown)], ["People", number(data?.people)],
			["Ordinal", number(snapshot?.ordinal)],
		]} />
		<p className="caption">{snapshot && !data ? "Unsupported snapshot schema" :
			[gap != null && BigInt(gap) > 0n ? `${number(gap)} earlier ordinals omitted` : "",
				data?.truncated ? "Truncated snapshot" : ""].filter(Boolean).join(" · ") || " "}</p>
		<Density data={data} colors={colors} setColors={setColors} />
	</section>;
}

export function GalaxyView({ data, status }: { data?: CoverageFeed; status?: string }) {
	const [colors, setColors] = useState(() => {
		try { return readColors(window.localStorage); }
		catch { return defaultColors; }
	});
	useEffect(() => {
		try { window.localStorage.setItem(colorStorageKey, JSON.stringify(colors)); }
		catch { /* Storage can be unavailable. */ }
	}, [colors]);
	return <section aria-labelledby="galaxy-heading">
		<h1 id="galaxy-heading">Galaxy coverage</h1>
		<FeedStatus data={data} status={status} />
		<div className="snapshots">
			<SnapshotCard kind="store" snapshot={data?.snapshots?.store} colors={colors} setColors={setColors} />
			<SnapshotCard kind="import" snapshot={data?.snapshots?.import} colors={colors} setColors={setColors} />
		</div>
	</section>;
}
