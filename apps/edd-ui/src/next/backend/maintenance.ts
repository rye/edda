import { duration, FEED_STALE_SECONDS, verdictLabels, type Assessment } from "../eddn-health";
import { readOutcomes, summarize } from "../eddn-outcomes";
import { statusLabel, time, type EddnWorker, type ImportFeed, type MaintenanceStatus } from "../feeds";
import { buildTimeline } from "../timeline-data";

/** A check starts as soon as it is due, so a later one means that the worker may have stopped. */
export const OVERDUE_SECONDS = 600;

const at = (value: string) => time(Date.parse(value) / 1000);
const tierLabels: Record<string, string> = { day: "Daily", week: "Weekly", month: "Monthly", full: "Full" };
export const tierLabel = (tier: string) => tierLabels[tier] ?? tier;

/** Phases in which the reported dump is being handled. In any other it is the last one handled. */
const busy: Record<string, string> = {
	downloading: "Downloading an update", held: "Import on hold", importing: "Importing an update",
};
export const isHandling = ({ phase }: MaintenanceStatus) => phase in busy;
/** A worker that shuts down clears its lease and its next check, but may leave the phase at `idle` or `error`. */
const isStopped = ({ phase, lease_holder, next_poll }: MaintenanceStatus) =>
	phase === "stopped" || ["idle", "error"].includes(phase) && !lease_holder && !next_poll;

/** What scheduled updates were doing at the last report. */
export function stateLabel(status: MaintenanceStatus) {
	if (isStopped(status)) return status.phase === "error" ? "Stopped after an error" : "Not running";
	return busy[status.phase] ?? ({ polling: "Checking for updates", idle: "Waiting for the next check", error: "Last check failed" })[status.phase]
		?? status.phase;
}

export interface Command { text: string; steps: string[]; after?: string[] }
export interface Alert {
	id: string;
	level: "urgent" | "warning" | "unknown";
	title: string;
	details: string[];
	command?: Command;
	/** The section that explains it further. */
	section: "ingest" | "backfill";
}
export const levelLabels: Record<Alert["level"], string> = { urgent: "Urgent", warning: "Warning", unknown: "Unknown" };

const quote = (value: string) => /^[\w./-]+$/.test(value) ? value : `'${value.replaceAll("'", `'\\''`)}'`;

function rejections(worker: EddnWorker, stale: boolean): Alert | undefined {
	const { outcomes } = readOutcomes(worker.outcomes);
	const summary = outcomes && summarize(outcomes, stale);
	if (!summary?.attention) return;
	return {
		id: `rejected:${worker.host}:${worker.root}`, level: "warning", section: "ingest", title: "Rejected messages are kept",
		details: [`${stale ? "As of the last report: " : ""}${summary.headline}`],
		command: {
			steps: [`On the worker's host, ${worker.host}, list the errors with this command. It changes nothing.`],
			text: `eddington galaxy --root ${quote(worker.root)} replay --errors`,
		},
	};
}

/** What needs a look in live EDDN capture, or cannot be judged. */
export function feedAlerts(result: Assessment): Alert[] {
	const { verdict, checking, reason, notes, worker, stale = false, others = [] } = result;
	if (checking) return [];
	const alerts: Alert[] = [];
	if (verdict !== "healthy" || notes.length) {
		alerts.push({
			id: "feed", section: "ingest",
			level: verdict === "not-capturing" ? "urgent" : verdict === "unknown" && !notes.length ? "unknown" : "warning",
			title: verdict === "healthy" ? "Live galaxy feed has a warning" : `Live galaxy feed: ${verdictLabels[verdict]}`,
			details: verdict === "healthy" ? notes : [reason, ...notes],
		});
	}
	// The verdict shows one worker. A fault of another live one must not disappear behind it.
	for (const { worker: other, verdict } of others) {
		if (!verdict || verdict === "healthy") continue;
		alerts.push({
			id: `feed:${other.host}:${other.root}`, section: "ingest",
			level: verdict === "not-capturing" ? "urgent" : verdict === "behind" ? "warning" : "unknown",
			title: `Another feed worker: ${verdictLabels[verdict]}`, details: [`Worker ${other.host}:${other.root}.`],
		});
	}
	if (worker) {
		const { unavailable } = readOutcomes(worker.outcomes);
		if (unavailable) alerts.push({ id: "outcomes", level: "unknown", section: "ingest", title: "Rejected messages cannot be checked", details: [unavailable] });
		const workers = [{ worker, stale }, ...others.filter(other => other.verdict).map(({ worker }) => ({ worker, stale: false }))];
		alerts.push(...workers.flatMap(({ worker, stale }) => rejections(worker, stale) ?? []));
	}
	return alerts;
}

function recovery(reported?: string): Command | undefined {
	if (!reported) return;
	return {
		steps: [
			"On the host that runs the scheduled Spansh worker, stop that worker. This page does not know which host it is.",
			"Run this command there. Replace <sync-root> with the worker's root, and add the same database and resource options that the worker uses.",
		],
		text: reported.startsWith("maintain ") ? `eddington galaxy --root <sync-root> ${reported}` : reported,
		after: [
			reported.includes("--rebootstrap") ? "It imports a monthly dump and records the gap as accepted, not as covered. If it is interrupted, run it again."
				: "It imports a monthly dump. If it is interrupted, run it again.",
			"When it completes, start the scheduled worker again.",
		],
	};
}

// The recovery steps replace this message, whose command lacks the program name.
const brokenError = /^broken Spansh coverage chain; no rolling tier bridges it\. Run [^;]*(?:; )?/;

/** What needs a look in the last report of scheduled Spansh updates. `now` is in milliseconds. */
export function spanshAlerts(imports: ImportFeed | undefined, now: number): Alert[] {
	const status = imports?.maintenance;
	if (!status) return [];
	const alerts: Alert[] = [];
	const add = (id: string, level: Alert["level"], title: string, details: string[], command?: Command) =>
		alerts.push({ id, level, title, details, command, section: "backfill" });
	const broken = status.chain_state?.broken_chain;
	const error = broken ? status.last_error?.replace(brokenError, "") : status.last_error;
	const reported = error ? [`Reported error: ${error}`] : [];
	if (broken) {
		const command = recovery(broken.recovery_command);
		add("chain", "urgent", "Spansh coverage is broken", [
			"No available update connects to the imported data, so scheduled updates cannot continue the coverage.",
			...command ? [] : ["The report names no recovery command. Check maintenance.json in the worker's root."], ...reported,
		], command);
	} else {
		const gaps = buildTimeline(imports).gaps.filter(gap => !gap.accepted);
		if (gaps.length) {
			add("gaps", "warning", `Spansh coverage has ${gaps.length === 1 ? "a gap" : `${gaps.length} gaps`}`,
				gaps.map(({ start, end }) => `${time(start / 1000)} to ${time(end / 1000)}`));
		}
		if (isStopped(status)) {
			add("stopped", "warning", "Scheduled Spansh updates are not running",
				["No worker holds the schedule. Start it on its host to check for updates again.", ...reported]);
		} else if (reported.length) add("error", "warning", "The last Spansh check failed", reported);
	}
	const late = status.next_poll ? (now - Date.parse(status.next_poll)) / 1000 : 0;
	if (late > OVERDUE_SECONDS) {
		add("overdue", "warning", "The next Spansh check is overdue",
			[`It was due ${duration(late)} ago, at ${at(status.next_poll!)}. The worker may have stopped. Check it on its host.`]);
	}
	return alerts;
}

/** Why the Spansh report cannot be judged, if so. */
function spanshUnknown(imports: ImportFeed | undefined, error: string | undefined, now: number): Alert | undefined {
	const unknown = (title: string, detail: string): Alert => ({ id: "spansh-unknown", level: "unknown", section: "backfill", title, details: [detail] });
	if (!imports) return error ? unknown("Spansh updates cannot be checked", `${error} Check the dashboard server and its database.`) : undefined;
	if (imports.status !== "available") return unknown("Spansh updates cannot be checked", `${statusLabel(imports.status)}.`);
	const age = imports.sampled_at_unix == null ? undefined : now / 1000 - Number(imports.sampled_at_unix);
	if (age === undefined || age > FEED_STALE_SECONDS) {
		return unknown("The Spansh report is out of date", age === undefined ? "It has no time." : `This page last received it ${duration(age)} ago.`);
	}
	if (!imports.maintenance) {
		return unknown("No report from scheduled Spansh updates", "Either no worker has run, or the dashboard login cannot read edda_galaxy.maintenance_status.");
	}
}

const order: Alert["level"][] = ["urgent", "warning", "unknown"];

/** Everything to look at, the most pressing first, and one line that sums it up. */
export function review({ result, imports, importStatus, now }: {
	result: Assessment; imports?: ImportFeed; importStatus?: string; now: number;
}): { headline: string; pending: boolean; alerts: Alert[] } {
	const unknown = spanshUnknown(imports, importStatus, now);
	const alerts = [...feedAlerts(result), ...spanshAlerts(imports, now), ...unknown ? [unknown] : []]
		.sort((a, b) => order.indexOf(a.level) - order.indexOf(b.level));
	const pending = Boolean(result.checking) || !imports && !importStatus;
	const known = alerts.filter(({ level }) => level !== "unknown").length;
	const headline = known ? `${known} ${known === 1 ? "item needs" : "items need"} attention`
		: alerts.length ? "Not everything can be checked"
		: pending ? "Checking…" : "The live feed and Spansh updates need no attention";
	return { headline, pending, alerts };
}
