import { useQuery } from "@tanstack/react-query";
import { useRouter, useRouterState } from "@tanstack/react-router";
import {
	createContext, useContext, useEffect, useId, useRef, useState, type ReactNode,
} from "react";
import { sessionContext } from "./access";
import { FeedHttpError, ReaderRefused, number, readJson, type Numeric } from "./feeds";
import { ageLabels } from "./density-map";

export type DirectorySystem = {
	address: string;
	name: string;
	/** Light-years from Sol. */
	position_ly: [x: number, y: number, z: number];
	/** When somebody there last reported anything. Null if it is known only from plotted routes. */
	updated_at: string | null;
};
/** Up to as many systems as the request allows. */
type DirectoryAnswer = {
	systems: DirectorySystem[];
	/** False if more systems match, or the server ran out of time before it had looked everywhere. */
	search_complete: boolean;
};

type NamedPart = { id?: number | string; name?: string; type?: string; provenance?: Provenance; stations?: NamedPart[] };
type Provenance = string | Record<string, string | [string, string] | [string, string, string]>;
type Coordinates = [unknown, unknown, unknown] | { x?: unknown; y?: unknown; z?: unknown };
type SystemRecord = {
	name?: string;
	// Spansh records and tiered reads use { x, y, z }; overlaid entity data uses [x, y, z].
	coords?: Coordinates;
	date?: string;
	updateTime?: string;
	population?: number | string;
	allegiance?: string;
	stations?: NamedPart[];
	bodies?: NamedPart[];
	bodyCount?: number | string;
	provenance?: Provenance;
};

export type MapCell = {
	minX: number;
	maxX: number;
	minZ: number;
	maxZ: number;
	systems: Numeric | bigint;
	populated: Numeric;
	ages?: readonly Numeric[];
	observed?: string;
	live?: boolean;
	/** Names the cell's source when it is neither the snapshot nor the live grid. */
	source?: string;
	/** Labels for `ages` when they are not the snapshot's eight buckets. */
	ageLabels?: readonly string[];
};
const systemsPath = "/v1/galaxy/systems";
const systemKeys = new Set(["id64", "systemAddress", "population"]);
const DirectoryContext = createContext<{
	available: boolean;
	selection?: { row: DirectorySystem; revision: number };
	remember: (row: DirectorySystem) => void;
}>({ available: false, remember: () => {} });

function useDirectoryQuery<T>(path: string | undefined, read: (signal: AbortSignal, token?: string) => Promise<T>) {
	const { revision, token, onRefused } = useContext(sessionContext);
	const query = useQuery({
		queryKey: ["system-directory", revision, path],
		enabled: path !== undefined,
		queryFn: ({ signal }) => read(signal, token),
		retry: false,
	});
	const refused = query.error instanceof ReaderRefused;
	useEffect(() => {
		if (refused) onRefused?.();
	}, [refused, onRefused]);
	return query;
}

export function SystemDirectory({ children }: { children: ReactNode }) {
	const [selection, setSelection] = useState<{ row: DirectorySystem; revision: number }>();
	const remember = (row: DirectorySystem) => setSelection(previous => ({ row, revision: (previous?.revision ?? 0) + 1 }));
	const probe = useDirectoryQuery(systemsPath, async (signal, token) => {
		try {
			await readJson(systemsPath, signal, token);
			return true;
		} catch (error) {
			// The directory rejects a missing query before accessing storage.
			if (error instanceof FeedHttpError && error.status === 400) return true;
			if (error instanceof FeedHttpError && error.status === 404) return false;
			throw error;
		}
	});
	return <DirectoryContext.Provider value={{ available: probe.data ?? probe.isError, selection, remember }}>
		{children}
	</DirectoryContext.Provider>;
}

function validAddress(address: string | null) {
	return address && /^\d{1,20}$/.test(address) && BigInt(address) <= 18446744073709551615n ? BigInt(address).toString() : undefined;
}

export function useSystemSelection() {
	const router = useRouter();
	const location = useRouterState({ select: state => state.location });
	const raw = new URLSearchParams(location.searchStr).get("system");
	const address = validAddress(raw);
	const { available, selection, remember } = useContext(DirectoryContext);
	// The explorer keeps its own view and selects in place; elsewhere selection opens the galaxy page.
	const to = location.pathname === "/explorer" ? "/explorer" : "/galaxy";
	function select(row?: DirectorySystem) {
		if (row) remember(row);
		void router.navigate({
			to,
			search: { ...(location.pathname === to ? location.search : {}), system: row?.address },
		});
	}
	const selected = selection?.row.address === address ? selection : undefined;
	return { available, address, invalid: raw !== null && !address, summary: selected?.row, revision: selected?.revision, select };
}

export function useSystemRecord(address?: string) {
	const path = address ? `/v1/galaxy/system/${address}` : undefined;
	return useDirectoryQuery(path, (signal, token) => readJson<SystemRecord>(path!, signal, token, systemKeys));
}

type Position3 = { x?: number; y?: number; z?: number };

function finite(value: unknown) {
	return typeof value === "number" && Number.isFinite(value) ? value : undefined;
}

export function systemPosition(record?: SystemRecord, summary?: DirectorySystem): Position3 {
	const coords = record?.coords;
	const [x, y, z] = Array.isArray(coords) ? coords :
		coords && typeof coords === "object" ? [coords.x, coords.y, coords.z] : summary?.position_ly ?? [];
	return { x: finite(x), y: finite(y), z: finite(z) };
}

export function observedTime(observed?: string | null) {
	// Edda records an unknown source time as the year-1 sentinel.
	if (!observed || observed.startsWith("0001-")) return undefined;
	// Spansh also emits UTC timestamps with a space separator and no offset.
	const iso = observed.replace(" ", "T").replace(/(\.\d{3})\d+/, "$1");
	const timestamp = Date.parse(/T.*(?:Z|[+-]\d{2}:?\d{2})$/i.test(iso) ? iso : `${iso}Z`);
	return Number.isFinite(timestamp) ? timestamp : undefined;
}

function age(observed?: string | null) {
	const timestamp = observedTime(observed);
	if (timestamp === undefined) return "Age unknown";
	const days = Math.max(0, Math.floor((Date.now() - timestamp) / 86400000));
	return days === 0 ? "Less than a day old" : `${number(days)} ${days === 1 ? "day" : "days"} old`;
}

function Observed({ value }: { value?: string | null }) {
	const timestamp = observedTime(value);
	if (timestamp === undefined) return <>Unknown</>;
	const iso = new Date(timestamp).toISOString();
	return <><time dateTime={iso}>{iso.slice(0, 16).replace("T", " ")} UTC</time><small>{age(value)}</small></>;
}

function coordinates({ x, y, z }: Position3) {
	return [x, y, z].map((value, i) => `${"XYZ"[i]} ${value === undefined ? "—" : value.toLocaleString("en-US", { maximumFractionDigits: 5 })}`).join(" · ") + " ly";
}

function resultLabel(row: DirectorySystem) {
	return <><strong>{row.name}</strong><small>{coordinates(systemPosition(undefined, row))} · {age(row.updated_at)}</small></>;
}

function failure(error: Error) {
	if (error instanceof FeedHttpError) {
		if (error.code === "system_not_found") return "System not found.";
		if (error.code === "busy" || error.code === "galaxy_directory_busy" ||
			error.status === 429 || error.status === 504 || error.status === 503 && !error.code) return "System directory busy. Try again.";
	}
	return "System directory unavailable.";
}

/** Finds a system by name. It opens the selection unless `onSelect` takes it. */
export function SystemSearch({ label = "Search systems", onSelect }: {
	label?: string; onSelect?: (row: DirectorySystem) => void;
}) {
	const { available, select } = useSystemSelection();
	const input = useRef<HTMLInputElement>(null);
	const list = useId();
	const [value, setValue] = useState("");
	const [debounced, setDebounced] = useState("");
	const [open, setOpen] = useState(false);
	const [active, setActive] = useState(0);
	const prefix = value.trim();
	const valid = prefix.length > 0 && new TextEncoder().encode(prefix).length <= 256;
	useEffect(() => {
		const timeout = setTimeout(() => setDebounced(prefix), 220);
		return () => clearTimeout(timeout);
	}, [prefix]);
	const path = available && open && valid && prefix === debounced ?
		`${systemsPath}?${new URLSearchParams({ q: prefix, limit: "20" })}` : undefined;
	const query = useDirectoryQuery(path, (signal, token) => readJson<DirectoryAnswer>(path!, signal, token));
	const rows = query.data?.systems ?? [];
	const hidden = !available || query.error instanceof FeedHttpError && query.error.status === 404;
	const expanded = open && prefix.length > 0;
	useEffect(() => {
		// The page's own search keeps the shortcut.
		if (hidden || onSelect) return;
		function shortcut(event: KeyboardEvent) {
			if (event.defaultPrevented || event.isComposing) return;
			const target = event.target;
			const editing = target instanceof window.Element && target.closest("input, textarea, select, [contenteditable]:not([contenteditable=false])");
			if ((event.key === "/" && !editing && !event.ctrlKey && !event.metaKey && !event.altKey) ||
				(event.key.toLowerCase() === "k" && (event.ctrlKey || event.metaKey) && !event.altKey)) {
				event.preventDefault();
				input.current?.focus();
				setOpen(true);
			}
		}
		window.addEventListener("keydown", shortcut);
		return () => window.removeEventListener("keydown", shortcut);
	}, [hidden, onSelect]);
	useEffect(() => {
		if (expanded) document.getElementById(`${list}-${active}`)?.scrollIntoView({ block: "nearest" });
	}, [active, expanded, list]);
	if (hidden) return null;
	function choose(row: DirectorySystem) {
		if (onSelect) {
			onSelect(row);
			setValue("");
		} else select(row);
		setOpen(false);
	}
	return <div className="system-search">
		<div className="system-search-field">
			<input ref={input} type="search" role="combobox" aria-label={label} aria-autocomplete="list"
				aria-expanded={expanded && rows.length > 0} aria-controls={expanded && rows.length ? list : undefined}
				aria-activedescendant={expanded && rows[active] ? `${list}-${active}` : undefined}
				placeholder={label} value={value} autoComplete="off" maxLength={256}
				onFocus={() => setOpen(true)} onBlur={() => setOpen(false)}
				onChange={event => { setValue(event.target.value); setActive(0); setOpen(true); }}
				onKeyDown={event => {
					if (event.key === "Escape") {
						if (open) event.preventDefault();
						setOpen(false);
					} else if (event.key === "ArrowDown" || event.key === "ArrowUp") {
						event.preventDefault();
						setOpen(true);
						if (rows.length) setActive(index => (index + rows.length + (event.key === "ArrowDown" ? 1 : -1)) % rows.length);
					} else if (event.key === "Enter" && expanded) {
						// Never submit an enclosing form while a system is being chosen.
						event.preventDefault();
						if (rows[active]) choose(rows[active]);
					}
				}} />
			{!onSelect && <kbd aria-hidden="true">/</kbd>}
		</div>
		{expanded && <div className="system-search-popover">
			{rows.length > 0 && <ul role="listbox" id={list} aria-label="System results" className="system-results">
				{rows.map((row, index) => <li key={row.address} id={`${list}-${index}`} role="option"
					aria-selected={active === index} onPointerMove={() => setActive(index)}
					onMouseDown={event => event.preventDefault()} onClick={() => choose(row)}>{resultLabel(row)}</li>)}
			</ul>}
			<p className={rows.length ? "visually-hidden" : "caption"} role="status">{!valid ? "Search text is too long." :
				query.error ? failure(query.error) : !query.data ? "Searching systems…" :
				rows.length ? `${rows.length} ${rows.length === 1 ? "system" : "systems"} found${query.data.search_complete ? "" : ". Type more of the name to narrow the list."}` :
				query.data.search_complete ? "No matching systems." : "No system found in time. Type more of the name."}</p>
		</div>}
	</div>;
}

function Sources({ value }: { value?: Provenance }) {
	if (!value) return null;
	if (typeof value === "string") return <p className="caption">Source · {value}</p>;
	const entries = Object.entries(value).flatMap(([field, stamp]) =>
		typeof stamp === "string" ? [[field, stamp]] : Array.isArray(stamp) && typeof (stamp[2] ?? stamp[1]) === "string" ? [[field, stamp[2] ?? stamp[1]]] : []);
	return entries.length ? <dl className="system-sources">{entries.map(([field, source]) =>
		<div key={field}><dt>{field}</dt><dd>{source}</dd></div>)}</dl> : null;
}

function stationsOf(data: SystemRecord) {
	// Spansh lists body-attached stations under their bodies.
	const lists = [data.stations, ...(data.bodies ?? []).map(body => body.stations)].filter(Array.isArray);
	if (!lists.length) return undefined;
	const seen = new Set<string>();
	return lists.flat().filter(station => {
		if (station.id == null) return true;
		const id = String(station.id);
		return !seen.has(id) && Boolean(seen.add(id));
	});
}

function Parts({ label, parts, count }: { label: string; parts?: NamedPart[]; count?: number | string }) {
	const listed = parts?.length;
	const total = count == null ? listed : Number(count);
	const summary = total === undefined ? "Unknown" :
		listed !== undefined && listed !== total ? `${number(listed)} of ${number(total)} recorded` : number(total);
	return <details>
		<summary>{label} · {summary}</summary>
		{parts?.length ? <ul className="system-parts">{parts.map((part, index) => <li key={index}>
			{part.name ?? "Unnamed"}{part.type && <small>{part.type}</small>}<Sources value={part.provenance} />
		</li>)}</ul> : <p className="caption">{parts ? "No entries recorded." : "List unavailable."}</p>}
	</details>;
}

export function SystemInspector({ address, summary, record, close }: {
	address?: string;
	summary?: DirectorySystem;
	record: ReturnType<typeof useSystemRecord>;
	close: () => void;
}) {
	const data = record.data;
	const observed = summary?.updated_at ?? data?.date ?? data?.updateTime;
	const panel = useRef<HTMLElement>(null);
	useEffect(() => panel.current?.scrollIntoView?.({ block: "nearest" }), [address]);
	return <section ref={panel} className="panel system-panel" aria-label="System inspector">
		<div className="system-panel-header"><h2>{data?.name ?? summary?.name ?? "System inspector"}</h2>
			<button type="button" onClick={close} aria-label="Close system inspector">×</button></div>
		{address ? <>
			<dl className="system-facts">
				<div><dt>Address</dt><dd>{address}</dd></div>
				<div><dt>Coordinates</dt><dd>{coordinates(systemPosition(data, summary))}</dd></div>
				<div><dt>Observed</dt><dd><Observed value={observed} /></dd></div>
				{data?.population != null && <div><dt>Population</dt><dd>{number(data.population)}</dd></div>}
				{data?.allegiance && <div><dt>Allegiance</dt><dd>{data.allegiance}</dd></div>}
			</dl>
			{record.isPending && <p role="status">Loading system details…</p>}
			{record.error && <p role="status">{failure(record.error)} <button type="button" onClick={() => void record.refetch()}>Retry</button></p>}
			{data && <div className="system-sections">
				<Parts label="Stations" parts={stationsOf(data)} />
				<Parts label="Bodies" parts={data.bodies} count={data.bodyCount} />
				{data.provenance && <details><summary>Sources</summary><Sources value={data.provenance} /></details>}
			</div>}
		</> : <p role="status">Invalid system address.</p>}
	</section>;
}

export function CellSystems({ cell, select, close }: {
	cell: MapCell; select: (row: DirectorySystem) => void; close: () => void;
}) {
	const { minX, minZ, maxX, maxZ } = cell;
	const source = cell.source ?? (cell.live ? "Live grid" : "Snapshot");
	const labels = cell.ageLabels ?? ageLabels;
	const path = `${systemsPath}?${new URLSearchParams({
		x0: String(minX), z0: String(minZ), x1: String(maxX), z1: String(maxZ), limit: "50",
	})}`;
	const results = useDirectoryQuery(path, (signal, token) => readJson<DirectoryAnswer>(path, signal, token));
	const panel = useRef<HTMLElement>(null);
	useEffect(() => panel.current?.scrollIntoView?.({ block: "nearest" }), [path]);
	return <section ref={panel} className="panel system-panel" aria-label="Systems in cell">
		<div className="system-panel-header"><h2>Systems in cell</h2>
			<button type="button" onClick={close} aria-label="Close cell results">×</button></div>
		<dl className="system-facts">
			<div><dt>Cell</dt><dd>X {number(minX)} to {number(maxX)} ly<small>Z {number(minZ)} to {number(maxZ)} ly</small></dd></div>
			<div><dt>{source}</dt><dd>{number(cell.systems.toString())} systems<small>{number(cell.populated)} populated · {age(cell.observed)}</small></dd></div>
		</dl>
		{cell.ages && <details><summary>{cell.source ?? (cell.live ? "Live" : "Snapshot")} observation ages</summary>
			<dl className="system-sources">{cell.ages.map((count, index) => <div key={labels[index] ?? index}>
				<dt>{labels[index]}</dt><dd>{number(count)}</dd>
			</div>)}</dl></details>}
		{results.isPending && <p role="status">Loading systems…</p>}
		{results.error && <p role="status">{failure(results.error)} <button type="button" onClick={() => void results.refetch()}>Retry</button></p>}
		{results.data?.systems.length === 0 && <p role="status">{results.data.search_complete ?
			"No known systems in this cell." : "No system found in time."}</p>}
		{results.data && results.data.systems.length > 0 && <>
			<p className="caption">Closest to cell center{!results.data.search_complete && ` · First ${results.data.systems.length}`}</p>
			<ul className="system-results">{results.data.systems.map(row => <li key={row.address}>
				<button type="button" onClick={() => select(row)}>{resultLabel(row)}</button>
			</li>)}</ul>
		</>}
	</section>;
}
