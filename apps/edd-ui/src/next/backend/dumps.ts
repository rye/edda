/** What the requested dumps are doing, in the words of the Coverage & imports section. */
import { day, lostIn, minute, parse, tolerance, windowName, type Coverage, type Lost } from "../coverage-days";
import { bytes, type ImportFeed, type SpanshDump } from "../feeds";
import { isBusy } from "./maintenance";
import type { IconName, Tone } from "../ui";
import { relativeTime } from "../ui/time";
import { duration } from "../timeline-data";

export type Tier = SpanshDump["tier"];
/** The longest first: when several are wanted, the shorter ones then build on it. */
export const tiers: readonly Tier[] = ["month", "week", "day"];
export const tierNames: Record<Tier, string> = { month: "30 days", week: "7 days", day: "1 day" };
export const importNames: Record<Tier, string> = { month: "30-day import", week: "7-day import", day: "1-day import" };

export const isActive = ({ state, progress }: SpanshDump) => state === "queued" || state === "running" || Boolean(progress);

/** The worker is at it now. The schedule can import a dump whose request still waits. */
const isRunning = ({ state, progress }: SpanshDump) => state === "running" || Boolean(progress);

/** Whether the worker takes requests now, and if not, why. */
export type WorkerState = "ready" | "busy" | "maybe-busy" | "empty" | "unreported" | "stopped";
export function workerState({ spansh_worker_ready, spansh_dumps = [], maintenance }: ImportFeed): WorkerState {
	if (spansh_worker_ready) return "ready";
	// Only a worker with a current lease has progress. An earlier one takes requests only between its checks.
	if (spansh_dumps.some(({ progress }) => progress)) return "busy";
	if (!maintenance) return "unreported";
	// A worker that died in the middle of a cycle leaves the same report.
	if (maintenance.lease_holder && isBusy(maintenance)) return "maybe-busy";
	return maintenance.chain_state?.chain?.covered_until ? "stopped" : "empty";
}

/** The dates of a dump, as "Nov 26 to Dec 25". */
export function datesOf({ latest }: SpanshDump) {
	const [start, end] = [parse(latest?.window_start), parse(latest?.window_end)];
	return start === undefined || end === undefined ? undefined : windowName(start, end);
}

/** New dumps come out every day, so what the worker saw longer ago may not be the latest anymore. */
const isOld = ({ latest }: SpanshDump, now: number) => now >= (parse(latest?.published_at) ?? Infinity) + day;

/** Only the very dump that was imported before is not worth another request. */
export const isImported = (dump: SpanshDump, now: number) => Boolean(dump.latest?.imported) && !isOld(dump, now);

/** How much of a download is there. Undefined before the first report, and with a worker that does not report it. */
function arrived({ latest, progress }: SpanshDump) {
	if (progress?.phase !== "downloading") return;
	const { bytes_received: received, bytes_total: size = latest?.bytes } = progress;
	return received == null || !(Number(size) > 0) ? undefined : { received: Number(received), size: Number(size), all: Number(received) >= Number(size) };
}

function arriving(dump: SpanshDump) {
	const download = arrived(dump);
	return download && (download.all ? "Verifying the download" : `Downloading, ${bytes(download.received)} of ${bytes(download.size)}`);
}

/** What the card says while the list below it has this word. */
const phases = {
	Starting: "The newest one is being looked up", Downloading: "Is being downloaded now", Verifying: "Verifying the download",
	"On hold": "Is on hold on the server", Importing: "Is being imported now",
};

/** What the card of a dump says about it. */
export function noteOf(dump: SpanshDump, now: number): { text: string; tone: Tone; icon?: IconName } {
	const { latest } = dump;
	if (isRunning(dump)) {
		const { word, tone, icon } = running(dump, now);
		return { text: arriving(dump) ?? phases[word], tone, icon };
	}
	if (dump.state === "queued") return { text: "Waits in the queue", tone: "accent", icon: "clock" };
	if (!latest) return { text: "The newest one is looked up when the import starts", tone: "quiet" };
	const at = parse(latest.imported_at);
	const imported = `Already imported${at === undefined ? "" : ` ${relativeTime(at, now)}`}`;
	if (isImported(dump, now)) return { text: imported, tone: "ok", icon: "check" };
	return latest.imported ? { text: `${imported}. A newer one may be out`, tone: "quiet" } : { text: "This dump isn't imported", tone: "quiet" };
}

/** What the import of a dump would do. */
export interface Effect {
	/** The days from which nothing else has everything. Undefined if nobody knows. */
	brings?: Lost[];
	/** The worker refuses it, because the days between the end of coverage and this dump would stay missing. */
	refused?: boolean;
	/** The import that has to come first, if one of these would do. */
	needs?: Tier;
}

/**
 * What each dump would do now. The worker takes them in this order, so a longer one that is chosen or waits
 * already makes way for a shorter one. `coverage` is what is imported, without the gap at its end.
 */
export function effectsOf(dumps: readonly SpanshDump[], coverage: Coverage | undefined, chosen: ReadonlySet<Tier> = new Set()) {
	const effects: Partial<Record<Tier, Effect>> = {};
	if (!coverage) return effects;
	const windows = tiers.flatMap(tier => {
		const dump = dumps.find(dump => dump.tier === tier);
		const [start, end] = [parse(dump?.latest?.window_start), parse(dump?.latest?.window_end)];
		return dump && start !== undefined && end !== undefined ? [{ tier, dump, start, end }] : [];
	});
	let reached = coverage.end;
	for (const { tier, dump, start, end } of windows) {
		// The same rule as `spansh_chain::leaves_gap`.
		const joins = (start: number) => start <= reached + tolerance;
		const refused = !dump.latest!.imported && !joins(start);
		effects[tier] = {
			brings: lostIn(coverage, [start, end]), refused,
			needs: refused ? windows.findLast(other => other.start < start && joins(other.start))?.tier : undefined,
		};
		if (!refused && (isActive(dump) || chosen.has(tier))) reached = Math.max(reached, end);
	}
	return effects;
}

export interface Report {
	tier: Tier;
	word: string;
	tone: Tone;
	icon: IconName;
	text: string;
	/** When it began or ended. */
	at?: string | null;
	/** From 0 to 1. Undefined is unknown. */
	part?: number;
	meter?: string;
	/** The next safe step after a failure: ask for this dump again, or for a longer one. */
	next?: Tier;
}

const failures: Record<string, string> = {
	no_baseline: "Nothing is imported yet that this dump could extend. The first import runs on the server.",
	month_pending: "A 30-day import that was started on the server has to finish first.",
	check_failed: "The dump site did not answer, and nothing was changed.",
	download_failed: "The download did not finish, and nothing was imported.",
	no_space: "The server has no room for this dump, and nothing was imported.",
	import_failed: "The import stopped with an error. What it stored so far stays. The worker's log has the cause.",
};
/** The end of a report on something that did not work: what to do now. */
function advice(tier: Tier, { refused, needs }: Effect = {}, again = " Try again."): Pick<Report, "text" | "next"> {
	if (!refused) return { text: again, next: tier };
	return needs ? { text: ` This dump needs the ${importNames[needs]} first.`, next: needs } : { text: " Now it starts after the end of coverage. Status has the steps for a new start." };
}

function failure(tier: Tier, reason?: string | null, effect?: Effect): Pick<Report, "text" | "next"> {
	const { text, next } = advice(tier, effect, reason === "no_space" ? " Free some space on it, then try again." : undefined);
	if (reason === "gap") {
		// Without the dates of the dump, a longer one is the best guess.
		const guess = tier === "month" ? undefined : "month";
		const now = !effect ? guess ? " Import a longer one." : "" : effect.refused ? effect.needs ? text : " Status has the steps for a new start." : " It would not now. Try again.";
		return { text: `Days between the end of coverage and this dump would have stayed missing, so nothing was imported.${now}`, next: effect ? next : guess };
	}
	const cause = failures[reason ?? ""] ?? "It failed, and the cause is not known here. The worker's log has it.";
	return reason === "no_baseline" ? { text: cause } : { text: cause + text, next };
}

function running(dump: SpanshDump, now: number): Report & { word: keyof typeof phases } {
	const { tier, state, latest, progress, started_at } = dump;
	// The times are those of the last request, and the schedule needs none.
	const report = { tier, word: "Importing", tone: "accent", icon: "download", at: state === "running" ? started_at : undefined } as const;
	const dates = datesOf(dump);
	switch (progress?.phase) {
		case "downloading": {
			const download = arrived(dump);
			const expected = progress.bytes_total ?? latest?.bytes;
			if (!download) return { ...report, word: "Downloading", text: `Downloading ${expected == null ? "the dump" : bytes(expected)}.` };
			const { received, size, all } = download;
			if (all) return { ...report, word: "Verifying", text: `All ${bytes(size)} have arrived. The worker verifies the download before it imports it.` };
			return { ...report, word: "Downloading", part: received / size, text: dates ? `Downloading ${dates}.` : "Downloading.", meter: `${bytes(received)} of ${bytes(size)}, ${Math.floor(received / size * 100)}%` };
		}
		case "held": return { ...report, word: "On hold", tone: "warn", icon: "pause", text: "Imports are on hold on the server. It goes on by itself when the hold ends." };
		case "importing": {
			const { source_position: position, source_total: total, eta_seconds: eta, observed_at } = progress;
			const part = position != null && Number(total) > 0 ? Math.min(1, Number(position) / Number(total)) : undefined;
			const silent = now - (parse(observed_at) ?? now);
			return {
				...report, part, text: silent > 5 * minute ? `No progress was reported for ${duration(silent)}.` : dates ? `Importing ${dates}.` : "Importing.",
				meter: part === undefined ? "Starting" : `${Math.floor(part * 100)}%${eta == null ? "" : `, about ${duration(Number(eta) * 1000)} left`}`,
			};
		}
		default: return { ...report, word: "Starting", text: "Looking up the newest dump." };
	}
}

function reportOf(dump: SpanshDump, now: number, effect?: Effect, ahead?: Tier, ready = true): Report | undefined {
	const { tier, state, latest, reason, requested_at, finished_at } = dump;
	if (isRunning(dump)) return running(dump, now);
	if (state === "queued") {
		return { tier, word: "Waiting", tone: "quiet", icon: "clock", at: requested_at,
			text: !ready ? "It starts when the import worker is back." : ahead ? `Starts after the ${importNames[ahead]}.` : "Starts as soon as the worker is free." };
	}
	const dates = datesOf(dump);
	const stopped = (cause: string, again?: string) => {
		const { text, next } = advice(tier, effect, again);
		return { text: cause + text, next };
	};
	switch (state) {
		case "ready": return;
		case "completed": return { tier, word: "Imported", tone: "ok", icon: "check", at: finished_at, text: dates && latest?.imported ? `${dates} is imported.` : "The dump is imported." };
		case "unchanged": return { tier, word: "Nothing new", tone: "ok", icon: "check", at: finished_at, text: `This very dump was imported before${latest?.imported_at ? `, ${relativeTime(parse(latest.imported_at)!, now)}` : ""}. There was nothing to do.` };
		case "interrupted": return { tier, word: "Stopped", tone: "danger", icon: "warning", at: finished_at, ...stopped("The worker stopped several times during this import.", " Try again, and it goes on where it was.") };
		case "expired": return { tier, word: "Not started", tone: "danger", icon: "warning", at: finished_at ?? requested_at, ...stopped("The worker did not take it in time, and nothing was imported.") };
		default: return { tier, word: "Failed", tone: "danger", icon: "warning", at: finished_at, ...failure(tier, reason, effect) };
	}
}

/** What runs, then what waits in its order, then what ended, the latest first. */
export function reports(dumps: readonly SpanshDump[], now: number, ready = true, effects: ReturnType<typeof effectsOf> = {}): Report[] {
	const time = (value?: string | null) => parse(value) ?? 0;
	const order = [
		...dumps.filter(isRunning),
		...dumps.filter(dump => dump.state === "queued" && !isRunning(dump)).sort((a, b) => (parse(a.requested_at) ?? Infinity) - (parse(b.requested_at) ?? Infinity) || 0),
		...dumps.filter(dump => !isActive(dump)).sort((a, b) => time(b.finished_at ?? b.requested_at) - time(a.finished_at ?? a.requested_at)),
	];
	return order.flatMap((dump, index) => reportOf(dump, now, effects[dump.tier], order[index - 1]?.tier, ready) ?? []);
}
