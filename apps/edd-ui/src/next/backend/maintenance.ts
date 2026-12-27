import { lastCutoff, lostCount, lostDays, lostNames, parse, timeName } from "../coverage-days";
import { duration, FEED_STALE_SECONDS, verdictLabels, WORKER_STALE_SECONDS, type Assessment, type Verdict } from "../eddn-health";
import { readOutcomes, summarize } from "../eddn-outcomes";
import { tileAlerts, type TilesFeed } from "./tiles";
import { statusLabel, time, type EddnWorker, type ImportFeed, type MaintenanceStatus } from "../feeds";
import { buildTimeline } from "../timeline-data";

/** A check starts as soon as it is due, so a later one means that the worker may have stopped. */
export const OVERDUE_SECONDS = 600;

const at = (value: string) => time(Date.parse(value) / 1000);
const tierLabels: Record<string, string> = { day: "Daily", week: "Weekly", month: "Monthly", full: "Full", archive: "EDDN archive" };
export const tierLabel = (tier: string) => tierLabels[tier] ?? tier;

/** Phases in which the reported file is being handled. It is a Spansh dump or, during archive recovery, an EDDN archive. */
const handling: Record<string, string> = { downloading: "Downloading", held: "Import on hold", importing: "Importing" };
export const isHandling = ({ phase }: MaintenanceStatus) => phase in handling;
const isSettled = ({ phase }: MaintenanceStatus) => ["idle", "error"].includes(phase);
/** The worker was stopped in the middle of a cycle, so any error is from before the step it was in. */
const isInterrupted = ({ phase }: MaintenanceStatus) => phase === "stopped";
/** A worker that shuts down clears its lease and its next check, but may leave the phase at `idle` or `error`. */
const isStopped = (status: MaintenanceStatus) =>
	isInterrupted(status) || isSettled(status) && !status.lease_holder && !status.next_poll;
/** The dump check has ended, but the worker has not set the next one. Archive recovery runs then. */
const isFinishing = (status: MaintenanceStatus) => isSettled(status) && Boolean(status.lease_holder) && !status.next_poll;
/** The worker was in the middle of a cycle, so any error is from before its current step. */
export const isBusy = (status: MaintenanceStatus) => isHandling(status) || status.phase === "polling" || isFinishing(status);

/** What scheduled updates were doing at the last report. */
export function stateLabel(status: MaintenanceStatus) {
	if (isInterrupted(status)) return "Stopped in the middle of a cycle";
	if (isStopped(status)) return status.phase === "error" ? "Stopped after an error" : "Not running";
	if (isFinishing(status)) return "Finishing the current cycle";
	return handling[status.phase] ?? ({ polling: "Checking for updates", idle: "Waiting for the next check", error: "Last cycle reported an error" })[status.phase]
		?? status.phase;
}
/** The status row has no time of its own, so a worker that died in the middle of a cycle looks busy. */
export const busyNote = "The report does not say when this step last advanced, so this page cannot confirm that the worker is still running.";

/** `text` is always one of this page's own templates, never text from a report. */
export interface Command { text: string; steps: string[]; after?: string[] }
export type AlertLink = "rejections" | "ingest" | "backfill" | "coverage" | "tiles";
export interface Alert {
	id: string;
	level: "urgent" | "warning" | "unknown";
	title: string;
	details: string[];
	command?: Command;
	/** Where it is explained further. */
	links: AlertLink[];
}
export const levelLabels: Record<Alert["level"], string> = { urgent: "Urgent", warning: "Warning", unknown: "Unknown" };

function outcomeAlert(worker: EddnWorker, stale: boolean): Alert | undefined {
	const { outcomes, unavailable } = readOutcomes(worker.outcomes);
	const source = `Worker ${worker.host}:${worker.root}.`;
	if (!outcomes) {
		return { id: `outcomes:${worker.host}:${worker.root}`, level: "unknown", links: ["ingest"], title: "Rejected messages cannot be checked", details: [unavailable, source] };
	}
	const summary = summarize(outcomes, stale);
	if (!summary.attention) return;
	return {
		id: `rejected:${worker.host}:${worker.root}`, level: "warning", links: ["rejections"], title: "Rejected messages are kept",
		details: [`${stale ? "As of the last report: " : ""}${summary.headline}`, source],
	};
}

/** What needs a look in live EDDN capture, or cannot be judged. */
export function feedAlerts(result: Assessment): Alert[] {
	const { verdict, checking, reason, notes, worker, stale = false, others = [] } = result;
	if (checking) return [];
	const alerts: Alert[] = [];
	const levelOf = (verdict: Verdict, notes: string[]) =>
		verdict === "not-capturing" ? "urgent" : verdict === "unknown" && !notes.length ? "unknown" : "warning";
	if (verdict !== "healthy" || notes.length) {
		alerts.push({
			id: "feed", links: ["ingest"], level: levelOf(verdict, notes),
			title: verdict === "healthy" ? "Live galaxy feed has a warning" : `Live galaxy feed: ${verdictLabels[verdict]}`,
			details: verdict === "healthy" ? notes : [reason, ...notes],
		});
	}
	// The verdict shows one worker. A fault of another one must not disappear behind it.
	for (const { worker: other, verdict, reason, notes } of others) {
		const id = `feed:${other.host}:${other.root}`;
		const name = `Worker ${other.host}:${other.root}`;
		if (!verdict) {
			// When this page's own response is old, every worker looks stale, and the first alert says so.
			const age = other.sample_age_seconds;
			if (Number.isFinite(age) && age <= WORKER_STALE_SECONDS) continue;
			alerts.push({ id, links: ["ingest"], level: "unknown", title: "Another feed worker has no current report",
				details: [Number.isFinite(age) ? `${name} last reported ${duration(age)} before this status arrived. It may have stopped.` : `${name} gives no usable time.`] });
		} else if (verdict !== "healthy" || notes.length) {
			alerts.push({
				id, links: ["ingest"], level: levelOf(verdict, notes),
				title: verdict === "healthy" ? "Another feed worker has a warning"
					: verdict === "unknown" ? "Another feed worker is reporting, but its capture is not confirmed" : `Another feed worker: ${verdictLabels[verdict]}`,
				details: [`${name}.`, ...verdict === "healthy" ? [] : [reason], ...notes],
			});
		}
	}
	if (worker) {
		const workers = [{ worker, stale }, ...others.filter(other => other.verdict).map(({ worker }) => ({ worker, stale: false }))];
		alerts.push(...workers.flatMap(({ worker, stale }) => outcomeAlert(worker, stale) ?? []));
	}
	return alerts;
}

/** The only recovery steps this page offers, as `spansh_chain::BrokenChain` names them. */
const recoveries = { bootstrap: "maintain --bootstrap month --once", rebootstrap: "maintain --rebootstrap month --once" } as const;
type Recovery = keyof typeof recoveries;
const kinds = Object.keys(recoveries) as Recovery[];

const recovery = (kind: Recovery): Command => ({
	steps: [
		"On the host that runs the scheduled Spansh worker, stop that worker. This page does not know which host it is.",
		"This command is a template, not ready to run. Set SYNC_ROOT to the worker's root, and add the database and resource options that the worker uses.",
	],
	text: `eddington galaxy --root "$SYNC_ROOT" ${recoveries[kind]}`,
	after: [
		kind === "rebootstrap" ? "It imports a monthly dump and records the gap as accepted, not as covered. If it is interrupted, run it again."
			: "It imports a monthly dump as the starting point. If it is interrupted, run it again.",
		"When it completes, start the scheduled worker again.",
	],
});

/** The worker joins the errors of the dump check and of archive recovery into one text. */
function splitError(error: string | null): { spansh?: string; archives?: string } {
	const archives = error?.match(/(?:^|; )archive recovery: /);
	if (!error || !archives) return { spansh: error || undefined };
	return { spansh: error.slice(0, archives.index) || undefined, archives: error.slice(archives.index! + archives[0].length) };
}

// The alert says the same in other words, and shows the command as a template.
const brokenError = /broken Spansh coverage chain; no rolling tier bridges it(?:\. Run (maintain --(?:re)?bootstrap month --once))?/;

function brokenChain(status: MaintenanceStatus, error: string | undefined, current: boolean): Alert | undefined {
	const broken = status.chain_state?.broken_chain;
	const reported = error?.match(brokenError);
	// A new cycle clears the reported break, but the error of the last one stays until the cycle ends.
	if (!broken && !reported) return;
	const command = broken?.recovery_command ?? reported?.[1];
	const kind = kinds.find(kind => recoveries[kind] === command);
	const empty = kind === "bootstrap";
	const [busy, interrupted] = [isBusy(status), isInterrupted(status)];
	const earlier = busy || interrupted;
	const [from, until] = [parse(broken?.previous_end ?? status.chain_state?.chain?.covered_until), parse(broken?.month_start)];
	const gap = empty ? "No starting point has been imported yet, so there is no gap to measure."
		: from !== undefined && until !== undefined && until > from
			? `Estimated gap: ${lostNames(lostDays([[from, until]]))}, from ${timeName(from)} to ${timeName(until)}.`
		: from !== undefined ? `Covered until ${timeName(from)}. The end of the gap is not reported.` : "The bounds of the gap are not reported.";
	const details = [
		empty ? "Rolling updates need imported data to continue from."
			: "No available update connects to the imported data, so scheduled updates cannot continue the coverage.",
		gap,
	];
	// `null` says that the worker looked and found none. Older reports lack the field.
	const waiting = broken?.month_start === null;
	if (busy) details.push("The worker was busy at the last report, and this is from before its current step. Wait for the cycle to end before any recovery.");
	else if (interrupted) details.push("The worker was stopped in the middle of a cycle, and this is from before the step it was in. Start it again and wait for the cycle to end before any recovery.");
	else if (!current) details.push("This report is out of date. Recovery steps appear with a current one.");
	else if (waiting) details.push("The worker found no newer monthly dump, which recovery needs. Wait for one to be published.");
	else if (!kind) details.push("The report names no recovery step that this page knows. Check maintenance.json in the worker's root.");
	const rest = error?.replace(brokenError, "").trim();
	if (rest) details.push(`${earlier ? "Earlier" : "Last"} reported error: ${rest}`);
	return {
		id: "chain", level: earlier ? "warning" : "urgent", links: ["coverage", "backfill"], details,
		title: `${empty ? "Spansh coverage has no starting point" : "Spansh coverage is broken"}${earlier ? ", as of the last finished check" : ""}`,
		command: kind && current && !earlier && !waiting ? recovery(kind) : undefined,
	};
}

/** What needs a look in the last report of scheduled updates. Only a `current` report leads to recovery steps. */
export function spanshAlerts(imports: ImportFeed | undefined, current = true): Alert[] {
	const status = imports?.maintenance;
	if (!status) return [];
	const alerts: Alert[] = [];
	const add = (id: string, level: Alert["level"], title: string, details: string[], ...links: AlertLink[]) =>
		alerts.push({ id, level, title, details, links: [...links, "backfill"] });
	const busy = isBusy(status);
	const { spansh, archives } = splitError(status.last_error);
	const interrupted = isInterrupted(status);
	const reported = (error: string) => busy ? `Error from before the worker's current step: ${error}`
		: interrupted ? `Error from before the interrupted step: ${error}` : `Last reported error: ${error}`;
	const broken = brokenChain(status, spansh, current);
	if (broken) alerts.push(broken);
	// As of this report, so that the time since then does not count. The alert about a broken chain tells what is missing at the end.
	const cutoff = broken || imports.sampled_at_unix == null ? undefined : lastCutoff(Number(imports.sampled_at_unix) * 1000);
	const gaps = buildTimeline(imports, undefined, cutoff).gaps.filter(gap => !gap.accepted);
	if (gaps.length) {
		add("gaps", "warning", lostCount(lostDays(gaps.map(({ start, end }) => [start, end]))),
			gaps.map(({ start, end }) => `${timeName(start)} to ${timeName(end)}, ${duration((end - start) / 1000)}`), "coverage");
	}
	// The alert about a broken chain already gives the error.
	const error = broken ? undefined : spansh;
	if (isStopped(status)) {
		add("stopped", "warning", "Scheduled Spansh updates are not running", [
			...interrupted ? ["The worker was stopped in the middle of a cycle."] : [],
			`No worker holds the schedule. ${broken?.command ? "Follow the recovery steps before you start it again." : "Start it on its host to check for updates again."}`,
			...error ? [reported(error)] : [],
		]);
	} else if (error) add("error", "warning", busy ? "The last finished Spansh check failed" : "The last Spansh check failed", [reported(error)]);
	if (archives) {
		add("archives", "warning", "Filling EDDN capture gaps from archives failed",
			["This is separate from Spansh coverage. The worker tries again in a later cycle.", reported(archives)], "coverage");
	}
	if (busy && !status.lease_holder) {
		add("unconfirmed", "unknown", "The Spansh worker is not confirmed", ["The last report shows work in progress, but no worker holds the schedule."]);
	}
	// Both times come from the servers, so a wrong browser clock cannot make a check look late.
	const late = status.next_poll && imports.sampled_at_unix != null ? Number(imports.sampled_at_unix) - Date.parse(status.next_poll) / 1000 : 0;
	if (late > OVERDUE_SECONDS) {
		add("overdue", "warning", "The next Spansh check is overdue",
			[`At this report it was ${duration(late)} late. It was due at ${at(status.next_poll!)}. The worker may have stopped. Check it on its host.`]);
	}
	return alerts;
}

/** Why the Spansh report cannot be judged, if so. `elapsed` is how long ago this page received it, in seconds. */
function spanshUnknown(imports: ImportFeed | undefined, error: string | undefined, elapsed: number): Alert | undefined {
	const unknown = (title: string, detail: string): Alert => ({ id: "spansh-unknown", level: "unknown", links: ["backfill"], title, details: [detail] });
	if (!imports) return unknown("Spansh updates cannot be checked", `${error} Check the dashboard server and its database.`);
	if (imports.status !== "available") return unknown("Spansh updates cannot be checked", `${statusLabel(imports.status)}.`);
	if (elapsed > FEED_STALE_SECONDS) return unknown("The Spansh report is out of date", `This page last received it ${duration(elapsed)} ago.`);
	if (!imports.maintenance) {
		return unknown("No report from scheduled Spansh updates", "Either no worker has run, or the dashboard login cannot read edda_galaxy.maintenance_status.");
	}
}

export interface SpanshInput {
	imports?: ImportFeed;
	importStatus?: string;
	/** The page was just shown again and a current response is still expected. */
	resumed?: boolean;
	/** The browser clock, in milliseconds. It is only compared with when this browser got the response. */
	now: number;
}

/** The alerts about scheduled updates, and whether a first or current report is still on its way. */
export function reviewSpansh({ imports, importStatus, resumed, now }: SpanshInput): { checking: boolean; alerts: Alert[] } {
	const elapsed = Math.max(0, (now - (imports?.received_at_ms ?? now)) / 1000);
	const old = elapsed > FEED_STALE_SECONDS;
	const checking = !importStatus && (!imports || old && Boolean(resumed));
	const unknown = checking ? undefined : spanshUnknown(imports, importStatus, elapsed);
	return { checking, alerts: [...spanshAlerts(imports, !old), ...unknown ? [unknown] : []] };
}

const order: Alert["level"][] = ["urgent", "warning", "unknown"];

/** Everything to look at, the most pressing first, and one line that sums it up. */
export function review({ result, tiles, ...spansh }: { result: Assessment; tiles?: TilesFeed } & SpanshInput): { headline: string; pending: boolean; alerts: Alert[] } {
	const { checking, alerts: spanshAlerts } = reviewSpansh(spansh);
	const alerts = [...feedAlerts(result), ...spanshAlerts, ...tileAlerts(tiles?.job)].sort((a, b) => order.indexOf(a.level) - order.indexOf(b.level));
	const pending = Boolean(result.checking) || checking;
	const maintenance = spansh.imports?.maintenance;
	const known = alerts.filter(({ level }) => level !== "unknown").length;
	const headline = known ? `${known} ${known === 1 ? "item needs" : "items need"} attention`
		: alerts.length ? "Not everything can be checked"
		: pending ? "Checking…"
		: maintenance && isBusy(maintenance) ? "No problem is reported. An import was running at the last report"
		: "Nothing needs attention";
	return { headline, pending, alerts };
}
