/**
 * What the imported dumps cover, as days that a person can count.
 *
 * Every dump ends at 22:00 UTC, so a day runs from 22:00 to 22:00 and has the date on which it ends.
 */
import type { GenerationBounds, SpanshCoverage } from "./feeds";

export const minute = 60_000;
const hour = 60 * minute;
export const day = 24 * hour;
/** Matches `spansh_chain::TOLERANCE`: windows this close still join. */
export const tolerance = 15 * minute;
/** The newest report in a dump can be a little older than its cutoff, and the next dump begins there. */
const shortfall = hour;
export const dayCount = 30;
export const windowDays: Record<string, number> = { day: 1, week: 7, month: 30 };

export type Span = [start: number, end: number];

export const parse = (value?: string | null) => {
	if (!value) return undefined;
	const at = Date.parse(value);
	return Number.isFinite(at) ? at : undefined;
};

/** The time that one complete dump covers. A full dump has no beginning. */
export function windowOf(generation: GenerationBounds): { start?: number; end: number } | undefined {
	const nominal = parse(generation.nominal_cutoff);
	if (nominal === undefined) return;
	const end = parse(generation.effective_cutoff) ?? nominal;
	if (generation.kind === "full") return { end };
	const days = windowDays[generation.kind];
	return days ? { start: parse(generation.window_start) ?? (generation.kind === "month" ? nominal : end) - days * day, end } : undefined;
}

/** What is covered in all. */
export interface Coverage {
	/** Undefined if a full dump covers everything from the beginning. */
	start?: number;
	end: number;
	/** What is missing between the start and the end, in order. */
	gaps: Span[];
	/** Where the newest complete full dump ends. */
	full?: number;
}

/** The newest of each kind joins the recent list, which may omit an old full dump or bootstrap. */
export const generationsOf = (spansh?: SpanshCoverage) => [...new Map([...spansh?.generations ?? [], ...spansh?.latest_generations ?? []]
	.map(generation => [`${generation.kind}:${generation.artifact}`, generation])).values()];

/** A complete full dump is coverage of everything before its end, also if there is a gap after it. */
export function coverageOf(spansh?: SpanshCoverage): Coverage | undefined {
	const chain = spansh?.chain;
	const end = parse(chain?.covered_until);
	if (!chain || end === undefined) return;
	const complete = generationsOf(spansh).filter(generation => generation.complete);
	const anchored = chain.baseline_status === "anchored";
	const ends = complete.filter(({ kind }) => kind === "full")
		// Without a measured end, nobody knows how far it reaches.
		.map(generation => parse(generation.effective_cutoff) === undefined ? undefined : windowOf(generation)?.end);
	if (chain.anchor) {
		const [cutoff, observed] = [parse(chain.anchor.cutoff), parse(chain.anchor.observed_data_cutoff)];
		ends.push(cutoff !== undefined && observed !== undefined ? Math.min(cutoff, observed) : cutoff ?? observed);
	}
	const known = ends.filter(end => end !== undefined);
	const since = parse(chain.continuous_since);
	const filled = known.length ? Math.max(...known) : -Infinity;
	const full = known.length ? filled : anchored ? since ?? end : undefined;
	const gaps = chain.gaps.flatMap(({ from, until }): Span[] => {
		const [start, stop] = [parse(from), parse(until)];
		// Earlier workers still report gaps from before the full dump, and it filled those.
		if (start === undefined || stop === undefined || stop <= filled + tolerance) return [];
		return [[Math.max(start, filled), stop]];
	}).sort((a, b) => a[0] - b[0]);
	const starts = [since, gaps[0]?.[0], ...complete.map(generation => windowOf(generation)?.start)].filter(start => start !== undefined);
	// Without any beginning, the end alone does not say what is covered.
	if (full === undefined && !starts.length) return;
	return { start: full === undefined ? Math.min(...starts, end) : undefined, end, gaps, full };
}

/** The last 22:00 UTC that is not after `now`. */
export function lastCutoff(now: number) {
	const date = new Date(now);
	const today = Date.UTC(date.getUTCFullYear(), date.getUTCMonth(), date.getUTCDate(), 22);
	return today <= now ? today : today - day;
}

/** The covered time, broken where something is missing. Without a start, a piece reaches back to the beginning. */
export function piecesOf({ start, end, gaps }: Coverage) {
	const pieces: { start?: number; end: number }[] = [];
	let from = start;
	for (const [gone, back] of gaps) {
		if (from === undefined || gone > from) pieces.push({ start: from, end: gone });
		from = back;
	}
	if (from === undefined || end > from) pieces.push({ start: from, end });
	return pieces;
}

/** A day that something is missing from. */
export interface Lost {
	/** 22:00 UTC of the date that names it. */
	end: number;
	/** Nothing or nearly nothing of it is there. Otherwise only a part is missing. */
	whole: boolean;
	spans: Span[];
}

/** The days that these gaps take something from, in order. Every gap takes something from at least one day. */
export function lostDays(gaps: readonly Span[]): Lost[] {
	const days = new Map<number, Span[]>();
	for (const [from, until] of gaps) {
		const pieces: Span[] = [];
		for (let start = lastCutoff(from); start < until; start += day) pieces.push([Math.max(from, start), Math.min(until, start + day)]);
		// A dump can end a minute early, so what a longer gap takes from the days beside it does not count.
		const long = pieces.filter(([start, end]) => end - start > tolerance);
		for (const piece of long.length ? long : pieces) {
			const end = lastCutoff(piece[0]) + day;
			days.set(end, [...days.get(end) ?? [], piece]);
		}
	}
	return [...days].sort(([a], [b]) => a - b).map(([end, spans]) => ({ end, spans, whole: spans.reduce((sum, [from, until]) => sum + until - from, 0) >= day - shortfall }));
}

/** The days of a dump from which something is missing. */
export function lostIn({ start, end, gaps }: Coverage, [from, until]: Span) {
	const sides: Span[] = [
		...start !== undefined && start > from + tolerance ? [[from, Math.min(start, until)] as Span] : [],
		...end < until - shortfall ? [[Math.max(end, from), until] as Span] : [],
	];
	return lostDays([...sides, ...gaps]).filter(({ end }) => end > from + tolerance && end <= until + tolerance);
}

/** The coverage as it should be by now: the last 30 days have an end, and what is missing at either side is a gap like the others. */
export interface CoverageNow extends Coverage {
	/** The time of the 30 days. */
	days: Span;
}

/**
 * The headline, the boxes, the sentences and the chart are all made from this, so they agree.
 *
 * A dump comes out some hours after its day has ended, so the day that ended last counts only once it is
 * covered. It is missing when the next one has ended too.
 */
export function coverageAt(spansh: SpanshCoverage | undefined, now: number): CoverageNow | undefined {
	const coverage = coverageOf(spansh);
	if (!coverage) return;
	const latest = lastCutoff(now);
	const { start, end, gaps, full } = coverage;
	const last = end >= latest - shortfall || gaps.some(([, until]) => until > latest - day + tolerance) ? latest : latest - day;
	const first = last - dayCount * day;
	const begins = start !== undefined && start > first + tolerance;
	// The end can be a little before the cutoff at which the missing time begins.
	const from = Math.max(end, lastCutoff(end + shortfall));
	const stops = from < last;
	return {
		start: begins ? first : start, end: stops ? last : end, full, days: [first, last],
		gaps: [...begins ? [[first, start] as Span] : [], ...gaps, ...stops ? [[from, last] as Span] : []],
	};
}

export interface Day {
	/** 22:00 UTC of the date that names it. */
	end: number;
	state: "covered" | "partial" | "missing";
	missing: Span[];
	/** The kinds of complete dumps that have all of it, the longest first. */
	by: ("full" | "month" | "week" | "day")[];
	/** Someone recorded the gap as accepted. It is missing all the same. */
	accepted: boolean;
}

/** The last 30 days that have a dump, the oldest first. */
export function lastDays(spansh: SpanshCoverage, now: number): Day[] {
	const coverage = coverageAt(spansh, now);
	if (!coverage) return [];
	const last = coverage.days[1], lost = new Map(lostDays(coverage.gaps).map(one => [one.end, one]));
	const complete = generationsOf(spansh).filter(generation => generation.complete);
	return Array.from({ length: dayCount }, (_, index) => {
		const end = last - (dayCount - 1 - index) * day, start = end - day;
		const { spans: missing = [], whole } = lost.get(end) ?? {};
		const holds = (kind: string) => complete.some(generation => {
			const window = generation.kind === kind && windowOf(generation);
			return window && window.start! <= start + tolerance && window.end >= end - shortfall;
		});
		return {
			end, missing,
			state: !missing.length ? "covered" : whole ? "missing" : "partial",
			by: (["full", "month", "week", "day"] as const).filter(kind => kind === "full" ? coverage.full !== undefined && coverage.full >= end - shortfall : holds(kind)),
			accepted: missing.length > 0 && missing.every(([from, until]) => (spansh.accepted_gaps ?? []).some(gap =>
				(parse(gap.start) ?? Infinity) <= from + tolerance && (parse(gap.end) ?? -Infinity) >= until - tolerance)),
		};
	});
}

const short = new Intl.DateTimeFormat("en", { month: "short", day: "numeric", timeZone: "UTC" });
/** "Dec 13" for the day that ends at this time. */
export const dayName = (end: number) => short.format(end);
/** "Dec 13, 22:00 UTC". */
export const timeName = (at: number) => `${dayName(at)}, ${new Date(at).toISOString().slice(11, 16)} UTC`;

/** The first and the last day of a window: "Nov 26 to Dec 25", or "Dec 25" for one day. */
export function windowName(start: number, end: number) {
	const first = start + day;
	return end - first < day / 2 ? dayName(end) : `${dayName(first)} to ${dayName(end)}`;
}

const list = (parts: string[]) => parts.length < 2 ? parts.join() : `${parts.slice(0, -1).join(", ")} and ${parts.at(-1)}`;

/** "Dec 13 and 14", "Dec 3, 9 and 14 to 17" or "Nov 29 to Dec 2". The days are in order. */
export function dayNames(ends: readonly number[]) {
	const runs: Span[] = [];
	for (const end of ends) {
		const last = runs.at(-1);
		if (last && end - last[1] <= day * 1.5) last[1] = end;
		else runs.push([end, end]);
	}
	let month = "";
	const name = (end: number) => {
		const [current, date] = dayName(end).split(" ");
		const text = current === month ? date : `${current} ${date}`;
		month = current;
		return text;
	};
	return list(runs.flatMap(([first, last]) => last - first < day / 2 ? [name(first)]
		: last - first < day * 1.5 ? [name(first), name(last)] : [`${name(first)} to ${name(last)}`]));
}

type Named = Pick<Lost, "end" | "whole">;
const count = (days: number) => `${days} ${days === 1 ? "day is" : "days are"}`;

/** "Mar 15 and 16", "part of Mar 10", or "Mar 15 and 16, and part of Mar 17". Every text about missing time takes its dates from here. */
export function lostNames(days: readonly Named[]) {
	const names = (whole: boolean) => dayNames(days.filter(day => day.whole === whole).map(({ end }) => end));
	const [all, some] = [names(true), names(false)];
	return [...all ? [all] : [], ...some ? [`part of ${some}`] : []].join(", and ");
}
const capital = (text: string) => text.charAt(0).toUpperCase() + text.slice(1);

/** "2 days are missing: Mar 15 and 16", or "Part of 1 day is missing: Mar 10". */
export function lostCount(days: readonly Named[]) {
	const whole = days.filter(({ whole }) => whole).length;
	return whole ? `${count(whole)} missing: ${lostNames(days)}` : `Part of ${days.length === 1 ? "1 day" : `${days.length} days`} is missing: ${dayNames(days.map(({ end }) => end))}`;
}

/** "Mar 15 and 16 are missing", or "Part of Mar 10 is missing". */
export const lostSentence = (days: readonly Named[]) => `${capital(lostNames(days))} ${days.length === 1 || !days.some(({ whole }) => whole) ? "is" : "are"} missing`;

/** The one line that says how the last 30 days are. `older` is what is missing before them. */
export function headline(days: readonly Day[], older: readonly Named[] = []) {
	if (!days.length) return "Coverage is unknown";
	const missing = days.filter(({ state }) => state !== "covered").map(({ end, state }) => ({ end, whole: state === "missing" }));
	if (!missing.length) return older.length ? "The last 30 days are covered, but older days are missing" : "The last 30 days are fully covered";
	return days.every(({ state }) => state === "missing") ? "None of the last 30 days are covered" : lostCount(missing);
}

export interface Earlier {
	state: "covered" | "missing" | "open";
	text: string;
	/** The days before the 30 that something is missing from, between the first import and them. */
	lost: Lost[];
}

/** One sentence for everything before the 30 days. */
export function earlier(coverage: Coverage, first: number): Earlier {
	const date = dayName(first + day), { full, start, gaps } = coverage;
	const lostUntil = (end: number) => lostDays(gaps.filter(([from]) => from < end)).filter(day => day.end <= first);
	const lost = lostUntil(first);
	if (full !== undefined) {
		const missing = lostCount(lost);
		if (lost.length) return { state: "missing", lost, text: `Before ${date}, ${missing.charAt(0).toLowerCase()}${missing.slice(1)}. The full import covers everything up to ${dayName(full)}.` };
		return { state: "covered", lost, text: `Everything before ${date} is covered by the full import${full >= first - shortfall ? "" : " and the ones after it"}.` };
	}
	const none = "No full import is complete.";
	if (start === undefined || start >= first - tolerance) return { state: "open", lost: [], text: `Nothing before ${start === undefined ? date : dayName(start + day)} is covered. ${none}` };
	const last = gaps.findLast(([from]) => from < first - tolerance);
	// Coverage that ended before the 30 days is not covered up to them.
	const end = last && last[1] >= first - tolerance ? last[0] : first;
	const between = lostUntil(end);
	return { state: "open", lost, text: [`${windowName(start, end)} ${end - start > day * 1.5 ? "are" : "is"} covered${between.length ? `, except ${lostNames(between)}` : ""}.`,
		...end < first ? [`${lostSentence(lostDays([[end, first]]))}.`] : [], `Nothing before ${dayName(start + day)} is covered.`, none].join(" ") };
}
