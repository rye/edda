import { workerKey, type Assessment } from "../eddn-health";
import { classes, isHandled, KIND_LIMIT, OTHER, readOutcomes, share, summarize, why, type Group, type Kind, type Outcomes } from "../eddn-outcomes";
import { bytes, number, type EddnWorker } from "../feeds";
import { Metrics } from "../shared";
import { ago, moment, name } from "./eddn-health";

const count = (value: bigint) => number(value.toString());
const nameOf = (value?: string) => value === OTHER ? "Other kinds" : value ?? "—";

/** Marks rejected messages by shape as well as by color. */
const warning = <svg className="outcome-warning" viewBox="0 0 24 24" aria-hidden="true">
	<path className="shape" d="M12 2.5 22.5 21h-21Z" /><path d="M12 9.5v5M12 17.4v.2" />
</svg>;

/** A small group keeps a visible width. The figures beneath name every part. */
function Bar({ groups, total }: { groups: Group[]; total: bigint }) {
	return <div className="outcome-bar" aria-hidden="true">{groups.filter(group => group.count > 0n).map(group =>
		<span key={`${group.id}:${group.label}`} className={`outcome-${group.id}`} style={{ flexGrow: Number(group.count * 100_000n / total) + 1 }}
			title={`${group.label}: ${count(group.count)} (${share(group.count, total)})`} />)}</div>;
}

function Totals({ groups, total, attention }: Outcomes & { attention: boolean }) {
	return <>
		{total > 0n && <Bar groups={groups} total={total} />}
		<dl className="health-figures outcome-figures">{groups.map(group => <div key={`${group.id}:${group.label}`}>
			<dt><span className={`outcome-key outcome-${group.id}`} aria-hidden="true" />
				{group.id === "unknown" ? <code>{group.label}</code> : group.label}</dt>
			<dd className="figure-value">{group.id === "rejected" && attention && warning}{count(group.count)}</dd>
			<dd className="figure-note">{group.count > 0n && `${share(group.count, total)}. `}{group.note}</dd>
		</div>)}</dl>
	</>;
}

const Incomplete = () =>
	<p className="resolution">The worker lists at most {KIND_LIMIT} kinds, those with the most kept messages, so some may be missing here.</p>;

// Explicit roles keep the table's structure where narrow pages lay its rows out as blocks.
function KindTable({ kinds, label }: { kinds: Kind[]; label: string }) {
	return <div className="outcome-frame" tabIndex={0} role="region" aria-label={label}>
		<table className="outcome-kinds" role="table">
			<thead role="rowgroup"><tr role="row">
				{["Schema", "Event", "Why"].map(heading => <th key={heading} scope="col" role="columnheader">{heading}</th>)}
				{["Messages", "Kept"].map(heading => <th key={heading} scope="col" role="columnheader" className="num">{heading}</th>)}
				<th scope="col" role="columnheader">Last seen</th>
			</tr></thead>
			<tbody role="rowgroup">{kinds.map((kind, index) => <tr key={index} role="row">
				<th scope="row" role="rowheader" data-label="Schema">{nameOf(kind.schema)}</th>
				<td role="cell" data-label="Event">{nameOf(kind.event)}</td>
				<td role="cell" data-label="Why" className="why" title={kind.classification}>{why(kind)}</td>
				<td role="cell" data-label="Messages" className="num">{count(kind.messages)}</td>
				<td role="cell" data-label="Kept" className="num">{count(kind.held)}</td>
				<td role="cell" data-label="Last seen" className="seen">{moment(kind.lastAt)}</td>
			</tr>)}</tbody>
		</table>
	</div>;
}

function Details({ outcomes, worker }: { outcomes: Outcomes; worker: string }) {
	const { trackedFrom, untracked, held, heldBytes, counts, kinds, truncated } = outcomes;
	const handled = kinds.filter(kind => isHandled(kind.classification));
	return <details>
		<summary>Details</summary>
		<Metrics values={[
			["Worker", worker],
			["Counted from message", trackedFrom === undefined ? "—" : count(trackedFrom)],
			["Kept for replay", `${count(held)} · ${bytes(heldBytes.toString())}`],
			["Without a recorded outcome", count(untracked)],
		]} />
		<p>Each message counts once, from the message above on. A replay moves a message to its new outcome, so a total can go down.</p>
		<h3>Messages by class</h3>
		<table className="outcome-classes">
			<thead><tr><th scope="col">Outcome and class</th><th scope="col" className="num">Messages</th></tr></thead>
			<tbody>{[...counts].map(([name, messages]) => <tr key={name}>
				<th scope="row">{classes.get(name)?.label ?? "Not known to this page"} <code>{name}</code></th><td className="num">{count(messages)}</td>
			</tr>)}</tbody>
		</table>
		{handled.length > 0 && <>
			<h3>Kinds that were handled or are not for live data</h3>
			{truncated && <Incomplete />}
			<KindTable kinds={handled} label="Handled message kinds" />
		</>}
	</details>;
}

function Rejections({ rejections }: Pick<Outcomes, "rejections">) {
	const hint = <p>To list the errors of rejected messages, run <code>eddington galaxy --root &lt;spool&gt; replay --errors</code> on the worker's host.</p>;
	if (!rejections) return hint;
	const { held, sample } = rejections;
	const incomplete = BigInt(sample.length) < held;
	return <>
		<h3>Why messages were rejected</h3>
		{incomplete && <p className="resolution">Showing {sample.length} of {count(held)} kept rejections. The worker samples up to 12 across reports.</p>}
		{sample.length > 0 && <div className="outcome-frame" tabIndex={0} role="region" aria-label="Kept rejections">
			<table className="outcome-kinds" role="table">
				<thead role="rowgroup"><tr role="row">
					{["Message", "Event", "Why", "Recorded"].map(title => <th key={title} scope="col" role="columnheader">{title}</th>)}
				</tr></thead>
				<tbody role="rowgroup">{sample.map(row => <tr key={row.sequence.toString()} role="row">
					<th scope="row" role="rowheader" data-label="Message">{row.sequence.toString()}</th>
					<td role="cell" data-label="Event">{nameOf(row.event)} · {nameOf(row.schema)}</td>
					<td role="cell" data-label="Why" className="why">{row.explanation ?? "Unclassified error"}</td>
					<td role="cell" data-label="Recorded" className="seen">{moment(row.recordedAt)}</td>
				</tr>)}</tbody>
			</table>
		</div>}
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
	return <>
		{stale && <h3 className="health-scope">As of the last report{sampleAge !== undefined && `, ${ago(sampleAge)}`}</h3>}
		<p className="outcome-lead">{attention && warning}<strong>{headline}</strong> {rest}</p>
		{attention && <Rejections rejections={outcomes.rejections} />}
		{kept && <p>{kept}</p>}
		<Totals {...outcomes} attention={attention} />
		{untracked > 0n && <p className="resolution">Not in these totals: {count(untracked)} {untracked === 1n ? "message" : "messages"} in the spool without a recorded outcome.</p>}
		{(unhandled > 0n || listed.length > 0) && <>
			<h3>Unhandled kinds{listed.length > 0 && ` · ${number(listed.length)} listed`}</h3>
			{truncated && <Incomplete />}
			{listed.length > 0 ? <KindTable kinds={listed} label="Unhandled message kinds" />
				: <p className="resolution">The worker's list of kinds does not include them.</p>}
		</>}
		<Details outcomes={outcomes} worker={name(worker!)} />
	</>;
}

/** What became of the messages of the worker that the health card shows. */
export function OutcomesCard({ result }: { result: Assessment }) {
	const { worker, live = 0, checking } = result;
	const reading = worker && readOutcomes(worker.outcomes);
	return <section className="panel outcomes" aria-labelledby="eddn-outcomes-heading">
		<h2 id="eddn-outcomes-heading">What became of captured messages</h2>
		{worker && live > 1 && <p className="health-scope">Showing <strong>{name(worker)}</strong>, the same worker as above.</p>}
		{reading?.outcomes ? <Figures outcomes={reading.outcomes} result={result} />
			: <p>{reading ? <><strong>Unavailable.</strong> {reading.unavailable}</>
				: checking ? "Waiting for the first status report."
				: <><strong>Unavailable.</strong> There is no worker status to read. EDDN capture health, above, says why.</>}</p>}
	</section>;
}

function OtherOutcomes({ result }: { result: Assessment & { worker: EddnWorker } }) {
	const { outcomes, unavailable } = readOutcomes(result.worker.outcomes);
	if (outcomes && !summarize(outcomes).attention) return null;
	const title = `What became of messages captured by ${name(result.worker)}`;
	return <section className="panel outcomes" aria-label={title}>
		<h2>{title}</h2>
		<p className="health-scope">Another live worker, shown because {outcomes ? "rejected messages are, or may be, still kept" : "its outcomes cannot be read"}.</p>
		{outcomes ? <Figures outcomes={outcomes} result={result} /> : <p><strong>Unavailable.</strong> {unavailable}</p>}
	</section>;
}

/** The outcomes of each further live worker that Maintenance has an alert about. */
export const OtherOutcomesCards = ({ result: { others = [] } }: { result: Assessment }) => others.map(({ verdict, ...other }) =>
	verdict && <OtherOutcomes key={workerKey(other.worker)} result={{ ...other, verdict }} />);
