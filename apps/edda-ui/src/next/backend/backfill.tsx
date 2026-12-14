import { useContext, useState } from "react";
import { sessionContext } from "../access";
import { number, statusLabel, time, useFeed, type Checkpoint, type ImportFeed, type ImportProgress, type LocalCheckpoint } from "../feeds";
import { FeedStatus, Metrics } from "../shared";
import { TimingLink } from "./timing";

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

export function BackfillSection() {
	const imports = useFeed<ImportFeed>("imports", useContext(sessionContext));
	return <>
		<TimingLink />
		<BackfillView imports={imports.data} importStatus={imports.status} />
	</>;
}

export function BackfillView({ imports, importStatus }: { imports?: ImportFeed; importStatus?: string }) {
	return <>
		{imports?.maintenance && <Maintenance data={imports.maintenance} />}
		<Imports data={imports} status={importStatus} />
	</>;
}
