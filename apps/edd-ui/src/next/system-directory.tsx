import { useQuery } from "@tanstack/react-query";
import { Link, useRouter, useRouterState } from "@tanstack/react-router";
import {
	createContext, useContext, useEffect, useId, useRef, useState, type ReactNode,
} from "react";
import { sessionContext } from "./access";
import { validAddress as validSearchCenter } from "./explorer/url-state";
import { FeedHttpError, ReaderRefused, number, readJson, type Numeric } from "./feeds";
import { words } from "./words";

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

type Station = { id: string; name?: string | null; type?: string | null; updated_at?: string | null };
/** A star, planet or moon. Barycenters are in the list too, because other bodies orbit them. */
type Body = { body_id: number; name?: string; kind?: string; class?: string; scanned_at?: string };
/** A system with everything that was reported about it. Null is what nobody reported. */
type SystemRecord = DirectorySystem & {
	population?: number | null;
	allegiance?: string | null;
	/** How many stars, planets and moons the game counts. */
	body_count?: number | null;
	/** How many stations there are. The list ends after the first 1,000. */
	known_stations?: number | null;
	stations?: Station[] | null;
	bodies?: Body[] | null;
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
	/** Names the cell's source when it is not the snapshot. */
	source?: string;
	/** Labels for `ages`. */
	ageLabels?: readonly string[];
};
const systemsPath = "/v1/galaxy/systems";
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
	return useDirectoryQuery(path, (signal, token) => readJson<SystemRecord>(path!, signal, token));
}

type Position3 = { x?: number; y?: number; z?: number };

export function systemPosition(record?: SystemRecord, summary?: DirectorySystem): Position3 {
	const [x, y, z] = (record ?? summary)?.position_ly ?? [];
	return { x, y, z };
}

export function observedTime(observed?: string | null) {
	// Eddington records an unknown source time as the year-1 sentinel.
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

function Stations({ stations, total }: { stations?: Station[] | null; total?: number | null }) {
	return <details>
		<summary>Stations · {!stations?.length ? "Unknown" : total != null && stations.length < total ?
			`${number(stations.length)} of ${number(total)}` : number(stations.length)}</summary>
		{stations?.length ? <ul className="system-parts">{stations.map(station => <li key={station.id}>
			{station.name ?? "Unnamed"}<small>{station.type && `${words(station.type)} · `}{age(station.updated_at)}</small>
		</li>)}</ul> : <p className="caption">Nobody has reported a station.</p>}
	</details>;
}

function Bodies({ bodies, total }: { bodies: Body[]; total?: number | null }) {
	// The game's count has only these. More can be known than were reported to be there.
	const known = bodies.filter(body => body.kind === "star" || body.kind === "planet");
	const others = bodies.filter(body => !known.includes(body));
	const list = (some: Body[]) => <ul className="system-parts">{some.map(body => <li key={body.body_id}>
		{body.name ?? `Body ${body.body_id}`}<small>{words(body.class ?? body.kind ?? "unknown")}</small>
	</li>)}</ul>;
	return <details>
		<summary>Bodies · {total != null && known.length < total ? `${number(known.length)} of ${number(total)} recorded` :
			known.length ? number(known.length) : "Unknown"}</summary>
		{known.length ? list(known) : <p className="caption">Nobody has reported a body.</p>}
		{others.length > 0 && <><p className="caption">Not in the count of stars, planets and moons</p>{list(others)}</>}
	</details>;
}

export function SystemInspector({ address, summary, record, close, open }: {
	address?: string;
	summary?: DirectorySystem;
	record: ReturnType<typeof useSystemRecord>;
	close: () => void;
	/** Goes into the system, where the page can do that. */
	open?: () => void;
}) {
	const data = record.data;
	const observed = data?.updated_at ?? summary?.updated_at;
	const panel = useRef<HTMLElement>(null);
	useEffect(() => panel.current?.scrollIntoView?.({ block: "nearest" }), [address]);
	return <section ref={panel} className="panel system-panel" aria-label="System inspector">
		<div className="system-panel-header"><h2>{data?.name ?? summary?.name ?? "System inspector"}</h2>
			<button type="button" onClick={close} aria-label="Close system inspector">×</button></div>
		{address ? <>
			{open && <button type="button" className="system-open" onClick={open}>Look at the system</button>}
			{validSearchCenter(address) && <p className="controls">
				<Link to="/search" search={{ mode: "stations", system: address }}>Find stations nearby</Link>
				<Link to="/search" search={{ system: address }}>Search markets nearby</Link>
			</p>}
			<dl className="system-facts">
				<div><dt>Address</dt><dd>{address}</dd></div>
				<div><dt>Coordinates</dt><dd>{coordinates(systemPosition(data, summary))}</dd></div>
				<div><dt>Observed</dt><dd><Observed value={observed} /></dd></div>
				{data?.population != null && <div><dt>Population</dt><dd>{number(data.population)}</dd></div>}
				{data?.allegiance && <div><dt>Allegiance</dt><dd>{words(data.allegiance)}</dd></div>}
			</dl>
			{record.isPending && <p role="status">Loading system details…</p>}
			{record.error && <p role="status">{failure(record.error)} <button type="button" onClick={() => void record.refetch()}>Retry</button></p>}
			{data && <div className="system-sections">
				<Stations stations={data.stations} total={data.known_stations} />
				<Bodies bodies={data.bodies ?? []} total={data.body_count} />
			</div>}
		</> : <p role="status">Invalid system address.</p>}
	</section>;
}

export function CellSystems({ cell, select, close }: {
	cell: MapCell; select: (row: DirectorySystem) => void; close: () => void;
}) {
	const { minX, minZ, maxX, maxZ } = cell;
	const source = cell.source ?? "Snapshot";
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
		{cell.ages && <details><summary>{source} observation ages</summary>
			<dl className="system-sources">{cell.ages.map((count, index) => <div key={cell.ageLabels?.[index] ?? index}>
				<dt>{cell.ageLabels?.[index]}</dt><dd>{number(count)}</dd>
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
