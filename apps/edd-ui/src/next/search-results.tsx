// The results of a search: a table, or cards if there are too many facts for one.
import { useState, type ReactNode } from "react";
import type { Center } from "./search-form";
import { failures, SearchFailure } from "./search-api";
import { sortRows, type Column, type Row, type Sort } from "./search-columns";
import type { Values } from "./search-fields";
import type { Mode } from "./search-modes";
import { Button, Table } from "./ui";
import { ageText } from "./ui/time";

const rowKey = (row: Row) => `${row.system_address}:${row.market_id ?? row.body_id ?? ""}`;
const content = (column: Column, row: Row): ReactNode => column.cell ? column.cell(row) : column.value(row);

/** The sort that was chosen for a search, for those who open a result and come back. */
const sorts = new Map<string, Sort>();

function Card({ columns: [title, place, ...facts], row }: { columns: readonly Column[]; row: Row }) {
	const known = facts.filter(column => column.value(row) !== null);
	const unknown = facts.filter(column => !known.includes(column));
	const list = (some: readonly Column[]) => <dl>{some.map(column => <div key={column.id}><dt>{column.label}</dt><dd>{content(column, row)}</dd></div>)}</dl>;
	const small = known.filter(({ big, wide }) => !big && !wide);
	const groups = [...new Set(small.map(({ group }) => group))];
	const isPlace = place.id === "system";
	return <article className="search-card">
		<header><h3>{content(title, row)}</h3>{isPlace && content(place, row)}</header>
		<div className="search-big">{list([...isPlace ? [] : [place], ...known.filter(({ big }) => big)])}</div>
		{groups.map(group => <section key={group ?? ""}>{group && <h4>{group}</h4>}{list(small.filter(column => column.group === group))}</section>)}
		{known.filter(({ wide }) => wide).map(column => <details key={column.id}><summary>{column.label}</summary>{content(column, row)}</details>)}
		{unknown.length > 0 && <p>Unknown: {unknown.map(({ label }) => label.toLowerCase()).join(", ")}.</p>}
	</article>;
}

function Cards({ columns, rows, initial, name }: { columns: readonly Column[]; rows: readonly Row[]; initial?: Sort; name: string }) {
	const [sort, setSort] = useState(sorts.get(name) ?? initial);
	const choose = (next?: Sort) => { if (next) sorts.set(name, next); else sorts.delete(name); setSort(next); };
	const by = columns.find(({ id }) => id === sort?.column);
	const sortable = columns.filter(({ wide }) => !wide);
	return <>
		<div className="search-sort">
			<label>Sort by <select value={sort?.column ?? ""} onChange={({ target }) => {
				const column = columns.find(({ id }) => id === target.value);
				choose(column && { column: column.id, descending: column.descending ?? false });
			}}>{!initial && <option value="">Rank</option>}{sortable.map(({ id, label, group }) => <option key={id} value={id}>{group ? `${group}: ${label.toLowerCase()}` : label}</option>)}</select></label>
			{sort && <Button icon={sort.descending ? "chevron-down" : "chevron-up"} onClick={() => choose({ ...sort, descending: !sort.descending })}>{sort.descending ? "Highest first" : "Lowest first"}</Button>}
		</div>
		<div className="search-cards">{(by && sort ? sortRows(rows, by, sort.descending) : rows).map(row => <Card key={rowKey(row)} columns={columns} row={row} />)}</div>
	</>;
}

/** Give it another key for another search. */
export function Results({ mode, values, rows, name }: { mode: Mode; values: Values; rows: readonly Row[]; /** Which search it is. */ name: string }) {
	const [columns] = useState(() => mode.columns(values, rows));
	const { sort } = mode.order(values);
	return mode.cards?.(values) ? <Cards columns={columns} rows={rows} initial={sort} name={name} /> :
		<Table label={`${mode.label} results`} columns={columns} rows={rows} rowKey={rowKey} sort={sort && [sort.column, sort.descending]} remember={name} />;
}

export type Answer = {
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
	return `Centered on your last confirmed position, ${context.location?.system_name ?? "an unnamed system"} (${age ? `seen ${age}` : "age unknown"}).` +
		(context.transport_gap ? " Some journal data is missing, so you may have moved since." : "");
}

type Query = { data?: unknown; dataUpdatedAt: number; error: Error | null; isFetching: boolean; refetch: () => unknown };

/** The state of a search whose request is known. */
export function QueryStatus({ mode, values, center, query }: { mode: Mode; values: Values; center?: Center; query: Query }) {
	if (query.isFetching) return <p>Searching…</p>;
	if (query.error) {
		const { reason, detail } = query.error instanceof SearchFailure ? query.error : new SearchFailure("unavailable");
		const failure = failures[reason];
		return <div className="search-failure"><p><strong>{failure.title}</strong> {detail ? `${detail.charAt(0).toUpperCase()}${detail.slice(1)}.` : failure.next}</p>{" "}
			{query.data !== undefined && <p>These are the results from {ageText(new Date(query.dataUpdatedAt))}.</p>}
			{failure.retry && <Button icon="refresh-cw" onClick={() => void query.refetch()}>Try again</Button>}</div>;
	}
	const { length } = mode.rows(query.data, values);
	const stopped = stoppedText(query.data as Answer);
	return <>
		<p>{length ? <><strong>{length.toLocaleString("en-US")} {mode.noun[length === 1 ? 0 : 1]} found.</strong> {mode.order(values).text}
			{length >= mode.limit(values) && " There may be more."}</> : <><strong>No matches.</strong> {mode.widen}</>}</p>
		{stopped && <p className="search-stopped">{stopped}</p>}
		{mode.near && <p>{centerText(query.data as Answer, center)}</p>}
	</>;
}

export function Limitations({ answer }: { answer: Answer }) {
	const items = Array.isArray(answer.limitations) ? answer.limitations.filter(item => typeof item === "string") : [];
	return items.length > 0 && <details><summary>Limits of this data</summary><ul>{items.map(item => <li key={item}>{item}</li>)}</ul></details>;
}
