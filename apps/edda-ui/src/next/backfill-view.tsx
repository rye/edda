import { useEffect, useMemo, useState } from "react";
import { bucketResolution, latency, latencyFields, phaseFamily, seriesNames, tableFields, windows } from "./chart-data";
import { number, statusLabel, time, type Checkpoint, type ImportFeed, type ImportProgress, type LocalCheckpoint,
	type Phase, type TimingFeed, type TimingPoint } from "./feeds";
import { FeedStatus, Metrics } from "./shared";
import { seriesClass, TimingChart, type TimingSeries } from "./timing-chart";

const noPoints: TimingPoint[] = [];
const preferredPhases = ["chunk_write", "commit", "checkpoint"];
const layoutKey = "edda-backfill-latency-layout";
type LatencyLayout = "combined" | "family";

function savedLayout(): LatencyLayout {
	try {
		return window.localStorage.getItem(layoutKey) === "family" ? "family" : "combined";
	} catch {
		return "combined";
	}
}

type LatencyField = typeof latencyFields[number];
const byName = (a: string, b: string) => a.localeCompare(b);

function ImportMetrics({ sample }: { sample: Checkpoint }) {
	return <Metrics values={[
		["Ordinal", number(sample.ordinal)], ["Selected", number(sample.selected)],
		["Outside", number(sample.outside)], ["Deferred", number(sample.deferred)],
		["Skipped future patches", number(sample.skipped_future_patches)], ["Records/s", number(sample.items_per_second)],
	]} />;
}

const classificationLabels: Record<string, string> = {
	active: "Active", complete: "Complete", superseded: "Superseded", stopped: "Stopped",
};
const finishedKey = "edda-backfill-show-finished";

/** Imports without a classification (older feeds) stay visible as active. */
export const isActive = (item: ImportProgress) => (item.classification ?? "active") === "active";

function DatabaseImport({ item }: { item: ImportProgress }) {
	const { latest } = item;
	const state = item.classification ? classificationLabels[item.classification] ?? item.classification
		: latest.complete ? "Complete" : "Incomplete";
	const position = latest.source_position == null ? null : BigInt(latest.source_position);
	const total = latest.source_total == null ? null : BigInt(latest.source_total);
	const progress = position != null && total != null && total > 0n && position >= 0n && position <= total
		? Number(position * 10000n / total) / 100 : undefined;
	const range = `${item.first_observed_at ?? "—"} → ${latest.observed_at}`;
	return <article className="card" data-import data-classification={item.classification}>
		<h3 className="caption" title={item.source}>{item.source}</h3>
		<p className="caption" title={`${item.root} · ${item.scope_hash}`}>{item.root} · {item.scope_hash}</p>
		<p className="caption" title={range}><span className={`import-state state-${item.classification ?? "unknown"}`}>{state}</span> · {range}</p>
		<ImportMetrics sample={latest} />
		<div className="progress-row">
			{progress === undefined ? "Source progress unavailable" : <>
				<progress max={100} value={progress} aria-label="Source progress" />
				{progress.toFixed(2)}%
			</>}
		</div>
		<p className="caption">ETA at sample {latest.eta_seconds == null ? "—" : `${number(latest.eta_seconds)} s`}</p>
	</article>;
}

function LocalImport({ item }: { item: LocalCheckpoint }) {
	const state = item.restarted ? "Restarted" : item.status !== "available" ? statusLabel(item.status)
		: item.complete === true ? "Complete" : item.complete === false ? "Incomplete" : "Completion unknown";
	return <article className="card" data-checkpoint>
		<h3 className="caption" title={item.name}>{item.name}</h3>
		<p className="caption">{state} · Modified {time(item.modified_at_unix)}</p>
		<ImportMetrics sample={item} />
	</article>;
}

function savedFinished() {
	try {
		return window.localStorage.getItem(finishedKey) === "true";
	} catch {
		return false;
	}
}

function Imports({ data, status }: { data?: ImportFeed; status?: string }) {
	const key = (item: ImportProgress) => JSON.stringify([item.root, item.scope_hash, item.source]);
	const all = [...(data?.imports ?? [])].sort((a, b) => byName(key(a), key(b)));
	const finished = all.filter(item => !isActive(item));
	const [showFinished, setShowFinished] = useState(savedFinished);
	const rows = showFinished ? [...all.filter(isActive), ...finished] : all.filter(isActive);
	function toggleFinished() {
		setShowFinished(!showFinished);
		try {
			window.localStorage.setItem(finishedKey, String(!showFinished));
		} catch {
			// The current view keeps the toggle when storage is blocked.
		}
	}
	const local = data?.local;
	return <section className="panel">
		<h2>Import progress</h2>
		<FeedStatus data={data} status={status} />
		<p className="caption">Database size {data?.database_bytes == null ? "—" : `${number(data.database_bytes)} bytes`}</p>
		<p className="caption">{local && `Local checkpoints · ${statusLabel(local.status)}${local.truncated ? " · Listing truncated" : ""}`}</p>
		<button type="button" className="finished-toggle" aria-pressed={showFinished} disabled={!finished.length}
			onClick={toggleFinished}>
			{showFinished ? "Hide" : "Show"} finished imports ({finished.length})
		</button>
		<div className="import-list">
			{rows.map(item => <DatabaseImport key={key(item)} item={item} />)}
			{local?.imports.map(item => <LocalImport key={item.name} item={item} />)}
			{!rows.length && !local?.imports.length && <p className="empty">{finished.length ? "No active imports" : "No import samples"}</p>}
		</div>
	</section>;
}

function phasePoints(phase: Phase) {
	return phase.trend.length ? phase.trend : phase.latest ? [phase.latest] : noPoints;
}

// Fixed categorical slots (dataviz rule: by entity, never by rank or visible order).
// The eight most-used write-timing phases (edda-galaxy `Phase`) own one hue each;
// the defaults take slots 0-2, which stay distinct for every pair of hues.
const phaseSlots: Record<string, number> = {
	chunk_write: 0, commit: 1, checkpoint: 2, decode: 3,
	entity_upsert: 4, evidence_insert: 5, entity_lock: 6, evidence_refs: 7,
};
// Remaining known phases reuse a slot plus point markers, chosen so a marked phase
// shares its hue with a phase from a different stage of the write path.
const markedSlots: Record<string, number> = {
	apply: 3, evidence_prune: 5, baseline_chunk: 0, baseline_system: 1, baseline_maintenance: 2,
};

export function phaseTone(name: string, sourceKind: string) {
	let slot = phaseSlots[name];
	let marked = false;
	if (slot === undefined) {
		marked = true;
		slot = markedSlots[name];
		if (slot === undefined) {
			// Unknown phases hash the name alone, so new phases and toggles never repaint others.
			let hash = 0;
			for (const character of name) hash = Math.imul(hash, 31) + character.codePointAt(0)!;
			slot = (hash >>> 0) % 8;
		}
	}
	// EDDN series reuse their phase hue at reduced opacity; the legend and readout name the source.
	return `hue-${slot}${marked ? " marked" : ""}${sourceKind === "import" ? "" : " source-eddn"}`;
}

export function timingPhases(phases: Phase[], showEddn = false) {
	const counts = new Map<string, number>();
	for (const { phase } of phases) counts.set(phase, (counts.get(phase) ?? 0) + 1);
	return [...phases].sort((a, b) => byName(a.phase, b.phase) || byName(a.source_kind, b.source_kind)).map(phase => ({
		...phase,
		id: JSON.stringify([phase.source_kind, phase.phase]),
		label: (!showEddn || phase.source_kind === "import") && counts.get(phase.phase) === 1 ? phase.phase : `${phase.source_kind} · ${phase.phase}`,
		tone: phaseTone(phase.phase, phase.source_kind),
		family: phaseFamily(phase.phase),
		points: phasePoints(phase),
	}));
}

type TimingPhase = ReturnType<typeof timingPhases>[number];
const seriesId = (phase: TimingPhase, field: LatencyField) => `${phase.id}:${field}`;

export function defaultSeries(phases: TimingPhase[], showEddn = false) {
	const names = [...new Set(phases.map(phase => phase.phase))];
	const defaults = names.filter(name => preferredPhases.includes(name));
	const chosen = defaults.length ? defaults : names.slice(0, 3);
	const eddn = phases.find(phase => phase.source_kind === "eddn" && !chosen.includes(phase.phase));
	const includeEddn = showEddn && !phases.some(phase => phase.source_kind === "eddn" && chosen.includes(phase.phase));
	return new Set(phases.filter(phase => chosen.includes(phase.phase) || (includeEddn && phase === eddn))
		.flatMap(phase => [seriesId(phase, "p99_micros"), seriesId(phase, "max_micros")]));
}

function savedSeries(key: string) {
	try {
		const stored: unknown = JSON.parse(window.localStorage.getItem(key) ?? "null");
		if (Array.isArray(stored) && stored.every(id => typeof id === "string")) return new Set<string>(stored);
	} catch {
		// Storage can be unavailable or contain an older format.
	}
}

function TimingTable({ phases }: { phases: TimingPhase[] }) {
	return <details>
		<summary>Latency data</summary>
		<div className="table-frame" tabIndex={0} role="region" aria-label="Latency data table">
			<table>
				<thead><tr><th scope="col">Phase</th><th scope="col">Family</th><th scope="col">Window</th><th scope="col">Ended (UTC)</th>{tableFields.map(field =>
					<th key={field} scope="col">{seriesNames[field]}</th>)}</tr></thead>
				<tbody>{phases.flatMap(phase => [
					{ kind: "Latest", point: phase.latest },
					...[...phase.trend].reverse().map(point => ({ kind: "Trend", point })),
				].map(({ kind, point }) => <tr key={`${phase.id}-${kind}-${point?.window_end}`}>
					<th scope="row">{phase.label}</th><td>{phase.family}</td><td>{kind}</td><td>{time(point?.window_end)}</td>
					{tableFields.map(field => <td key={field}>{point?.[field] == null ? "Unavailable" : latency(Number(point[field]))}</td>)}
				</tr>))}</tbody>
			</table>
		</div>
	</details>;
}

function TimingLegend({ phases, selected, update, defaults }: {
	phases: TimingPhase[]; selected: Set<string>; update: (next: Set<string>) => void; defaults: Set<string>;
}) {
	function toggle(ids: string[]) {
		const next = new Set(selected);
		const all = ids.every(id => selected.has(id));
		for (const id of ids) {
			if (all) next.delete(id);
			else next.add(id);
		}
		update(next);
	}

	function groupButton(label: string, text: string, ids: string[]) {
		const count = ids.filter(id => selected.has(id)).length;
		return <button type="button" aria-label={label} disabled={!ids.length}
			aria-pressed={count > 0 && (count === ids.length || "mixed")} onClick={() => toggle(ids)}>{text}</button>;
	}

	return <section className="legend" aria-label="Latency series">
		<div className="legend-heading">
			<h3>Latency series</h3>
			<button type="button" disabled={!phases.length} onClick={() => update(defaults)}>Reset to defaults</button>
		</div>
		<div className="legend-frame" role="region" aria-label="Series toggles" tabIndex={0}>
			<table>
				<thead><tr><th scope="col">Phase</th>{latencyFields.map(field => <th key={field} scope="col">
					{groupButton(`All ${seriesNames[field]} series`, seriesNames[field], phases.map(phase => seriesId(phase, field)))}
				</th>)}</tr></thead>
				<tbody>{phases.map(phase => <tr key={phase.id}>
					<th scope="row">{groupButton(`All ${phase.label} series`, phase.label, latencyFields.map(field => seriesId(phase, field)))}</th>
					{latencyFields.map(field => {
						const id = seriesId(phase, field);
						return <td key={field}><button type="button" className={seriesClass(phase.tone, field)}
							aria-label={`${phase.label} ${seriesNames[field]}`} aria-pressed={selected.has(id)} onClick={() => toggle([id])}>
							<svg viewBox="0 0 24 8" aria-hidden="true"><path d="M 1 4 H 23" /></svg>
						</button></td>;
					})}
				</tr>)}</tbody>
			</table>
		</div>
	</section>;
}

export function WriteTiming({ data, status, showEddn = false }: { data?: TimingFeed; status?: string; showEddn?: boolean }) {
	const phases = useMemo(() => timingPhases(data?.phases ?? [], showEddn), [data?.phases, showEddn]);
	const defaults = useMemo(() => defaultSeries(phases, showEddn), [phases, showEddn]);
	const selectionKey = showEddn ? "edda-ingest-latency-series" : "edda-backfill-latency-series";
	const [selection, setSelection] = useState(() => savedSeries(selectionKey));
	const [layout, setLayout] = useState(savedLayout);
	const families = useMemo(() => [...new Set(phases.map(phase => phase.family))].sort(byName), [phases]);
	function updateLayout(next: LatencyLayout) {
		setLayout(next);
		try {
			window.localStorage.setItem(layoutKey, next);
		} catch {
			// The current view keeps its layout when storage is blocked.
		}
	}
	const [logarithmic, setLogarithmic] = useState(true);
	// Capture defaults from the first populated feed. Polls only update the chart data.
	useEffect(() => {
		if (defaults.size) setSelection(previous => previous ?? defaults);
	}, [defaults]);
	const selected = selection ?? defaults;
	function update(next: Set<string>) {
		setSelection(next);
		try {
			window.localStorage.setItem(selectionKey, JSON.stringify([...next]));
		} catch {
			// The current view still keeps its selection when storage is blocked.
		}
	}
	const times = useMemo(() => windows(phases.flatMap(phase => phase.points)), [phases]);
	const visible = useMemo(() => {
		const latency: TimingSeries[] = [];
		const throughput: TimingSeries[] = [];
		for (const phase of phases) {
			const fields = latencyFields.filter(field => selected.has(seriesId(phase, field)));
			if (!fields.length) continue;
			const { label, points, tone } = phase;
			throughput.push({ id: phase.id, label, points, tone, field: "rows_per_second" });
			for (const field of fields) latency.push({
				id: seriesId(phase, field), label: `${label} ${seriesNames[field]}`, points, tone, field, family: phase.family,
			});
		}
		return { latency, throughput };
	}, [phases, selected]);

	return <section className="panel">
		<h2>Write timing</h2>
		<FeedStatus data={data} status={status} />
		<div className="controls">
			<label>Layout <select value={layout} onChange={event => updateLayout(event.target.value === "family" ? "family" : "combined")}>
				<option value="combined">Combined</option><option value="family">By family</option>
			</select></label>
			<label>Latency scale <select value={logarithmic ? "log" : "linear"}
				onChange={event => setLogarithmic(event.target.value === "log")}>
				<option value="log">Logarithmic</option><option value="linear">Linear</option>
			</select></label>
		</div>
		<p className="resolution">{bucketResolution}</p>
		<TimingChart title="Write latency" series={visible.latency} times={times} metric="latency" logarithmic={logarithmic}
			hasPhases={phases.length > 0} families={layout === "family" ? families : undefined} />
		<TimingLegend phases={phases} selected={selected} update={update} defaults={defaults} />
		<TimingTable phases={phases} />
		<details className="throughput">
			<summary>Throughput (rows/s)</summary>
			<TimingChart title="Rows per second" series={visible.throughput} times={times} metric="throughput" hasPhases={phases.length > 0} />
		</details>
	</section>;
}

function Maintenance({ data }: { data: NonNullable<ImportFeed["maintenance"]> }) {
	const chain = data.chain_state?.chain;
	return <section aria-labelledby="maintenance-heading">
		<h2 id="maintenance-heading">Spansh maintenance</h2>
		<Metrics values={[
			["Phase", data.phase], ["Tier", data.tier ?? "—"],
			["ETag", data.etag ?? "—"], ["Last modified", data.last_modified ?? "—"],
			["Artifact bytes", number(data.bytes)], ["Ordinal", number(data.ordinal)],
			["Next poll", data.next_poll ?? "—"], ["Lease holder", data.lease_holder ?? "—"],
			["Chain", data.chain_state?.broken_chain ? "Broken" : chain?.baseline_status ?? "—"],
			["Covered until", chain?.covered_until ?? "—"],
		]} />
		{data.last_error && <p>{data.last_error}</p>}
	</section>;
}

export function BackfillView({ imports, timing, importStatus, timingStatus }: {
	imports?: ImportFeed; timing?: TimingFeed; importStatus?: string; timingStatus?: string;
}) {
	return <section aria-labelledby="backfill-heading">
		<h1 id="backfill-heading">Backfill</h1>
		{imports?.maintenance && <Maintenance data={imports.maintenance} />}
		<div className="backfill">
			<Imports data={imports} status={importStatus} />
			<WriteTiming data={timing} status={timingStatus} />
		</div>
	</section>;
}
