import { useEffect, useId, useMemo, useRef, useState, type PointerEvent } from "react";
import {
	boxZoom, cellAt, colorScale, colorStorageKey, defaultColors, fullView, geometry, indexGrid,
	keyboardView, ramp, readColors, zoomAt, type ColorSettings, type Point, type Scale,
} from "./density-map";
import { number, type CoverageData, type CoverageFeed, type DensityGrid, type Landmark, type Snapshot } from "./feeds";
import { FeedStatus, Metrics } from "./shared";

const noLandmarks: Landmark[] = [];
type ColorProps = { colors: ColorSettings; setColors: (settings: ColorSettings) => void };
type Box = { start: Point; end: Point };

function Density({ data, colors, setColors }: { data?: CoverageData } & ColorProps) {
	const [layout, setLayout] = useState<"detail" | "galaxy">("detail");
	const [populated, setPopulated] = useState(false);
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
		{map ? <DensityMap key={grid} map={map} landmarks={data?.landmarks ?? noLandmarks}
			populated={populated} colors={colors} setColors={setColors} /> :
			<div className="map-frame"><p className="empty">No density grid</p></div>}
	</figure>;
}

function DensityMap({ map, landmarks, populated, colors, setColors }:
	{ map: DensityGrid; landmarks: Landmark[]; populated: boolean } & ColorProps) {
	const canvas = useRef<HTMLCanvasElement>(null);
	const [size, setSize] = useState(560);
	const [view, setView] = useState(fullView);
	const [hover, setHover] = useState<Point>();
	const [box, setBox] = useState<Box>();
	const boxStart = useRef<Point>(null);
	const pointers = useRef(new Map<number, Point>());
	const help = useId();
	const g = useMemo(() => geometry(map, size, view), [map, size, view]);
	const { rows, peak } = useMemo(() => indexGrid(map, populated), [map, populated]);
	const scale = useMemo(() => colorScale(colors, peak), [colors, peak]);
	const marks = useMemo(() => landmarks.flatMap(mark => {
		const x = (Number(mark.x) - Number(map.origin_x)) / Number(map.cell_ly);
		const z = (Number(mark.z) - Number(map.origin_z)) / Number(map.cell_ly);
		return x >= 0 && x < Number(map.width) && z >= 0 && z < Number(map.height) ? [{ name: mark.name, x, z }] : [];
	}), [landmarks, map]);
	const hit = hover && cellAt(map, g, rows, hover);
	const visible = useMemo(() => {
		const bounds = g.range({ x: 0, y: 0 }, { x: size, y: size });
		const cells = [];
		let total = 0n;
		let peak = 0n;
		for (let y = bounds.top; y < bounds.bottom; y++) {
			const row = rows.get(y);
			if (!row) continue;
			for (let x = bounds.left; x < bounds.right; x++) {
				const cell = row.get(x);
				if (!cell) continue;
				const count = BigInt(cell[populated ? 3 : 2]);
				if (!count) continue;
				total += count;
				if (count > peak) peak = count;
				cells.push({ x, y, count: Number(count) });
			}
		}
		return { cells, total, peak };
	}, [g, size, rows, populated]);

	useEffect(() => {
		const element = canvas.current!;
		const observer = new window.ResizeObserver(([entry]) => {
			if (entry.contentRect.width > 0) setSize(entry.contentRect.width);
		});
		observer.observe(element);
		return () => observer.disconnect();
	}, []);

	useEffect(() => {
		const center = { x: size / 2, y: size / 2 };
		setView(current => current.zoom > g.maxZoom ? zoomAt(current, size, g.maxZoom, center, 1) : current);
	}, [size, g.maxZoom]);

	useEffect(() => {
		const element = canvas.current!;
		const wheel = (event: WheelEvent) => {
			event.preventDefault();
			const point = pointerPosition(element, size, event);
			const delta = event.deltaY * (event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? size : 1);
			setView(current => zoomAt(current, size, g.maxZoom, point, Math.exp(-delta * .002)));
			setHover(point);
		};
		element.addEventListener("wheel", wheel, { passive: false });
		return () => element.removeEventListener("wheel", wheel);
	}, [size, g.maxZoom]);

	useEffect(() => {
		const element = canvas.current!;
		const ratio = window.devicePixelRatio || 1;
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
			const x = g.left + mark.x * g.step;
			const y = g.top + (g.height - mark.z) * g.step;
			if (x < 0 || y < 0 || x > size || y > size) continue;
			const labelX = Math.max(2, Math.min(x + 6, size - ctx.measureText(mark.name).width - 4));
			const labelY = y < 18 ? y + 15 : y - 5;
			ctx.fillRect(x - 2, y - 2, 4, 4);
			ctx.strokeText(mark.name, labelX, labelY);
			ctx.fillText(mark.name, labelX, labelY);
		}
	}, [size, visible, g, marks, scale]);

	const position = (event: PointerEvent<HTMLCanvasElement>) => pointerPosition(event.currentTarget, size, event);
	const reset = () => { setView(fullView); setHover(undefined); };
	const finish = (event: PointerEvent<HTMLCanvasElement>, canceled = false) => {
		if (!pointers.current.delete(event.pointerId)) return;
		if (boxStart.current && !canceled) {
			const start = boxStart.current;
			const end = position(event);
			setView(current => boxZoom(map, size, current, start, end));
		}
		boxStart.current = null;
		setBox(undefined);
	};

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
			<div aria-hidden="true" className="density-ramp" style={{ background: `linear-gradient(to right in hsl, ${ramp(0)}, ${ramp(1)})` }} />
			<div className="density-ticks">{scale.ticks.map((tick, index) => <span key={tick}
				style={{ left: `${100 * scale.position(tick)}%`, transform: index === 0 ? undefined :
					index === scale.ticks.length - 1 ? "translateX(-100%)" : "translateX(-50%)" }}>{number(tick)}</span>)}</div>
		</div>
		<div className="map-frame">
			<canvas ref={canvas} tabIndex={0} aria-describedby={help}
				aria-label={`${populated ? "Populated" : "All"} systems per cell. X increases to the right and Z increases upward.`}
				onKeyDown={event => {
					const next = keyboardView(view, size, g.maxZoom, event.key);
					if (!next) return;
					event.preventDefault();
					setHover(undefined);
					setView(current => keyboardView(current, size, g.maxZoom, event.key) ?? current);
				}}
				onPointerDown={event => {
					if (event.button !== 0 || pointers.current.size >= 2) return;
					event.currentTarget.focus({ preventScroll: true });
					event.currentTarget.setPointerCapture(event.pointerId);
					const point = position(event);
					pointers.current.set(event.pointerId, point);
					setHover(undefined);
					boxStart.current = pointers.current.size === 1 && event.shiftKey ? point : null;
					setBox(boxStart.current ? { start: point, end: point } : undefined);
				}}
				onPointerMove={event => {
					const point = position(event);
					const previous = pointers.current.get(event.pointerId);
					if (!previous) { if (!pointers.current.size) setHover(point); return; }
					pointers.current.set(event.pointerId, point);
					if (boxStart.current) { setBox({ start: boxStart.current, end: point }); return; }
					const other = [...pointers.current].find(([id]) => id !== event.pointerId)?.[1];
					if (other) {
						const oldDistance = Math.hypot(previous.x - other.x, previous.y - other.y);
						const newDistance = Math.hypot(point.x - other.x, point.y - other.y);
						setView(current => zoomAt(current, size, g.maxZoom, midpoint(previous, other),
							oldDistance > 0 ? newDistance / oldDistance : 1, midpoint(point, other)));
					} else {
						setView(current => ({ ...current, x: current.x + point.x - previous.x, y: current.y + point.y - previous.y }));
					}
				}}
				onPointerUp={event => finish(event)}
				onPointerCancel={event => finish(event, true)}
				onLostPointerCapture={event => finish(event, true)}
				onPointerLeave={() => setHover(undefined)} />
			{box && <div className="density-selection" aria-hidden="true" style={{
				left: Math.min(box.start.x, box.end.x), top: Math.min(box.start.y, box.end.y),
				width: Math.abs(box.start.x - box.end.x), height: Math.abs(box.start.y - box.end.y),
			}} />}
		</div>
		<p id={help} className="readout">Scroll or pinch to zoom. Drag to pan. Shift-drag to zoom to a box. Keys +, −, arrows and 0.</p>
		<p className="readout density-cell">{hit
			? `X ${number(hit.minX)} to ${number(hit.maxX)} ly · Z ${number(hit.minZ)} to ${number(hit.maxZ)} ly · ${number(hit.systems)} systems · ${number(hit.populated)} populated`
			: "Point to a cell for counts."}</p>
		<p className="readout">{view.zoom.toFixed(2)}× · {visible.total.toLocaleString()} {populated ? "populated systems" : "systems"} in view · peak {visible.peak.toLocaleString()} per {number(map.cell_ly)} ly cell</p>
		{marks.length > 0 && <p className="caption" title={marks.map(mark => mark.name).join(", ")}>
			Landmarks · {marks.map(mark => mark.name).join(", ")}
		</p>}
	</>;
}

function clearClipValidity(form: HTMLFormElement | null) {
	(form?.elements.namedItem("high") as HTMLInputElement | null)?.setCustomValidity("");
}

function pointerPosition(element: HTMLCanvasElement, size: number, event: { clientX: number; clientY: number }): Point {
	const rect = element.getBoundingClientRect();
	return { x: (event.clientX - rect.left) * size / (rect.width || size), y: (event.clientY - rect.top) * size / (rect.height || size) };
}

function midpoint(a: Point, b: Point): Point {
	return { x: (a.x + b.x) / 2, y: (a.y + b.y) / 2 };
}

function SnapshotCard({ kind, snapshot, colors, setColors }: { kind: "import" | "store"; snapshot?: Snapshot } & ColorProps) {
	const data = Number(snapshot?.data?.schema) === 1 ? snapshot?.data : undefined;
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
