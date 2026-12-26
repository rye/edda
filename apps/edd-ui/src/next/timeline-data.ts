import { number, type CoverageFeed, type GenerationBounds, type ImportFeed, type ImportProgress,
	type SpanshChain, type SpanshCoverage } from "./feeds";

export const minute = 60_000;
const hour = 60 * minute;
export const day = 24 * hour;
/** Matches `spansh_chain::TOLERANCE`: windows this close still join. */
const tolerance = 15 * minute;
const windowDays: Record<string, number> = { day: 1, week: 7, month: 30 };

export type LaneId = "full" | "month" | "week" | "day" | "eddn-live" | "eddn-archive";
export type LayerId = LaneId | "covered" | "gaps" | "now" | "next";
// Fixed categorical slots by source family (validated order in app.css).
export const lanes: { id: LaneId; label: string; tone: string; spansh: boolean }[] = [
	{ id: "full", label: "Full dump", tone: "hue-0", spansh: true },
	{ id: "month", label: "1-month", tone: "hue-1", spansh: true },
	{ id: "week", label: "7-day", tone: "hue-2", spansh: true },
	{ id: "day", label: "1-day", tone: "hue-3", spansh: true },
	{ id: "eddn-live", label: "EDDN live", tone: "hue-6", spansh: false },
	{ id: "eddn-archive", label: "EDDN archives", tone: "hue-4", spansh: false },
];
export const layers: { id: LayerId; label: string }[] = [
	...lanes.map(({ id, label }) => ({ id, label })),
	{ id: "covered", label: "Covered band" },
	{ id: "gaps", label: "Gaps" },
	{ id: "now", label: "Now" },
	{ id: "next", label: "Next expected" },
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
	/** Without a start, a full dump covers everything before the end but the gaps between the pieces. */
	covered?: { start?: number; end: number; pieces: [number, number][] };
	next?: number;
	/** Earliest and latest instants the data mentions, before padding. */
	extent?: [number, number];
	/** Where the Spansh chain came from: the live maintenance row or a store snapshot. */
	chainSource?: "maintenance" | "snapshot";
	truncated: boolean;
}

export const iso = (at: number) => `${new Date(at).toISOString().slice(0, -5)}Z`;
export const parse = (value?: string | null) => {
	if (!value) return undefined;
	const at = Date.parse(value);
	return Number.isFinite(at) ? at : undefined;
};

export function statusLabel(status: SegmentStatus) {
	return {
		complete: "Complete", incomplete: "Incomplete", active: "Active", superseded: "Superseded",
		stopped: "Stopped", observed: "Observed", captured: "Captured", unknown: "Unknown",
	}[status];
}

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
	const nominal = parse(generation.nominal_cutoff);
	if (!lane || nominal === undefined) return;
	const end = parse(generation.effective_cutoff) ?? nominal;
	const days = windowDays[generation.kind];
	const start = lane === "full" ? undefined
		: parse(generation.window_start) ?? (generation.kind === "month" ? nominal : end) - days * day;
	const status: SegmentStatus = generation.complete ? "complete" : progress?.classification ?? "incomplete";
	const percent = progressPercent(progress);
	const details: [string, string][] = [
		["Artifact", generation.artifact],
		["Status", statusLabel(status)],
		["Nominal cutoff", iso(nominal)],
		["Observed data cutoff", generation.observed_data_cutoff ?? "—"],
		["Window", start === undefined ? `Through ${iso(end)}` : `${iso(start)} → ${iso(end)}`],
	];
	if (progress) {
		details.push(["Ordinal", number(progress.latest.ordinal)]);
		if (percent !== undefined) details.push(["Source progress", `${percent.toFixed(2)}%`]);
		details.push(["Last sample", progress.latest.observed_at]);
	}
	const name = lanes.find(entry => entry.id === lane)!.label;
	return {
		id: `${lane}:${generation.artifact}`, lane, start, end, status, details,
		label: `${name} ${statusLabel(status).toLowerCase()}${percent !== undefined && !generation.complete ? ` at ${percent.toFixed(2)}%` : ""}`,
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
		id: "eddn-archive", lane: "eddn-archive", start, end, status: "observed", label: "EDDN archive catch-up",
		details: [...archive.observations === undefined ? [] : [["Observations", number(archive.observations)] as [string, string]],
			["First observation", archive.first_seen!], ["Last observation", archive.last_seen!]],
	}] : [];
}

export function chainOf(imports?: ImportFeed, coverage?: CoverageFeed): [SpanshCoverage | undefined, Timeline["chainSource"]] {
	const live = imports?.maintenance?.chain_state;
	if (live?.chain) return [live, "maintenance"];
	const snapshot = coverage?.snapshots?.store?.data.spansh_coverage ?? coverage?.snapshots?.import?.data.spansh_coverage;
	return snapshot ? [snapshot, "snapshot"] : [undefined, undefined];
}

/** Where the newest complete full dump ends, which has everything before that. */
function anchorEnd(chain?: SpanshChain) {
	const ends = [parse(chain?.anchor?.cutoff), parse(chain?.anchor?.observed_data_cutoff)].filter(end => end !== undefined);
	return ends.length ? Math.min(...ends) : undefined;
}

/** Everything but the live EDDN lane and the current time, which change between polls. */
export function buildTimeline(imports?: ImportFeed, coverage?: CoverageFeed): Timeline {
	const [spansh, chainSource] = chainOf(imports, coverage);
	// Import progress for the chain's own scope; another scope may import the same artifact.
	const scope = spansh?.scope_hash;
	const progress = new Map((imports?.imports ?? []).filter(item => !scope || item.scope_hash === scope)
		.map(item => [item.source, item]));
	// The newest of each kind joins the recent list, which may omit an old full dump or bootstrap.
	const generations = [...new Map([...spansh?.generations ?? [], ...spansh?.latest_generations ?? []]
		.map(generation => [`${generation.kind}:${generation.artifact}`, generation])).values()]
		.sort((a, b) => (parse(a.nominal_cutoff) ?? 0) - (parse(b.nominal_cutoff) ?? 0));
	const segments = generations.flatMap(generation => generationSegment(generation, progress.get(generation.artifact)) ?? []);
	segments.push(...archiveSegment(coverage));
	const accepted = (spansh?.accepted_gaps ?? []).flatMap(gap => {
		const [start, end] = [parse(gap.start), parse(gap.end)];
		return start === undefined || end === undefined ? [] : [{ start, end }];
	});
	const [since, until] = [parse(spansh?.chain?.continuous_since), parse(spansh?.chain?.covered_until)];
	// `baseline_status` does not tell: a gap after the full dump changes it.
	const anchor = anchorEnd(spansh?.chain);
	const gaps: Gap[] = [];
	const covers = (outer: { start: number; end: number }, start: number, end: number) =>
		outer.start <= start + tolerance && outer.end >= end - tolerance;
	for (const gap of spansh?.chain?.gaps ?? []) {
		const [from, end] = [parse(gap.from), parse(gap.until)];
		// Earlier workers still list the gaps that the full dump filled.
		if (from === undefined || end === undefined || (anchor !== undefined && end <= anchor)) continue;
		const start = Math.max(from, anchor ?? from);
		const isAccepted = accepted.some(outer => covers(outer, start, end));
		gaps.push({
			id: `gap:${start}`, start, end, accepted: isAccepted,
			label: isAccepted ? "Accepted gap" : "Unaccepted gap",
			details: [["Gap", `${iso(start)} → ${iso(end)}`], ["Length", duration(end - start)],
				["Status", isAccepted ? "Accepted by operator" : "Not accepted; the chain restarts after it"]],
		});
	}
	const start = anchor === undefined ? since : undefined;
	const covered = until !== undefined && (anchor !== undefined || start !== undefined)
		? { start, end: until, pieces: between(start ?? -Infinity, until, gaps) } : undefined;
	// Accepted gaps before the chain began (a bootstrap) are not chain gaps. With a full dump,
	// the chain has every gap that is left before its end.
	for (const outer of accepted) {
		if ((anchor !== undefined && until !== undefined && outer.end <= until) || gaps.some(gap => covers(outer, gap.start, gap.end))) continue;
		gaps.push({
			id: `accepted:${outer.start}`, start: outer.start, end: outer.end, accepted: true, label: "Accepted gap",
			details: [["Gap", `${outer.start <= 0 ? "Start of history" : iso(outer.start)} → ${iso(outer.end)}`],
				["Status", "Accepted by operator"]],
		});
	}
	const next = until === undefined ? undefined : nextCutoff(until);
	const extent = extentOf([...segments, ...gaps, ...(covered ? [covered] : []), ...(next === undefined ? [] : [{ end: next }])]);
	return {
		segments, gaps, eddnDays: eddnObservations(coverage), covered, next, extent, chainSource,
		truncated: Boolean(spansh?.generations_truncated),
	};
}

/** The parts of a span that no gap takes. */
function between(start: number, end: number, gaps: Gap[]): [number, number][] {
	const pieces: [number, number][] = [];
	let from = start;
	for (const gap of [...gaps].sort((a, b) => a.start - b.start)) {
		if (gap.end <= from || gap.start >= end) continue;
		if (gap.start > from) pieces.push([from, gap.start]);
		from = gap.end;
	}
	if (from < end) pieces.push([from, end]);
	return pieces;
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

/** Approximate width of the chart's 11px system-ui text, for collision checks. */
export const textWidth = (text: string) => text.length * 6.8;

export interface Label {
	id: string;
	text: string;
	x: number;
	priority: number;
	/** How far the label may move sideways to clear others. */
	slide?: number;
}

/**
 * Places one row of centered labels without overlap: lower `priority` first, then
 * left to right. Each label is shifted to fit within [min, max]. One that would
 * overlap a placed label takes the nearest free spot within its `slide`, or is
 * dropped; its item stays focusable and in the data table.
 */
export function placeLabels(labels: Label[], min: number, max: number, space = 6) {
	const placed: [number, number][] = [];
	const positions = new Map<string, number>();
	for (const label of [...labels].sort((a, b) => a.priority - b.priority || a.x - b.x)) {
		const half = textWidth(label.text) / 2;
		if (2 * half > max - min) continue;
		const wanted = Math.min(max - half, Math.max(min + half, label.x));
		const x = [wanted, ...placed.flatMap(([left, right]) => [left - space - half, right + space + half])]
			.filter(x => x === wanted || (Math.abs(x - label.x) <= (label.slide ?? 0) && x - half >= min && x + half <= max))
			.sort((a, b) => Math.abs(a - wanted) - Math.abs(b - wanted))
			.find(x => !placed.some(([left, right]) => x - half < right + space && x + half > left - space));
		if (x === undefined) continue;
		placed.push([x - half, x + half]);
		positions.set(label.id, x);
	}
	return positions;
}

const tickSteps = [hour, 3 * hour, 6 * hour, 12 * hour, day, 2 * day, 7 * day, 14 * day, 30 * day, 91 * day, 365 * day];

/** UTC-aligned ticks, about one per `spacing` pixels. */
export function timeTicks([start, end]: [number, number], width: number, spacing = 90) {
	const wanted = Math.max(2, Math.floor(width / spacing));
	const step = tickSteps.find(step => (end - start) / step <= wanted) ?? tickSteps.at(-1)!;
	const ticks: number[] = [];
	for (let at = Math.ceil(start / step) * step; at <= end; at += step) ticks.push(at);
	const label = (at: number) => {
		const text = iso(at);
		return step < day ? `${text.slice(5, 10)} ${text.slice(11, 16)}` : step < 365 * day ? text.slice(0, 10) : text.slice(0, 7);
	};
	return ticks.map(at => ({ at, label: label(at) }));
}
