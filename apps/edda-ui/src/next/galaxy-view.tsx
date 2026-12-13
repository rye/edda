import { Link } from "@tanstack/react-router";
import { useEffect, useId, useMemo, useRef, useState, type ReactNode } from "react";
import { maxDensityCells, minDensityCellLy } from "../density-limits";
import {
	ageLabels, cellAt, colorScale, colorStorageKey, defaultColors, fullView, gridExtent, indexGrid, projectGrid, rampStops, readColors,
	type AgeFilter, type ColorSettings, type Point, type Position, type Scale, type View,
} from "./density-map";
import { CoverageTimeline } from "./coverage-timeline";
import { number, type CoverageData, type CoverageFeed, type DensityGrid, type ImportFeed, type Landmark, type Snapshot } from "./feeds";
import { FeedStatus, Metrics } from "./shared";
import { CellSystems, SystemInspector, systemPosition, useSystemRecord, useSystemSelection, type MapCell } from "./system-directory";
import { useDensityView, type ViewControl } from "./use-density-view";
import { useFineDensity, type FineStatus } from "./use-fine-density";

const noLandmarks: Landmark[] = [];
const ageEdges: Record<number, string> = { 2: "7 days", 3: "30 days", 4: "90 days", 5: "1 year", 6: "3 years" };

function describeAgeFilter({ edge, direction }: AgeFilter) {
	if (!ageEdges[edge]) return "Systems of any age";
	return direction === "older" ? `Not observed in the last ${ageEdges[edge]}` : `Observed in the last ${ageEdges[edge]}`;
}

function matchesAgeFilter({ edge, direction }: AgeFilter, bucket: number) {
	if (edge === 0) return true;
	return direction === "older" ? bucket >= edge && bucket < 7 : bucket < edge;
}
type ColorProps = { colors: ColorSettings; setColors: (settings: ColorSettings) => void };

type Marker = Position & { address: string; name: string; revision?: number };
type DirectoryMap = { marker?: Marker; inspectCell?: (cell: MapCell) => void };
type Layout = "detail" | "galaxy";

function contains(map: DensityGrid | null | undefined, point: Position) {
	if (!map) return false;
	const { west, east, south, north } = gridExtent(map);
	return point.x >= west && point.x <= east && point.z >= south && point.z <= north;
}

function Density({ live, data, colors, setColors, marker, inspectCell }: { live: boolean; data?: CoverageData } & ColorProps & DirectoryMap) {
	const [layout, setLayout] = useState<{ value: Layout; address?: string; revision?: number }>();
	const preferred = marker && !contains(data?.detail_grid, marker) && data?.galaxy_grid ? "galaxy" : "detail";
	const requested = layout && layout.address === marker?.address && layout.revision === marker?.revision ? layout.value : preferred;
	const [populated, setPopulated] = useState(false);
	const [edge, setEdge] = useState(0);
	const [direction, setDirection] = useState<AgeFilter["direction"]>("older");
	const filter = useMemo(() => ({ edge, direction }), [edge, direction]);
	const ageAvailable = Number(data?.schema) === 2;
	const grid = data?.[`${requested}_grid`] ? requested : data?.detail_grid ? "detail" : "galaxy";
	const map = data?.[`${grid}_grid`];
	return <figure className="density">
		<figcaption>System density <span>X/Z plane</span></figcaption>
		<div className="controls">
			<label>Grid <select value={grid} onChange={event => setLayout({ value: event.target.value === "detail" ? "detail" : "galaxy", address: marker?.address, revision: marker?.revision })}>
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
					<option value={0}>Any</option>
					{Object.entries(ageEdges).map(([value, label]) => <option key={value} value={value}>{label}</option>)}
				</select></label>
				<label>Age direction <select value={direction} disabled={!ageAvailable || edge === 0}
					onChange={event => setDirection(event.target.value === "newer" ? "newer" : "older")}>
					<option value="older">Older than</option><option value="newer">Newer than</option>
				</select></label>
			</div>
			{!ageAvailable && <p className="caption">Age data unavailable</p>}
		</>}
		{map ? <DensityMaps key={grid} live={live} map={map} landmarks={data?.landmarks ?? noLandmarks} ageReference={data?.age_reference}
			filter={ageAvailable ? filter : undefined} marker={marker}
			inspectCell={inspectCell} populated={populated} colors={colors} setColors={setColors} /> :
			<div className="map-frame"><p className="empty">No density grid</p></div>}
	</figure>;
}

type MapProps = { live: boolean; map: DensityGrid; landmarks: Landmark[]; populated: boolean } & ColorProps & DirectoryMap;

function DensityMaps({ filter, ageReference, ...props }: MapProps & { filter?: AgeFilter; ageReference?: string }) {
	const { map, colors, setColors, populated, marker, inspectCell } = props;
	const focus = marker && `${marker.address}/${marker.x}/${marker.z}/${marker.revision ?? 0}`;
	const [manual, setManual] = useState<{ focus?: string; view: View }>();
	const defaultView = useMemo(() => marker ?
		{ center: { x: marker.x, z: marker.z }, zoom: 8 } : fullView(map), [map, marker]);
	const view = manual && manual.focus === focus ? manual.view : defaultView;
	const control = {
		view,
		onViewChange: (next: View) => setManual({ focus, view: next }),
		minSpanLy: props.live ? maxDensityCells * minDensityCellLy : undefined,
	};
	const activate = inspectCell ? (point: Point) => {
		const cell = inspectedCell(map, mainView.g, point, fine ? { map: activeMap, rows: main.rows } : undefined, coarseMain.rows);
		if (cell) inspectCell({ ...cell, observed: cell.live ? activeReference : ageReference });
	} : undefined;
	const mainView = useDensityView(map, control, undefined, activate, marker);
	const { status: fineStatus, feed: fine } = useFineDensity(mainView.g, map, props.live);
	const activeMap = fine?.grid ?? map;
	const activeReference = fine?.age_reference ?? ageReference;
	const coarseMain = useMemo(() => indexGrid(map, populated), [map, populated]);
	const coarseFiltered = useMemo(() => filter ? indexGrid(map, false, filter) : undefined, [map, filter]);
	const main = useMemo(() => fine?.grid ? indexGrid(fine.grid, populated) : coarseMain, [fine, populated, coarseMain]);
	const filtered = useMemo(() => fine?.grid && filter ? indexGrid(fine.grid, false, filter) : coarseFiltered,
		[fine, filter, coarseFiltered]);
	const source = fineSource(fineStatus, Boolean(fine));
	const scale = useMemo(() => colorScale(colors, Math.max(main.peak, filtered?.peak ?? 0)), [colors, main, filtered]);
	const coarseScale = useMemo(() => colorScale(colors, Math.max(coarseMain.peak, coarseFiltered?.peak ?? 0)),
		[colors, coarseMain, coarseFiltered]);
	return <>
		<DensityOptions colors={colors} setColors={setColors} reset={mainView.reset} scale={scale} />
		<div className={filter ? "density-pair" : undefined}>
			<div className="density-primary">
				{filter && <h3>{populated ? "Populated systems" : "All systems"}</h3>}
				<DensityMap baseMap={map} map={activeMap} landmarks={props.landmarks} populated={populated} interaction={mainView}
					marker={marker} interactive={Boolean(inspectCell)} ages={filter && { filter, reference: activeReference }}
					rows={main.rows} scale={scale} coarseRows={fine ? coarseMain.rows : undefined} coarseScale={coarseScale} source={source} />
			</div>
			{filter && filtered && <div className="density-filtered">
				<h3>{describeAgeFilter(filter)}</h3>
				<FilteredDensityMap baseMap={map} map={activeMap} landmarks={props.landmarks} control={control} label={describeAgeFilter(filter)}
					referenceSize={mainView.g.size} observed={{ live: activeReference, snapshot: ageReference }} marker={marker}
					inspectCell={inspectCell} rows={filtered.rows} scale={scale}
					coarseRows={fine ? coarseFiltered?.rows : undefined} coarseScale={coarseScale} source={source} />
			</div>}
		</div>
	</>;
}

type DensityScale = ReturnType<typeof colorScale>;
type Rows = ReturnType<typeof indexGrid>["rows"];

function fineSource(status: FineStatus | undefined, shown: boolean) {
	switch (status) {
		case "live": return "Live grid";
		case "loading": return shown ? "Updating live grid…" : "Loading live grid…";
		case "busy": return shown ? "Live grid busy" : "Live grid busy · snapshot cells";
		case "unavailable": return "Live grid unavailable · snapshot cells";
		default: return undefined;
	}
}

/** Prefer the live cell under the pointer, then the snapshot cell around it. */
function inspectedCell(map: DensityGrid, base: ReturnType<typeof useDensityView>["g"], point: Point,
	fine: { map: DensityGrid; rows: Rows } | undefined, coarse: Rows) {
	const live = fine && cellAt(fine.map, projectGrid(fine.map, base), fine.rows, point, false);
	if (live) return { ...live, live: true };
	const cell = cellAt(map, base, coarse, point, false);
	return cell && { ...cell, live: false };
}

type PlotProps = {
	baseMap: DensityGrid; map: DensityGrid; landmarks: Landmark[]; rows: Rows; scale: DensityScale; marker?: Marker;
	coarseRows?: Rows; coarseScale: DensityScale; source?: string;
};

function FilteredDensityMap({ control, referenceSize, label, inspectCell, observed, ...props }:
	PlotProps & { observed: { live?: string; snapshot?: string }; control: ViewControl; referenceSize: number; label: string; inspectCell?: DirectoryMap["inspectCell"] }) {
	const activate = inspectCell ? (point: Point) => {
		const cell = inspectedCell(props.baseMap, interaction.g, point, props.coarseRows ? { map: props.map, rows: props.rows } : undefined,
			props.coarseRows ?? props.rows);
		if (cell) inspectCell({ ...cell, observed: cell.live ? observed.live : observed.snapshot });
	} : undefined;
	const interaction = useDensityView(props.baseMap, control, referenceSize, activate, props.marker);
	return <DensityMap {...props} interactive={Boolean(inspectCell)} populated={false} filtered={label} interaction={interaction} />;
}

type AgeSummary = { filter: AgeFilter; reference?: string };

function DensityMap({ baseMap, map, landmarks, populated, interaction, filtered, ages: ageSummary, rows, scale, marker, interactive, coarseRows, coarseScale, source }:
	PlotProps & { populated: boolean; interaction: ReturnType<typeof useDensityView>; filtered?: string; ages?: AgeSummary; interactive?: boolean }) {
	const showAges = Boolean(ageSummary);
	const showedFine = useRef(false);
	const { canvas, ratio, hover, focused, box, handlers } = interaction;
	const g = useMemo(() => projectGrid(map, interaction.g), [map, interaction.g]);
	const { size } = g;
	const help = useId();
	// Landmarks belong to the snapshot extent so the caption does not change as live boxes load.
	const marks = useMemo(() => landmarks.flatMap(mark => {
		const x = (Number(mark.x) - Number(baseMap.origin_x)) / Number(baseMap.cell_ly);
		const z = (Number(mark.z) - Number(baseMap.origin_z)) / Number(baseMap.cell_ly);
		return x >= 0 && x < Number(baseMap.width) && z >= 0 && z < Number(baseMap.height) ?
			[{ name: mark.name, x: Number(mark.x), z: Number(mark.z) }] : [];
	}), [landmarks, baseMap]);
	const probe = (point: Point, snap: boolean) => cellAt(map, g, rows, point, snap, Boolean(filtered))
		?? (coarseRows ? cellAt(baseMap, interaction.g, coarseRows, point, snap, Boolean(filtered)) : undefined);
	const hit = hover ? probe(hover, true) : focused ? probe({ x: size / 2, y: size / 2 }, false) : undefined;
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
		const tokens = window.getComputedStyle(element);
		const background = tokens.getPropertyValue("--panel").trim();
		// Snap every edge to device pixels the same way so nested live cells share
		// their outer edges with the snapshot cells and adjacent cells never leave seams.
		const snap = (value: number) => Math.round(value * ratio) / ratio;
		const fillBox = (grid: typeof g, x0: number, y0: number, x1: number, y1: number) => {
			const left = snap(grid.left + x0 * grid.step);
			const top = snap(grid.top + y0 * grid.step);
			ctx.fillRect(left, top, snap(grid.left + x1 * grid.step) - left, snap(grid.top + y1 * grid.step) - top);
		};
		const drawCell = (grid: typeof g, palette: DensityScale, x: number, y: number, count: number) => {
			ctx.fillStyle = palette.color(count);
			fillBox(grid, x, y, x + 1, y + 1);
		};
		const base = interaction.g;
		let frame: number | undefined;
		const draw = (opacity: number) => {
			ctx.clearRect(0, 0, size, size);
			if (coarseRows) {
				// Snapshot cells fill any part of the view the live box does not cover yet.
				const bounds = base.range({ x: 0, y: 0 }, { x: size, y: size });
				for (let y = bounds.top; y < bounds.bottom; y++) {
					const row = coarseRows.get(y);
					if (!row) continue;
					for (let x = bounds.left; x < bounds.right; x++) {
						const count = row.get(x)?.count;
						if (count && count > 0n) drawCell(base, coarseScale, x, y, Number(count));
					}
				}
				ctx.globalAlpha = opacity;
				ctx.fillStyle = background;
				fillBox(g, 0, 0, g.width, g.height);
			}
			for (const { x, y, count } of visible.cells) drawCell(g, scale, x, y, count);
			ctx.globalAlpha = 1;
			ctx.lineWidth = 1;
			ctx.strokeStyle = tokens.getPropertyValue("--line").trim();
			ctx.strokeRect(base.left, base.top, base.width * base.step, base.height * base.step);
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
		};
		// Fade only when the live grid first replaces snapshot cells. Later live
		// boxes swap in place because their cells are aligned with the previous ones.
		const fade = Boolean(coarseRows) && !showedFine.current;
		showedFine.current = Boolean(coarseRows);
		if (fade && !window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
			const started = performance.now();
			const tick = (now: number) => {
				const opacity = Math.min(1, Math.max(0, (now - started) / 120));
				draw(opacity);
				if (opacity < 1) frame = window.requestAnimationFrame(tick);
			};
			draw(0);
			frame = window.requestAnimationFrame(tick);
		} else {
			draw(1);
		}
		return () => {
			if (frame !== undefined) window.cancelAnimationFrame(frame);
		};
	}, [canvas, size, visible, g, marks, scale, ratio, interaction.g, coarseRows, coarseScale, map]);

	const pin = marker && g.toPixel(marker);
	return <>
		<div className="map-frame">
			<canvas ref={canvas} tabIndex={0} role="application" aria-roledescription="map" aria-describedby={help}
				aria-label={`${filtered ?? (populated ? "Populated systems" : "All systems")} per cell. X increases to the right and Z increases upward.`}
				{...handlers} />
			{marker && pin && pin.x >= 0 && pin.y >= 0 && pin.x <= size && pin.y <= size &&
				<span className="system-marker" role="img" aria-label={`Selected system: ${marker.name}`}
					style={{ left: pin.x, top: pin.y }} />}
			{box && <div className="density-selection" aria-hidden="true" style={{
				left: Math.min(box.start.x, box.end.x), top: Math.min(box.start.y, box.end.y),
				width: Math.abs(box.start.x - box.end.x), height: Math.abs(box.start.y - box.end.y),
			}} />}
		</div>
		<p id={help} className="readout">Scroll or pinch to zoom. Drag to pan. Shift-drag to zoom to a box. Keys +, −, arrows and 0. Escape cancels box selection.{interactive && " Click a cell or press Enter at the map center to list systems."}</p>
		<div aria-live="polite" aria-atomic="true">
			<p className="readout density-cell">{hit
				? `X ${number(hit.minX)} to ${number(hit.maxX)} ly · Z ${number(hit.minZ)} to ${number(hit.maxZ)} ly · ${number(hit.systems.toString())} systems${filtered ? "" : ` · ${number(hit.populated)} populated`}`
				: "Point to a cell or focus the map for counts."}</p>
			<p className="readout density-stats">{g.view.zoom.toFixed(2)}× · {visible.total.toLocaleString()} {populated ? "populated systems" : "systems"} in view · peak {visible.peak.toLocaleString()} per {number(map.cell_ly)} ly cell{source && ` · ${source}`}</p>
		</div>
		{ageSummary && <AgeDistribution counts={visible.ages} {...ageSummary} />}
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

function AgeDistribution({ counts, filter, reference }: { counts: bigint[] } & AgeSummary) {
	const peak = Math.max(1, ...counts.map(Number));
	const heading = useId();
	return <section className="density-ages" aria-labelledby={heading}>
		<h3 id={heading}>Age distribution of all systems in view</h3>
		<p className="readout">Since last observed{reference ? ` · measured from ${reference}` : ""} · highlighted bars match the filter</p>
		<ul>{counts.map((count, i) => {
			const matched = matchesAgeFilter(filter, i);
			return <li key={ageLabels[i]} data-matched={matched}>
				<span>{ageLabels[i]}{matched && filter.edge !== 0 && <span className="visually-hidden">, matches filter</span>}</span>
				<span className="age-track" aria-hidden="true">
					<span style={{ width: `${100 * Number(count) / peak}%`, background: matched ? rampStops[3] : "var(--line)" }} />
				</span>
				<span>{number(count.toString())}</span>
			</li>;
		})}</ul>
	</section>;
}

function clearClipValidity(form: HTMLFormElement | null) {
	(form?.elements.namedItem("high") as HTMLInputElement | null)?.setCustomValidity("");
}

function SnapshotCard({ kind, snapshot, colors, setColors, marker, inspectCell }: { kind: "import" | "store"; snapshot?: Snapshot } & ColorProps & DirectoryMap) {
	const data = [1, 2].includes(Number(snapshot?.data?.schema)) ? snapshot?.data : undefined;
	const gap = snapshot?.resumed_gap_ordinals;
	const chain = data?.spansh_coverage?.chain;
	const nominalEnd = data?.spansh_coverage?.nominal_covered_until;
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
		{chain && <section>
			<h3>Spansh coverage</h3>
			<Metrics values={[
				["Baseline", chain.baseline_status],
				["Anchor artifact", chain.anchor?.artifact ?? "—"],
				["Continuous since", chain.continuous_since ?? "—"],
				["Covered until", chain.covered_until ?? "—"],
				...nominalEnd && nominalEnd !== chain.covered_until
					? [["Nominal end", nominalEnd] as [string, string]] : [],
			]} />
			{chain.gaps.length > 0 && <details>
				<summary>Gaps ({chain.gaps.length})</summary>
				<ul>{chain.gaps.map(({ from, until }) => <li key={from}>{from} to {until}</li>)}</ul>
			</details>}
		</section>}
		<Density live={kind === "store"} data={data} colors={colors} setColors={setColors} marker={marker}
			inspectCell={inspectCell && (cell => inspectCell({ ...cell, observed: cell.observed ?? snapshot?.observed_at }))} />
	</section>;
}

type CoverageProps = { data?: CoverageFeed; status?: string; imports?: ImportFeed };

export function GalaxyDirectoryView(props: CoverageProps) {
	const { available, address, invalid, summary, revision, select } = useSystemSelection();
	const record = useSystemRecord(available ? address : undefined);
	const [cell, setCell] = useState<MapCell>();
	const { x, z } = systemPosition(record.data, summary);
	const name = record.data?.name ?? summary?.name ?? address;
	// A stable marker keeps the map geometry memoized between renders.
	const marker = useMemo(() => address && name && x !== undefined && z !== undefined ?
		{ address, x, z, revision, name } : undefined, [address, x, z, revision, name]);
	const sidebar = <>
		{(address || invalid) && <SystemInspector address={address} summary={summary} record={record} close={() => select()} />}
		{cell && <CellSystems cell={cell} select={select} close={() => setCell(undefined)} />}
	</>;
	const explore = <p className="caption explorer-link"><Link to="/explorer" search={address ? { system: address } : {}}>
		Open the full-screen explorer{address ? " at the selected system" : ""}</Link> · 2D and 3D, systems not seen in months</p>;
	return <GalaxyView {...props} marker={marker} inspectCell={available ? setCell : undefined} explore={explore}
		sidebar={available && (address || invalid || cell) ? sidebar : undefined} />;
}

export function GalaxyView({ data, status, imports, marker, inspectCell, sidebar, explore }:
	CoverageProps & DirectoryMap & { sidebar?: ReactNode; explore?: ReactNode }) {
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
		{explore}
		<FeedStatus data={data} status={status} />
		<CoverageTimeline imports={imports} coverage={data} />
		<div className={sidebar ? "galaxy-exploration" : undefined}>
			<div className="snapshots">
				<SnapshotCard kind="store" snapshot={data?.snapshots?.store} colors={colors} setColors={setColors}
					marker={marker} inspectCell={inspectCell} />
				<SnapshotCard kind="import" snapshot={data?.snapshots?.import} colors={colors} setColors={setColors}
					marker={marker} inspectCell={inspectCell} />
			</div>
			{sidebar && <aside className="galaxy-sidebar" aria-label="Galaxy exploration">{sidebar}</aside>}
		</div>
	</section>;
}
