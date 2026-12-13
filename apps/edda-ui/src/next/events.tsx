import { createContext, useCallback, useContext, useEffect, useRef, useState, type ReactNode } from "react";
import { sessionContext } from "./access";
import { reconnect, readStream } from "./stream";
import { useVoice, VoiceControls } from "./voice";

const sources = { collector: "Collector", derived: "Derived", snapshot: "State" };
type Source = keyof typeof sources;
type Envelope = {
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
type Row = { envelope: Envelope; arrived: Date; key: number; search: string; bytes: number };

type JournalListener = (message: Message) => void;
export const journalContext = createContext<(listener: JournalListener) => () => void>(() => () => {});

const empty = { rows: [] as Row[], total: 0, gaps: 0, evicted: 0, bytes: 0, last: null as Date | null };
const eventsContext = createContext<{
	buffer: typeof empty;
	status: string;
	reconnected: boolean;
	lagged: boolean;
	clear: () => void;
	voice: ReturnType<typeof useVoice>;
} | null>(null);

export function EventsSession({ children }: { children: ReactNode }) {
	const { token, revision, onRefused } = useContext(sessionContext);
	const [buffer, setBuffer] = useState(empty);
	const [status, setStatus] = useState("Connecting");
	const [reconnected, setReconnected] = useState(false);
	const [lagged, setLagged] = useState(false);
	const listeners = useRef(new Set<JournalListener>());
	const subscribe = useCallback((listener: JournalListener) => {
		listeners.current.add(listener);
		return () => { listeners.current.delete(listener); };
	}, []);
	const voice = useVoice({ token, revision, onRefused });

	useEffect(() => {
		const controller = new AbortController();
		const { signal } = controller;
		let connected = false;
		setStatus("Connecting");
		setReconnected(false);
		setLagged(false);
		void reconnect(signal, ready => readStream<Message>("/v1/dashboard/events", signal, token, message => {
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
			const raw = JSON.stringify(envelope);
			const size = new TextEncoder().encode(raw).length;
			const last = new Date();
			setBuffer(previous => {
				const total = previous.total + 1;
				if (size > 2 * 1024 * 1024) return { ...previous, total, last, gaps: previous.gaps + 1 };
				const rows = [{ envelope, arrived: last, key: total, search: raw.toLowerCase(), bytes: size }, ...previous.rows];
				let bytes = previous.bytes + size;
				let evicted = previous.evicted;
				while (rows.length > 300 || bytes > 8 * 1024 * 1024) {
					bytes -= rows.pop()!.bytes;
					evicted++;
				}
				return { ...previous, rows, total, last, bytes, evicted };
			});
		}), seconds => setStatus(`Reconnecting in ${seconds}s · live events are not replayed`), onRefused);
		return () => controller.abort();
	}, [token, revision, onRefused]);

	return <journalContext.Provider value={subscribe}><eventsContext.Provider value={{
		buffer, status, reconnected, lagged, voice, clear: () => setBuffer(previous => ({ ...previous, rows: [], bytes: 0 })),
	}}>{children}</eventsContext.Provider></journalContext.Provider>;
}

function summary({ payload, source }: Envelope) {
	const p = (payload ?? {}) as Record<string, unknown>;
	return [p.StarSystem || p.SystemName || p.systemName, p.StationName || p.stationName,
		p.BodyName || p.Body, p.Name_Localised || p.Name].filter(value => typeof value === "string").join(" · ")
		|| (source === "snapshot" ? "Current state snapshot" : "Private journal observation");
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

function Detail({ row }: { row: Row | null }) {
	const [view, setView] = useState("Fields");
	const [notice, setNotice] = useState("");
	if (!row) return <section className="panel"><h2>Event details</h2><p>Select an event to inspect it.</p></section>;
	const event = row.envelope;
	const received = event.received_at_unix == null ? null : new Date(Number(event.received_at_unix) * 1000);
	const json = JSON.stringify(view === "Envelope" ? event : event.payload, null, 2);
	return <section className="panel event-detail">
		<h2>{event.kind} · {sources[event.source]}</h2>
		<p>{summary(event)}</p>
		<dl className="metrics">
			<div><dt>Sequence</dt><dd>{event.sequence ?? "—"}</dd></div>
			<div><dt>Event ID</dt><dd title={event.id}>{event.id ?? "—"}</dd></div>
			<div><dt>Observed</dt><dd>{event.observed_at ?? "—"}</dd></div>
			<div><dt>Received</dt><dd>{received?.toLocaleString() ?? "—"}</dd></div>
			<div><dt>Arrival</dt><dd>{row.arrived.toLocaleTimeString()}</dd></div>
			<div><dt>Replay</dt><dd>{event.replay == null ? "Unknown" : event.replay ? "Yes" : "No"}</dd></div>
		</dl>
		{event.processing && <p>{event.processing}</p>}
		<div className="controls">
			{["Fields", "Payload JSON", "Envelope"].map(value => <button key={value} aria-pressed={view === value}
				onClick={() => { setView(value); setNotice(""); }}>{value}</button>)}
			<button onClick={async () => {
				try { await navigator.clipboard.writeText(json); setNotice("JSON copied"); }
				catch { setNotice("Clipboard unavailable. Copy from the JSON view."); }
			}}>Copy JSON</button>
		</div>
		<p role="status">{notice}</p>
		{view === "Fields" ? fields(event.payload) : <pre>{json}</pre>}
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
		<h1>Live events</h1>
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
				{Object.entries(sources).map(([value, label]) => <option key={value} value={value}>{label}</option>)}
			</select></label>
			<label>Type <select value={kind} onChange={event => setKind(event.target.value)}>
				<option value="">All event types</option>
				{kinds.map(value => <option key={value}>{value}</option>)}
			</select></label>
			<button aria-pressed={frozen !== null} onClick={() => freeze(frozen ? null : buffer.rows)}>{frozen ? "Resume list" : "Freeze list"}</button>
			<button onClick={() => { clear(); if (frozen) freeze([]); select(null); }}>Clear</button>
			<span>{visible.length} events{frozen && " · Frozen, intake continues"}</span>
		</div>
		<div className="event-grid">
			<section className="panel event-list" aria-label="Event list">
				{visible.length === 0 && <p>{rows.length ? "No matching events" : "Waiting for live events"}</p>}
				{visible.map(row => <button key={row.key} aria-pressed={row === selected} onClick={() => select(row)}>
					<strong>{row.envelope.kind}</strong> · {sources[row.envelope.source]} · {row.arrived.toLocaleTimeString()}
					<span>{summary(row.envelope)}</span>
				</button>)}
			</section>
			<Detail key={selected?.key} row={selected} />
		</div>
	</>;
}
