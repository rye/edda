import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Link, useRouter, useRouterState } from "@tanstack/react-router";
import { useContext, useEffect, useId, useState, type FormEvent, type ReactNode } from "react";
import { sessionContext } from "./access";
import { FeedHttpError, number } from "./feeds";
import { failures, listTerms, runSearch, SearchFailure } from "./search-api";
import {
	carryDraft, decodeSearch, emptyDraft, encodeSearch, isActive, listed, readDraft, type Draft, type Field, type Values,
} from "./search-fields";
import { ageText, modes, sortRows, type Column, type Mode, type Position, type Row, type Sort } from "./search-modes";
import { systemPosition, SystemSearch, useSystemRecord, type DirectorySystem } from "./system-directory";
import { words } from "./words";

type Problems = Readonly<Record<string, string>>;

/** Service choices for common errands. Each replaces the chosen services and nothing else. */
const stationPresets = [
	["Repair and refuel", "Refuel,Repair"],
	["Sell exploration data", "Universal Cartographics"],
	["Sell biological samples", "Vista Genomics"],
	["Trade materials", "Material Trader"],
	["Find Interstellar Factors", "Interstellar Factors"],
] as const;

const sameChoices = (a: string, b: string) => listed(a).sort().join() === listed(b).sort().join();

const emperor = "arissa_lavigny_duval";
const company = "East India Company";
const colony = { survey: "overview", colonizable: "true", max_population: "0", rocky: "true" };
const systemPresets: readonly [string, Draft][] = [
	["EIC influence", { faction: company, min_population: "1" }],
	["EIC colonies", { ...colony, claim_faction: company }],
	["Imperial colonies in Arissa’s reach", { ...colony, claim_allegiance: "empire", acquisition_power: emperor }],
	["Arissa acquisition targets", { min_population: "1", power_states: "unoccupied", acquisition_power: emperor }],
	["Fill EIC + Arissa colony search", { ...colony, survey: "footfall", min_leads: "3", claim_faction: company,
		departure_faction: company, departure_power: emperor, acquisition_power: emperor }],
];

/** Names to choose from while typing. Without them the box still works. */
function Suggestions({ id, vocabulary }: { id: string; vocabulary: string }) {
	const { token, revision } = useContext(sessionContext);
	const { data = [] } = useQuery({
		queryKey: ["search-terms", revision, vocabulary],
		queryFn: ({ signal }) => listTerms(vocabulary, signal, token),
		staleTime: Infinity, retry: false, refetchOnWindowFocus: false, refetchOnReconnect: false,
	});
	return <datalist id={id}>{data.map(name => <option key={name} value={name} />)}</datalist>;
}

function FieldControl({ field, value, problem, change }: {
	field: Field; value: string; problem?: string; change: (value: string) => void;
}) {
	const id = useId();
	const describedBy = [field.hint && `${id}-hint`, problem && `${id}-problem`].filter(Boolean).join(" ") || undefined;
	const described = { "aria-describedby": describedBy, "aria-invalid": problem ? true : undefined };
	const notes = <>
		{field.hint && <small id={`${id}-hint`}>{field.hint}</small>}
		{problem && <small id={`${id}-problem`} className="search-problem">{problem}</small>}
	</>;
	if (field.kind === "toggle") return <div className="search-field search-toggle">
		<label><input type="checkbox" name={field.key} checked={value === "true"} {...described}
			onChange={event => change(String(event.target.checked))} /> {field.label}</label>{notes}
	</div>;
	if (field.kind === "many") {
		const chosen = new Set(listed(value));
		return <fieldset className="search-field search-many" aria-describedby={describedBy}>
			<legend>{field.label} <span>({chosen.size} chosen)</span></legend>{notes}
			<div className="search-options">{field.options.map(option => <label key={option}>
				<input type="checkbox" name={field.key} checked={chosen.has(option)} aria-invalid={described["aria-invalid"]}
					onChange={() => change(field.options.filter(item => chosen.has(item) !== (item === option)).join(","))} /> {words(option)}
			</label>)}</div>
		</fieldset>;
	}
	return <div className="search-field">
		<label htmlFor={id}>{field.label}</label>
		{field.kind === "choice" ?
			<select id={id} name={field.key} value={value} {...described} onChange={event => change(event.target.value)}>
				{field.options.map(([option, label]) => <option key={option} value={option}>{label}</option>)}
			</select> :
			// Numbers stay text so that an unusable value is still visible next to its problem.
			<input id={id} name={field.key} type="text" inputMode={field.kind === "number" ? field.integer ? "numeric" : "decimal" : undefined}
				autoComplete="off" required={field.required} list={field.kind === "text" && field.suggest ? `${id}-names` : undefined}
				value={value} {...described} onChange={event => change(event.target.value)} />}
		{field.kind === "text" && field.suggest && <Suggestions id={`${id}-names`} vocabulary={field.suggest} />}
		{notes}
	</div>;
}

interface Center { name: string; position?: Position; pending: boolean; problem?: string; retry?: () => void }

/** Resolves a center address. A system chosen on this page needs no lookup. */
function useCenter(address: string, picked: ReadonlyMap<string, DirectorySystem>): Center | undefined {
	const row = picked.get(address);
	const record = useSystemRecord(address && !row ? address : undefined);
	if (!address) return undefined;
	const { x, y, z } = systemPosition(record.data, row);
	const name = row?.name ?? record.data?.name ?? `System ${address}`;
	const position = x !== undefined && y !== undefined && z !== undefined ? [x, y, z] as const : undefined;
	if (!row && record.isPending) return { name, pending: true };
	// A failed refresh keeps the position already known.
	if (!row && !record.data && record.error instanceof FeedHttpError && record.error.code === "system_not_found") return {
		name, pending: false, problem: "Eddington has no record of that center system. Choose another.",
	};
	if (!row && !record.data && record.error) return {
		name, pending: false, problem: "The center system could not be looked up. Try again, or choose another.", retry: () => void record.refetch(),
	};
	return { name, position, pending: false, problem: position ? undefined : `Eddington does not know where ${name} is. Choose another center.` };
}

function CenterControl({ address, center, problem, pick }: {
	address: string; center?: Center; problem?: string; pick: (row?: DirectorySystem) => void;
}) {
	const label = useId();
	return <div className="search-field search-center" role="group" aria-labelledby={label}>
		<span id={label}>Search near</span>
		<p><strong>{address ? center?.name : "Your last confirmed position"}</strong>
			{address && <button type="button" onClick={() => pick()}>Use my position</button>}</p>
		<SystemSearch label="Choose a center system" onSelect={pick} />
		{problem && <small className="search-problem">{problem}</small>}
	</div>;
}

/**
 * Opens the explorer at the system, looking from 60 ly away. Without
 * coordinates the explorer finds the system by its address.
 */
export function explorerSearch({ system_address: system, coords = [] }: Row) {
	const target = coords.filter(value => typeof value === "number" && Number.isFinite(value)).map(value => Number(value!.toFixed(1)));
	return target.length === 3 ? { system, t: target.join(","), d: 60 } : { system };
}

function SystemCell({ row }: { row: Row }) {
	const name = row.system_name ?? `System ${row.system_address}`;
	return <>{name}<small>
		<Link to="/explorer" search={explorerSearch(row)} aria-label={`Show ${name} in the explorer`}>Explorer</Link>
		{" · "}
		<Link to="/galaxy" search={{ system: row.system_address }} aria-label={`Show ${name} on the galaxy page`}>Galaxy</Link>
	</small></>;
}

function cellContent(column: Column, row: Row): ReactNode {
	if (column.key === "system") return <SystemCell row={row} />;
	const value = column.value(row);
	if (value === null) return <span className="search-unknown">Unknown</span>;
	return column.cell ? column.cell(row) : typeof value === "number" ? number(value) : value;
}

function ResultsTable({ mode, values, rows }: { mode: Mode; values: Values; rows: readonly Row[] }) {
	const [chosen, setChosen] = useState<Sort>();
	const columns = mode.columns(values);
	const sorted = columns.find(column => column.key === chosen?.column);
	// Until a column is chosen, show the API's order untouched.
	const shown = chosen && sorted ? sortRows(rows, sorted, chosen.descending) : rows;
	const sort = chosen ?? mode.order(values).sort;
	return <div className="storage-scroll search-results" role="region" aria-label={`${mode.label} results`} tabIndex={0}>
		<table className="storage-table">
			<thead><tr>{columns.map(({ key, label, numeric, highestFirst = false }) => {
				const active = sort?.column === key;
				return <th key={key} scope="col" className={numeric ? "num" : undefined}
					aria-sort={active ? sort.descending ? "descending" : "ascending" : undefined}>
					<button type="button" onClick={() => setChosen({ column: key, descending: active ? !sort.descending : highestFirst })}>
						{label}{active && <span aria-hidden="true">{sort.descending ? " ↓" : " ↑"}</span>}
					</button>
				</th>;
			})}</tr></thead>
			<tbody>{shown.map(row => <tr key={`${row.system_address}:${row.market_id ?? row.body_id ?? ""}`}>
				{columns.map((column, position) => position === 0 ? <th key={column.key} scope="row">{cellContent(column, row)}</th> :
					<td key={column.key} className={column.numeric ? "num" : undefined}>{cellContent(column, row)}</td>)}
			</tr>)}</tbody>
		</table>
	</div>;
}

type Answer = {
	/** False when a search stopped at its work budget. Nothing is known beyond the radius. */
	search_complete?: boolean;
	searched_radius_ly?: number | null;
	limitations?: unknown;
	center_context?: {
		kind?: string; transport_gap?: boolean;
		location?: { system_name?: string | null; observation?: { observed_at?: string | null } | null } | null;
	};
};

/** Says how far a search that ran out of time can be trusted. */
function stoppedText({ search_complete: complete, searched_radius_ly: radius }: Answer) {
	if (complete !== false) return undefined;
	return typeof radius === "number" ?
		`The search ran out of time. Only results within ${radius.toLocaleString("en-US", { maximumFractionDigits: 1 })} ly are complete.` :
		"The search ran out of time, so results are incomplete.";
}

/** Says which center the API used. */
function centerText(answer: Answer, center?: Center) {
	const context = answer.center_context;
	if (context?.kind !== "last_confirmed_commander") return center ? `Centered on ${center.name}.` : undefined;
	const age = ageText(context.location?.observation?.observed_at);
	return `Centered on your last confirmed position, ${context.location?.system_name ?? "an unnamed system"} (${age ? `seen ${age.toLowerCase()}` : "age unknown"}).` +
		(context.transport_gap ? " Some journal data is missing, so you may have moved since." : "");
}

type Query = { data?: unknown; error: Error | null; isFetching: boolean; refetch: () => unknown };

/** The state of a search whose request is known. */
function QueryStatus({ mode, values, center, query }: { mode: Mode; values: Values; center?: Center; query: Query }) {
	if (query.isFetching) return <p>Searching…</p>;
	if (query.error) {
		const { reason, detail } = query.error instanceof SearchFailure ? query.error : new SearchFailure("unavailable");
		const failure = failures[reason];
		return <p><strong>{failure.title}</strong> {detail ? `${detail.charAt(0).toUpperCase()}${detail.slice(1)}.` : failure.next}{" "}
			{failure.retry && <button type="button" onClick={() => void query.refetch()}>Try again</button>}</p>;
	}
	const { length } = mode.rows(query.data, values);
	const stopped = stoppedText(query.data as Answer);
	return <>
		<p>{length ? <><strong>{length.toLocaleString("en-US")} {mode.noun[length === 1 ? 0 : 1]} found.</strong> {mode.order(values).text}
			{length >= mode.limit(values) && " There may be more."}</> : <><strong>No matches.</strong> {mode.widen}</>}</p>
		{stopped && <p>{stopped}</p>}
		{mode.near && <p>{centerText(query.data as Answer, center)}</p>}
	</>;
}

function Limitations({ answer }: { answer: Answer }) {
	const items = Array.isArray(answer.limitations) ? answer.limitations.filter(item => typeof item === "string") : [];
	return items.length > 0 && <details><summary>Limits of this data</summary><ul>{items.map(item => <li key={item}>{item}</li>)}</ul></details>;
}

const without = (problems: Problems, keys: readonly string[]): Problems =>
	Object.fromEntries(Object.entries(problems).filter(([key]) => !keys.includes(key)));

/** Whether two drafts ask for different things. Hidden fields and spelled-out defaults do not count. */
function differs(mode: Mode, a: Draft, b: Draft) {
	const asked = (draft: Draft) => JSON.stringify([encodeSearch(mode, draft), readDraft(mode, draft).problems]);
	return asked(a) !== asked(b);
}

export function SearchView() {
	const router = useRouter();
	const client = useQueryClient();
	const { token, commander, revision, onRefused } = useContext(sessionContext);
	const url = useRouterState({ select: state => state.location }).search as Readonly<Record<string, unknown>>;
	const address = JSON.stringify(url);
	const { mode, draft: submitted, invalid } = decodeSearch(modes, url);

	// The URL holds the submitted search; the form holds edits to it until the next submit.
	const [draft, setDraft] = useState(submitted);
	const [problems, setProblems] = useState<Problems>(invalid);
	const [shown, setShown] = useState(address);
	const [picked, setPicked] = useState<ReadonlyMap<string, DirectorySystem>>(new Map());
	const current = shown === address;
	if (!current) {
		setShown(address);
		setDraft(submitted);
		setProblems(invalid);
	}
	const form = current ? draft : submitted;

	const { values, problems: unread, missing } = readDraft(mode, submitted);
	const usable = !missing && Object.keys(invalid).length === 0 && Object.keys(unread).length === 0;
	const center = useCenter(submitted.system, picked);
	const formCenter = useCenter(form.system, picked);
	const ready = usable && (!center || center.position !== undefined);
	const request = ready ? mode.request(values, center?.position) : undefined;
	const query = useQuery({
		queryKey: ["search", revision, request],
		enabled: request !== undefined,
		queryFn: ({ signal }) => runSearch(request!, signal, { token, commander }),
		// A search runs when asked for. Back and forward show the earlier answer.
		staleTime: Infinity, gcTime: 300_000, retry: false, networkMode: "always",
		refetchOnWindowFocus: false, refetchOnReconnect: false,
	});
	const unauthorized = query.error instanceof SearchFailure && query.error.reason === "unauthorized";
	useEffect(() => {
		if (unauthorized) onRefused?.();
	}, [unauthorized, onRefused]);

	function edit(key: string, value: string) {
		setDraft({ ...form, [key]: value });
		setProblems(without(problems, [key, "mode"]));
	}
	function pick(row?: DirectorySystem) {
		if (row) setPicked(previous => new Map(previous).set(row.address, row));
		edit("system", row?.address ?? "");
	}
	function submit(event: FormEvent<HTMLFormElement>) {
		event.preventDefault();
		const { values: next, problems } = readDraft(mode, form);
		const found: Record<string, string> = { ...problems };
		const box = event.currentTarget.querySelector<HTMLInputElement>(".search-center [role=combobox]");
		if (box?.value.trim()) found.system = "Choose a system from the list, or clear the box.";
		setProblems(found);
		const first = mode.fields.find(field => found[field.key]);
		if (first) {
			event.currentTarget.querySelector<HTMLElement>(`[name="${first.key}"]`)?.focus();
			return;
		}
		if (found.system) {
			box?.focus();
			return;
		}
		const search = encodeSearch(mode, form);
		if (request && JSON.stringify(search) === JSON.stringify(encodeSearch(mode, submitted))) void query.refetch();
		else {
			// Submitting always searches, even where an earlier answer is still cached.
			client.removeQueries({ queryKey: ["search", revision, mode.request(next, formCenter?.position)], exact: true });
			void router.navigate({ to: "/search", search });
		}
	}

	// An edit can hide a field along with its problem.
	const unfit = Object.keys(problems).some(key => mode.fields.every(field => field.key !== key || isActive(field, form)));
	const rows = query.isSuccess && request ? mode.rows(query.data, values) : [];
	const outdated = query.isSuccess && request !== undefined && differs(mode, form, submitted);
	return <div className="search-view">
		<h1>Search</h1>
		<nav className="search-modes" aria-label="Search for">{modes.map(item => {
			const search = item === mode ? url : encodeSearch(item, carryDraft(mode, item, form));
			const { href } = router.buildLocation({ to: "/search", search });
			return <a key={item.id} href={href} aria-current={item === mode ? "page" : undefined} onClick={event => {
				if (event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
				event.preventDefault();
				if (item !== mode) void router.navigate({ to: "/search", search });
			}}>{item.label}</a>;
		})}</nav>
		<form className="panel search-form" noValidate onSubmit={submit} aria-label={`Search ${mode.label.toLowerCase()}`}>
			{mode.id === "stations" && <div className="controls">
				<span>Set services</span>
				{stationPresets.map(([label, services]) => <button key={label} type="button"
					aria-pressed={sameChoices(form.services, services)} onClick={() => edit("services", services)}>{label}</button>)}
			</div>}
			{mode.id === "systems" && <div className="controls">
				<span>Fill search</span>
				{systemPresets.map(([label, fields]) => <button key={label} type="button" onClick={() => {
					setProblems({});
					setDraft({ ...emptyDraft(mode), system: form.system, radius_ly: form.radius_ly || "200", limit: "100", ...fields });
				}}>{label}</button>)}
			</div>}
			<div className="search-fields">
				{mode.fields.map(field => isActive(field, form) && <FieldControl key={`${mode.id}-${field.key}`} field={field}
					value={form[field.key]} problem={problems[field.key]} change={value => edit(field.key, value)} />)}
				{mode.near && <CenterControl address={form.system} center={formCenter} problem={problems.system ?? formCenter?.problem} pick={pick} />}
			</div>
			{mode.id === "systems" && form.colonizable === "true" && form.survey && form.rocky === "true" &&
				<p>Before claiming, check for an orbital site for a Dodec or another T2/T3 port with outfitting.
					On the rocky world, look for a Civilian surface port site and room for a Refinery Hub.
					Keep Refinery in the port’s top two economies for CMM Composite and steel.
					Eddington can’t verify free sites, production or Powerplay acquisition.</p>}
			<button type="submit" className="search-submit">Search</button>
			{unfit && <p role="alert">{problems.mode ?? "Some values cannot be used."} Check the form, then search.</p>}
		</form>
		{/* One live region that outlives each search, so every change of state is announced. */}
		<div className="search-status" role="status">
			{request ? <QueryStatus mode={mode} values={values} center={center} query={query} /> :
				usable && center && <p>{center.pending ? "Looking up the center system…" : center.problem}{" "}
					{center.retry && <button type="button" onClick={center.retry}>Try again</button>}</p>}
			{outdated && <p className="search-outdated">The form has changed. These results are for the previous search. Search again to update them.</p>}
		</div>
		{rows.length > 0 && <section className="panel" aria-label="Results">
			<ResultsTable key={JSON.stringify(request)} mode={mode} values={values} rows={rows} />
		</section>}
		{query.isSuccess && request && mode.extra?.(query.data)}
		<div className="search-coverage">
			<p>Coverage is partial: results list only what Eddington has observed, and may be out of date.</p>
			{query.isSuccess && request && <Limitations answer={query.data as Answer} />}
		</div>
	</div>;
}
