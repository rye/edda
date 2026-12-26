import { createContext, useCallback, useContext, useEffect, useRef, useState, type ReactNode, type RefObject } from "react";
import { flushSync } from "react-dom";
import { sessionContext } from "./access";
import { forCommander } from "./feeds";
import { reconnect, readStream } from "./stream";
import { Ago } from "./ui/ago";
import { Menu } from "./ui/menu";
import { useVoice, VoiceControls } from "./voice";

const sources = { collector: "Collector", derived: "Derived", snapshot: "State", eddn: "EDDN" };
type Source = keyof typeof sources;
export type Envelope = {
	kind: string;
	source: Source;
	payload: unknown;
	id?: string;
	sequence?: number | string;
	observed_at?: string;
	received_at_unix?: number | string;
	processing?: string;
	replay?: boolean | null;
};
type Message =
	| { type: "ready"; latest_sequence: string | number }
	| { type: "event"; event: Omit<Envelope, "source"> }
	| { type: "snapshot"; snapshot: Omit<Envelope, "kind" | "source"> & { topic: string } }
	| { type: "lagged"; dropped: number };
export type Row = { envelope: Envelope; arrived: Date; key: number; search: string; bytes: number };

type JournalListener = (message: Message) => void;
export const journalContext = createContext<(listener: JournalListener) => () => void>(() => () => {});

export const emptyEventBuffer = { rows: [] as Row[], total: 0, /** Without the snapshots, which are no events of the game. */ written: 0, gaps: 0, evicted: 0, bytes: 0, last: null as Date | null };

export function retainEvent(previous: typeof emptyEventBuffer, envelope: Envelope) {
	const raw = JSON.stringify(envelope);
	const size = new TextEncoder().encode(raw).length;
	const last = new Date();
	const total = previous.total + 1, written = previous.written + Number(envelope.source !== "snapshot");
	if (size > 2 * 1024 * 1024) return { ...previous, total, written, last, gaps: previous.gaps + 1 };
	const rows = [{ envelope, arrived: last, key: total, search: raw.toLowerCase(), bytes: size }, ...previous.rows];
	let bytes = previous.bytes + size;
	let evicted = previous.evicted;
	while (rows.length > 300 || bytes > 8 * 1024 * 1024) {
		bytes -= rows.pop()!.bytes;
		evicted++;
	}
	return { ...previous, rows, total, written, last, bytes, evicted };
}

const eventsContext = createContext<{
	buffer: typeof emptyEventBuffer;
	status: string;
	reconnected: boolean;
	lagged: boolean;
	clear: () => void;
	voice: ReturnType<typeof useVoice>;
} | null>(null);

export function EventsSession({ children }: { children: ReactNode }) {
	const { token, commander, revision, onRefused } = useContext(sessionContext);
	const [buffer, setBuffer] = useState(emptyEventBuffer);
	const [status, setStatus] = useState("Connecting");
	const [reconnected, setReconnected] = useState(false);
	const [lagged, setLagged] = useState(false);
	const listeners = useRef(new Set<JournalListener>());
	const subscribe = useCallback((listener: JournalListener) => {
		listeners.current.add(listener);
		return () => { listeners.current.delete(listener); };
	}, []);
	// Another commander's events do not belong in this list.
	useEffect(() => setBuffer(emptyEventBuffer), [commander]);
	const voice = useVoice({ token, commander, revision, onRefused });

	useEffect(() => {
		const controller = new AbortController();
		const { signal } = controller;
		let connected = false;
		setStatus("Connecting");
		setReconnected(false);
		setLagged(false);
		void reconnect(signal, ready => readStream<Message>(forCommander("/v1/dashboard/events", commander), signal, token, message => {
			ready();
			if (message.type === "ready") {
				if (connected) setReconnected(true);
				connected = true;
				setStatus(`Connected · live watermark ${message.latest_sequence}`);
				return;
			}
			for (const listener of listeners.current) listener(message);
			if (message.type === "lagged") {
				setLagged(true);
				setBuffer(previous => ({ ...previous, gaps: previous.gaps + (Number(message.dropped) || 0) }));
				return;
			}
			let envelope: Envelope;
			if (message.type === "event") {
				envelope = { ...message.event, source: message.event.kind === "ExplorationOpportunity" ? "derived" : "collector" };
			} else if (message.type === "snapshot") {
				const { snapshot } = message;
				envelope = { ...snapshot, kind: snapshot.topic, source: "snapshot", id: `snapshot:${snapshot.sequence}`,
					replay: null, processing: "Current state snapshot" };
			} else return;
			setBuffer(previous => retainEvent(previous, envelope));
		}), seconds => setStatus(`Reconnecting in ${seconds}s · live events are not replayed`), onRefused);
		return () => controller.abort();
	}, [token, commander, revision, onRefused]);

	return <journalContext.Provider value={subscribe}><eventsContext.Provider value={{
		buffer, status, reconnected, lagged, voice, clear: () => setBuffer(previous => ({ ...previous, rows: [], bytes: 0 })),
	}}>{children}</eventsContext.Provider></journalContext.Provider>;
}

/** The journal events that came in while the page was open. Null outside a session. */
export const useLiveEvents = () => useContext(eventsContext);

/** The session's one voice player, for pages other than Live events. Renders nothing outside a session. */
export function SharedVoice({ className }: { className?: string }) {
	const voice = useContext(eventsContext)?.voice;
	return voice && <Menu icon="volume-2" className={className} label={<>Voice <small>{voice.enabled ? "on" : "off"}</small></>}>
		<div role="group" aria-label="Voice"><VoiceControls voice={voice} /></div></Menu>;
}

function summary({ payload, source }: Envelope) {
	const p = (payload ?? {}) as Record<string, unknown>;
	return [p.StarSystem || p.SystemName || p.systemName || p.system, p.StationName || p.stationName,
		p.BodyName || p.Body, p.Name_Localised || p.Name].filter(value => typeof value === "string").join(" · ")
		|| (source === "snapshot" ? "Current state snapshot"
			: source === "eddn" ? "Public observation · worker acknowledged" : "Private journal observation");
}

function fields(value: unknown, depth = 0, budget = { remaining: 1000 }): ReactNode {
	if (value === null || typeof value !== "object") return String(JSON.stringify(value));
	const rows: ReactNode[] = [];
	for (const [key, child] of Object.entries(value)) {
		if (budget.remaining-- <= 0) return <>{rows}<p>Use Payload JSON to see the remaining fields.</p></>;
		rows.push(child !== null && typeof child === "object" && depth < 12
			? <details key={key}><summary>{key}</summary>{fields(child, depth + 1, budget)}</details>
			: <div key={key}><strong>{key}</strong> {typeof child === "string" ? child : JSON.stringify(child)}</div>);
	}
	return rows;
}

function Detail({ row, heading, listed, back, title }: {
	row: Row | null; heading: RefObject<HTMLHeadingElement | null>; listed: boolean; back: () => void; title?: (row: Row) => string;
}) {
	const administrator = useContext(sessionContext).canMaintain !== false;
	const [view, setView] = useState("Fields");
	const [notice, setNotice] = useState("");
	if (!row) return <section className="panel"><h2>Event details</h2><p>Choose an event to see all of it.</p></section>;
	const event = row.envelope;
	const received = event.received_at_unix == null ? null : new Date(Number(event.received_at_unix) * 1000);
	const json = JSON.stringify(view === "Envelope" ? event : event.payload, null, 2);
	const record = <dl className="metrics">
		<div><dt>Sequence</dt><dd>{event.sequence ?? "—"}</dd></div>
		<div><dt>Event ID</dt><dd title={event.id}>{event.id ?? "—"}</dd></div>
		<div><dt>Observed</dt><dd>{event.observed_at ?? "—"}</dd></div>
		<div><dt>Received</dt><dd>{received?.toLocaleString() ?? "—"}</dd></div>
		<div><dt>Arrival</dt><dd>{row.arrived.toLocaleTimeString()}</dd></div>
		<div><dt>Replay</dt><dd>{event.replay == null ? "Unknown" : event.replay ? "Yes" : "No"}</dd></div>
	</dl>;
	// The heading of a player's event has its name and its time already.
	const shown = title && event.payload !== null && typeof event.payload === "object" ? Object.fromEntries(Object.entries(event.payload).filter(([key]) => key !== "event" && key !== "timestamp")) : event.payload;
	return <section className="panel event-detail">
		<h2 ref={heading} tabIndex={-1}>{title ? title(row) : `${event.kind} · ${sources[event.source]}`}</h2>
		<button onClick={back}>{listed ? "Back to selected event" : "Back to event list"}</button>
		{title ? <>
			<p><Ago time={event.observed_at ?? row.arrived} /></p>
			{administrator && <details><summary>Details</summary>{record}</details>}
		</> : <>
			<p>{summary(event)}</p>
			{record}
			{event.processing && <p>{event.processing}</p>}
		</>}
		<div className="controls">
			{["Fields", "Payload JSON", ...title && !administrator ? [] : ["Envelope"]].map(value => <button key={value} aria-pressed={view === value}
				onClick={() => { setView(value); setNotice(""); }}>{value}</button>)}
			<button onClick={async () => {
				try { await navigator.clipboard.writeText(json); setNotice("JSON copied"); }
				catch { setNotice("Clipboard unavailable. Copy from the JSON view."); }
			}}>Copy JSON</button>
		</div>
		<p role="status">{notice}</p>
		{view === "Fields" ? fields(shown) : <pre>{json}</pre>}
	</section>;
}

export function EventsView() {
	const { buffer, status, reconnected, lagged, clear, voice } = useContext(eventsContext)!;
	const [frozen, freeze] = useState<Row[] | null>(null);
	const [selected, select] = useState<Row | null>(null);
	const [search, setSearch] = useState("");
	const [source, setSource] = useState("");
	const [kind, setKind] = useState("");
	const rows = frozen ?? buffer.rows;
	const kinds = [...new Set([...rows.map(row => row.envelope.kind), ...(kind ? [kind] : [])])].sort();
	const query = search.trim().toLowerCase();
	const visible = rows.filter(({ envelope, search }) =>
		(!source || source === envelope.source) && (!kind || kind === envelope.kind) && search.includes(query));
	return <>
		<p role="status">{status}</p>
		{reconnected && <p role="status">Collector stream reconnected at a new live watermark. Offline activity is not replayed.</p>}
		{lagged && <p role="status">Collector feed lagged. Some live events were dropped.</p>}
		<dl className="metrics">
			<div><dt>Received</dt><dd>{buffer.total.toLocaleString()}</dd></div>
			<div><dt>Dropped</dt><dd>{buffer.gaps.toLocaleString()}</dd></div>
			<div><dt>Retained</dt><dd>{buffer.rows.length}</dd></div>
			<div><dt>Evicted</dt><dd>{buffer.evicted.toLocaleString()}</dd></div>
			<div><dt>Last arrival</dt><dd>{buffer.last?.toLocaleTimeString() ?? "—"}</dd></div>
		</dl>
		<VoiceControls voice={voice} />
		<div className="controls">
			<label>Search <input type="search" value={search} onChange={event => setSearch(event.target.value)} /></label>
			<label>Source <select value={source} onChange={event => setSource(event.target.value)}>
				<option value="">All sources</option>
				{Object.entries(sources).filter(([value]) => value !== "eddn")
					.map(([value, label]) => <option key={value} value={value}>{label}</option>)}
			</select></label>
			<label>Type <select value={kind} onChange={event => setKind(event.target.value)}>
				<option value="">All event types</option>
				{kinds.map(value => <option key={value}>{value}</option>)}
			</select></label>
			<button aria-pressed={frozen !== null} onClick={() => freeze(frozen ? null : buffer.rows)}>{frozen ? "Resume list" : "Freeze list"}</button>
			<button onClick={() => { clear(); if (frozen) freeze([]); select(null); }}>Clear</button>
			<span>{visible.length} events{frozen && " · Frozen, intake continues"}</span>
		</div>
		<EventWorkspace rows={visible} selected={selected} select={select}
			emptyMessage={rows.length ? "No matching events" : "Waiting for live events"} />
	</>;
}

export function EventWorkspace({ rows, selected, select, emptyMessage, describe, title }: {
	rows: Row[]; selected: Row | null; select: (row: Row) => void; emptyMessage: string;
	/** What a row says, instead of the event's own name and source. */
	describe?: (row: Row) => ReactNode;
	/** For players: heads the details with this, and leaves what only programs need to administrators. */
	title?: (row: Row) => string;
}) {
	const heading = useRef<HTMLHeadingElement>(null);
	const list = useRef<HTMLElement>(null);
	const selectedButton = useRef<HTMLButtonElement>(null);
	// Focus moves only here, in response to a click or key press, so arriving events cannot take it.
	function open(row: Row) {
		flushSync(() => select(row));
		const target = heading.current;
		if (!target) return;
		target.focus({ preventScroll: true });
		const { top, bottom } = target.getBoundingClientRect();
		if (top < 0 || bottom > document.documentElement.clientHeight) target.scrollIntoView({ block: "start" });
	}
	return <div className="event-grid">
		<section className="panel event-list" aria-label="Event list" ref={list} tabIndex={-1}>
			{rows.length === 0 && <p>{emptyMessage}</p>}
			{rows.map(row => <button key={row.key} aria-pressed={row === selected}
				ref={row === selected ? selectedButton : undefined} onClick={() => open(row)}>
				{describe ? describe(row) : <><strong>{row.envelope.kind}</strong> · {sources[row.envelope.source]} · {row.arrived.toLocaleTimeString()}
					<span>{summary(row.envelope)}</span></>}
			</button>)}
		</section>
		<Detail key={selected?.key} row={selected} title={title} heading={heading} listed={selected !== null && rows.includes(selected)}
			back={() => (selectedButton.current ?? list.current)?.focus()} />
	</div>;
}
