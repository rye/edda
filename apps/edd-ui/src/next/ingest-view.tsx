import { useContext, useEffect, useRef, useState } from "react";
import { sessionContext } from "./access";
import { EddnHealth } from "./backend/eddn-health";
import { OtherOutcomesCards, OutcomesCard } from "./backend/eddn-outcomes";
import styles from "./backend/report.module.css";
import { TimingLink } from "./backend/timing";
import { emptyEventBuffer, EventWorkspace, retainEvent, type Envelope } from "./events";
import { forCommander, number, readJson, ReaderRefused, statusLabel, type Feed, type Numeric } from "./feeds";
import { Button, Field, Panel } from "./ui";

type Filter = { scope: "nearby" | "all"; radius: number };
interface Batch extends Feed {
	events: Envelope[];
	through?: Numeric;
	next_after?: Numeric;
	has_more?: boolean;
	reset?: boolean;
	skipped?: number;
	skip_reasons?: Record<string, number>;
	/** Opaque worker identity; the cursor applies only within one source. */
	source_id?: string;
	/** The request's source was replaced, so the cursor was not applied. */
	source_changed?: boolean;
	filter?: {
		location?: { system_name?: string };
		transport_gap?: boolean;
		lookup_status?: string;
		outside_radius?: number;
		unlocated?: number;
	};
}

/** Why the API could not include a record. Every one is at or below the worker's acknowledged sequence. */
const skipLabels: Record<string, string> = {
	not_retained: "no longer kept for viewing", missing: "no longer in the spool",
	unreadable: "unreadable here", oversized: "too large to list", malformed: "not valid JSON",
};

/** Messages the event list passed over. The worker had acknowledged each of them. */
export function skippedCaption(gaps: number, reasons: Record<string, number>) {
	const causes = Object.entries(reasons).map(([reason, count]) => `${number(count)} ${skipLabels[reason] ?? reason}`).join(", ");
	return `Not shown here: ${number(gaps)} ${gaps === 1 ? "message" : "messages"} this page could not list${causes && ` (${causes})`}. `
		+ "The worker had already finished with them, so this does not mean data was lost.";
}

const initial = { buffer: emptyEventBuffer, outside: 0, unlocated: 0, gaps: 0, reasons: {} as Record<string, number>, sample: undefined as Batch | undefined };

/**
 * Folds one batch into the retained events. Sequences restart when the source
 * changes or its watermark moves backward, so retained events are dropped
 * instead of mixed with, or duplicated by, the new sequence.
 */
export function applyBatch(previous: typeof initial, batch: Batch): typeof initial {
	const restart = Boolean(batch.reset || batch.source_changed);
	const base = restart ? { ...initial, gaps: previous.gaps, reasons: previous.reasons } : previous;
	const reasons = { ...base.reasons };
	for (const [reason, count] of Object.entries(batch.skip_reasons ?? {})) reasons[reason] = (reasons[reason] ?? 0) + count;
	return {
		sample: batch,
		buffer: batch.events.reduce(retainEvent, base.buffer),
		outside: base.outside + (batch.filter?.outside_radius ?? 0),
		unlocated: base.unlocated + (batch.filter?.unlocated ?? 0),
		gaps: base.gaps + (batch.skipped ?? 0),
		reasons,
	};
}

export function IngestSection() {
	const { revision } = useContext(sessionContext);
	return <IngestView key={revision} />;
}

/** Polls the EDDN inspector while the section is mounted. */
function useIngest() {
	const { token, commander, onRefused } = useContext(sessionContext);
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
		setState(previous => ({ ...initial, gaps: previous.gaps, reasons: previous.reasons }));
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
				const batch = await readJson<Batch>(forCommander(`/v1/dashboard/eddn?${params}`, commander), signal, token);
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
	}, [filter, token, commander, onRefused]);

	return { filter, changeFilter, state, status };
}

function IngestView() {
	const { filter, changeFilter, state, status } = useIngest();
	const [selected, select] = useState<(typeof state.buffer.rows)[number] | null>(null);
	const radiusInput = useRef<HTMLInputElement>(null);
	const { sample, buffer, gaps, reasons, outside, unlocated } = state;
	const waiting = sample?.status === "center_unavailable";
	const detail = sample?.filter;
	const listState = status ?? (waiting ? "Waiting for location" : sample?.status === "available"
		? sample.has_more ? "Loading recent messages" : "Up to date with the worker"
		: sample?.status === "not_configured" ? "Not configured" : sample ? statusLabel(sample.status) : "Loading…");
	function update(next: Filter) {
		changeFilter(next);
		select(null);
	}
	return <>
		<EddnHealth>{result => <><OutcomesCard result={result} /><OtherOutcomesCards result={result} /></>}</EddnHealth>
		<Panel title="Live messages near you" note={<span data-list-state>Event list: <span role="status">{listState}</span> · {number(buffer.rows.length)} listed, at most 300 kept in this browser</span>}>
			<div className={styles.stack}>
				<form className={styles.filters} onSubmit={event => {
					event.preventDefault();
					const radius = radiusInput.current?.valueAsNumber ?? NaN;
					if (filter.scope === "nearby" && Number.isInteger(radius) && radius >= 1 && radius <= 500) update({ ...filter, radius });
				}}>
					<Field label="Show"><select value={filter.scope} onChange={event =>
						update({ ...filter, scope: event.target.value === "all" ? "all" : "nearby" })}>
						<option value="nearby">Near my commander</option>
						<option value="all">Every message</option>
					</select></Field>
					{filter.scope === "nearby" && <>
						<Field label="Within light years"><input ref={radiusInput} key={filter.radius} name="radius" type="number" min="1" max="500" step="1"
							required defaultValue={filter.radius} /></Field>
						<Button type="submit">Apply</Button>
					</>}
				</form>
				<p role="status">{waiting ? "Waiting for the location of your commander. Start the game and the collector, or show every message."
					: filter.scope === "all" ? "Every message from EDDN is listed."
					: detail ? `Within ${filter.radius} ly of ${detail.location?.system_name || "your last known position"}. ${number(outside)} were farther away, and ${number(unlocated)} had no known place.`
					: `Within ${filter.radius} ly of your commander.`}
					{detail?.transport_gap && " Some of your journal is missing, so your position may be old."}
					{detail?.lookup_status === "not_configured" && " The galaxy database is not configured, so some places are unknown."}
					{detail?.lookup_status === "unavailable" && " The galaxy database does not answer, so some places are unknown."}
				</p>
				{sample?.status === "not_configured" && <p>The list requires an EDDN sync directory or a dashboard database.</p>}
				{gaps > 0 && <p className={styles.quiet}>{skippedCaption(gaps, reasons)}</p>}
				{sample?.reset && <p role="status">The worker's sequence moved backward, so the list started over.</p>}
				{sample?.source_changed && <p role="status">The list now follows a different worker and started over.</p>}
				<EventWorkspace rows={buffer.rows} selected={selected} select={select}
					emptyMessage={waiting ? "Messages appear once the location of your commander is known."
						: !sample && !status ? "Loading messages…" : "No message has arrived for this choice yet."} />
			</div>
		</Panel>
		<TimingLink />
	</>;
}
