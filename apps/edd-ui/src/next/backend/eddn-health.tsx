import { useContext, useEffect, useState, type ReactNode } from "react";
import { sessionContext } from "../access";
import { useCaptureStatus, type CaptureSnapshot } from "../capture-status";
import { assess, duration, FEED_STALE_SECONDS, observe, percent, RESUME_WAIT_MS, TREND_MIN_SECONDS, verdictLabels, workerKey,
	type Assessment, type Verdict } from "../eddn-health";
import { bytes, number, time, useFeed, type EddnStatusFeed, type EddnWorker, type Numeric } from "../feeds";
import { Metrics } from "../shared";

/** A longer pause between ticks means the page was hidden or the computer slept. */
const RESUME_GAP_MS = 5000;

/** Each verdict has its own shape, so color is never the only signal. */
const shapes: Record<Verdict, ReactNode> = {
	healthy: <><circle cx="12" cy="12" r="10" /><path d="m7.5 12.5 3 3 6-6.5" /></>,
	behind: <><path className="shape" d="M12 2.5 22.5 21h-21Z" /><path d="M12 9.5v5M12 17.4v.2" /></>,
	"not-capturing": <><path className="shape" d="M8 2h8l6 6v8l-6 6H8l-6-6V8Z" /><path d="m8.5 8.5 7 7m0-7-7 7" /></>,
	unknown: <><circle className="open" cx="12" cy="12" r="9.5" /><path d="M9.2 9.6a2.8 2.8 0 1 1 4 2.6c-.8.4-1.2.9-1.2 1.8M12 17v.2" /></>,
};

export const moment = (value?: string | null) => value ? time(Date.parse(value) / 1000) : "—";
export const name = ({ host, root }: EddnWorker) => `${host}:${root}`;
export const ago = (seconds?: number) => seconds === undefined ? "—" : `${duration(seconds)} ago`;
const rate = (value: number) => number(value, value < 10 ? 1 : 0);
const size = (value?: Numeric) => value == null ? "—" : bytes(value);

function Figure({ label, value, title, children }: { label: string; value: string; title?: string; children: ReactNode }) {
	return <div><dt>{label}</dt><dd className="figure-value" title={title}>{value}</dd><dd className="figure-note">{children}</dd></div>;
}

function backlogNote({ backlog, stale }: Assessment) {
	const meaning = "Saved messages the worker has not stored in the database yet.";
	if (!backlog) return meaning;
	const { age, pending, trend } = backlog;
	if (stale) return "Saved messages the worker had not stored in the database at that report. The number may have changed since.";
	const held = pending === 0n ? "Nothing is waiting." : `${age < 1 ? "Under a second" : `About ${duration(age)}`} of traffic.`;
	if (!trend) return pending === 0n ? `${meaning} ${held}` : `${meaning} ${held} The direction is known after 20 seconds of reports.`;
	const direction = trend.direction === "draining" && pending > 0n ? `Draining, done in about ${duration(trend.clears!)}`
		: trend.direction === "growing" ? "Growing" : "Steady";
	return `${meaning} ${held} ${direction}: ${rate(trend.arrival)} arriving and ${rate(trend.processing)} processed per second.`;
}

function dropsNote({ drops, recentDrops, stale }: Assessment) {
	const meaning = "Messages dropped because the receive buffer was full, since the listener started. 0 is expected. Messages missed while disconnected are not counted.";
	if (!drops || stale) return meaning;
	if (recentDrops && recentDrops.count > 0n) return `${meaning} ${number(recentDrops.count.toString())} in the last ${duration(recentDrops.seconds)}.`;
	return recentDrops && recentDrops.seconds >= TREND_MIN_SECONDS ? `${meaning} None in the last ${duration(recentDrops.seconds)}.`
		: `${meaning} Lost earlier; checking whether it is still happening.`;
}

function SavedFigure({ worker, stale, savedAge, savedBound, savedBeforeReport }: Assessment) {
	const title = moment(worker?.listener?.last_durable_at);
	if (stale) {
		return <Figure label="Last saved message" title={title}
			value={savedBeforeReport === undefined ? "—" : `${duration(savedBeforeReport)} before`}>
			How long before that report a message was last saved. Later messages may have been saved since.
		</Figure>;
	}
	const usual = "When EDDN last delivered a message that was saved. Normally under a minute.";
	const estimated = "Estimated from the message count, because the listener's clock does not match the database's.";
	return <Figure label="Last saved message" title={title}
		value={savedAge !== undefined && savedBound ? `${savedBound === "over" ? "Over" : "Under"} ${ago(savedAge)}` : ago(savedAge)}>
		{usual}{savedBound && ` ${estimated}`}
	</Figure>;
}

function Details({ result }: { result: Assessment }) {
	const { worker, others = [] } = result;
	if (!worker) return null;
	const { listener } = worker;
	const spool = worker.outcomes?.spool;
	return <details>
		<summary>Details</summary>
		<Metrics values={[
			["Worker", name(worker)],
			["Worker started", moment(worker.started_at)],
			["Processed through", number(worker.ack)],
			["Saved through", number(worker.captured_through)],
			...(listener ? [
				["Connected since", moment(listener.started_at)],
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
			<ul>{others.map(({ worker: other, sampleAge, verdict, reason, notes }) => <li key={workerKey(other)}>
				{name(other)} · {verdict ? `${verdictLabels[verdict]} · ` : "No current report · "}
				reported {ago(sampleAge)} with {number(other.pending)} waiting
				{verdict && [...verdict === "healthy" ? [] : [reason], ...notes].map(note => <p key={note}>{note}</p>)}
			</li>)}</ul>
		</>}
	</details>;
}

/** Capture hosted by the Rust API. Absent when capture runs elsewhere. */
function HostedCapture({ capture, retrying, age = 0 }: { capture: CaptureSnapshot; retrying?: boolean; age?: number }) {
	const state = capture.failed ? "Capture failed" : capture.connected ? "Connected"
		: capture.running ? "Connecting or draining" : "Stopped";
	return <details className="hosted-capture">
		<summary>Capture on this server</summary>
		<Metrics values={[
			["Connection", `${state}${age > FEED_STALE_SECONDS ? ` · as of ${ago(age)}` : ""}${retrying ? " · status retrying" : ""}`],
			["Last frame", capture.last_frame_at ? moment(capture.last_frame_at) : "Waiting for first frame"],
			["Buffered bytes", number(capture.channel_depth_bytes)],
			["Loss and reconnect events", number(capture.loss_events)],
			["Lost on receive, all restarts", number(capture.dropped_messages)],
			["Restarts", number(capture.restarts)],
			["Next retry", moment(capture.next_retry_at)],
			...(capture.storage_retrying_since ? [["Waiting for storage since", moment(capture.storage_retrying_since)]] satisfies [string, string][] : []),
		]} />
		{capture.last_error && <p>Last error: {capture.last_error}</p>}
	</details>;
}

export function HealthCard({ result, capture, retrying, captureAge }: {
	result: Assessment; capture?: CaptureSnapshot | null; retrying?: boolean; captureAge?: number;
}) {
	const { verdict, checking, reason, notes, worker, stale, live = 0, sampleAge, backlog, drops, spool } = result;
	return <section className={`panel health verdict-${verdict}`} aria-labelledby="eddn-health-heading">
		<h2 id="eddn-health-heading">EDDN capture health</h2>
		<div className="verdict">
			<svg viewBox="0 0 24 24" aria-hidden="true">{shapes[verdict]}</svg>
			<div>
				{/* Only the verdict is live, so a poll that changes a number is not announced. */}
				<p className="verdict-label" role="status" aria-busy={checking}>
					<span className="visually-hidden">EDDN capture: </span>{checking ? "Checking…" : verdictLabels[verdict]}
				</p>
				<p>{reason}</p>
				{notes.map(note => <p key={note} className="verdict-note">{note}</p>)}
			</div>
		</div>
		{worker && live > 1 && <p className="health-scope">Showing <strong>{name(worker)}</strong>, the one of {live} live workers that most needs attention. The others are under Details.</p>}
		{worker && stale && <h3 className="health-scope">As of the last report{sampleAge !== undefined && `, ${ago(sampleAge)}`}</h3>}
		{worker && <dl className="health-figures">
			<SavedFigure {...result} />
			<Figure label={stale ? "Was waiting to be processed" : "Waiting to be processed"} value={backlog ? number(backlog.pending.toString()) : "—"}>
				{backlogNote(result)}
			</Figure>
			<Figure label="Lost on receive" value={drops === undefined ? "—" : number(drops.toString())}>{dropsNote(result)}</Figure>
			<Figure label="Worker reported" value={ago(sampleAge)} title={moment(worker.updated_at)}>
				When the worker last published these numbers. Normally every 15 seconds or less.
			</Figure>
			{spool && <Figure label="Spool usage" value={percent(spool.usage)} title={`${bytes(spool.bytes)} of ${bytes(spool.quota)}`}>
				Space used for saved messages, {bytes(spool.bytes)} of {bytes(spool.quota)}. Normally 40–50%.
			</Figure>}
		</dl>}
		<Details result={result} />
		{capture && <HostedCapture capture={capture} retrying={retrying} age={captureAge} />}
	</section>;
}

/**
 * The browser clock, each second while the page is visible. `resumed` is when it
 * last started again after a pause, such as a hidden tab or a sleeping computer.
 */
export function useClock() {
	const [clock, setClock] = useState(() => ({ now: Date.now(), resumed: 0 }));
	useEffect(() => {
		const tick = () => {
			if (document.hidden) return;
			setClock(({ now: before, resumed }) => {
				const now = Date.now();
				return { now, resumed: now - before > RESUME_GAP_MS ? now : resumed };
			});
		};
		const timer = setInterval(tick, 1000);
		document.addEventListener("visibilitychange", tick);
		return () => {
			clearInterval(timer);
			document.removeEventListener("visibilitychange", tick);
		};
	}, []);
	return clock;
}

/**
 * Judges EDDN capture from the workers' published status and this page's recent
 * samples. Both the overview and detail screens use the same thresholds.
 */
export function useEddnHealth() {
	const credentials = useContext(sessionContext);
	const { data, status } = useFeed<EddnStatusFeed>("eddn-status", credentials);
	const { capture, receivedAt, retrying } = useCaptureStatus(credentials);
	const { now, resumed: resumedAt } = useClock();
	const resumed = now - resumedAt < RESUME_WAIT_MS;
	// Safe during render: repeating a sample changes nothing.
	const result = assess(observe(data?.workers), { feed: data, error: status, capture, captureReceivedAt: receivedAt, resumed, now });
	return { result, capture, captureAge: (now - receivedAt) / 1000, retrying, now, resumed };
}

export function EddnHealth({ children }: { children?: (result: Assessment) => ReactNode }) {
	const health = useEddnHealth();
	const { result } = health;
	return <>
		<HealthCard {...health} />
		{children?.(result)}
	</>;
}
