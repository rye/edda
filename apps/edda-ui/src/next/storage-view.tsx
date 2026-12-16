import { useQuery } from "@tanstack/react-query";
import { useContext, useEffect, useId, useRef, useState } from "react";
import { sessionContext } from "./access";
import { bytes, number, parseExact, ReaderRefused, readJson, statusLabel, time, type Credentials, type Feed, type Numeric } from "./feeds";
import { Metrics } from "./shared";

const endpoint = "/v1/dashboard/database";
const actions = {
	vacuum: "Vacuum + analyze table",
	analyze: "Analyze table",
	purge_evidence: "Purge unreferenced evidence older than 30 days",
	compact_records: "Compact system record chunks",
} as const;
const tables = ["entity", "evidence", "system_record_chunk", "system_record_location"] as const;
type Action = keyof typeof actions;
type Table = typeof tables[number];
type Operation = { action: "vacuum" | "analyze"; table: Table } |
	{ action: "purge_evidence" | "compact_records"; limit: number };

const sizeColumns = [
	["table_bytes", "Table size"], ["index_bytes", "Index size"], ["total_bytes", "Total size"],
] as const;
type Size = typeof sizeColumns[number][0];
type StorageTable = Record<Size, Numeric> & {
	name: string; description?: string | null; live_rows_estimate: Numeric; dead_rows_estimate: Numeric;
	last_vacuum: string | null; last_autovacuum: string | null;
	last_analyze: string | null; last_autoanalyze: string | null;
};
interface Snapshot extends Feed {
	database?: {
		name: string; size_bytes: Numeric; maintenance_user: string; connections: Numeric;
		cache_hit_ratio?: Numeric | null; deadlocks?: Numeric; stats_reset?: string | null;
	};
	tables?: StorageTable[];
	indexes?: { name: string; description?: string | null; table: string; bytes: Numeric; scans: Numeric }[];
	activity?: { active: Numeric; waiting: Numeric; idle_in_transaction: Numeric; autovacuum: Numeric };
	accounting?: string;
}

function total(tables: StorageTable[], field: Size) {
	return tables.reduce((sum, table) => sum + BigInt(table[field]), 0n).toString();
}

function latest(first: string | null, second: string | null) {
	const timestamp = Math.max(first ? Date.parse(first) : -Infinity, second ? Date.parse(second) : -Infinity);
	return Number.isFinite(timestamp) ? time(timestamp / 1000) : "—";
}

function Named({ item }: { item: { name: string; description?: string | null } }) {
	const id = useId();
	if (!item.description) return <th scope="row">{item.name}</th>;
	// Screen readers repeat a row header for its cells, so name the row without the description.
	return <th scope="row" aria-labelledby={`${id}name`} aria-describedby={`${id}use`}>
		<span id={`${id}name`}>{item.name}</span><small id={`${id}use`}>{item.description}</small>
	</th>;
}

function StorageSnapshot({ data }: { data: Snapshot }) {
	const [sort, setSort] = useState<{ field: Size; descending: boolean }>({ field: "total_bytes", descending: true });
	const rows = [...(data.tables ?? [])].sort((a, b) => {
		const difference = BigInt(a[sort.field]) - BigInt(b[sort.field]);
		return (sort.descending ? -1 : 1) * Math.sign(Number(difference)) || a.name.localeCompare(b.name);
	});
	const database = data.database;
	const identity = `${database?.name ?? "Database"} · Maintenance login ${database?.maintenance_user ?? "—"}`;
	return <>
		<p className="feed-status"><span title={identity}>{identity}</span><span>Sampled {time(data.sampled_at_unix)}</span></p>
		<Metrics values={[
			["Database size", database ? bytes(database.size_bytes) : "—"],
			["Galaxy tables + TOAST", bytes(total(data.tables ?? [], "table_bytes"))],
			["Galaxy indexes", bytes(total(data.tables ?? [], "index_bytes"))],
			["Connections", number(database?.connections)],
			["Active sessions", number(data.activity?.active)],
			["Lock waits", number(data.activity?.waiting)],
			["Idle transactions", number(data.activity?.idle_in_transaction)],
			["Autovacuum workers", number(data.activity?.autovacuum)],
			["Cache hit ratio", database?.cache_hit_ratio == null ? "—" : `${(Number(database.cache_hit_ratio) * 100).toFixed(2)}%`],
			["Deadlocks", number(database?.deadlocks)],
		]} />
		{data.accounting && <p className="feed-status">{data.accounting}</p>}
		<h3>Galaxy tables</h3>
		{rows.length === 0 ? <p>No galaxy tables reported.</p> : <div className="storage-scroll"><table className="storage-table">
			<thead><tr><th scope="col">Table</th>
				{sizeColumns.map(([field, label]) => <th key={field} scope="col" className="num" aria-sort={sort.field === field ? sort.descending ? "descending" : "ascending" : undefined}>
					<button type="button" onClick={() => setSort({ field, descending: sort.field !== field || !sort.descending })}>
						{label}{sort.field === field && (sort.descending ? " ↓" : " ↑")}
					</button>
				</th>)}
				<th scope="col" className="num">Live rows</th><th scope="col" className="num">Dead rows</th>
				<th scope="col">Last vacuum</th><th scope="col">Last analyze</th>
			</tr></thead>
			<tbody>{rows.map(row => <tr key={row.name}><Named item={row} />
				{sizeColumns.map(([field]) => <td key={field} className="num">{bytes(row[field])}</td>)}
				<td className="num">{number(row.live_rows_estimate)}</td><td className="num">{number(row.dead_rows_estimate)}</td>
				<td>{latest(row.last_vacuum, row.last_autovacuum)}</td><td>{latest(row.last_analyze, row.last_autoanalyze)}</td>
			</tr>)}</tbody>
		</table></div>}
		<h3>Galaxy indexes</h3>
		{!data.indexes?.length ? <p>No galaxy indexes reported.</p> : <div className="storage-scroll"><table className="storage-table">
			<thead><tr><th scope="col">Index</th><th scope="col">Table</th><th scope="col" className="num">Size</th><th scope="col" className="num">Scans</th></tr></thead>
			<tbody>{data.indexes.map(index => <tr key={index.name}><Named item={index} /><td>{index.table}</td><td className="num">{bytes(index.bytes)}</td><td className="num">{number(index.scans)}</td></tr>)}</tbody>
		</table></div>}
	</>;
}

class MaintenanceFailed extends Error {
	constructor(readonly status: number, readonly code?: string) {
		super(`HTTP ${status}`);
	}
}

function failureMessage(error: unknown, apply: boolean) {
	const step = apply ? "Apply" : "Preview";
	if (error instanceof ReaderRefused) return `${step} refused: reader authentication failed.`;
	if (error instanceof MaintenanceFailed) {
		// The API takes one operation at a time and rejects invalid settings before running anything.
		if (error.status === 429) return `Another maintenance operation is running, so this ${step.toLowerCase()} did not start. Try again when it finishes.`;
		if (error.status === 400) return `The API rejected these maintenance settings. Nothing was ${apply ? "applied" : "previewed"}.`;
		if (error.code === "database_not_configured") return "Database maintenance is not configured in the API.";
		if (error.code === "maintenance_permission_required") return `The database login may not do this. Nothing was ${apply ? "applied" : "previewed"}.`;
		if (error.code === "maintenance_timed_out") return `The ${step.toLowerCase()} reached its time limit and was stopped. Run large operations from the command line.`;
	}
	return apply ? "Apply could not be confirmed. Refresh storage before retrying: the operation may have completed."
		: "Preview failed. Check that the API and its database are running.";
}

function Maintenance({ credentials, available, onApplied }: { credentials: Credentials; available: boolean; onApplied: () => void }) {
	const [action, setAction] = useState<Action>("vacuum");
	const [table, setTable] = useState<Table>("entity");
	const [limit, setLimit] = useState("1000");
	const [preview, setPreview] = useState<Operation>();
	const [result, setResult] = useState<Record<string, unknown>>();
	const [busy, setBusy] = useState(false);
	const [message, setMessage] = useState("");
	const [failed, setFailed] = useState(false);
	const inFlight = useRef(false);
	const active = useRef(false);
	useEffect(() => {
		active.current = true;
		return () => { active.current = false; };
	}, []);

	function clear() {
		setPreview(undefined);
		setResult(undefined);
		setMessage("");
		setFailed(false);
	}

	const needsTable = action === "vacuum" || action === "analyze";
	const maximum = action === "compact_records" ? 5 : 10000;
	const validLimit = Number.isInteger(Number(limit)) && Number(limit) >= 1 && Number(limit) <= maximum;
	const operation: Operation | undefined = needsTable ? { action, table } : validLimit ? { action, limit: Number(limit) } : undefined;

	async function submit(apply: boolean) {
		if (inFlight.current || !available || !operation) return;
		const selected = apply ? preview : operation;
		if (!selected || JSON.stringify(selected) !== JSON.stringify(operation)) return;
		inFlight.current = true;
		setBusy(true);
		clear();
		setMessage(apply ? "Applying the previewed operation…" : "Preparing preview…");
		try {
			const response = await fetch("/v1/dashboard/maintenance", {
				method: "POST",
				mode: "same-origin",
				// The page's no-referrer policy would make this POST send `Origin: null`, which the API refuses.
				referrerPolicy: "same-origin",
				credentials: "omit",
				redirect: "error",
				headers: {
					"content-type": "application/json",
					...(credentials.token && { authorization: `Bearer ${credentials.token}` }),
				},
				body: JSON.stringify({ ...selected, apply }),
			});
			if (!active.current) return;
			if (response.status === 401 || response.status === 403) throw new ReaderRefused();
			if (!response.ok) {
				let code: unknown;
				try { code = (JSON.parse(await response.text()) as { error?: unknown }).error; } catch { /* Not every failure has a JSON body. */ }
				throw new MaintenanceFailed(response.status, typeof code === "string" ? code : undefined);
			}
			const body = parseExact<Record<string, unknown>>(await response.text());
			if (body.status !== (apply ? "completed" : "preview")) throw new Error("Unexpected maintenance response");
			setResult(body);
			if (!apply) setPreview(selected);
			setMessage(apply ? "Operation completed. Storage is refreshing; PostgreSQL row estimates may update later."
				: "Preview ready. Review the operation and its effect before applying.");
			if (apply) onApplied();
		} catch (error) {
			if (!active.current) return;
			if (error instanceof ReaderRefused) credentials.onRefused?.();
			setFailed(true);
			setMessage(failureMessage(error, apply));
		} finally {
			inFlight.current = false;
			setBusy(false);
		}
	}

	return <section className="panel">
		<h2>Maintenance</h2>
		<fieldset className="controls storage-controls" disabled={busy || !available}>
			<label>Operation <select value={action} onChange={event => {
				const next = event.target.value as Action;
				setAction(next);
				setLimit(next === "compact_records" ? "1" : "1000");
				clear();
			}}>{Object.entries(actions).map(([value, label]) => <option key={value} value={value}>{label}</option>)}</select></label>
			{needsTable ? <label>Table <select value={table} onChange={event => {
				setTable(event.target.value as Table);
				clear();
			}}>{tables.map(value => <option key={value}>{value}</option>)}</select></label> :
				<label>Batch limit <input type="number" min={1} max={maximum} value={limit} onChange={event => {
					setLimit(event.target.value);
					clear();
				}} /></label>}
			<button type="button" disabled={!operation} onClick={() => void submit(false)}>Preview</button>
			<button type="button" disabled={!preview} onClick={() => void submit(true)}>Apply</button>
		</fieldset>
		<p role={failed ? "alert" : "status"}>{message || (available ? "Preview an operation to enable Apply." : "Maintenance requires an available storage snapshot.")}</p>
		{preview && <p className="storage-confirmation"><strong>{actions[preview.action]}</strong>
			{"table" in preview ? ` · ${preview.table}` : ` · Batch limit ${number(preview.limit)}`}
		</p>}
		{result && <>
			{typeof result.effect === "string" && <p>{result.effect}</p>}
			<details><summary>Result details</summary><pre className="storage-result">{JSON.stringify(result, null, 2)}</pre></details>
		</>}
	</section>;
}

export function StorageView() {
	const credentials = useContext(sessionContext);
	const { token, revision, onRefused } = credentials;
	const query = useQuery({
		queryKey: ["database", revision],
		queryFn: ({ signal }) => readJson<Snapshot>(endpoint, signal, token),
		retry: false,
		refetchOnWindowFocus: false,
	});
	useEffect(() => {
		if (query.error instanceof ReaderRefused) onRefused?.();
	}, [query.error, onRefused]);
	const available = query.data?.status === "available";
	return <div className="storage-view">
		<section className="panel">
			<div className="controls"><h2>Database storage</h2>
				<button type="button" disabled={query.isFetching} onClick={() => void query.refetch()}>Refresh</button>
			</div>
			{query.isFetching && <p role="status">{query.isPending ? "Loading storage…" : "Refreshing storage…"}</p>}
			{query.isError && <p role="alert">Storage snapshot unavailable.{available && " Showing the last successful snapshot."}</p>}
			{available && query.data ? <StorageSnapshot data={query.data} /> : query.data && <p>{statusLabel(query.data.status)}</p>}
		</section>
		<Maintenance key={revision} credentials={credentials} available={available && !query.isError} onApplied={() => void query.refetch()} />
	</div>;
}
