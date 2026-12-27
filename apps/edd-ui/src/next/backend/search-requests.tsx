import { useContext } from "react";
import { sessionContext } from "../access";
import { number, time, useFeed, type SearchGroup, type SearchRequestsFeed, type SearchSummary } from "../feeds";
import { SearchComparisonsPanel } from "./search-comparisons";
import { Empty, Facts, Panel, Stat, StatStrip, Table, type Column, type Fact } from "../ui";
import { FeedNotice, Updated } from "./freshness";
import { duration } from "./query-performance";
import reports from "./report.module.css";

const stops: Record<string, string> = {
	enough_rows: "Had the nearest results asked for", radius_covered: "Searched the whole radius", whole_radius: "One query covered the whole radius",
	budget_exhausted: "Out of time between two queries", statement_timeout: "A query ran out of time", statement_canceled: "Somebody canceled a query",
	statement_ended: "The database ended a query, cause unknown", request_deadline: "The whole request ran out of time",
	pool_timeout: "No database connection in time", refused: "The request was not valid", unavailable: "Something it needs was unavailable",
	unexpected_error: "The database failed", abandoned: "Nobody waited for the answer",
};
const words = (name: string) => name.replaceAll("_", " ");
const stopLabel = (stop: string) => stops[stop] ?? words(stop);
const percent = (rate?: number | null) => rate == null ? "—" : `${number(rate * 100, 1)}%`;

export function SearchRequestsSection() {
	return <SearchRequests {...useFeed<SearchRequestsFeed>("search-requests", useContext(sessionContext))} />;
}

export function SearchRequests({ data, status }: { data?: SearchRequestsFeed; status?: string }) {
	const { foreground, background, samples, window } = data ?? {};
	return <>
		<FeedNotice data={data} status={status} subject="The search report"
			remedy={data?.status === "disabled" ? "It is turned off with disable_galaxy_search_metrics in the API's settings." : undefined} />
		{data && foreground && samples && window && <>
			<Totals title="Searches by players and tools" summary={foreground.totals}
				note={`Since ${time(window.from_unix)}. Restarting the API clears the counts.`} />
			<Kinds rows={foreground.kinds} />
			<Groups rows={foreground.groups} omitted={foreground.groups_omitted} />
			{background && background.totals.requests > 0 && <Totals title="Background comparisons" summary={background.totals}
				note="Nobody waits for these, so they are in none of the numbers above." />}
			{data.comparisons && <SearchComparisonsPanel data={data.comparisons} />}
			<Panel title="How it is measured" note={<Updated data={data} />}>
				<div className={reports.stack}>
					<Facts min="14rem" facts={[
						["Missed, since the API started", number(samples.dropped_since_start)],
						["Turned away, too many at once", number(samples.turned_away)],
						["Counted without details", number(samples.without_shape)],
						["API started", time(window.process_started_unix)],
					]} />
					<p className={reports.note}>Percentiles use the upper end of each time range. Query times include the network.
						Rows and storage that the database read are not measured. Names, places and values of a search are never kept, and neither is a filter that reads a commander's journal.</p>
				</div>
			</Panel>
		</>}
	</>;
}

function Totals({ title, note, summary }: { title: string; note: string; summary: SearchSummary }) {
	const { complete, denominator, rate } = summary.completion;
	const partial = summary.searched_radius_share?.partial;
	return <Panel title={title} note={note}>
		<div className={reports.stack}>
			<StatStrip>
				<Stat label="Complete answers" value={percent(rate)} note={`${number(complete)} of ${number(denominator)}`} />
				<Stat label="Partial, with results" value={number(summary.outcomes.partial_with_rows)} />
				<Stat label="Partial, without results" value={number(summary.outcomes.partial_without_rows)} />
				<Stat label="Failed" value={number(summary.outcomes.failed)} />
				<Stat label="90th percentile" value={duration(summary.cost.latency_ms?.p90)} note="estimated" />
			</StatStrip>
			{partial && (summary.outcomes.partial_with_rows > 0 || summary.outcomes.partial_without_rows > 0) && <details>
				<summary>How far partial searches got</summary>
				<p className={reports.note}>Counts by share of the requested radius searched. A search can reach the full radius and still run out of time on a follow-up lookup.</p>
				<Facts min="12rem" facts={[
					["No radius covered", number(partial.none)],
					["Under 25%", number(partial.under_25_percent)],
					["25% to under 50%", number(partial["25_to_50_percent"])],
					["50% to under 75%", number(partial["50_to_75_percent"])],
					["75% to under 100%", number(partial["75_to_100_percent"])],
					["Full radius", number(partial.all)],
				]} />
			</details>}
			{Object.keys(summary.stops).length > 0 && <details>
				<summary>Why they ended</summary>
				<Facts min="16rem" facts={Object.entries(summary.stops).map(([stop, count]): Fact => [stopLabel(stop), number(count)])} />
			</details>}
			{summary.outcomes.refused > 0 && <p className={reports.quiet}>{number(summary.outcomes.refused)} more were not valid, and count for nothing here.</p>}
		</div>
	</Panel>;
}

const amount = <Row, >(id: string, label: string, value: (row: Row) => number | null | undefined, show: (value?: number | null) => string = number): Column<Row> =>
	({ id, label, end: true, descending: true, value: row => value(row) ?? undefined, cell: row => show(value(row)) });

const kindColumns: Column<SearchSummary & { kind: string }>[] = [
	{ id: "kind", label: "Search", value: row => row.kind, cell: row => words(row.kind).replaceAll("-", " ") },
	amount("requests", "Requests", row => row.completion.denominator),
	amount("rate", "Complete", row => row.completion.rate, percent),
	amount("p50", "Median", row => row.cost.latency_ms?.p50, duration),
	amount("p99", "P99", row => row.cost.latency_ms?.p99, duration),
	amount("max", "Longest", row => row.cost.latency_ms?.max, duration),
	amount("statements", "Avg queries", row => row.cost.statements?.mean),
	amount("shells", "Avg shells", row => row.cost.shells?.mean),
];
const Kinds = ({ rows }: { rows: (SearchSummary & { kind: string })[] }) => <Panel title="By kind of search">
	<Table label="Kinds of searches" columns={kindColumns} rows={rows} rowKey={row => row.kind}
		empty={<Empty title="No searches yet" icon="clock">They appear here as soon as somebody searches.</Empty>} />
</Panel>;

const shape = ({ shape }: SearchGroup) => typeof shape === "string" ? words(shape)
	: `${shape.filters.length ? shape.filters.map(words).join(", ") : "no filters"} · by ${words(shape.order)} · ${shape.radius_ly} ly · ${shape.limit} results`;
const groupColumns: Column<SearchGroup>[] = [
	{ id: "group", label: "Search", wrap: true, value: row => `${row.kind} ${shape(row)}`, cell: row => <><strong>{words(row.kind).replaceAll("-", " ")}</strong><br /><small>{shape(row)}</small></>, name: row => `${row.kind} ${shape(row)}` },
	{ id: "stop", label: "Ended", value: row => stopLabel(row.stop), cell: row => <>{stopLabel(row.stop)}{row.strategies.length > 0 && <><br /><small>{row.strategies.map(words).join(", then ")}</small></>}</> },
	amount("requests", "Requests", row => row.requests),
	amount("p50", "Median", row => row.cost.latency_ms?.p50, duration),
	amount("wait", "Waited for a connection", row => row.cost.pool_wait_ms?.mean, duration),
	amount("queries", "In queries", row => row.cost.statement_time_ms?.mean, duration),
	amount("statements", "Queries each", row => row.cost.statements?.mean),
	amount("rows", "Results each", row => row.cost.rows?.mean),
];
const Groups = ({ rows, omitted }: { rows: SearchGroup[]; omitted: number }) => <Panel title="The most frequent searches"
	note={omitted > 0 ? `${number(omitted)} rarer groups are not listed.` : undefined}>
	<Table label="Groups of searches" columns={groupColumns} rows={rows} limit={25}
		rowKey={row => JSON.stringify([row.kind, row.shape, row.strategies, row.stop])}
		empty={<Empty title="No searches yet" icon="clock">Similar searches are counted together here.</Empty>} />
</Panel>;
