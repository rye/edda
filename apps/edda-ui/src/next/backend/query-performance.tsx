import { useContext, useState } from "react";
import { sessionContext } from "../access";
import {
	bytes, number, time, useFeed, type Numeric, type QueryFinding, type QueryPerformanceFeed, type QueryPlan, type QueryReport,
	type QueryStatement, type Severity,
} from "../feeds";
import { FeedStatus, Metrics } from "../shared";

/** What to do when the feed has no report at all. */
const feedRemedies: Record<string, string> = {
	migration_required: "The query performance tables are missing. Run edda-galaxy-sync migrate, then restart the maintain service.",
	permission_required: "The dashboard's database login cannot read the report. Grant it USAGE on the edda_galaxy schema and SELECT on its query_* tables.",
	not_configured: "The dashboard has no database connection, so it cannot read the report.",
};
/** What to do about a collector that is not collecting. */
const stateRemedies: Record<string, string> = {
	never_ran: "The collector has not run yet. It runs inside edda-galaxy-sync maintain; restart that service if it predates this feature.",
	starting: "The collector is measuring its first window since it started. Statement results appear when it ends.",
	extension_missing: "The pg_stat_statements extension is not installed in this database. A superuser can create it.",
	extension_outdated: "Collection needs PostgreSQL 17 or later and pg_stat_statements 1.11 or later. After a server upgrade, a superuser can update the extension.",
	not_preloaded: "pg_stat_statements is not in shared_preload_libraries. Adding it needs a PostgreSQL restart.",
	permission_denied: "The collector's database login cannot read pg_stat_statements. Grant it EXECUTE on the function pg_stat_statements(boolean) and USAGE on its schema.",
};
const ruleLabels: Record<string, string> = {
	top_total_time: "Most database time", slow_statement: "Slow statement", incomplete_statement: "Long or canceled statement",
	regression: "Slower than usual", temp_spill: "Spills to disk", long_transaction: "Long transaction", lock_wait: "Lock wait",
	io_stall: "Storage stall", sequential_scan: "Full table scans", unused_index: "Unused index", redundant_index: "Redundant index",
	dead_tuples: "Dead rows", stale_statistics: "Stale planner statistics",
};
const severities: Severity[] = ["critical", "warning", "info"];
const severityLabels = { critical: "Critical", warning: "Warning", info: "Info" } as const;

export function duration(value?: Numeric | null) {
	if (value == null) return "—";
	const ms = Number(value);
	if (ms < 1000) return `${number(ms, ms < 10 ? 2 : 0)} ms`;
	if (ms < 60_000) return `${number(ms / 1000, 1)} s`;
	if (ms < 3_600_000) return `${number(ms / 60_000, 1)} min`;
	return `${number(ms / 3_600_000, 1)} h`;
}

const share = (value?: Numeric | null) => value == null ? "—" : `${number(Number(value) * 100, 0)}%`;
const at = (value?: string | null) => value ? time(Date.parse(value) / 1000) : "—";
const ago = (seconds?: Numeric | null) => seconds == null ? "—" : `${duration(Number(seconds) * 1000)} ago`;
const ruleLabel = (rule: string) => ruleLabels[rule] ?? rule.replaceAll("_", " ");

/** The collector reports every window, whatever its state. */
function stopped({ age_seconds: age, window_seconds: window }: QueryReport["collector"]) {
	return age != null && Number(age) > 3 * Number(window);
}

/** "Nothing found" is only true of what was measured. */
function nothingFound({ collector, windows }: QueryReport) {
	if (Number(windows) === 0) return "Nothing has been measured yet.";
	if (stopped(collector)) return `No findings were open when the collector last reported, ${ago(collector.age_seconds)}.`;
	if (collector.state !== "collecting") return "No open findings about sessions, tables or indexes. Statements are not being judged right now.";
	const skipped = collector.skipped_rules ?? [];
	if (skipped.length) return `No open findings from the rules that ran. Not judged: ${skipped.map(ruleLabel).join(", ")}.`;
	return "No open findings.";
}

export function QueryPerformanceSection() {
	return <QueryPerformance {...useFeed<QueryPerformanceFeed>("query-performance", useContext(sessionContext))} />;
}

export function QueryPerformance({ data, status }: { data?: QueryPerformanceFeed; status?: string }) {
	const report = data?.report;
	const remedy = data && feedRemedies[data.status];
	return <>
		<section className="panel">
			<h2>Collector</h2>
			<FeedStatus data={data} status={status} />
			{remedy && <p role="note" className="query-remedy">{remedy}</p>}
			{report && <Collector report={report} />}
		</section>
		{report && <>
			<Findings report={report} />
			<Statements report={report} />
		</>}
	</>;
}

function Collector({ report: { collector, storage, finding_counts: counts, hours, windows } }: { report: QueryReport }) {
	const notes = [
		// An old state says nothing about what the collector is doing now.
		stopped(collector) ? `The collector last reported ${ago(collector.age_seconds)}. Check that edda-galaxy-sync maintain is running.`
			: stateRemedies[collector.state],
		collector.detail,
		Number(collector.omitted_statements) > 0
			&& `The last window left out ${number(collector.omitted_statements)} smaller statements.`,
	].filter(Boolean);
	return <>
		{notes.map(note => <p key={String(note)} role="note" className="query-remedy">{note}</p>)}
		{collector.last_error && <p className="query-remedy">Last error, {at(collector.last_error_at)}: {collector.last_error}</p>}
		<Metrics values={[
			["Last window ended", ago(collector.last_window_age_seconds)],
			[`Windows in ${number(hours)} h`, number(windows)],
			["Open findings", number(severities.reduce((sum, severity) => sum + Number(counts[severity]), 0))],
			["Storage stall samples", `${number(storage.stalled_samples)} of ${number(storage.samples)}`],
			["Longest stall", `${number(storage.longest_stall_samples)} samples`],
			["Mean WAL write", duration(storage.wal_write_mean_ms)],
			["Checkpoints", number(storage.checkpoints)],
		]} />
	</>;
}

function Findings({ report }: { report: QueryReport }) {
	const [severity, setSeverity] = useState<Severity>();
	const shown = report.findings.filter(finding => !severity || finding.severity === severity);
	const total = severities.reduce((sum, name) => sum + Number(report.finding_counts[name]), 0);
	const empty = severity && total > 0 ? `No ${severityLabels[severity].toLowerCase()} findings listed.` : nothingFound(report);
	return <section className="panel">
		<h2>Findings</h2>
		<div className="controls query-severities" role="group" aria-label="Finding severity">
			{severities.map(name => <button key={name} type="button" aria-pressed={severity === name}
				onClick={() => setSeverity(severity === name ? undefined : name)}>
				{severityLabels[name]} {number(report.finding_counts[name])}
			</button>)}
			{total > report.findings.length && <span className="caption">Listing the {number(report.findings.length)} most important</span>}
		</div>
		{shown.length === 0 ? <p>{empty}</p> : <ul className="query-findings">{shown.map(finding =>
			<Finding key={`${finding.rule}:${finding.subject}`} finding={finding} />)}</ul>}
	</section>;
}

function Finding({ finding }: { finding: QueryFinding }) {
	const id = /^-?\d+$/.test(finding.subject);
	return <li className={`card query-finding ${finding.severity}`}>
		<h3><span className="query-severity">{severityLabels[finding.severity]}</span> {ruleLabel(finding.rule)}</h3>
		<p className="query-subject"><code>{id ? finding.statement ?? `Statement ${finding.subject}` : finding.subject}</code></p>
		<p>{finding.explanation}</p>
		<p><strong>Next:</strong> {finding.suggestion}</p>
		<details>
			<summary>Evidence</summary>
			{finding.statement && <pre className="storage-result">{finding.statement}</pre>}
			<dl className="query-evidence">
				{id && <div><dt>statement id</dt><dd>{finding.subject}</dd></div>}
				<div><dt>first seen</dt><dd>{at(finding.first_seen)}</dd></div>
				<div><dt>last seen</dt><dd>{at(finding.last_seen)}</dd></div>
				<div><dt>times opened</dt><dd>{number(finding.occurrences)}</dd></div>
				{Object.entries(finding.evidence).map(([name, value]) =>
					<div key={name}><dt>{name.replace(/_ms(?=_|$)/, "").replace(/_bytes$/, "_size").replaceAll("_", " ")}</dt><dd>{evidence(name, value)}</dd></div>)}
			</dl>
		</details>
	</li>;
}

function evidence(name: string, value: unknown) {
	if (value == null) return "—";
	if (typeof value === "number") {
		if (/_ms(_|$)/.test(name)) return duration(value);
		if (/_bytes$/.test(name)) return bytes(value);
		if (/share$/.test(name)) return share(value);
		return number(value);
	}
	if (Array.isArray(value) && value.every(item => typeof item !== "object")) return value.join(", ") || "—";
	return typeof value === "object" ? JSON.stringify(value) : String(value);
}

function Statements({ report }: { report: QueryReport }) {
	return <section className="panel">
		<h2>Top statements</h2>
		<p className="resolution">By total time over {number(report.hours)} hours. Select a statement for its full text and plan.
			Values are never recorded: placeholders stand in for them.</p>
		{report.statements.length === 0 ? <p>No statements recorded.</p> :
			<div className="storage-scroll" tabIndex={0} role="region" aria-label="Top statements table">
				<table className="storage-table query-statements">
					<thead><tr>
						<th scope="col">Statement</th><th scope="col" className="num">Share</th><th scope="col" className="num">Total</th>
						<th scope="col" className="num">Calls</th><th scope="col" className="num">Mean</th><th scope="col" className="num">Max</th>
						<th scope="col" className="num">Reading storage</th><th scope="col" className="num">Temporary files</th>
					</tr></thead>
					<tbody>{report.statements.map(row => <tr key={`${row.query_id}:${row.toplevel}`}>
						{/* Screen readers repeat a row header for its cells, so it has a short name. */}
						<th scope="row" aria-label={row.text.replace(/\s+/g, " ").slice(0, 60)}><Statement row={row} /></th>
						<td className="num">{row.toplevel ? share(row.share) : "nested"}</td><td className="num">{duration(row.total_ms)}</td>
						<td className="num">{number(row.calls)}</td><td className="num">{duration(row.mean_ms)}</td>
						<td className="num">{duration(row.max_ms)}</td><td className="num">{duration(row.read_ms)}</td>
						<td className="num">{bytes(row.temp_written_bytes)}</td>
					</tr>)}</tbody>
				</table>
			</div>}
	</section>;
}

function Statement({ row }: { row: QueryStatement }) {
	const origin = [
		row.components.length ? row.components.join(", ") : "Component not seen",
		row.components.length > 0 && row.ad_hoc && "ad hoc",
		row.collector && "this collector",
		row.longest_running_ms != null && `seen running for ${duration(row.longest_running_ms)}`,
		Number(row.lock_wait_samples) > 0 && "waited for locks",
	].filter(Boolean).join(" · ");
	return <details>
		<summary><code>{row.text.replace(/\s+/g, " ")}</code><span className="caption">{origin}</span></summary>
		<pre className="storage-result">{row.text}</pre>
		{row.plan ? <>
			<p className="resolution">Estimated plan from {at(row.plan_at)}. PostgreSQL chose it without running the statement, so its row counts are not measurements.</p>
			<ul className="query-plan"><PlanNode plan={row.plan} /></ul>
		</> : <p className="resolution">{row.plan_note ?? "No plan captured yet."}</p>}
	</details>;
}

const planFields = new Set(["node", "relation", "index", "rows", "plans", "cost"]);

function PlanNode({ plan }: { plan: QueryPlan }) {
	const details = Object.entries(plan).filter(([name, value]) => !planFields.has(name) && value != null);
	return <li>
		<strong>{plan.node}</strong>{plan.index && <> using <code>{plan.index}</code></>}{plan.relation && <> on <code>{plan.relation}</code></>}
		{plan.rows != null && ` · about ${number(plan.rows)} rows`}
		{details.map(([name, value]) => <div key={name} className="resolution">{name.replaceAll("_", " ")}: <code>{String(value)}</code></div>)}
		{plan.plans && plan.plans.length > 0 && <ul className="query-plan">{plan.plans.map((child, index) => <PlanNode key={index} plan={child} />)}</ul>}
	</li>;
}
