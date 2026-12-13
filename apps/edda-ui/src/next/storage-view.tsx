import { useQuery } from "@tanstack/react-query";
import { useContext, useEffect, useRef, useState } from "react";
import { sessionContext } from "./access";
import { number, parseExact, ReaderRefused, readJson, statusLabel, time, type Credentials, type Feed, type Numeric } from "./feeds";
import { Metrics } from "./shared";

const endpoint = "/v1/dashboard/database";
const actions = {
	vacuum: "Vacuum + analyze table",
	analyze: "Analyze table",
	purge_evidence: "Purge unreferenced evidence older than 30 days",
	compact_baseline: "Compact baseline chunks",
} as const;
const tables = ["entity", "evidence", "baseline_chunk", "baseline_system"] as const;
type Action = keyof typeof actions;
type Table = typeof tables[number];
type Operation = { action: "vacuum" | "analyze"; table: Table } |
	{ action: "purge_evidence" | "compact_baseline"; limit: number };

const sizeColumns = [
	["table_bytes", "Table size"], ["index_bytes", "Index size"], ["total_bytes", "Total size"],
] as const;
type Size = typeof sizeColumns[number][0];
type StorageTable = Record<Size, Numeric> & {
	name: string; live_rows_estimate: Numeric; dead_rows_estimate: Numeric;
	last_vacuum: string | null; last_autovacuum: string | null;
	last_analyze: string | null; last_autoanalyze: string | null;
};
interface Snapshot extends Feed {
	database?: { name: string; size_bytes: Numeric; maintenance_user: string; connections: Numeric };
	tables?: StorageTable[];
	indexes?: { name: string; table: string; bytes: Numeric; scans: Numeric }[];
	activity?: { active: Numeric; waiting: Numeric; idle_in_transaction: Numeric; autovacuum: Numeric };
	accounting?: string;
}

function bytes(value: Numeric) {
	let size = Number(value);
	const units = ["B", "KiB", "MiB", "GiB", "TiB", "PiB", "EiB"];
	let unit = 0;
	while (size >= 1024 && unit < units.length - 1) {
		size /= 1024;
		unit++;
	}
	return `${number(size, 1)} ${units[unit]}`;
}

function latest(first: string | null, second: string | null) {
	const timestamp = Math.max(first ? Date.parse(first) : -Infinity, second ? Date.parse(second) : -Infinity);
	return Number.isFinite(timestamp) ? time(timestamp / 1000) : "—";
}

function StorageSnapshot({ data }: { data: Snapshot }) {
	const [sort, setSort] = useState<{ field: Size; descending: boolean }>({ field: "total_bytes", descending: true });
	const rows = [...(data.tables ?? [])].sort((a, b) => {
		const difference = BigInt(a[sort.field]) - BigInt(b[sort.field]);
		return (sort.descending ? -1 : 1) * Math.sign(Number(difference)) || a.name.localeCompare(b.name);
	});
	return <>
		<p>{data.database?.name} · Sampled {time(data.sampled_at_unix)} · Maintenance login {data.database?.maintenance_user}</p>
		<Metrics values={[
			["Database size", data.database ? bytes(data.database.size_bytes) : "—"],
			["Connections", number(data.database?.connections)],
			["Active sessions", number(data.activity?.active)],
			["Lock waits", number(data.activity?.waiting)],
			["Idle transactions", number(data.activity?.idle_in_transaction)],
			["Autovacuum workers", number(data.activity?.autovacuum)],
		]} />
		{data.accounting && <p className="feed-status">{data.accounting}</p>}
		<h3>Galaxy tables</h3>
		{rows.length === 0 ? <p>No galaxy tables reported.</p> : <div className="storage-scroll"><table className="storage-table">
			<thead><tr><th scope="col">Table</th>
				{sizeColumns.map(([field, label]) => <th key={field} scope="col" aria-sort={sort.field === field ? sort.descending ? "descending" : "ascending" : undefined}>
					<button type="button" onClick={() => setSort({ field, descending: sort.field !== field || !sort.descending })}>
						{label}{sort.field === field && (sort.descending ? " ↓" : " ↑")}
					</button>
				</th>)}
				<th scope="col">Live rows</th><th scope="col">Dead rows</th><th scope="col">Last vacuum</th><th scope="col">Last analyze</th>
			</tr></thead>
			<tbody>{rows.map(row => <tr key={row.name}><th scope="row">{row.name}</th>
				{sizeColumns.map(([field]) => <td key={field}>{bytes(row[field])}</td>)}
				<td>{number(row.live_rows_estimate)}</td><td>{number(row.dead_rows_estimate)}</td>
				<td>{latest(row.last_vacuum, row.last_autovacuum)}</td><td>{latest(row.last_analyze, row.last_autoanalyze)}</td>
			</tr>)}</tbody>
		</table></div>}
		<h3>Galaxy indexes</h3>
		{!data.indexes?.length ? <p>No galaxy indexes reported.</p> : <div className="storage-scroll"><table className="storage-table">
			<thead><tr><th scope="col">Index</th><th scope="col">Table</th><th scope="col">Size</th><th scope="col">Scans</th></tr></thead>
			<tbody>{data.indexes.map(index => <tr key={index.name}><th scope="row">{index.name}</th><td>{index.table}</td><td>{bytes(index.bytes)}</td><td>{number(index.scans)}</td></tr>)}</tbody>
		</table></div>}
	</>;
}

function Maintenance({ credentials, available }: { credentials: Credentials; available: boolean }) {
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
	const maximum = action === "compact_baseline" ? 5 : 10000;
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
			if (!response.ok) throw new Error(`HTTP ${response.status}`);
			const body = parseExact<Record<string, unknown>>(await response.text());
			if (body.status !== (apply ? "completed" : "preview")) throw new Error("Unexpected maintenance response");
			setResult(body);
			if (!apply) setPreview(selected);
			setMessage(apply ? "Operation completed. Refresh storage to inspect the result." : "Preview ready. Review the operation and its effect before applying.");
		} catch (error) {
			if (!active.current) return;
			if (error instanceof ReaderRefused) credentials.onRefused?.();
			setFailed(true);
			setMessage(apply ? "Apply could not be confirmed. Refresh storage before retrying." : "Preview failed. Check database availability and maintenance permissions.");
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
				setLimit(next === "compact_baseline" ? "1" : "1000");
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
		<h1>Storage &amp; maintenance</h1>
		<section className="panel">
			<div className="controls"><h2>Database storage</h2>
				<button type="button" disabled={query.isFetching} onClick={() => void query.refetch()}>Refresh</button>
			</div>
			{query.isFetching && <p role="status">{query.isPending ? "Loading storage…" : "Refreshing storage…"}</p>}
			{query.isError && <p role="alert">Storage snapshot unavailable.{available && " Showing the last successful snapshot."}</p>}
			{available && query.data ? <StorageSnapshot data={query.data} /> : query.data && <p>{statusLabel(query.data.status)}</p>}
		</section>
		<Maintenance key={revision} credentials={credentials} available={available && !query.isError} />
	</div>;
}
