import { useQuery } from "@tanstack/react-query";
import { useContext, useEffect, useRef, useState } from "react";
import { sessionContext } from "./access";
import { bytes, number, parseExact, ReaderRefused, readJson, type Credentials, type Feed, type Numeric } from "./feeds";
import { FeedNotice, Updated } from "./backend/freshness";
import reports from "./backend/report.module.css";
import styles from "./storage-view.module.css";
import { Ago, Button, classes, Empty, ErrorNotice, Facts, Field, Loading, Notice, Panel, Stat, StatStrip, Table, type Column } from "./ui";

const endpoint = "/v1/dashboard/database";
const actions = {
	vacuum: "Vacuum + analyze table",
	analyze: "Analyze table",
} as const;
type Action = keyof typeof actions;
interface Operation { action: Action; table: string }

type Size = "table_bytes" | "index_bytes" | "total_bytes";
type StorageTable = Record<Size, Numeric> & {
	schema: string; name: string; description?: string | null; can_maintain: boolean; live_rows_estimate: Numeric; dead_rows_estimate: Numeric;
	last_vacuum: string | null; last_autovacuum: string | null;
	last_analyze: string | null; last_autoanalyze: string | null;
};
interface Snapshot extends Feed {
	database?: {
		name: string; size_bytes: Numeric; maintenance_user: string; connections: Numeric;
		cache_hit_ratio?: Numeric | null; deadlocks?: Numeric; stats_reset?: string | null;
	};
	tables?: StorageTable[];
	indexes?: { schema: string; name: string; description?: string | null; table: string; bytes: Numeric; scans: Numeric }[];
	activity?: { active: Numeric; waiting: Numeric; idle_in_transaction: Numeric; autovacuum: Numeric };
	accounting?: string;
}

function total(tables: StorageTable[], field: Size) {
	return tables.reduce((sum, table) => sum + BigInt(table[field]), 0n).toString();
}

/** The later of the two, for a table that someone and PostgreSQL itself may have cleaned. */
function latest(first: string | null, second: string | null) {
	return first && second ? Date.parse(first) > Date.parse(second) ? first : second : first ?? second;
}

const key = (item: { schema: string; name: string }) => `${item.schema}.${item.name}`;
const named = ({ schema, name, description }: { schema: string; name: string; description?: string | null }) =>
	<>{schema}.{name}{description && <small className={styles.use}>{description}</small>}</>;
const size = (field: Size, label: string): Column<StorageTable> =>
	({ id: field, label, end: true, descending: true, value: row => String(row[field]), cell: row => bytes(row[field]) });
const rows = (value: Numeric) => number(value, 0);

const tableColumns: Column<StorageTable>[] = [
	{ id: "name", label: "Table", value: row => `${row.name}.${row.schema}`, cell: named, name: key },
	size("total_bytes", "Total size"), size("table_bytes", "Table size"), size("index_bytes", "Index size"),
	{ id: "live", label: "Rows", end: true, descending: true, value: row => String(row.live_rows_estimate), cell: row => rows(row.live_rows_estimate) },
	{ id: "dead", label: "Dead rows", end: true, descending: true, value: row => String(row.dead_rows_estimate), cell: row => rows(row.dead_rows_estimate) },
	{ id: "vacuum", label: "Last vacuum", value: row => latest(row.last_vacuum, row.last_autovacuum), cell: row => <Ago time={latest(row.last_vacuum, row.last_autovacuum)} unknown="Never" /> },
	{ id: "analyze", label: "Last analyze", value: row => latest(row.last_analyze, row.last_autoanalyze), cell: row => <Ago time={latest(row.last_analyze, row.last_autoanalyze)} unknown="Never" /> },
];
type StorageIndex = NonNullable<Snapshot["indexes"]>[number];
const indexColumns: Column<StorageIndex>[] = [
	{ id: "name", label: "Index", value: row => `${row.name}.${row.schema}`, cell: named, name: key },
	{ id: "table", label: "Table", value: row => row.table, cell: row => `${row.schema}.${row.table}` },
	{ id: "bytes", label: "Size", end: true, descending: true, value: row => String(row.bytes), cell: row => bytes(row.bytes) },
	{ id: "scans", label: "Scans", end: true, descending: true, value: row => String(row.scans), cell: row => number(row.scans) },
];

function Overview({ data: { database, tables = [], activity, accounting } }: { data: Snapshot }) {
	return <div className={reports.stack}>
		<StatStrip>
			<Stat label="Whole database" value={database && bytes(database.size_bytes)} />
			<Stat label="Galaxy tables" value={bytes(total(tables, "table_bytes"))} />
			<Stat label="Galaxy indexes" value={bytes(total(tables, "index_bytes"))} />
			<Stat label="Waiting for a lock" value={activity && number(activity.waiting)} note={activity && Number(activity.waiting) > 0 ? "Something blocks them" : undefined} />
		</StatStrip>
		<details>
			<summary>Details</summary>
			<Facts facts={[
				["Connections", database && number(database.connections)], ["Active sessions", activity && number(activity.active)],
				["Idle transactions", activity && number(activity.idle_in_transaction)], ["Autovacuum workers", activity && number(activity.autovacuum)],
				["Cache hit ratio", database?.cache_hit_ratio == null ? undefined : `${(Number(database.cache_hit_ratio) * 100).toFixed(2)}%`],
				["Deadlocks", database?.deadlocks == null ? undefined : number(database.deadlocks)],
				["Database", database?.name], ["Maintenance login", database?.maintenance_user],
			]} />
			{accounting && <p className={reports.quiet}>{accounting}</p>}
		</details>
	</div>;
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

function Maintenance({ credentials, available, tables, onApplied }: { credentials: Credentials; available: boolean; tables: string[]; onApplied: () => void }) {
	const [action, setAction] = useState<Action>("vacuum");
	const [chosen, setTable] = useState("system");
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

	const table = tables.includes(chosen) ? chosen : tables[0];
	const operation: Operation | undefined = table === undefined ? undefined : { action, table };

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
				credentials: "same-origin",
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

	return <Panel title="Clean up a table" note="A preview changes nothing. It says what will run, and only then can you run it.">
		<div className={reports.stack}>
			<fieldset className={classes(reports.filters, styles.controls)} disabled={busy || !available || !tables.length} aria-label="Clean up a table">
				<Field label="Operation"><select value={action} onChange={event => {
					setAction(event.target.value as Action);
					clear();
				}}>{Object.entries(actions).map(([value, label]) => <option key={value} value={value}>{label}</option>)}</select></Field>
				<Field label="Table"><select value={table} onChange={event => {
					setTable(event.target.value);
					clear();
				}}>{tables.map(value => <option key={value}>{value}</option>)}</select></Field>
				<Button disabled={!operation} onClick={() => void submit(false)}>Preview</Button>
				<Button look="primary" disabled={!preview} onClick={() => void submit(true)}>Apply</Button>
			</fieldset>
			{failed ? <Notice tone="danger">{message}</Notice> : <p role="status">{message || (!available ? "This needs a current storage report."
				: tables.length ? "Preview an operation to enable Apply." : "The maintenance login does not own the galaxy tables.")}</p>}
			{preview && <p className={styles.chosen}><strong>{actions[preview.action]}</strong> · {preview.table}</p>}
			{result && <>
				{typeof result.effect === "string" && <p>{result.effect}</p>}
				<details><summary>Result details</summary><pre className={reports.code}>{JSON.stringify(result, null, 2)}</pre></details>
			</>}
		</div>
	</Panel>;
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
	const data = query.data?.status === "available" ? query.data : undefined;
	const permitted = credentials.canMaintain !== false;
	return <>
		<Panel title="Database" note={<><Updated data={data} />{data && ". It does not refresh by itself."}</>}
			actions={<Button icon="refresh-cw" disabled={query.isFetching} onClick={() => void query.refetch()}>Refresh</Button>}>
			<div className={reports.stack}>
				<span className="visually-hidden" role="status">{query.isFetching && !query.isPending && "Refreshing storage…"}</span>
				{query.isPending ? <Loading label="Loading storage…" lines={4} />
					: query.isError ? <ErrorNotice>The storage report could not be loaded.{data ? <> What you see is from <Ago time={data.sampled_at_unix} />.</> : " Refresh to try again."}</ErrorNotice>
					: !data && query.data && <FeedNotice data={query.data} subject="The storage report" />}
				{data && <Overview data={data} />}
			</div>
		</Panel>
		{permitted ? <Maintenance key={revision} credentials={credentials} available={Boolean(data) && !query.isError}
			tables={(query.data?.tables ?? []).filter(table => table.can_maintain).map(table => table.name).sort()} onApplied={() => void query.refetch()} />
			: <Panel title="Clean up a table"><p>Only an administrator can run maintenance.</p></Panel>}
		{data && <>
			<Panel title="Galaxy tables" note="Row counts are PostgreSQL's estimates.">
				<Table label="Galaxy tables" columns={tableColumns} rows={data.tables ?? []} rowKey={key} sort={["total_bytes", true]} limit={12}
					empty={<Empty title="No galaxy tables reported" icon="layers">The database login may not see them, or the galaxy schema is not there yet.</Empty>} />
			</Panel>
			<Panel title="Galaxy indexes" note="An index that is never scanned only costs space, unless a rare job needs it.">
				<Table label="Galaxy indexes" columns={indexColumns} rows={data.indexes ?? []} rowKey={key} sort={["bytes", true]} limit={12}
					empty={<Empty title="No galaxy indexes reported" icon="layers" />} />
			</Panel>
		</>}
	</>;
}
