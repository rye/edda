import { useContext, useEffect, useState, type ReactNode } from "react";
import { sessionContext } from "../access";
import { useCaptureStatus, type CaptureSnapshot } from "../capture-status";
import { assess, duration, percent, remember, verdictLabels, workerKey,
	type Assessment, type History, type Verdict } from "../eddn-health";
import { bytes, number, time, useFeed, type EddnStatusFeed, type Numeric } from "../feeds";
import { Metrics } from "../shared";

// Kept outside the component so the trend survives a change of section.
let history: History = new Map();

/** Each verdict has its own shape, so color is never the only signal. */
const shapes: Record<Verdict, ReactNode> = {
	healthy: <><circle cx="12" cy="12" r="10" /><path d="m7.5 12.5 3 3 6-6.5" /></>,
	behind: <><path className="shape" d="M12 2.5 22.5 21h-21Z" /><path d="M12 9.5v5M12 17.4v.2" /></>,
	"not-capturing": <><path className="shape" d="M8 2h8l6 6v8l-6 6H8l-6-6V8Z" /><path d="m8.5 8.5 7 7m0-7-7 7" /></>,
	unknown: <><circle className="open" cx="12" cy="12" r="9.5" /><path d="M9.2 9.6a2.8 2.8 0 1 1 4 2.6c-.8.4-1.2.9-1.2 1.8M12 17v.2" /></>,
};

const moment = (value?: string | null) => value ? time(Date.parse(value) / 1000) : "—";
const ago = (seconds?: number) => seconds === undefined ? "—" : `${duration(seconds)} ago`;
const rate = (value: number) => number(value, value < 10 ? 1 : 0);
const size = (value?: Numeric) => value == null ? "—" : bytes(value);

function Figure({ label, value, title, children }: { label: string; value: string; title?: string; children: ReactNode }) {
	return <div><dt>{label}</dt><dd className="figure-value" title={title}>{value}</dd><dd className="figure-note">{children}</dd></div>;
}

function backlogNote({ age, pending, trend }: NonNullable<Assessment["backlog"]>) {
	const held = pending === 0n ? "Nothing is waiting." : `${age < 1 ? "Under a second" : `About ${duration(age)}`} of traffic.`;
	if (!trend) return pending === 0n ? held : `${held} The direction is known after 20 seconds of reports.`;
	const direction = trend.direction === "draining" && pending > 0n ? `Draining, done in about ${duration(trend.clears!)}`
		: trend.direction === "growing" ? "Growing" : "Steady";
	return `${held} ${direction}: ${rate(trend.arrival)} arriving and ${rate(trend.processing)} processed per second.`;
}

function dropsNote({ drops, recentDrops }: Assessment) {
	const expected = "Messages that arrived but were not saved since the listener started. 0 is expected.";
	if (!drops || !recentDrops) return expected;
	return `${expected} ${recentDrops.count === 0n ? "None" : number(recentDrops.count.toString())} in the last ${duration(recentDrops.seconds)}.`;
}

function Details({ result, feed }: { result: Assessment; feed?: EddnStatusFeed }) {
	const { worker } = result;
	if (!worker) return null;
	const { listener } = worker;
	const spool = worker.outcomes?.spool;
	const others = (feed?.workers ?? []).filter(other => workerKey(other) !== workerKey(worker));
	return <details>
		<summary>Details</summary>
		<Metrics values={[
			["Worker", `${worker.host}:${worker.root}`],
			["Worker started", moment(worker.started_at)],
			["Processed through", number(worker.ack)],
			["Saved through", number(worker.captured_through)],
			...(listener ? [
				["Listener started", moment(listener.started_at)],
				["EDDN endpoint", listener.endpoint ?? "—"],
				["Receive buffer", `${size(listener.channel_depth_bytes)} of ${size(listener.channel_byte_limit)}`],
				["Receive buffer peak", size(listener.channel_high_water_bytes)],
				["Slowest save", listener.max_receive_to_durable_ms == null ? "—" : `${number(listener.max_receive_to_durable_ms)} ms`],
				["Last batch", listener.last_batch_records == null ? "—" : `${number(listener.last_batch_records)} messages`],
			] satisfies [string, string][] : []),
			...(spool?.file_bytes != null ? [["Spool file size", size(spool.file_bytes)]] satisfies [string, string][] : []),
		]} />
		{others.length > 0 && <>
			<h3>Other workers</h3>
			<ul>{others.map(other => <li key={workerKey(other)}>
				{other.host}:{other.root} · reported {ago(other.sample_age_seconds)} · {number(other.pending)} waiting
			</li>)}</ul>
		</>}
	</details>;
}

/** Capture hosted by the Rust API. Absent when capture runs elsewhere. */
function HostedCapture({ capture, retrying }: { capture: CaptureSnapshot; retrying?: boolean }) {
	const state = capture.failed ? "Capture failed" : capture.connected ? "Connected"
		: capture.running ? "Connecting or draining" : "Stopped";
	return <details className="hosted-capture">
		<summary>Capture on this server</summary>
		<Metrics values={[
			["Connection", `${state}${retrying ? " · status retrying" : ""}`],
			["Last frame", capture.last_frame_at ? moment(capture.last_frame_at) : "Waiting for first frame"],
			["Buffered bytes", number(capture.channel_depth_bytes)],
			["Loss and reconnect events", number(capture.loss_events)],
			["Lost on receive, all restarts", number(capture.dropped_messages)],
			["Restarts", number(capture.restarts)],
			["Next retry", moment(capture.next_retry_at)],
		]} />
		{capture.last_error && <p>Last error: {capture.last_error}</p>}
	</details>;
}

export function HealthCard({ result, feed, capture, retrying }: {
	result: Assessment; feed?: EddnStatusFeed; capture?: CaptureSnapshot | null; retrying?: boolean;
}) {
	const { verdict, reason, notes, worker, sampleAge, savedAge, backlog, drops, spool } = result;
	return <section className={`panel health verdict-${verdict}`} aria-labelledby="eddn-health-heading">
		<h2 id="eddn-health-heading">EDDN capture health</h2>
		<div className="verdict">
			<svg viewBox="0 0 24 24" aria-hidden="true">{shapes[verdict]}</svg>
			<div>
				{/* Only the verdict is live, so a poll that changes a number is not announced. */}
				<p className="verdict-label" role="status"><span className="visually-hidden">EDDN capture: </span>{verdictLabels[verdict]}</p>
				<p>{reason}</p>
				{notes.map(note => <p key={note} className="verdict-note">{note}</p>)}
			</div>
		</div>
		{worker && <dl className="health-figures">
			<Figure label="Last saved message" value={ago(savedAge)} title={moment(worker.listener?.last_durable_at)}>
				When EDDN last delivered a message that was saved. Normally under a minute.
			</Figure>
			<Figure label="Waiting to be processed" value={backlog ? number(backlog.pending.toString()) : "—"}>
				Saved messages the worker has not stored in the database yet. {backlog && backlogNote(backlog)}
			</Figure>
			<Figure label="Lost on receive" value={drops === undefined ? "—" : number(drops.toString())}>{dropsNote(result)}</Figure>
			<Figure label="Worker reported" value={ago(sampleAge)} title={moment(worker.updated_at)}>
				When the worker last published these numbers. Normally every 15 seconds or less.
			</Figure>
			{spool && <Figure label="Spool usage" value={percent(spool.usage)} title={`${bytes(spool.bytes)} of ${bytes(spool.quota)}`}>
				Space used for saved messages, {bytes(spool.bytes)} of {bytes(spool.quota)}. Normally 40–50%.
			</Figure>}
		</dl>}
		<Details result={result} feed={feed} />
		{capture && <HostedCapture capture={capture} retrying={retrying} />}
	</section>;
}

/** Judges EDDN capture from the worker's published status and this page's recent samples. */
export function EddnHealth() {
	const credentials = useContext(sessionContext);
	const { data, status } = useFeed<EddnStatusFeed>("eddn-status", credentials);
	const { capture, retrying } = useCaptureStatus(credentials);
	const [now, setNow] = useState(Date.now);
	useEffect(() => {
		const timer = setInterval(() => setNow(Date.now()), 1000);
		return () => clearInterval(timer);
	}, []);
	// Safe during render: repeating a sample changes nothing.
	if (data?.workers) history = remember(history, data.workers);
	return <HealthCard result={assess(history, { feed: data, error: status, capture, now })} feed={data} capture={capture} retrying={retrying} />;
}
