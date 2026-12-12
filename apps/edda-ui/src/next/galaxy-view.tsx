import { useEffect, useMemo, useRef, useState } from "react";
import { number, type CoverageData, type CoverageFeed, type DensityGrid, type Landmark, type Snapshot } from "./feeds";
import { FeedStatus, Metrics } from "./shared";

const noLandmarks: Landmark[] = [];
const size = 560;
const margin = 20;

function density(map: DensityGrid, landmarks: Landmark[], populated: boolean) {
	const width = Number(map.width);
	const height = Number(map.height);
	const step = (size - 2 * margin) / Math.max(width, height);
	const left = (size - width * step) / 2;
	const top = (size - height * step) / 2;
	const index = populated ? 3 : 2;
	let total = 0n;
	let peak = 0n;
	for (const cell of map.cells) {
		const value = BigInt(cell[index]);
		total += value;
		if (value > peak) peak = value;
	}
	const marks = landmarks.flatMap(mark => {
		const x = (Number(mark.x) - Number(map.origin_x)) / Number(map.cell_ly);
		const z = (Number(mark.z) - Number(map.origin_z)) / Number(map.cell_ly);
		return x >= 0 && x < width && z >= 0 && z < height ? [{ name: mark.name, x, z }] : [];
	});
	return {
		total, peak, marks,
		draw(ctx: CanvasRenderingContext2D) {
			ctx.clearRect(0, 0, size, size);
			for (const cell of map.cells) {
				const value = Number(cell[index]);
				if (!value) continue;
				const alpha = 0.15 + 0.85 * Math.log1p(value) / Math.log1p(Number(peak));
				ctx.fillStyle = `rgba(95, 221, 199, ${alpha})`;
				ctx.fillRect(Math.floor(left + Number(cell[0]) * step),
					Math.floor(top + (height - 1 - Number(cell[1])) * step), Math.ceil(step), Math.ceil(step));
			}
			ctx.strokeStyle = "#526b80";
			ctx.strokeRect(left, top, width * step, height * step);
			ctx.font = "16px system-ui";
			ctx.lineWidth = 3;
			for (const mark of marks) {
				const x = left + mark.x * step;
				const y = top + (height - mark.z) * step;
				const label = Math.max(2, Math.min(x + 6, size - ctx.measureText(mark.name).width - 4));
				ctx.fillStyle = "#ffe2a3";
				ctx.fillRect(x - 2, y - 2, 4, 4);
				ctx.strokeStyle = "#0c1622";
				ctx.strokeText(mark.name, label, y - 5);
				ctx.fillText(mark.name, label, y - 5);
			}
		},
	};
}

function Density({ data }: { data?: CoverageData }) {
	const [layout, setLayout] = useState<"detail" | "galaxy">("detail");
	const [populated, setPopulated] = useState(false);
	const canvas = useRef<HTMLCanvasElement>(null);
	const grid = data?.[`${layout}_grid`] ? layout : data?.detail_grid ? "detail" : "galaxy";
	const map = data?.[`${grid}_grid`];
	const landmarks = data?.landmarks ?? noLandmarks;
	const plot = useMemo(() => map && density(map, landmarks, populated), [map, landmarks, populated]);
	useEffect(() => {
		const ctx = canvas.current?.getContext("2d");
		if (!ctx) return;
		if (plot) plot.draw(ctx);
		else ctx.clearRect(0, 0, size, size);
	}, [plot]);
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
		<div className="map-frame">
			<canvas ref={canvas} width={size} height={size} role="img"
				aria-label={`${populated ? "Populated" : "All"} systems per cell. X increases to the right and Z increases upward.`} />
			{!plot && <p className="empty">No density grid</p>}
		</div>
		<p className="caption">{plot && map
			? `${plot.total.toLocaleString()} systems · peak ${plot.peak.toLocaleString()} per ${number(map.cell_ly)} ly cell`
			: "—"}</p>
		<p className="caption" title={plot?.marks.map(mark => mark.name).join(", ")}>{plot?.marks.length
			? `Landmarks · ${plot.marks.map(mark => mark.name).join(", ")}` : "X → · Z ↑"}</p>
	</figure>;
}

function SnapshotCard({ kind, snapshot }: { kind: "import" | "store"; snapshot?: Snapshot }) {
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
		<Density data={data} />
	</section>;
}

export function GalaxyView({ data, status }: { data?: CoverageFeed; status?: string }) {
	return <section aria-labelledby="galaxy-heading">
		<h1 id="galaxy-heading">Galaxy coverage</h1>
		<FeedStatus data={data} status={status} />
		<div className="snapshots">
			<SnapshotCard kind="store" snapshot={data?.snapshots?.store} />
			<SnapshotCard kind="import" snapshot={data?.snapshots?.import} />
		</div>
	</section>;
}
