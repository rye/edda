import { memo, useContext, useState } from "react";
import { sessionContext } from "../access";
import { duration, RESUME_WAIT_MS } from "../eddn-health";
import { bytes, number, statusLabel, useFeed, type Checkpoint, type ImportFeed, type ImportProgress, type LocalCheckpoint, type SpanshChain } from "../feeds";
import { Ago, Badge, Chip, Empty, Facts, Meter, Panel, type Fact, type Tone } from "../ui";
import { Alerts } from "./alerts";
import styles from "./backfill.module.css";
import { moment, useClock } from "./eddn-health";
import { FeedNotice, since, Updated } from "./freshness";
import { busyNote, isBusy, isHandling, reviewSpansh, stateLabel, tierLabel, type SpanshInput } from "./maintenance";
import reports from "./report.module.css";
import { TimingLink } from "./timing";

const byName = (a: string, b: string) => a.localeCompare(b);
const count = (value: Parameters<typeof number>[0]) => value == null ? undefined : number(value);

const ImportFacts = ({ sample }: { sample: Checkpoint }) => <Facts min="7rem" facts={[
	["Records read", count(sample.ordinal)], ["Records per second", count(sample.items_per_second)], ["In scope", count(sample.selected)],
	["Outside scope", count(sample.outside)], ["Deferred", count(sample.deferred)], ["Future patches skipped", count(sample.skipped_future_patches)],
]} />;

const classificationLabels: Record<string, string> = {
	// The feed also calls an import active for 30 minutes after its last sample.
	active: "Recently active", complete: "Complete", superseded: "Superseded", stopped: "Stopped",
};
const tones: Record<string, Tone> = { active: "accent", complete: "ok", stopped: "warn" };
const finishedKey = "edda-backfill-show-finished";

/** Imports without a classification (older feeds) stay visible as active. */
export const isActive = (item: ImportProgress) => (item.classification ?? "active") === "active";

function DatabaseImport({ item }: { item: ImportProgress }) {
	const { latest, classification } = item;
	const state = classification ? classificationLabels[classification] ?? classification : latest.complete ? "Complete" : "Incomplete";
	const position = latest.source_position == null ? null : BigInt(latest.source_position);
	const total = latest.source_total == null ? null : BigInt(latest.source_total);
	const progress = position != null && total != null && total > 0n && position >= 0n && position <= total
		? Number(position * 10000n / total) / 100 : undefined;
	const remaining = latest.complete || latest.eta_seconds == null ? undefined : Number(latest.eta_seconds);
	return <article className={styles.item} data-import data-classification={classification}>
		<header>
			<h3>{item.source}</h3><Badge tone={classification ? tones[classification] : "quiet"}>{state}</Badge>
			<p>First report <Ago time={item.first_observed_at} />, latest <Ago time={latest.observed_at} /></p>
		</header>
		<Meter label="Read so far" value={progress} text={progress === undefined ? undefined : `${progress.toFixed(1)}%`} />
		{remaining !== undefined && <p className={reports.note}>About {duration(remaining)} left at the last sample's speed.</p>}
		<ImportFacts sample={latest} />
		<p className={reports.quiet}>{item.root} · {item.scope_hash}</p>
	</article>;
}

function LocalImport({ item }: { item: LocalCheckpoint }) {
	const state = item.restarted ? "Restarted" : item.status !== "available" ? statusLabel(item.status)
		: item.complete === true ? "Complete" : item.complete === false ? "Incomplete" : "Completion unknown";
	return <article className={styles.item} data-checkpoint>
		<header><h3>{item.name}</h3><Badge tone={item.complete === true ? "ok" : "quiet"}>{state}</Badge><p>Changed <Ago time={item.modified_at_unix} unknown="at an unknown time" /></p></header>
		<ImportFacts sample={item} />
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
	return <Panel title="Imports" note={<><Updated data={data} />{data?.database_bytes != null && <>. The database had {bytes(data.database_bytes)}.</>}</>}
		actions={<Chip pressed={showFinished} disabled={!finished.length} onClick={toggleFinished}>
			{showFinished ? "Hide" : "Show"} finished imports ({finished.length})</Chip>}>
		<div className={reports.stack}>
			<FeedNotice data={data} status={status} subject="The import report" />
			{rows.map(item => <DatabaseImport key={key(item)} item={item} />)}
			{local && local.imports.length > 0 && <h3>Checkpoints on this server</h3>}
			{local?.imports.map(item => <LocalImport key={item.name} item={item} />)}
			{local?.truncated && <p className={reports.quiet}>There are more checkpoints than this page lists.</p>}
			{local && !["available", "not_configured", "missing"].includes(local.status) && <p className={reports.quiet}>Checkpoints on this server: {statusLabel(local.status)}.</p>}
			{data && !rows.length && !local?.imports.length && <Empty title={finished.length ? "No import is running" : "No import has reported yet"} icon="clock">
				{finished.length ? "The finished ones are behind the button above." : "An import appears here as soon as it starts."}</Empty>}
		</div>
	</Panel>;
});

const baselineLabels: Record<string, string> = {
	anchored: "Complete since the full import", "baseline incomplete": "The full import is not complete", unanchored: "No full import",
};

const baselineLabel = ({ anchor, baseline_status }: SpanshChain) =>
	anchor && baseline_status !== "anchored" ? "Gaps after the full import" : baselineLabels[baseline_status] ?? baseline_status;

function Maintenance({ linked, ...input }: SpanshInput & { linked?: boolean }) {
	const { checking, alerts } = reviewSpansh(input);
	const data = input.imports?.maintenance;
	return <Panel title="Scheduled updates">
		<div className={reports.stack}>
			{checking && <p role="status">Checking…</p>}
			<Alerts alerts={alerts} linked={linked} here="backfill" />
			{data && <Report data={data} />}
		</div>
	</Panel>;
}

function Report({ data }: { data: NonNullable<ImportFeed["maintenance"]> }) {
	const chain = data.chain_state?.chain;
	const update = isHandling(data) ? "Current update" : "Last update";
	return <>
		<p className={reports.lead}>{stateLabel(data)}</p>
		{isBusy(data) && <p className={reports.quiet}>{busyNote}</p>}
		<Facts facts={[
			["Next check", since(data.next_poll) ?? "Not planned"],
			["Covered until", since(chain?.covered_until)],
			["Coverage", data.chain_state?.broken_chain ? "Broken" : chain ? baselineLabel(chain) : undefined],
			[update, data.tier ? tierLabel(data.tier) : "None"], ...data.last_modified ? [["Its data ends", since(data.last_modified)] satisfies Fact] : [],
			...data.bytes == null ? [] : [["Its size", bytes(data.bytes)] satisfies Fact], ...data.ordinal == null ? [] : [["Records read", count(data.ordinal)] satisfies Fact],
		]} />
		<details>
			<summary>Details</summary>
			<Facts min="16rem" facts={[
				["Next check", moment(data.next_poll)], ["Covered until", moment(chain?.covered_until)], ["Data until", moment(data.last_modified)],
				["Version tag (ETag)", data.etag], ["Lease holder", data.lease_holder],
			]} />
		</details>
	</>;
}

export function BackfillSection() {
	const imports = useFeed<ImportFeed>("imports", useContext(sessionContext));
	const { now, resumed } = useClock();
	return <>
		<BackfillView imports={imports.data} importStatus={imports.status} now={now} resumed={now - resumed < RESUME_WAIT_MS} linked />
		<TimingLink />
	</>;
}

/** `linked` needs a router. */
export function BackfillView({ now = Date.now(), ...input }: Partial<SpanshInput> & { linked?: boolean }) {
	return <>
		<Maintenance {...input} now={now} />
		<Imports data={input.imports} status={input.importStatus} />
	</>;
}
