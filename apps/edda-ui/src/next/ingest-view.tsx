import { createContext, useContext, useEffect, useRef, useState, type ReactNode } from "react";
import { sessionContext } from "./access";
import { WriteTiming } from "./backend/timing";
import { useCaptureStatus } from "./capture-status";
import { emptyEventBuffer, EventWorkspace, retainEvent, type Envelope } from "./events";
import { number, readJson, ReaderRefused, statusLabel, time, useFeed, type Feed, type Numeric, type TimingFeed } from "./feeds";
import { FeedStatus, Metrics } from "./shared";

type Filter = { scope: "nearby" | "all"; radius: number };
interface Batch extends Feed {
	events: Envelope[];
	through?: Numeric;
	pending?: Numeric;
	next_after?: Numeric;
	has_more?: boolean;
	reset?: boolean;
	skipped?: number;
	skip_reasons?: Record<string, number>;
	/** "database" when a worker on another host published this sample. */
	source?: "spool" | "database";
	/** Opaque worker identity; the cursor applies only within one source. */
	source_id?: string;
	/** The request's source was replaced, so the cursor was not applied. */
	source_changed?: boolean;
	source_host?: string;
	source_root?: string;
	liveness?: "live" | "stale";
	sample_age_seconds?: number;
	worker?: { listener?: { channel_dropped_messages?: Numeric; last_durable_at?: string } | null } | null;
	filter?: {
		location?: { system_name?: string };
		transport_gap?: boolean;
		lookup_status?: string;
		outside_radius?: number;
		unlocated?: number;
	};
}

/** Worker liveness caption for the queue health panel. */
export function workerCaption(sample: Pick<Batch, "source" | "source_host" | "source_root" | "liveness" | "sample_age_seconds" | "has_more" | "pending">) {
	if (sample.source === "database") {
		const age = sample.sample_age_seconds == null ? "unknown age" : `${number(Math.round(sample.sample_age_seconds))} s old`;
		const where = [sample.source_host, sample.source_root].filter(Boolean).join(":");
		return `${sample.liveness === "live" ? "Worker live" : "Worker stale"} · database sample ${age}${where ? ` · ${where}` : ""}`;
	}
	return sample.has_more ? `${number(sample.pending)} queue records remain · reading consecutive pages` : "Worker liveness unknown";
}

const initial = { buffer: emptyEventBuffer, outside: 0, unlocated: 0, gaps: 0, sample: undefined as Batch | undefined };

/**
 * Folds one batch into the retained events. Sequences restart when the source
 * changes or its watermark moves backward, so retained events are dropped
 * instead of mixed with, or duplicated by, the new sequence.
 */
export function applyBatch(previous: typeof initial, batch: Batch): typeof initial {
	const restart = Boolean(batch.reset || batch.source_changed);
	const base = restart ? { ...initial, gaps: previous.gaps } : previous;
	return {
		sample: batch,
		buffer: batch.events.reduce(retainEvent, base.buffer),
		outside: base.outside + (batch.filter?.outside_radius ?? 0),
		unlocated: base.unlocated + (batch.filter?.unlocated ?? 0),
		gaps: base.gaps + (batch.skipped ?? 0),
	};
}
const ingestContext = createContext<{
	filter: Filter;
	changeFilter: (filter: Filter) => void;
	state: typeof initial;
	status?: string;
} | null>(null);

export function IngestSession({ children }: { children: ReactNode }) {
	const { revision } = useContext(sessionContext);
	return <IngestPoller key={revision}>{children}</IngestPoller>;
}

function IngestPoller({ children }: { children: ReactNode }) {
	const { token, onRefused } = useContext(sessionContext);
	const [filter, setFilter] = useState<Filter>({ scope: "nearby", radius: 50 });
	const [state, setState] = useState(initial);
	const [status, setStatus] = useState<string>();
	const cursor = useRef<Numeric>(undefined);
	const source = useRef<string>(undefined);
	const active = useRef<AbortController>(undefined);

	function changeFilter(next: Filter) {
		if (filter.scope === next.scope && filter.radius === next.radius) return;
		active.current?.abort();
		setFilter(next);
		setState(previous => ({ ...initial, gaps: previous.gaps }));
		setStatus(undefined);
	}

	useEffect(() => {
		let timer: ReturnType<typeof setTimeout> | undefined;
		let delay = 1000;
		let stopped = false;
		async function poll() {
			const controller = new AbortController();
			const { signal } = controller;
			active.current = controller;
			const params = new URLSearchParams({ scope: filter.scope, radius_ly: String(filter.radius) });
			if (cursor.current != null) params.set("after", String(cursor.current));
			if (source.current != null) params.set("source", source.current);
			try {
				const batch = await readJson<Batch>(`/v1/dashboard/eddn?${params}`, signal, token);
				if (signal.aborted) return;
				if (batch.status === "busy" || batch.status === "unavailable") {
					setStatus(statusLabel(batch.status));
					delay = 1000;
				} else {
					if (batch.next_after != null) cursor.current = batch.next_after;
					if (batch.source_id != null) source.current = batch.source_id;
					setState(previous => applyBatch(previous, batch));
					setStatus(undefined);
					// An unconfigured sync directory only changes when the server restarts.
					delay = batch.status === "not_configured" ? 30000 : batch.has_more ? 100 : 1000;
				}
			} catch (error) {
				if (signal.aborted) return;
				if (error instanceof ReaderRefused) {
					stopped = true;
					onRefused?.();
					return;
				}
				setStatus("Feed unavailable · retrying");
				delay = Math.min(delay * 2, 30000);
			}
			timer = setTimeout(() => {
				if (!signal.aborted) void poll();
			}, delay);
		}
		function pause() {
			clearTimeout(timer);
			active.current?.abort();
		}
		function onVisibility() {
			pause();
			if (!document.hidden && !stopped) void poll();
		}
		document.addEventListener("visibilitychange", onVisibility);
		onVisibility();
		return () => {
			document.removeEventListener("visibilitychange", onVisibility);
			pause();
		};
	}, [filter, token, onRefused]);

	return <ingestContext.Provider value={{ filter, changeFilter, state, status }}>{children}</ingestContext.Provider>;
}

function CaptureCard() {
	const { capture, retrying } = useCaptureStatus(useContext(sessionContext));
	if (!capture) return null;
	const connection = capture.failed ? "Capture failed" : capture.connected ? "Connected" : capture.running ? "Connecting or draining" : "Stopped";
	return <section className="panel" aria-labelledby="eddn-capture-heading">
		<h2 id="eddn-capture-heading">EDDN capture</h2>
		<p className="feed-status" role="status">{connection}{retrying ? " · Status feed retrying" : ""}</p>
		<Metrics values={[
			["Last frame", capture.last_frame_at ? time(Date.parse(capture.last_frame_at) / 1000) : "Waiting for first frame"],
			["Buffered bytes", number(capture.channel_depth_bytes)],
			["Loss and reconnect events", number(capture.loss_events)],
			["Receive drops", number(capture.dropped_messages)],
			["Restarts", number(capture.restarts)],
			["Next retry", capture.next_retry_at ? time(Date.parse(capture.next_retry_at) / 1000) : "—"],
		]} />
		{capture.last_error && <p className="caption" title={capture.last_error}>Last error: {capture.last_error}</p>}
	</section>;
}

export function IngestView() {
	const { filter, changeFilter, state, status } = useContext(ingestContext)!;
	const [selected, select] = useState<(typeof state.buffer.rows)[number] | null>(null);
	const radiusInput = useRef<HTMLInputElement>(null);
	const timing = useFeed<TimingFeed>("write-timing", useContext(sessionContext));
	const { sample, buffer, gaps, outside, unlocated } = state;
	const waiting = sample?.status === "center_unavailable";
	const detail = sample?.filter;
	const listener = sample?.source === "database" ? sample.worker?.listener : undefined;
	const feedState = waiting ? "Waiting for location" : sample?.status === "available"
		? sample.has_more ? "Catching up" : "Observing" : sample?.status === "not_configured" ? "Not configured" : undefined;
	function update(next: Filter) {
		changeFilter(next);
		select(null);
	}
	return <section className="ingest" aria-labelledby="ingest-heading">
		<h1 id="ingest-heading">Ingest</h1>
		<CaptureCard />
		<section className="panel" aria-labelledby="eddn-queue-heading">
			<h2 id="eddn-queue-heading">EDDN queue health</h2>
			<FeedStatus data={sample} status={status ?? feedState} />
			<Metrics values={[
				["Worker ACK", number(sample?.through)], ["Pending", number(sample?.pending)],
				["Inspection gaps", number(gaps)], ["Retained events", number(buffer.rows.length)],
				...(listener ? [
					["Receive drops", number(listener.channel_dropped_messages)],
					["Last durable capture", listener.last_durable_at ? time(Date.parse(listener.last_durable_at) / 1000) : "—"],
				] satisfies [string, string][] : []),
			]} />
			{sample?.status === "available" && <p className="caption">{workerCaption(sample)}</p>}
			{sample?.status === "not_configured" && <p>Requires an EDDN sync directory or a dashboard database.</p>}
			{sample?.reset && <p role="status">Worker watermark moved backward. Inspector cursor reset.</p>}
			{sample?.source_changed && <p role="status">EDDN source changed. Inspector cursor reset.</p>}
			{Boolean(sample?.skipped) && <p role="status">Queue records unavailable: {
				Object.entries(sample?.skip_reasons ?? {}).map(([reason, count]) => `${number(count)} ${reason}`).join(", ") || number(sample?.skipped)
			}</p>}
		</section>
		<section aria-labelledby="eddn-events-heading">
			<h2 id="eddn-events-heading">EDDN events</h2>
			<form className="controls" onSubmit={event => {
				event.preventDefault();
				const radius = radiusInput.current?.valueAsNumber ?? NaN;
				if (filter.scope === "nearby" && Number.isInteger(radius) && radius >= 1 && radius <= 500) update({ ...filter, radius });
			}}>
				<label>Delivery scope <select value={filter.scope} onChange={event =>
					update({ ...filter, scope: event.target.value === "all" ? "all" : "nearby" })}>
					<option value="nearby">Near my commander</option>
					<option value="all">All EDDN · firehose</option>
				</select></label>
				<label>Radius <input ref={radiusInput} key={filter.radius} name="radius" type="number" min="1" max="500" step="1"
					required defaultValue={filter.radius} disabled={filter.scope === "all"} /> ly</label>
				<button disabled={filter.scope === "all"}>Apply radius</button>
			</form>
			<p role="status">{waiting ? "Nearby EDDN waits for a confirmed commander location."
				: filter.scope === "all" ? "All EDDN enabled"
				: detail ? `Within ${filter.radius} ly of ${detail.location?.system_name || "last confirmed position"}`
				: `Nearby delivery within ${filter.radius} ly`}
				{detail?.transport_gap && " · journal transport gap"}
				{detail?.lookup_status === "not_configured" && " · galaxy reader not configured"}
				{detail?.lookup_status === "unavailable" && " · galaxy lookup unavailable"}
			</p>
			{filter.scope === "nearby" && <p className="caption">{number(outside)} outside radius · {number(unlocated)} unlocated · excluded before delivery</p>}
			<EventWorkspace rows={buffer.rows} selected={selected} select={select}
				emptyMessage={waiting ? "Events will appear once commander coordinates are confirmed."
					: !sample && !status ? "Loading EDDN events…" : "No EDDN events received for this filter."} />
		</section>
		<WriteTiming showEddn data={timing.data} status={timing.status} />
	</section>;
}
