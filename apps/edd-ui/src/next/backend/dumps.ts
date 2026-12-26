/** What the requested dumps are doing, in the words of the Coverage & imports section. */
import { day, minute, parse, tolerance, windowName, type Day } from "../coverage-days";
import { bytes, type SpanshDump } from "../feeds";
import type { IconName, Tone } from "../ui";
import { relativeTime } from "../ui/time";
import { duration } from "../timeline-data";

export type Tier = SpanshDump["tier"];
/** The longest first: when several are wanted, the shorter ones then build on it. */
export const tiers: readonly Tier[] = ["month", "week", "day"];
export const tierNames: Record<Tier, string> = { month: "30 days", week: "7 days", day: "1 day" };
export const importNames: Record<Tier, string> = { month: "30-day import", week: "7-day import", day: "1-day import" };

export const isActive = ({ state, progress }: SpanshDump) => state === "queued" || state === "running" || Boolean(progress);

/** The dates of a dump, as "Nov 26 to Dec 25". */
export function datesOf({ latest }: SpanshDump) {
	const [start, end] = [parse(latest?.window_start), parse(latest?.window_end)];
	return start === undefined || end === undefined ? undefined : windowName(start, end);
}

/** New dumps come out every day, so what the worker saw longer ago may not be the latest anymore. */
const isOld = ({ latest }: SpanshDump, now: number) => now >= (parse(latest?.published_at) ?? Infinity) + day;

/** Only the very dump that was imported before is not worth another request. */
export const isImported = (dump: SpanshDump, now: number) => Boolean(dump.latest?.imported) && !isOld(dump, now);

/** What the card of a dump says about it. */
export function noteOf(dump: SpanshDump, now: number): { text: string; tone: Tone; icon?: IconName } {
	const { latest, state } = dump;
	if (state === "queued") return { text: "Waits in the queue", tone: "accent", icon: "clock" };
	if (isActive(dump)) return { text: "Is being imported now", tone: "accent", icon: "download" };
	if (!latest) return { text: "The newest one is looked up when the import starts", tone: "quiet" };
	const at = parse(latest.imported_at);
	const imported = `Already imported${at === undefined ? "" : ` ${relativeTime(at, now)}`}`;
	if (isImported(dump, now)) return { text: imported, tone: "ok", icon: "check" };
	return latest.imported ? { text: `${imported}. A newer one may be out`, tone: "quiet" } : { text: "Not imported yet", tone: "quiet" };
}

/** The missing days that a dump would fill. */
export function fills({ latest }: SpanshDump, days: readonly Day[]) {
	const [start, end] = [parse(latest?.window_start), parse(latest?.window_end)];
	if (start === undefined || end === undefined) return [];
	return days.filter(({ missing }) => missing.length && missing.every(([from, until]) => from >= start - tolerance && until <= end + tolerance));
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
	month_pending: "A 30-day import that was started on the server has to finish first. Try again after it.",
	check_failed: "The dump site did not answer, and nothing was changed. Try again in a few minutes.",
	download_failed: "The download did not finish, and nothing was imported. Try again.",
	no_space: "The server has no room for this dump, and nothing was imported. Free some space on it, then try again.",
	import_failed: "The import stopped with an error. What it stored so far stays. Try again. If it fails again, the worker's log has the cause.",
};
const longer: Partial<Record<Tier, Tier>> = { day: "week", week: "month" };

function failure(tier: Tier, reason?: string | null): Pick<Report, "text" | "next"> {
	if (reason === "gap") {
		return longer[tier] ? { text: "This dump starts after the end of coverage, so days between them would stay missing. Import a longer one.", next: "month" }
			: { text: "Even this dump starts after the end of coverage, so days between them would stay missing. Status has the steps for a new start." };
	}
	const text = failures[reason ?? ""];
	return { text: text ?? "It failed, and the cause is not known here. Try again. The worker's log has the cause.", next: reason === "no_baseline" ? undefined : tier };
}

function running({ tier, latest, progress, started_at }: SpanshDump, now: number): Report {
	const report = { tier, word: "Importing", tone: "accent", icon: "download", at: started_at } as const;
	const dates = datesOf({ latest } as SpanshDump);
	switch (progress?.phase) {
		case "downloading": {
			const { bytes_received: received, bytes_total: size = latest?.bytes } = progress;
			// Nothing is known yet, or the worker is from before it reported this.
			if (received == null || !(Number(size) > 0)) return { ...report, word: "Downloading", text: `Downloading ${size == null ? "the dump" : bytes(size)}.` };
			if (Number(received) >= Number(size)) return { ...report, word: "Checking the file", text: `All ${bytes(size!)} have arrived. The worker is checking the file.` };
			const part = Number(received) / Number(size);
			return { ...report, word: "Downloading", part, text: dates ? `Downloading ${dates}.` : "Downloading.", meter: `${bytes(received)} of ${bytes(size!)}, ${Math.floor(part * 100)}%` };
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

function reportOf(dump: SpanshDump, now: number, ahead?: Tier, ready = true): Report | undefined {
	const { tier, state, latest, reason, requested_at, finished_at } = dump;
	if (state === "queued") {
		return { tier, word: "Waiting", tone: "quiet", icon: "clock", at: requested_at,
			text: !ready ? "It starts when the import worker is back." : ahead ? `Starts after the ${importNames[ahead]}.` : "Starts as soon as the worker is free." };
	}
	if (state === "running" || dump.progress) return running(dump, now);
	const dates = datesOf(dump);
	switch (state) {
		case "ready": return;
		case "completed": return { tier, word: "Imported", tone: "ok", icon: "check", at: finished_at, text: dates && latest?.imported ? `${dates} is imported.` : "The dump is imported." };
		case "unchanged": return { tier, word: "Nothing new", tone: "ok", icon: "check", at: finished_at, text: `This very dump was imported before${latest?.imported_at ? `, ${relativeTime(parse(latest.imported_at)!, now)}` : ""}. There was nothing to do.` };
		case "interrupted": return { tier, word: "Stopped", tone: "danger", icon: "warning", at: finished_at, text: "The worker stopped several times during this import. Try again, and it goes on where it was.", next: tier };
		case "expired": return { tier, word: "Not started", tone: "danger", icon: "warning", at: finished_at ?? requested_at, text: "The worker did not take it in time, and nothing was imported. Try again.", next: tier };
		default: return { tier, word: "Failed", tone: "danger", icon: "warning", at: finished_at, ...failure(tier, reason) };
	}
}

/** What runs, then what waits in its order, then what ended, the latest first. */
export function reports(dumps: readonly SpanshDump[], now: number, ready = true): Report[] {
	const runs = (dump: SpanshDump) => dump.state !== "queued" && isActive(dump);
	const time = (value?: string | null) => parse(value) ?? 0;
	const order = [
		...dumps.filter(runs),
		...dumps.filter(({ state }) => state === "queued").sort((a, b) => (parse(a.requested_at) ?? Infinity) - (parse(b.requested_at) ?? Infinity) || 0),
		...dumps.filter(dump => !isActive(dump)).sort((a, b) => time(b.finished_at ?? b.requested_at) - time(a.finished_at ?? a.requested_at)),
	];
	return order.flatMap((dump, index) => reportOf(dump, now, dump.state === "queued" ? order[index - 1]?.tier : undefined, ready) ?? []);
}

