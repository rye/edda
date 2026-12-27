// The results of a search: a table, or cards if there are too many facts for one.
import { useState, type ReactNode } from "react";
import type { Center } from "./search-form";
import { failures, roundDown, SearchFailure } from "./search-api";
import type { Column, Row } from "./search-columns";
import type { Draft, Values } from "./search-fields";
import type { Mode } from "./search-modes";
import { Button, Chip, Chips, Table } from "./ui";
import { ageText } from "./ui/time";

const rowKey = (row: Row) => `${row.system_address}:${row.market_id ?? row.body_id ?? row.opportunity?.id ?? ""}`;
const content = (column: Column, row: Row): ReactNode => column.cell ? column.cell(row) : column.value(row);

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

/** Give it another key for another search. */
export function Results({ mode, values, rows, name }: { mode: Mode; values: Values; rows: readonly Row[]; /** Which search it is. */ name: string }) {
	const [columns] = useState(() => mode.columns(values, rows));
	const { sort } = mode.order(values);
	return <Table label={`${mode.label} results`} columns={columns} rows={rows} rowKey={rowKey} sort={sort && [sort.column, sort.descending]} remember={name}
		card={mode.card ? row => mode.card!(row, values) : mode.cards?.(values) ? row => <Card columns={columns} row={row} /> : undefined} />;
}

export type Answer = {
	/** False when a search stopped at its work budget. Nothing is known beyond the radius. */
	search_complete?: boolean;
	searched_radius_ly?: number | null;
	limitations?: unknown;
	/** How to go on with a search that stopped early, or why it can't. */
	continuation?: { token?: string; unavailable?: string };
	center_context?: {
		kind?: string; transport_gap?: boolean;
		location?: { system_name?: string | null; observation?: { observed_at?: string | null } | null } | null;
	};
};

const plain = (radius: number) => radius.toLocaleString("en-US", { maximumFractionDigits: 20 });
export const ly = (radius: number) => `${plain(radius)} ly`;

/** How far a search got that stopped early, or undefined if it finished. */
export function stoppedAt({ search_complete: complete, searched_radius_ly: radius }: Answer) {
	if (complete !== false) return undefined;
	const known = typeof radius === "number" && radius >= 0;
	return { known, radius: known && radius > 0 ? roundDown(radius) : undefined };
}

/** How far the request looks, or undefined if it has no limit. */
const askedFor = (mode: Mode, values: Values) => mode.reach ? mode.reach(values) : values.radius_ly as number;
const isRanked = (mode: Mode, values: Values) => mode.order(values).sort?.column !== "distance";

/** Says which center the API used. */
function centerText(answer: Answer, center?: Center) {
	const context = answer.center_context;
	if (context?.kind !== "last_confirmed_commander") return center ? `Centered on ${center.name}.` : undefined;
	const age = ageText(context.location?.observation?.observed_at);
	return `Centered on your last confirmed position, ${context.location?.system_name ?? "an unnamed system"} (${age ? `seen ${age}` : "age unknown"}).` +
		(context.transport_gap ? " Some journal data is missing, so you may have moved since." : "");
}

/** What an answer says about the area that was searched, before what it found there. */
function Found({ mode, values, center, answer }: { mode: Mode; values: Values; center?: Center; answer: Answer }) {
	const { length } = mode.rows(answer, values);
	const { text, note } = mode.order(values);
	const count = `${length.toLocaleString("en-US")} ${mode.noun[length === 1 ? 0 : 1]} found`;
	const more = length >= mode.limit(values) && " There may be more.";
	const stopped = stoppedAt(answer);
	const asked = askedFor(mode, values);
	const within = stopped?.radius && ly(stopped.radius);
	const parts = stopped && mode.parts?.(answer);
	if (parts) return <>
		<p className="search-stopped"><strong>The search ran out of time.</strong> {parts} Nothing is known farther out.</p>
		<p>{length ? <><strong>{count}.</strong> {text}{more}</> : <><strong>No matches there.</strong> {mode.unknown}</>}</p>
		{length > 0 && note && <p className="search-note">{note}</p>}
		{mode.near && <p>{centerText(answer, center)}</p>}
	</>;
	return <>
		{!stopped ? <p>{length ? <><strong>{count}.</strong> {text}{more}</> : <><strong>No matches.</strong> {mode.widen} {mode.unknown}</>}</p> : within ? <>
			<p className="search-stopped"><strong>Searched only {asked === undefined ? within : `${plain(stopped.radius!)} of ${ly(asked)}`}.</strong> The search ran out of time, so nothing is known farther out.</p>
			<p>{length ? <><strong>{count} within {within}.</strong> {text}{isRanked(mode, values) && " Only that area was compared, so there may be better ones farther out."}{more}</> :
				<><strong>No matches within {within}.</strong> {mode.unknown}</>}</p>
		</> : <>
			<p className="search-stopped"><strong>Coverage was not established.</strong> {stopped.known ?
				`The search ran out of time before it finished any part of ${asked === undefined ? "the galaxy" : `the ${ly(asked)}`}.` : "The search ran out of time, and the answer does not say how far it got."}</p>
			<p>{length ? <><strong>{count}.</strong> {text} Nearer or better ones may be missing.{more}</> : "Nothing was found, but there may be matches at any distance."}</p>
		</>}
		{length > 0 && note && <p className="search-note">{note}</p>}
		{mode.near && <p>{centerText(answer, center)}</p>}
	</>;
}

type Query = { data?: unknown; dataUpdatedAt: number; error: Error | null; fetchStatus: string; refetch: () => unknown };

/** The state of a search whose request is known. */
export function QueryStatus({ mode, values, center, query }: { mode: Mode; values: Values; center?: Center; query: Query }) {
	const answer = query.data as Answer | undefined;
	const earlier = answer && <p>These are the results from {ageText(new Date(query.dataUpdatedAt))}.</p>;
	const found = answer && <Found mode={mode} values={values} center={center} answer={answer} />;
	// A repeat waits while nobody sees the window. There is no answer yet then, and no failure either.
	if (query.fetchStatus !== "idle") return <><p>Searching…</p>{earlier}{found}</>;
	if (query.error) {
		const { reason, detail } = query.error instanceof SearchFailure ? query.error : new SearchFailure("unavailable");
		const failure = failures[reason];
		return <><div className="search-failure"><p><strong>{failure.title}</strong> {detail ? `${detail.charAt(0).toUpperCase()}${detail.slice(1)}.` : failure.next}</p>{" "}
			{earlier}
			{failure.retry && <Button icon="refresh-cw" onClick={() => void query.refetch()}>Try again</Button>}</div>{found}</>;
	}
	return found;
}

/** Where to begin if not even the first part of the area was finished. */
const smallRadius = 10;

/**
 * What to change after a search that stopped early. Like a preset, it only fills in the form, and a second click takes
 * that back. Put it outside of the live region, which would read the buttons out with each change.
 */
export function Recovery({ mode, values, answer, form, submitted, fill, retry }: {
	mode: Mode; values: Values; answer: Answer; form: Draft; submitted: Draft; fill: (fields: Draft) => void;
	/** Left out after a failure, which has a button of its own. */
	retry?: () => void;
}) {
	const stopped = stoppedAt(answer);
	if (!stopped) return null;
	const asked = askedFor(mode, values) ?? Infinity;
	const radius = stopped.radius ?? smallRadius;
	// In an area without matches there is nothing to put in another order.
	const nearest = isRanked(mode, values) && (!stopped.radius || mode.rows(answer, values).length > 0) ? mode.nearest?.(form) : undefined;
	const choices: [string, Draft][] = [
		...radius < asked ? [[`Search only within ${ly(radius)}`, { radius_ly: String(radius) }] as [string, Draft]] : [],
		...nearest ? [["Order by nearest first", nearest] as [string, Draft]] : [],
	];
	return <div className="search-recovery">
		{choices.length > 0 && <Chips label="Change the search">{choices.map(([label, fields]) => {
			const pressed = Object.entries(fields).every(([key, value]) => form[key] === value);
			return <Chip key={label} pressed={pressed} onClick={() => fill(pressed ? Object.fromEntries(Object.keys(fields).map(key => [key, submitted[key]])) : fields)}>{label}</Chip>;
		})}</Chips>}
		{!stopped.radius && retry && <Button icon="refresh-cw" onClick={retry}>Try the same search again</Button>}
		{choices.length > 0 && <p>A change fills in the form and keeps the center and the other filters. It runs when you choose Search again.</p>}
	</div>;
}

export function Limitations({ answer }: { answer: Answer }) {
	const items = Array.isArray(answer.limitations) ? answer.limitations.filter(item => typeof item === "string") : [];
	return items.length > 0 && <details><summary>About this data</summary><ul>{items.map(item => <li key={item}>{item}</li>)}</ul></details>;
}
