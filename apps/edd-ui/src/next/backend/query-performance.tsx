import { useContext, useState } from "react";
import { sessionContext } from "../access";
import {
	bytes, number, time, useFeed, type Numeric, type QueryFinding, type QueryPerformanceFeed, type QueryPlan, type QueryReport,
	type QueryStatement, type Severity,
} from "../feeds";
import { Badge, Chip, Empty, Facts, Notice, Panel, Table, Verdict, type Column, type Fact, type Tone } from "../ui";
import { FeedNotice, Updated } from "./freshness";
import styles from "./query-performance.module.css";
import reports from "./report.module.css";

/** What to do when the feed has no report at all. */
const feedRemedies: Record<string, string> = {
	migration_required: "The query performance tables are missing. Run eddington galaxy migrate, then restart the maintain service.",
	permission_required: "The dashboard's database login cannot read the report. Grant it USAGE on the edda_galaxy schema and SELECT on its query_* tables.",
	not_configured: "The dashboard has no database connection, so it cannot read the report.",
};
/** What to do about a collector that is not collecting. */
const stateRemedies: Record<string, string> = {
	never_ran: "The collector has not run yet. It runs inside eddington galaxy maintain; restart that service if it predates this feature.",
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
	return <>
		<FeedNotice data={data} status={status} subject="The query report" remedy={data && feedRemedies[data.status]} lines={6} />
		{report && <>
			<Problems report={report} />
			<Findings report={report} />
			<Statements report={report} />
			<Measurement data={data} report={report} />
		</>}
	</>;
}

/** Why there may be fewer findings than there should be. */
function Problems({ report: { collector } }: { report: QueryReport }) {
	const notes = [
		// An old state says nothing about what the collector is doing now.
		stopped(collector) ? `The collector last reported ${ago(collector.age_seconds)}. Check that eddington galaxy maintain is running.`
			: stateRemedies[collector.state],
		collector.detail,
	].filter(Boolean);
	return notes.length > 0 && <Notice tone={collector.state === "starting" ? "info" : "warn"}>{notes.map(note => <p key={String(note)} role="note">{note}</p>)}</Notice>;
}

function Measurement({ data, report: { collector, storage, hours, windows } }: { data?: QueryPerformanceFeed; report: QueryReport }) {
	return <Panel title="How it is measured" note={<Updated data={data} />}>
		<div className={reports.stack}>
			{Number(collector.omitted_statements) > 0 && <p className={reports.note}>The last window left out {number(collector.omitted_statements)} smaller statements.</p>}
			{collector.last_error && <p className={reports.note}>Last error, {at(collector.last_error_at)}: {collector.last_error}</p>}
			<Facts facts={[
				["Last window ended", ago(collector.last_window_age_seconds)],
				[`Windows in ${number(hours)} hours`, number(windows)],
				["Samples with stalled storage", `${number(storage.stalled_samples)} of ${number(storage.samples)}`],
				["Longest stall", `${number(storage.longest_stall_samples)} samples`],
				["Mean WAL write", duration(storage.wal_write_mean_ms)],
				["Checkpoints", number(storage.checkpoints)],
			]} />
		</div>
	</Panel>;
}

const tones: Record<Severity, Tone> = { critical: "danger", warning: "warn", info: "info" };

function Findings({ report }: { report: QueryReport }) {
	const [severity, setSeverity] = useState<Severity>();
	const shown = report.findings.filter(finding => !severity || finding.severity === severity);
	const total = severities.reduce((sum, name) => sum + Number(report.finding_counts[name]), 0);
	const worst = severities.find(name => Number(report.finding_counts[name]) > 0);
	const clean = nothingFound(report);
	return <Verdict tone={worst ? tones[worst] : clean === "No open findings." ? "ok" : "quiet"}
		title={worst ? `${number(total)} ${total === 1 ? "query problem is" : "query problems are"} open` : clean}
		note={worst && total > report.findings.length ? `Listing the ${number(report.findings.length)} most important.` : undefined}>
		{total > 0 && <div className={styles.severities} role="group" aria-label="Finding severity">
			{severities.map(name => <Chip key={name} pressed={severity === name} onClick={() => setSeverity(severity === name ? undefined : name)}>
				{severityLabels[name]} {number(report.finding_counts[name])}</Chip>)}
		</div>}
		{shown.length > 0 ? <ul className={styles.findings}>{shown.map(finding => <Finding key={`${finding.rule}:${finding.subject}`} finding={finding} />)}</ul>
			: total > 0 && <p>{severity ? `No ${severityLabels[severity].toLowerCase()} findings listed.` : clean}</p>}
	</Verdict>;
}

function Finding({ finding }: { finding: QueryFinding }) {
	const id = /^-?\d+$/.test(finding.subject);
	return <li data-severity={finding.severity}>
		<h3><Badge tone={tones[finding.severity]}>{severityLabels[finding.severity]}</Badge> {ruleLabel(finding.rule)}</h3>
		<p className={styles.subject}><code>{id ? finding.statement ?? `Statement ${finding.subject}` : finding.subject}</code></p>
		<p>{finding.explanation}</p>
		<p><strong>Next:</strong> {finding.suggestion}</p>
		<details>
			<summary>Evidence</summary>
			{finding.statement && <pre className={reports.code}>{finding.statement}</pre>}
			<Facts min="12rem" facts={[
				...id ? [["statement id", finding.subject]] satisfies Fact[] : [],
				["first seen", at(finding.first_seen)], ["last seen", at(finding.last_seen)], ["times opened", number(finding.occurrences)],
				...Object.entries(finding.evidence).map(([name, value]): Fact =>
					[name.replace(/_ms(?=_|$)/, "").replace(/_bytes$/, "_size").replaceAll("_", " "), evidence(name, value)]),
			]} />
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

const milliseconds = (id: string, label: string, value: (row: QueryStatement) => Numeric | null | undefined): Column<QueryStatement> =>
	({ id, label, end: true, descending: true, value: row => value(row) == null ? undefined : Number(value(row)), cell: row => duration(value(row)) });

const statementColumns: Column<QueryStatement>[] = [
	{ id: "statement", label: "Statement", cell: row => <Statement row={row} />, name: row => row.text.replace(/\s+/g, " ").slice(0, 60) },
	{ id: "share", label: "Share", end: true, descending: true, value: row => row.toplevel && row.share != null ? Number(row.share) : undefined, cell: row => row.toplevel ? share(row.share) : "nested" },
	milliseconds("total", "Total", row => row.total_ms),
	{ id: "calls", label: "Calls", end: true, descending: true, value: row => String(row.calls), cell: row => number(row.calls) },
	milliseconds("mean", "Mean", row => row.mean_ms), milliseconds("max", "Max", row => row.max_ms), milliseconds("read", "Reading storage", row => row.read_ms),
	{ id: "temp", label: "Temporary files", end: true, descending: true, value: row => row.temp_written_bytes == null ? undefined : String(row.temp_written_bytes), cell: row => row.temp_written_bytes == null ? undefined : bytes(row.temp_written_bytes) },
];

const Statements = ({ report }: { report: QueryReport }) => <Panel title="What takes the most time"
	note={`Over the last ${number(report.hours)} hours. Open a statement for its full text and plan. Values are never recorded: placeholders stand in for them.`}>
	<div className={styles.statements}>
		<Table label="Top statements" columns={statementColumns} rows={report.statements} rowKey={row => `${row.query_id}:${row.toplevel}`} limit={10}
			empty={<Empty title="No statements recorded" icon="clock">They appear when the first window ends.</Empty>} />
	</div>
</Panel>;

function Statement({ row }: { row: QueryStatement }) {
	const origin = [
		row.components.length ? row.components.join(", ") : "Component not seen",
		row.components.length > 0 && row.ad_hoc && "ad hoc",
		row.collector && "this collector",
		row.longest_running_ms != null && `seen running for ${duration(row.longest_running_ms)}`,
		Number(row.lock_wait_samples) > 0 && "waited for locks",
	].filter(Boolean).join(" · ");
	return <details>
		<summary><code>{row.text.replace(/\s+/g, " ")}</code><small>{origin}</small></summary>
		<pre className={reports.code}>{row.text}</pre>
		{row.plan ? <>
			<p className={reports.quiet}>Estimated plan from {at(row.plan_at)}. PostgreSQL chose it without running the statement, so its row counts are not measurements.</p>
			<ul className={styles.plan}><PlanNode plan={row.plan} /></ul>
		</> : <p className={reports.quiet}>{row.plan_note ?? "No plan captured yet."}</p>}
	</details>;
}

const planFields = new Set(["node", "relation", "index", "rows", "plans", "cost"]);

function PlanNode({ plan }: { plan: QueryPlan }) {
	const details = Object.entries(plan).filter(([name, value]) => !planFields.has(name) && value != null);
	return <li>
		<strong>{plan.node}</strong>{plan.index && <> using <code>{plan.index}</code></>}{plan.relation && <> on <code>{plan.relation}</code></>}
		{plan.rows != null && ` · about ${number(plan.rows)} rows`}
		{details.map(([name, value]) => <div key={name} className={reports.quiet}>{name.replaceAll("_", " ")}: <code>{String(value)}</code></div>)}
		{plan.plans && plan.plans.length > 0 && <ul className={styles.plan}>{plan.plans.map((child, index) => <PlanNode key={index} plan={child} />)}</ul>}
	</li>;
}
