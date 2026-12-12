import { memo, useState } from "react";
import { latency, latencyFields, seriesNames, tableFields } from "./chart-data";
import { number, statusLabel, time, type Checkpoint, type ImportFeed, type ImportProgress, type LocalCheckpoint,
	type Phase, type TimingFeed, type TimingPoint } from "./feeds";
import { FeedStatus, Metrics } from "./shared";
import { TimingChart } from "./timing-chart";

const noPoints: TimingPoint[] = [];
const throughput = ["rows_per_second"] as const;
const byName = (a: string, b: string) => a.localeCompare(b);

function ImportMetrics({ sample }: { sample: Checkpoint }) {
	return <Metrics values={[
		["Ordinal", number(sample.ordinal)], ["Selected", number(sample.selected)],
		["Outside", number(sample.outside)], ["Deferred", number(sample.deferred)],
		["Skipped future patches", number(sample.skipped_future_patches)], ["Records/s", number(sample.items_per_second)],
	]} />;
}

function DatabaseImport({ item }: { item: ImportProgress }) {
	const { latest } = item;
	const position = latest.source_position == null ? null : BigInt(latest.source_position);
	const total = latest.source_total == null ? null : BigInt(latest.source_total);
	const progress = position != null && total != null && total > 0n && position >= 0n && position <= total
		? Number(position * 10000n / total) / 100 : undefined;
	return <article className="card" data-import>
		<h3 className="caption" title={item.source}>{item.source}</h3>
		<p className="caption" title={`${item.root} · ${item.scope_hash}`}>{item.root} · {item.scope_hash}</p>
		<p className="caption">{latest.complete ? "Complete" : "Incomplete"} · {latest.observed_at}</p>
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

function Imports({ data, status }: { data?: ImportFeed; status?: string }) {
	const key = (item: ImportProgress) => JSON.stringify([item.root, item.scope_hash, item.source]);
	const rows = [...(data?.imports ?? [])].sort((a, b) => byName(key(a), key(b)));
	const local = data?.local;
	return <section className="panel">
		<h2>Import progress</h2>
		<FeedStatus data={data} status={status} />
		<p className="caption">
			{local ? `Local checkpoints · ${statusLabel(local.status)}${local.truncated ? " · Listing truncated" : ""}`
				: `Database size ${data?.database_bytes == null ? "—" : `${number(data.database_bytes)} bytes`}`}
		</p>
		<div className="import-list">
			{rows.map(item => <DatabaseImport key={key(item)} item={item} />)}
			{local?.imports.map(item => <LocalImport key={item.name} item={item} />)}
			{!rows.length && !local?.imports.length && <p className="empty">No import samples</p>}
		</div>
	</section>;
}

function TimingTable({ phase }: { phase?: Phase }) {
	const trend = phase?.trend ?? noPoints;
	const rows = [
		{ kind: "Latest", point: phase?.latest },
		...[...trend].reverse().map(point => ({ kind: "Trend", point })),
	];
	return <details>
		<summary>Latency data</summary>
		<div className="table-frame" tabIndex={0} role="region" aria-label="Latency data table">
			<table>
				<thead><tr><th scope="col">Window</th><th scope="col">Ended (UTC)</th>{tableFields.map(field =>
					<th key={field} scope="col">{seriesNames[field]}</th>)}</tr></thead>
				<tbody>{rows.map(({ kind, point }) => <tr key={`${kind}-${point?.window_end}`}>
					<th scope="row">{kind}</th><td>{time(point?.window_end)}</td>
					{tableFields.map(field => <td key={field}>{point?.[field] == null ? "Unavailable" : latency(Number(point[field]))}</td>)}
				</tr>)}</tbody>
			</table>
		</div>
	</details>;
}

interface PhaseSelectProps {
	phase: string | undefined;
	options: string[];
	onChange: (phase: string) => void;
}

// Keep the browser's open select untouched when only timing values change.
const PhaseSelect = memo(function PhaseSelect({ phase, options, onChange }: PhaseSelectProps) {
	return <label>Phase <select value={phase ?? ""} onChange={event => onChange(event.target.value)} disabled={!phase}>
		{!phase && <option value="">No phases</option>}
		{options.map(name => <option key={name} value={name}>{name}</option>)}
	</select></label>;
}, (before, after) => before.phase === after.phase && before.onChange === after.onChange
	&& before.options.length === after.options.length && before.options.every((name, index) => name === after.options[index]));

function SourceTiming({ source, phases }: { source: string; phases: Phase[] }) {
	const [selected, setSelected] = useState("");
	const [logarithmic, setLogarithmic] = useState(true);
	const phase = phases.find(value => value.phase === selected) ?? phases[0];
	const points = phase?.trend.length ? phase.trend : phase?.latest ? [phase.latest] : noPoints;
	return <article className="timing-source" data-source={source}>
		<h3>{source}</h3>
		<div className="controls">
			<PhaseSelect phase={phase?.phase} options={phases.map(value => value.phase)} onChange={setSelected} />
			<label>Latency scale <select value={logarithmic ? "log" : "linear"}
				onChange={event => setLogarithmic(event.target.value === "log")}>
				<option value="log">Logarithmic</option><option value="linear">Linear</option>
			</select></label>
		</div>
		<div className="charts">
			{/* TODO(#114): p90 and p99 become available when the shared SQL publishes them. */}
			<TimingChart title="Write latency" points={points} fields={latencyFields} logarithmic={logarithmic} />
			<TimingChart title="Throughput" points={points} fields={throughput} />
		</div>
		<TimingTable phase={phase} />
	</article>;
}

function WriteTiming({ data, status }: { data?: TimingFeed; status?: string }) {
	const groups = new Map<string, Phase[]>();
	for (const phase of data?.phases ?? []) {
		const group = groups.get(phase.source_kind) ?? [];
		group.push(phase);
		groups.set(phase.source_kind, group);
	}
	const sources = [...groups].sort(([a], [b]) => byName(a, b));
	return <section className="panel">
		<h2>Write timing</h2>
		<FeedStatus data={data} status={status} />
		<div className="timing-list">
			{sources.length ? sources.map(([source, phases]) => <SourceTiming key={source} source={source}
				phases={phases.sort((a, b) => byName(a.phase, b.phase))} />)
				: <SourceTiming source="No timing samples" phases={[]} />}
		</div>
	</section>;
}

export function BackfillView({ imports, timing, importStatus, timingStatus }: {
	imports?: ImportFeed; timing?: TimingFeed; importStatus?: string; timingStatus?: string;
}) {
	return <section aria-labelledby="backfill-heading">
		<h1 id="backfill-heading">Backfill</h1>
		<div className="backfill">
			<Imports data={imports} status={importStatus} />
			<WriteTiming data={timing} status={timingStatus} />
		</div>
	</section>;
}
