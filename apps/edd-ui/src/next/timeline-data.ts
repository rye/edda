import { coverageAt, coverageOf, day, generationsOf, minute, parse, piecesOf, timeName, tolerance, windowOf, type Span } from "./coverage-days";
import { number, type CoverageFeed, type GenerationBounds, type ImportFeed, type ImportProgress,
	type SpanshCoverage } from "./feeds";

const hour = 60 * minute;
/** How much of something without a beginning shows at least, when everything is shown. */
const room = 9 * day;

export type LaneId = "full" | "month" | "week" | "day" | "eddn-live" | "eddn-archive";
/** Rows in order. `color` is the place in the palette, which never changes when another row is hidden. */
export const lanes: { id: LaneId; label: string; short: string; one: string; color: number; spansh: boolean }[] = [
	{ id: "full", label: "Full import", short: "Full", one: "Full import", color: 1, spansh: true },
	{ id: "month", label: "30-day imports", short: "30 days", one: "30-day import", color: 2, spansh: true },
	{ id: "week", label: "7-day imports", short: "7 days", one: "7-day import", color: 3, spansh: true },
	{ id: "day", label: "1-day imports", short: "1 day", one: "1-day import", color: 4, spansh: true },
	{ id: "eddn-live", label: "Live messages", short: "Live", one: "Live messages", color: 7, spansh: false },
	{ id: "eddn-archive", label: "EDDN archives", short: "Archives", one: "EDDN archives", color: 5, spansh: false },
];

export type SegmentStatus = "complete" | "incomplete" | "active" | "superseded" | "stopped" | "observed"
	| "captured" | "unknown";
export interface Segment {
	id: string;
	lane: LaneId;
	/** Milliseconds since the epoch; undefined when the span has no lower bound (a full dump). */
	start?: number;
	end: number;
	/** Drawn thin, so time without a record stays quiet. */
	faint?: boolean;
	/** The parts to draw when gaps split the span. */
	pieces?: [number, number][];
	status: SegmentStatus;
	label: string;
	details: [string, string][];
}
export interface Gap { id: string; start: number; end: number; accepted: boolean; label: string; details: [string, string][] }
export interface EddnDays {
	days: { at: number; count: bigint }[];
	firstSeen?: string | null;
	/** When the days were counted, which bounds the last one. */
	snapshotAt?: number;
}
export interface Timeline {
	segments: Segment[];
	gaps: Gap[];
	/** UTC days with live EDDN observations, oldest first. `eddnLane` draws those before the live capture record. */
	eddnDays: EddnDays;
	/** Without a start, a full dump covers everything from the beginning. Gaps split it into its pieces. */
	covered?: { start?: number; end: number; pieces: { start?: number; end: number }[] };
	next?: number;
	/** Earliest and latest instants the data mentions, before padding. */
	extent?: [number, number];
	/** Where the Spansh chain came from: the live maintenance row or a store snapshot. */
	chainSource?: "maintenance" | "snapshot";
	truncated: boolean;
}

export const iso = (at: number) => `${new Date(at).toISOString().slice(0, -5)}Z`;

export const statusLabel = (status: SegmentStatus) => ({
	complete: "Imported", incomplete: "Not finished", active: "Importing now", superseded: "Replaced by a newer one",
	stopped: "Stopped before its end", observed: "Messages seen", captured: "Captured", unknown: "Unknown",
})[status];

/** "Dec 12, 22:00 UTC to Dec 13, 22:00 UTC". */
export const reach = (start: number | undefined, end: number) => `${start === undefined ? "From the beginning" : timeName(start)} to ${timeName(end)}`;

export function duration(milliseconds: number) {
	if (milliseconds >= 2 * day) return `${number(milliseconds / day, 1)} days`;
	if (milliseconds >= 2 * hour) return `${number(milliseconds / hour, 1)} hours`;
	if (milliseconds >= 2 * minute) return `${number(milliseconds / minute, 0)} minutes`;
	const seconds = Math.round(Math.max(0, milliseconds) / 1000);
	return `${seconds} ${seconds === 1 ? "second" : "seconds"}`;
}

/** The first 22:00 UTC Spansh cutoff after `coveredUntil` plus the join tolerance. */
export function nextCutoff(coveredUntil: number) {
	const after = coveredUntil + tolerance;
	const date = new Date(after);
	let next = Date.UTC(date.getUTCFullYear(), date.getUTCMonth(), date.getUTCDate(), 22);
	if (next <= after) next += day;
	return next;
}

function progressPercent(progress?: ImportProgress) {
	const position = progress?.latest.source_position, total = progress?.latest.source_total;
	if (position == null || total == null) return undefined;
	const [p, t] = [BigInt(position), BigInt(total)];
	return t > 0n && p >= 0n && p <= t ? Number(p * 10000n / t) / 100 : undefined;
}

function generationSegment(generation: GenerationBounds, progress?: ImportProgress): Segment | undefined {
	const lane = lanes.find(lane => lane.spansh && lane.id === generation.kind)?.id;
	const nominal = parse(generation.nominal_cutoff), window = windowOf(generation);
	if (!lane || nominal === undefined || !window) return;
	const { start, end } = window;
	const status: SegmentStatus = generation.complete ? "complete" : progress?.classification ?? "incomplete";
	const percent = progressPercent(progress);
	const imported = parse(generation.imported_at);
	return {
		id: `${lane}:${generation.artifact}`, lane, start, end, status, label: lanes.find(entry => entry.id === lane)!.one,
		details: [
			["Covers", reach(start, end)],
			["State", `${statusLabel(status)}${percent !== undefined && !generation.complete ? `, ${percent.toFixed(1)}% done` : ""}`],
			...imported === undefined ? [] : [["Imported", timeName(imported)] as [string, string]],
			["File", generation.artifact],
		],
	};
}

function eddnObservations(coverage?: CoverageFeed): EddnDays {
	const store = coverage?.snapshots?.store;
	const evidence = store?.data.evidence;
	return {
		days: (evidence?.eddn_days ?? [])
			.map(([date, count]) => ({ at: parse(`${date}T00:00:00Z`), count: BigInt(count) }))
			.filter((entry): entry is { at: number; count: bigint } => entry.at !== undefined)
			.sort((a, b) => a.at - b.at),
		firstSeen: evidence?.sources?.find(source => source.label === "EDDN live")?.first_seen,
		snapshotAt: parse(evidence?.days_until ?? store?.observed_at),
	};
}

function archiveSegment(coverage?: CoverageFeed): Segment[] {
	const archive = coverage?.snapshots?.store?.data.evidence?.sources?.find(source => source.label === "EDDN archives");
	const [start, end] = [parse(archive?.first_seen), parse(archive?.last_seen)];
	return archive && start !== undefined && end !== undefined ? [{
		id: "eddn-archive", lane: "eddn-archive", start, end, status: "observed", label: "EDDN archives",
		details: [...archive.observations === undefined ? [] : [["Observations", number(archive.observations)] as [string, string]],
			["First", timeName(start)], ["Last", timeName(end)]],
	}] : [];
}

export function chainOf(imports?: ImportFeed, coverage?: CoverageFeed): [SpanshCoverage | undefined, Timeline["chainSource"]] {
	const live = imports?.maintenance?.chain_state;
	if (live?.chain) return [live, "maintenance"];
	const snapshot = coverage?.snapshots?.store?.data.spansh_coverage ?? coverage?.snapshots?.import?.data.spansh_coverage;
	return snapshot ? [snapshot, "snapshot"] : [undefined, undefined];
}

/**
 * Everything but the live EDDN lane and the current time, which change between polls. With `cutoff`, the last
 * 22:00 UTC, whatever should be covered by then and is not is a gap, as in the boxes.
 */
export function buildTimeline(imports?: ImportFeed, coverage?: CoverageFeed, cutoff?: number): Timeline {
	const [spansh, chainSource] = chainOf(imports, coverage);
	// Import progress for the chain's own scope; another scope may import the same artifact.
	const scope = spansh?.scope_hash;
	const progress = new Map((imports?.imports ?? []).filter(item => !scope || item.scope_hash === scope)
		.map(item => [item.source, item]));
	const generations = generationsOf(spansh).sort((a, b) => (parse(a.nominal_cutoff) ?? 0) - (parse(b.nominal_cutoff) ?? 0));
	const segments = generations.flatMap(generation => generationSegment(generation, progress.get(generation.artifact)) ?? []);
	segments.push(...archiveSegment(coverage));
	const accepted = (spansh?.accepted_gaps ?? []).flatMap(gap => {
		const [start, end] = [parse(gap.start), parse(gap.end)];
		return start === undefined || end === undefined ? [] : [{ start, end }];
	});
	const current = cutoff === undefined ? undefined : coverageAt(spansh, cutoff);
	const chain = current ?? coverageOf(spansh);
	const gaps: Gap[] = [];
	const covers = (outer: { start: number; end: number }, start: number, end: number) =>
		outer.start <= start + tolerance && outer.end >= end - tolerance;
	const reported = (spansh?.chain?.gaps ?? []).flatMap(({ from, until }): Span[] => {
		const [start, end] = [parse(from), parse(until)];
		return start === undefined || end === undefined ? [] : [[start, end]];
	});
	// A chain without bounds can still have gaps, and someone should know.
	for (const [start, end] of chain?.gaps ?? reported) {
		const outer = accepted.find(outer => covers(outer, start, end));
		const isAccepted = outer !== undefined;
		// The accepted gap below reaches further back than the 30 days.
		if (outer && start === current?.days[0] && outer.start < start) continue;
		gaps.push({
			id: `gap:${start}`, start, end, accepted: isAccepted,
			label: isAccepted ? "Missing, accepted" : "Missing",
			details: [["Missing", `${timeName(start)} to ${timeName(end)}`], ["Length", duration(end - start)],
				...isAccepted ? [["Note", "Recorded as accepted"] as [string, string]] : []],
		});
	}
	// Accepted gaps before the first import are not chain gaps. A full dump that arrived later filled them.
	for (const outer of accepted) {
		if (chain?.full !== undefined && outer.end <= chain.full + tolerance || gaps.some(gap => covers(outer, gap.start, gap.end))) continue;
		gaps.push({
			id: `accepted:${outer.start}`, start: outer.start, end: outer.end, accepted: true, label: "Missing, accepted",
			details: [["Missing", outer.start <= 0 ? `Everything before ${timeName(outer.end)}` : `${timeName(outer.start)} to ${timeName(outer.end)}`],
				["Note", "Recorded as accepted"]],
		});
	}
	const until = parse(spansh?.chain?.covered_until);
	const pieces = chain && piecesOf(chain);
	const covered = pieces?.length ? { start: pieces[0].start, end: pieces.at(-1)!.end, pieces } : undefined;
	// While days are missing at the end, the next one is not the news.
	const next = until === undefined || current && covered && covered.end < current.days[1] - day / 2 ? undefined : nextCutoff(until);
	const extent = extentOf([...segments, ...segments.flatMap(({ start, end }) => start === undefined ? [{ end: end - room }] : []), ...gaps, ...(covered ? [covered] : []), ...(next === undefined ? [] : [{ end: next }]), ...(current ? [{ end: current.days[0] }] : [])]);
	return {
		segments, gaps, eddnDays: eddnObservations(coverage), covered, next, extent, chainSource,
		truncated: Boolean(spansh?.generations_truncated),
	};
}

export function extentOf(spans: { start?: number; end: number }[]): [number, number] | undefined {
	// Instants before 1990 are sentinels such as the Unix epoch for a bootstrap gap.
	const instants = spans.flatMap(span => span.start === undefined ? [span.end] : [span.start, span.end])
		.filter(at => at >= Date.UTC(1990, 0, 1));
	return instants.length ? [Math.min(...instants), Math.max(...instants)] : undefined;
}

export const zooms = [
	{ id: "all", label: "All", days: Infinity },
	{ id: "90d", label: "90 days", days: 90 },
	{ id: "30d", label: "30 days", days: 30 },
	{ id: "7d", label: "7 days", days: 7 },
] as const;
export type ZoomId = typeof zooms[number]["id"];

/**
 * The visible range. An N-day zoom starts N days before `now`. Every range ends
 * at the later of `now` and `next`, plus padding.
 */
export function viewRange(extent: [number, number] | undefined, zoom: ZoomId, now: number, next = now): [number, number] {
	const days = zooms.find(entry => entry.id === zoom)?.days ?? Infinity;
	const future = Math.max(now, next);
	if (Number.isFinite(days)) return [now - days * day, future + Math.max(hour, days * day * .03)];
	const [first, last] = extent ? [Math.min(extent[0], now), Math.max(extent[1], future)] : [now - 7 * day, future];
	const pad = Math.max(hour, (last - first) * .03);
	return [first - Math.max(day, pad), last + pad];
}

/** How far `at` is from `now`, as a detail: "Due in 3.2 hours" or "Overdue by 2 days". */
export const due = (at: number, now: number): [string, string] =>
	at >= now ? ["Due", `in ${duration(at - now)}`] : ["Overdue", `by ${duration(now - at)}`];
