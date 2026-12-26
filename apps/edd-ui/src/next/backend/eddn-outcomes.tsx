import { workerKey, type Assessment } from "../eddn-health";
import { classes as classInfo, isHandled, KIND_LIMIT, OTHER, readOutcomes, share, summarize, why, type Group, type Kind, type Outcomes, type Rejection } from "../eddn-outcomes";
import { bytes, number, type EddnWorker } from "../feeds";
import { Ago, classes, Facts, Icon, Panel, Table, type Column } from "../ui";
import { ago, name } from "./eddn-health";
import styles from "./eddn-outcomes.module.css";
import reports from "./report.module.css";

const count = (value: bigint) => number(value.toString());
const nameOf = (value?: string) => value === OTHER ? "Other kinds" : value ?? "Not given";

/** Marks rejected messages by shape as well as by color. */
const warning = <span className={styles.warning} data-warning><Icon name="warning" /></span>;

/** A small group keeps a visible width. The figures beneath name every part. */
function Bar({ groups, total }: { groups: Group[]; total: bigint }) {
	return <div className={styles.bar} aria-hidden="true">{groups.filter(group => group.count > 0n).map(group =>
		<span key={`${group.id}:${group.label}`} data-outcome={group.id} style={{ flexGrow: Number(group.count * 100_000n / total) + 1 }}
			title={`${group.label}: ${count(group.count)} (${share(group.count, total)})`} />)}</div>;
}

function Totals({ groups, total, attention }: Outcomes & { attention: boolean }) {
	return <div>
		{total > 0n && <Bar groups={groups} total={total} />}
		<dl className={styles.totals}>{groups.map(group => <div key={`${group.id}:${group.label}`}>
			<dt><i data-outcome={group.id} aria-hidden="true" />{group.id === "unknown" ? <code>{group.label}</code> : group.label}</dt>
			<dd>{group.id === "rejected" && attention && warning}{count(group.count)}</dd>
			<dd>{group.count > 0n && `${share(group.count, total)}. `}{group.note}</dd>
		</div>)}</dl>
	</div>;
}

const Incomplete = () =>
	<p className={reports.quiet}>The worker lists at most {KIND_LIMIT} kinds, those with the most kept messages, so some may be missing here.</p>;

const kindColumns: Column<Kind>[] = [
	{ id: "event", label: "Message", value: kind => nameOf(kind.event), cell: kind => <>{nameOf(kind.event)}<small className={styles.schema}>{nameOf(kind.schema)}</small></> },
	{ id: "why", label: "Why", wrap: true, value: why, cell: kind => <span title={kind.classification}>{why(kind)}</span> },
	{ id: "messages", label: "Messages", end: true, descending: true, value: kind => kind.messages.toString(), cell: kind => count(kind.messages) },
	{ id: "held", label: "Kept", end: true, descending: true, value: kind => kind.held.toString(), cell: kind => count(kind.held) },
	{ id: "last", label: "Last seen", descending: true, value: kind => kind.lastAt, cell: kind => <Ago time={kind.lastAt} /> },
];
const KindTable = ({ kinds, label }: { kinds: Kind[]; label: string }) =>
	<Table label={label} columns={kindColumns} rows={kinds} rowKey={kind => JSON.stringify([kind.schema, kind.event, kind.classification, kind.reason])} limit={8} />;

function Details({ outcomes, worker }: { outcomes: Outcomes; worker: string }) {
	const { trackedFrom, untracked, held, heldBytes, counts, kinds, truncated } = outcomes;
	const handled = kinds.filter(kind => isHandled(kind.classification));
	return <details>
		<summary>Details</summary>
		<Facts min="12rem" facts={[
			["Worker", worker],
			["Counted from message", trackedFrom === undefined ? undefined : count(trackedFrom)],
			["Kept for replay", `${count(held)} · ${bytes(heldBytes.toString())}`],
			["Without a recorded outcome", count(untracked)],
		]} />
		<p className={reports.quiet}>Each message counts once, from the message above on. A replay moves a message to its new outcome, so a total can go down.</p>
		<h3>Messages by class</h3>
		<table className={styles.classes}>
			<thead><tr><th scope="col">Outcome and class</th><th scope="col">Messages</th></tr></thead>
			<tbody>{[...counts].map(([name, messages]) => <tr key={name}>
				<th scope="row">{classInfo.get(name)?.label ?? "Not known to this page"} <code>{name}</code></th><td>{count(messages)}</td>
			</tr>)}</tbody>
		</table>
		{handled.length > 0 && <>
			<h3>Kinds that were handled or are not for live data</h3>
			{truncated && <Incomplete />}
			<KindTable kinds={handled} label="Handled message kinds" />
		</>}
	</details>;
}

const rejectionColumns: Column<Rejection>[] = [
	{ id: "event", label: "Message", cell: row => <>{nameOf(row.event)}<small className={styles.schema}>{nameOf(row.schema)}</small></> },
	{ id: "why", label: "Why", wrap: true, cell: row => row.explanation ?? "Unclassified error" },
	{ id: "recorded", label: "Recorded", cell: row => <Ago time={row.recordedAt} /> },
	{ id: "sequence", label: "Number", end: true, cell: row => row.sequence.toString() },
];

function Rejections({ rejections }: Pick<Outcomes, "rejections">) {
	const hint = <p>To list the errors of rejected messages, run <code>eddington galaxy --root &lt;spool&gt; replay --errors</code> on the worker's host.</p>;
	if (!rejections) return hint;
	const { held, sample } = rejections;
	const incomplete = BigInt(sample.length) < held;
	return <>
		<h3>Why messages were rejected</h3>
		{incomplete && <p className={reports.quiet}>Showing {sample.length} of {count(held)} kept rejections. The worker samples up to 12 across reports.</p>}
		{sample.length > 0 && <Table label="Kept rejections" columns={rejectionColumns} rows={sample} rowKey={row => row.sequence.toString()} />}
		{(incomplete || sample.some(row => !row.explanation)) && <details>
			<summary>Inspect original errors on the worker</summary>
			{hint}
		</details>}
	</>;
}

function Figures({ outcomes, result: { worker, stale, sampleAge } }: { outcomes: Outcomes; result: Assessment }) {
	const { headline, rest, kept, attention, unhandled } = summarize(outcomes, stale);
	const { untracked, kinds, truncated } = outcomes;
	// Rejected kinds are few and need a look, so the many unsupported ones must not push them out of view.
	const rejected = ({ classification }: Kind) => classification === "rejected";
	const listed = kinds.filter(kind => !isHandled(kind.classification)).sort((a, b) => Number(rejected(b)) - Number(rejected(a)));
	return <div className={reports.stack}>
		{stale && <h3>As of the last report{sampleAge !== undefined && `, ${ago(sampleAge)}`}</h3>}
		<div><p className={classes(reports.lead, styles.lead)}>{attention && warning}{headline}</p> <p className={reports.note}>{rest}</p></div>
		<Totals {...outcomes} attention={attention} />
		{attention && <Rejections rejections={outcomes.rejections} />}
		{kept && <p className={reports.note}>{kept}</p>}
		{untracked > 0n && <p className={reports.quiet}>Not in these totals: {count(untracked)} {untracked === 1n ? "message" : "messages"} in the spool without a recorded outcome.</p>}
		{(unhandled > 0n || listed.length > 0) && <>
			<h3>Kinds that could not be used{listed.length > 0 && ` · ${number(listed.length)} listed`}</h3>
			{truncated && <Incomplete />}
			{listed.length > 0 ? <KindTable kinds={listed} label="Unhandled message kinds" />
				: <p className={reports.quiet}>The worker's list of kinds does not include them.</p>}
		</>}
		<Details outcomes={outcomes} worker={name(worker!)} />
	</div>;
}

/** What became of the messages of the worker that the health card shows. */
export function OutcomesCard({ result }: { result: Assessment }) {
	const { worker, live = 0, checking } = result;
	const reading = worker && readOutcomes(worker.outcomes);
	return <Panel title="What became of the messages" note={worker && live > 1 && <>Showing <strong>{name(worker)}</strong>, the same worker as above.</>}>
		{reading?.outcomes ? <Figures outcomes={reading.outcomes} result={result} />
			: <p className={reports.note}>{reading ? <><strong>Unavailable.</strong> {reading.unavailable}</>
				: checking ? "Waiting for the first status report."
				: <><strong>Unavailable.</strong> No worker reports, so nobody knows. The top of this page says why.</>}</p>}
	</Panel>;
}

function OtherOutcomes({ result }: { result: Assessment & { worker: EddnWorker } }) {
	const { outcomes, unavailable } = readOutcomes(result.worker.outcomes);
	if (outcomes && !summarize(outcomes).attention) return null;
	return <Panel title={`What became of the messages of ${name(result.worker)}`}
		note={`Another live worker, shown because ${outcomes ? "rejected messages are, or may be, still kept" : "its outcomes cannot be read"}.`}>
		{outcomes ? <Figures outcomes={outcomes} result={result} /> : <p className={reports.note}><strong>Unavailable.</strong> {unavailable}</p>}
	</Panel>;
}

/** The outcomes of each further live worker that Maintenance has an alert about. */
export const OtherOutcomesCards = ({ result: { others = [] } }: { result: Assessment }) => others.map(({ verdict, ...other }) =>
	verdict && <OtherOutcomes key={workerKey(other.worker)} result={{ ...other, verdict }} />);
