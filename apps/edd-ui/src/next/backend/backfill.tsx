import { memo, useContext, useState } from "react";
import { sessionContext } from "../access";
import { duration, RESUME_WAIT_MS } from "../eddn-health";
import { bytes, number, statusLabel, time, useFeed, type Checkpoint, type ImportFeed, type ImportProgress, type LocalCheckpoint, type SpanshChain } from "../feeds";
import { FeedStatus, Metrics } from "../shared";
import { Alerts } from "./alerts";
import { moment, useClock } from "./eddn-health";
import { busyNote, isBusy, isHandling, reviewSpansh, stateLabel, tierLabel, type SpanshInput } from "./maintenance";
import { TimingLink } from "./timing";

const byName = (a: string, b: string) => a.localeCompare(b);

function ImportMetrics({ sample }: { sample: Checkpoint }) {
	return <Metrics values={[
		["Records read", number(sample.ordinal)], ["In scope", number(sample.selected)],
		["Outside scope", number(sample.outside)], ["Deferred", number(sample.deferred)],
		["Future patches skipped", number(sample.skipped_future_patches)], ["Records per second", number(sample.items_per_second)],
	]} />;
}

const classificationLabels: Record<string, string> = {
	// The feed also calls an import active for 30 minutes after its last sample.
	active: "Recently active", complete: "Complete", superseded: "Superseded", stopped: "Stopped",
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
	const range = `${moment(item.first_observed_at)} → ${moment(latest.observed_at)}`;
	const remaining = latest.complete || latest.eta_seconds == null ? undefined : Number(latest.eta_seconds);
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
		{remaining !== undefined && <p className="caption">About {duration(remaining)} left at the last sample's speed</p>}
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

/** Kept from rendering at each tick of the clock that the report above it needs. */
const Imports = memo(function Imports({ data, status }: { data?: ImportFeed; status?: string }) {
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
		<p className="caption">Database size at last report · {data?.database_bytes == null ? "—" : bytes(data.database_bytes)}</p>
		<p className="caption">{local && `Local checkpoints · ${statusLabel(local.status)}${local.truncated ? " · Listing truncated" : ""}`}</p>
		<button type="button" className="finished-toggle" aria-pressed={showFinished} disabled={!finished.length}
			onClick={toggleFinished}>
			{showFinished ? "Hide" : "Show"} finished imports ({finished.length})
		</button>
		<div className="import-list">
			{rows.map(item => <DatabaseImport key={key(item)} item={item} />)}
			{local?.imports.map(item => <LocalImport key={item.name} item={item} />)}
			{!rows.length && !local?.imports.length && <p className="empty">{finished.length ? "No recently active imports" : "No import samples"}</p>}
		</div>
	</section>;
});

const baselineLabels: Record<string, string> = {
	anchored: "Connected to a baseline", "baseline incomplete": "Baseline incomplete", unanchored: "No baseline",
};

function baselineLabel({ anchor, baseline_status }: SpanshChain) {
	return anchor && baseline_status !== "anchored" ? "Gaps after the full dump" : baselineLabels[baseline_status] ?? baseline_status;
}

function Maintenance({ linked, ...input }: SpanshInput & { linked?: boolean }) {
	const { checking, alerts } = reviewSpansh(input);
	const data = input.imports?.maintenance;
	return <section className="panel" aria-labelledby="maintenance-heading">
		<h2 id="maintenance-heading">Spansh maintenance</h2>
		{checking && <p role="status">Checking…</p>}
		<Alerts alerts={alerts} linked={linked} here="backfill" />
		{data && <Report data={data} />}
	</section>;
}

function Report({ data }: { data: NonNullable<ImportFeed["maintenance"]> }) {
	const chain = data.chain_state?.chain;
	const update = isHandling(data) ? "Current update" : "Last update";
	return <>
		{isBusy(data) && <p className="caption">{busyNote}</p>}
		<Metrics values={[
			["State at last report", stateLabel(data)], ["Next check", moment(data.next_poll)],
			["Covered until", moment(chain?.covered_until)],
			["Coverage", data.chain_state?.broken_chain ? "Broken" : chain ? baselineLabel(chain) : "—"],
			[update, data.tier ? tierLabel(data.tier) : "—"], [`${update} data until`, moment(data.last_modified)],
			[`${update} size`, data.bytes == null ? "—" : bytes(data.bytes)], [`${update} records read`, number(data.ordinal)],
		]} />
		<details>
			<summary>Details</summary>
			<Metrics values={[["Version tag (ETag)", data.etag ?? "—"], ["Lease holder", data.lease_holder ?? "—"]]} />
		</details>
	</>;
}

export function BackfillSection() {
	const imports = useFeed<ImportFeed>("imports", useContext(sessionContext));
	const { now, resumed } = useClock();
	return <>
		<TimingLink />
		<BackfillView imports={imports.data} importStatus={imports.status} now={now} resumed={now - resumed < RESUME_WAIT_MS} linked />
	</>;
}

/** `linked` needs a router. */
export function BackfillView({ now = Date.now(), ...input }: Partial<SpanshInput> & { linked?: boolean }) {
	return <div className="backfill">
		<Maintenance {...input} now={now} />
		<Imports data={input.imports} status={input.importStatus} />
	</div>;
}
