import { useContext, useEffect, useState, type ReactNode } from "react";
import { sessionContext } from "../access";
import { useCaptureStatus, type CaptureSnapshot } from "../capture-status";
import { assess, duration, FEED_STALE_SECONDS, observe, percent, RESUME_WAIT_MS, TREND_MIN_SECONDS, verdictLabels, workerKey,
	type Assessment, type Verdict } from "../eddn-health";
import { bytes, number, time, useFeed, type EddnStatusFeed, type EddnWorker, type Numeric } from "../feeds";
import { Facts, Icon, Verdict as VerdictPanel, type Fact, type IconName, type Tone } from "../ui";
import styles from "./eddn-health.module.css";
import reports from "./report.module.css";

/** A longer pause between ticks means the page was hidden or the computer slept. */
const RESUME_GAP_MS = 5000;

export const moment = (value?: string | null) => value ? time(Date.parse(value) / 1000) : "Unknown";
export const name = ({ host, root }: EddnWorker) => `${host}:${root}`;
export const ago = (seconds?: number) => seconds === undefined ? "Unknown" : `${duration(seconds)} ago`;
const rate = (value: number) => number(value, value < 10 ? 1 : 0);
const size = (value?: Numeric) => value == null ? "Unknown" : bytes(value);

function Figure({ label, value, title, children }: { label: string; value: string; title?: string; children: ReactNode }) {
	return <div><dt>{label}</dt><dd data-value title={title}>{value}</dd><dd className={styles.figureNote}>{children}</dd></div>;
}

function backlogNote({ backlog, stale }: Assessment) {
	if (!backlog) return "Not reported.";
	const { age, pending, trend } = backlog;
	if (stale) return "The number may have changed since that report.";
	const held = pending === 0n ? "Nothing is waiting." : `${age < 1 ? "Under a second" : `About ${duration(age)}`} of traffic.`;
	if (!trend) return pending === 0n ? held : `${held} The direction is known after 20 seconds of reports.`;
	const direction = trend.direction === "draining" && pending > 0n ? `Draining, done in about ${duration(trend.clears!)}`
		: trend.direction === "growing" ? "Growing" : "Steady";
	return `${held} ${direction}: ${rate(trend.arrival)} arriving and ${rate(trend.processing)} processed per second.`;
}

function dropsNote({ drops, recentDrops, stale }: Assessment) {
	if (drops === undefined) return "Not reported.";
	if (!drops || stale) return "0 is normal.";
	if (recentDrops && recentDrops.count > 0n) return `0 is normal. ${number(recentDrops.count.toString())} in the last ${duration(recentDrops.seconds)}.`;
	return recentDrops && recentDrops.seconds >= TREND_MIN_SECONDS ? `None in the last ${duration(recentDrops.seconds)}.`
		: "Lost earlier; checking whether it is still happening.";
}

function SavedFigure({ worker, stale, savedAge, savedBound, savedBeforeReport }: Assessment) {
	const title = moment(worker?.listener?.last_durable_at);
	if (stale) {
		return <Figure label="Last saved message" title={title}
			value={savedBeforeReport === undefined ? "Unknown" : `${duration(savedBeforeReport)} before`}>
			Before that report. Later messages may have been saved since.
		</Figure>;
	}
	const estimated = "Estimated from the message count, because the listener's clock does not match the database's.";
	return <Figure label="Last saved message" title={title}
		value={savedAge !== undefined && savedBound ? `${savedBound === "over" ? "Over" : "Under"} ${ago(savedAge)}` : ago(savedAge)}>
		Under a minute is normal.{savedBound && ` ${estimated}`}
	</Figure>;
}

/** What the figures count, for whoever wants to know. */
const meanings: Fact[] = [
	["Last saved message", "When EDDN last delivered a message that was saved."],
	["Waiting to be processed", "Saved messages the worker has not stored in the database yet."],
	["Lost on receive", "Messages dropped because the receive buffer was full, since the listener started. Messages missed while disconnected are not counted."],
	["Worker reported", "When the worker last published these numbers."],
	["Spool usage", "Space used for saved messages. 40% to 50% is normal."],
];

function Details({ result }: { result: Assessment }) {
	const { worker, others = [] } = result;
	if (!worker) return null;
	const { listener } = worker;
	const spool = worker.outcomes?.spool;
	return <details>
		<summary>Details</summary>
		<Facts min="12rem" facts={[
			["Worker", name(worker)],
			["Worker started", moment(worker.started_at)],
			["Processed through", number(worker.ack)],
			["Saved through", number(worker.captured_through)],
			...(listener ? [
				["Connected since", moment(listener.started_at)],
				["EDDN endpoint", listener.endpoint],
				["Receive buffer", `${size(listener.channel_depth_bytes)} of ${size(listener.channel_byte_limit)}`],
				["Receive buffer peak", size(listener.channel_high_water_bytes)],
				["Slowest save", listener.max_receive_to_durable_ms == null ? undefined : `${number(listener.max_receive_to_durable_ms)} ms`],
				["Last batch", listener.last_batch_records == null ? undefined : `${number(listener.last_batch_records)} messages`],
			] satisfies Fact[] : []),
			...(spool?.file_bytes != null ? [["Spool file size", size(spool.file_bytes)]] satisfies Fact[] : []),
		]} />
		<h3>What the numbers count</h3>
		<Facts min="16rem" facts={spool ? meanings : meanings.slice(0, -1)} />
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
	return <details data-hosted-capture>
		<summary>Capture on this server</summary>
		<Facts min="12rem" facts={[
			["Connection", `${state}${age > FEED_STALE_SECONDS ? ` · as of ${ago(age)}` : ""}${retrying ? " · status retrying" : ""}`],
			["Last frame", capture.last_frame_at ? moment(capture.last_frame_at) : "Waiting for first frame"],
			["Buffered bytes", number(capture.channel_depth_bytes)],
			["Loss and reconnect events", number(capture.loss_events)],
			["Lost on receive, all restarts", number(capture.dropped_messages)],
			["Restarts", number(capture.restarts)],
			["Next retry", capture.next_retry_at ? moment(capture.next_retry_at) : "None planned"],
			...(capture.storage_retrying_since ? [["Waiting for storage since", moment(capture.storage_retrying_since)]] satisfies Fact[] : []),
		]} />
		{capture.last_error && <p>Last error: {capture.last_error}</p>}
	</details>;
}

/** The tone and the sign of live capture, wherever it is judged. */
export const healthLooks: Record<Verdict, { tone: Tone; icon: IconName }> = {
	healthy: { tone: "ok", icon: "check" }, behind: { tone: "warn", icon: "warning" },
	"not-capturing": { tone: "danger", icon: "x" }, unknown: { tone: "quiet", icon: "info" },
};

export function HealthCard({ result, capture, retrying, captureAge }: {
	result: Assessment; capture?: CaptureSnapshot | null; retrying?: boolean; captureAge?: number;
}) {
	const { verdict, checking, reason, notes, worker, stale, live = 0, sampleAge, backlog, drops, spool } = result;
	// Only the verdict is live, so a poll that changes a number is not announced.
	return <VerdictPanel {...checking ? { tone: "quiet", icon: "clock" } as const : healthLooks[verdict]} note={reason}
		title={<span role="status" aria-busy={checking}><span className="visually-hidden">EDDN capture: </span>{checking ? "Checking…" : verdictLabels[verdict]}</span>}>
		{notes.length > 0 && <ul className={styles.notes}>{notes.map(note => <li key={note}><Icon name="warning" />{note}</li>)}</ul>}
		{worker && live > 1 && <p className={reports.note}>Showing <strong>{name(worker)}</strong>, the one of {live} live workers that most needs attention. The others are under Details.</p>}
		{worker && stale && <h3>As of the last report{sampleAge !== undefined && `, ${ago(sampleAge)}`}</h3>}
		{worker && <dl className={styles.figures} data-figures>
			<SavedFigure {...result} />
			<Figure label={stale ? "Was waiting to be processed" : "Waiting to be processed"} value={backlog ? number(backlog.pending.toString()) : "Unknown"}>
				{backlogNote(result)}
			</Figure>
			<Figure label="Lost on receive" value={drops === undefined ? "Unknown" : number(drops.toString())}>{dropsNote(result)}</Figure>
			<Figure label="Worker reported" value={ago(sampleAge)} title={moment(worker.updated_at)}>Every 15 seconds is normal.</Figure>
			{spool && <Figure label="Spool usage" value={percent(spool.usage)} title={`${bytes(spool.bytes)} of ${bytes(spool.quota)}`}>
				{bytes(spool.bytes)} of {bytes(spool.quota)}. 40% to 50% is normal.
			</Figure>}
		</dl>}
		{(worker || capture) && <div className={reports.stack}>
			<Details result={result} />
			{capture && <HostedCapture capture={capture} retrying={retrying} age={captureAge} />}
		</div>}
	</VerdictPanel>;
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
