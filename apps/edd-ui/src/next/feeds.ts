import { useQuery } from "@tanstack/react-query";
import { useEffect } from "react";

export type Numeric = number | string;
export interface Feed {
	status: string;
	sampled_at_unix?: Numeric;
	/** Browser clock, in milliseconds, when this response arrived. Only the feeds judged by their age have it. */
	received_at_ms?: number;
}
export interface Landmark {
	name: string;
	x: Numeric;
	z: Numeric;
}
/** Systems per age bucket, newest first; the last bucket has unknown ages. */
export type AgeCounts = Numeric[];
export interface DensityGrid {
	width: Numeric;
	height: Numeric;
	cell_ly: Numeric;
	origin_x: Numeric;
	origin_z: Numeric;
	cells: [Numeric, Numeric, Numeric, Numeric, AgeCounts?][];
	cells_gzip?: string;
}
export interface SpanshChain {
	/** The newest complete full dump. With one, everything before `covered_until` is covered except `gaps`. */
	anchor?: { artifact: string; cutoff: string; observed_data_cutoff?: string | null } | null;
	/** `anchored`: no gap after the full dump. It says nothing else about coverage. */
	baseline_status: string;
	/** Start of the dated dumps. A lower bound of coverage only without an anchor. */
	continuous_since?: string | null;
	covered_until?: string | null;
	gaps: { from: string; until: string }[];
}
/** One Spansh generation's bounds, as `spansh_chain::Generation::bounds` reports them. */
export interface GenerationBounds {
	artifact: string;
	kind: string;
	etag?: string;
	complete: boolean;
	nominal_cutoff: string;
	observed_data_cutoff?: string | null;
	window_start?: string | null;
	effective_cutoff?: string | null;
	shortfall_seconds?: Numeric | null;
	/** Absent for imports from before it was recorded, and for a full dump imported elsewhere. */
	imported_at?: string | null;
}
export interface AcceptedGap { start: string; end: string; accepted_by_operator?: boolean }
export interface SpanshCoverage {
	scope_hash?: string;
	chain?: SpanshChain;
	nominal_covered_until?: string | null;
	accepted_gaps?: AcceptedGap[];
	latest_generations?: GenerationBounds[];
	/** Newest generations, oldest first; absent from status written by older releases. */
	generations?: GenerationBounds[];
	generations_truncated?: boolean;
	superseded_bootstraps?: string[];
	/** `previous_end` is null when nothing is imported, and `month_start` when no newer monthly dump exists. */
	broken_chain?: { previous_end?: string | null; month_start?: string | null; recovery_command?: string } | null;
}
export interface EvidenceSource {
	label: string;
	/** Absent for archives once the single observations are no longer kept. */
	observations?: Numeric;
	first_seen?: string | null;
	last_seen?: string | null;
}
export interface CoverageData {
	spansh_coverage?: SpanshCoverage & { chain: SpanshChain };
	/** Observations by source, and EDDN live observations per UTC day until `days_until`, or else until the snapshot. */
	evidence?: { sources?: EvidenceSource[]; eddn_days?: [string, Numeric][]; days_until?: string | null };
	/** 1 and 2 come from imports and old scans; 3 is stored with the explorer's tiles and has their cells and ages. */
	schema: Numeric;
	age_reference?: string;
	age_months?: Numeric[];
	age_edges?: string[];
	systems?: Numeric;
	populated?: Numeric;
	population_unknown?: Numeric;
	people?: Numeric;
	truncated?: boolean;
	detail_grid?: DensityGrid | null;
	galaxy_grid?: DensityGrid | null;
	landmarks?: Landmark[];
}
export interface Snapshot {
	source?: string;
	observed_at: string;
	ordinal?: Numeric;
	complete: boolean;
	resumed_gap_ordinals?: Numeric;
	data: CoverageData;
}
/** The snapshot's data when this app knows its schema. */
export function supportedData(snapshot?: Snapshot) {
	return [1, 2, 3].includes(Number(snapshot?.data?.schema)) ? snapshot?.data : undefined;
}
export interface CoverageFeed extends Feed {
	snapshots?: Partial<Record<"import" | "store", Snapshot>>;
}
export interface Checkpoint {
	ordinal?: Numeric;
	selected?: Numeric;
	outside?: Numeric;
	deferred?: Numeric;
	skipped_future_patches?: Numeric;
	items_per_second?: Numeric | null;
	complete?: boolean | null;
}
export interface LocalCheckpoint extends Checkpoint {
	name: string;
	status: string;
	restarted?: boolean;
	modified_at_unix?: Numeric | null;
}
/** `active` imports are running; the rest are finished or idle. */
export type ImportClassification = "active" | "complete" | "superseded" | "stopped";
export interface ImportProgress {
	root: string;
	scope_hash: string;
	source: string;
	classification?: ImportClassification;
	first_observed_at?: string;
	latest: Checkpoint & {
		observed_at: string;
		source_position?: Numeric | null;
		source_total?: Numeric | null;
		eta_seconds?: Numeric | null;
	};
}
export interface MaintenanceStatus {
	phase: string;
	tier: string | null;
	etag: string | null;
	last_modified: string | null;
	bytes: Numeric | null;
	ordinal: Numeric | null;
	next_poll: string | null;
	last_error: string | null;
	lease_holder: string | null;
	chain_state: SpanshCoverage | null;
}
/** The newest dump of one tier that the worker found. */
export interface SpanshLatest {
	artifact: string;
	published_at: string;
	window_start: string;
	window_end: string;
	bytes: Numeric;
	checked_at: string;
	/** This very dump, not just its dates. */
	imported: boolean;
	imported_at: string | null;
}
export interface SpanshProgress {
	phase: "checking" | "downloading" | "held" | "importing";
	/** With `downloading`. */
	bytes_received?: Numeric | null;
	bytes_total?: Numeric | null;
	ordinal?: Numeric | null;
	source_position?: Numeric | null;
	source_total?: Numeric | null;
	eta_seconds?: Numeric | null;
	observed_at?: string;
}
/** One dump tier that can be requested. apps/edd-ui/README.md has the contract. */
export interface SpanshDump {
	tier: "month" | "week" | "day";
	state: "ready" | "queued" | "running" | "unchanged" | "completed" | "failed" | "expired" | "interrupted";
	can_request: boolean;
	requested_at: string | null;
	started_at?: string | null;
	finished_at?: string | null;
	/** A fixed code, with `failed`. */
	reason?: string | null;
	latest?: SpanshLatest | null;
	progress?: SpanshProgress | null;
}
export interface ImportFeed extends Feed {
	/** Absent if this dashboard cannot request dumps. */
	spansh_dumps?: SpanshDump[];
	/** The worker is alive and has a baseline. It may be busy with another import. */
	spansh_worker_ready?: boolean;
	database_bytes?: Numeric;
	imports?: ImportProgress[];
	maintenance?: MaintenanceStatus;
	local?: { status: string; truncated?: boolean; imports: LocalCheckpoint[] };
}

export type LatencyField = "p50_micros" | "p90_micros" | "p95_micros" | "p99_micros" | "max_micros";
export type SeriesField = LatencyField | "rows_per_second";
export type TimingPoint = Partial<Record<SeriesField, Numeric | null>> & { window_end: Numeric };
export interface Phase {
	source_kind: string;
	phase: string;
	latest: TimingPoint | null;
	trend: TimingPoint[];
}
export interface TimingFeed extends Feed {
	phases?: Phase[];
}

/** An interval without durable capture; `until` is null while it is still open. */
export interface EddnCaptureGap { from: string; until: string | null; cause: string }
/** Counters the EDDN listener last wrote, as the worker published them. */
export interface EddnListener {
	endpoint?: string;
	/** When the current connection began. Every reconnect moves it. */
	started_at?: string | null;
	last_durable_at?: string | null;
	channel_depth_bytes?: Numeric;
	channel_byte_limit?: Numeric;
	channel_high_water_bytes?: Numeric;
	/** Messages dropped from a full receive buffer since the listener process started. */
	channel_dropped_messages?: Numeric;
	max_receive_to_durable_ms?: Numeric;
	last_batch_records?: Numeric;
	capture?: { since?: string | null; gaps?: EddnCaptureGap[]; truncated?: boolean } | null;
}
export interface EddnSpool {
	bytes?: Numeric;
	/** Null when the worker runs without retention. */
	quota_bytes?: Numeric | null;
	/** Allocated file size, which stays at its peak. Not a usage figure. */
	file_bytes?: Numeric;
	oldest_sequence?: Numeric | null;
	oldest_at?: string | null;
}
/** Up to 64 of these, so they never add up to the totals. */
export interface EddnOutcomeKind {
	schema: string | null;
	event: string | null;
	classification: string;
	reason: string | null;
	messages: Numeric;
	held: Numeric;
	last_sequence: Numeric;
	last_at: string | null;
}
/** What became of the worker's messages. `readOutcomes` checks it before use. */
export interface EddnOutcomes {
	version?: Numeric;
	/** First sequence with a recorded outcome. */
	tracked_from?: Numeric | null;
	/** Retained, acknowledged messages without a recorded outcome. */
	untracked?: Numeric;
	/** Messages kept for a later replay. */
	held?: Numeric;
	held_bytes?: Numeric;
	/** Messages by class since `tracked_from`. */
	counts?: Record<string, Numeric>;
	/** The most held first. */
	kinds?: EddnOutcomeKind[];
	/** Optional on older workers. Only fixed diagnostic codes, never raw errors. */
	rejections?: {
		held: Numeric;
		sample: { sequence: string; schema: string | null; event: string | null; recorded_at: string | null; reason: string | null }[];
	} | null;
	spool?: EddnSpool | null;
}
/** One worker's published status. Ages were current when the response was sent. */
export interface EddnWorker {
	host: string;
	root: string;
	scope_hash?: string;
	ack: Numeric;
	captured_through: Numeric;
	/** `captured_through` minus `ack`. */
	pending: Numeric;
	listener?: EddnListener | null;
	started_at: string;
	updated_at: string;
	/** Null when the worker does not publish it. */
	outcomes?: EddnOutcomes | null;
	sample_age_seconds: number;
	/** Null when the listener has not reported a valid time. Negative when its clock is ahead of the database's. */
	last_durable_age_seconds: number | null;
}
export interface EddnStatusFeed extends Feed {
	/** Most recently updated first. */
	workers?: EddnWorker[];
}

export type Severity = "critical" | "warning" | "info";
export interface QueryFinding {
	rule: string;
	/** A statement id, a relation, a component or a pair of them, depending on the rule. */
	subject: string;
	severity: Severity;
	first_seen: string;
	last_seen: string;
	occurrences: Numeric;
	evidence: Record<string, unknown>;
	explanation: string;
	suggestion: string;
	/** Text of the statement the evidence names, if any. */
	statement?: string | null;
}
/** One node of an estimated generic plan. Conditions hold no literal values. */
export interface QueryPlan {
	node: string;
	relation?: string;
	index?: string;
	rows?: Numeric;
	plans?: QueryPlan[];
	[condition: string]: unknown;
}
export interface QueryStatement {
	query_id: string;
	toplevel: boolean;
	calls: Numeric;
	total_ms: Numeric;
	mean_ms: Numeric | null;
	max_ms: Numeric | null;
	/** Of all top-level statement time; null for a statement inside another. */
	share: Numeric | null;
	read_ms: Numeric | null;
	temp_written_bytes: Numeric;
	longest_running_ms: Numeric | null;
	lock_wait_samples: Numeric;
	collector: boolean;
	text: string;
	components: string[];
	ad_hoc: boolean;
	plan: QueryPlan | null;
	plan_at: string | null;
	plan_note: string | null;
}
export interface QueryReport {
	collector: {
		state: string;
		detail?: string | null;
		/** Rules whose facts the database refused in the last window. */
		skipped_rules?: string[];
		/** Since the collector last reported, in any state. */
		age_seconds?: Numeric | null;
		last_window_end?: string | null;
		last_window_age_seconds?: Numeric | null;
		window_seconds?: Numeric;
		omitted_statements?: Numeric;
		last_error?: string | null;
		last_error_at?: string | null;
	};
	hours: Numeric;
	windows: Numeric;
	storage: {
		samples: Numeric; stalled_samples: Numeric; longest_stall_samples: Numeric;
		checkpoints: Numeric | null; wal_writes: Numeric | null; wal_write_mean_ms: Numeric | null;
	};
	finding_counts: Record<Severity, Numeric>;
	findings: QueryFinding[];
	statements: QueryStatement[];
}
export interface QueryPerformanceFeed extends Feed {
	report?: QueryReport;
}

/** Null when nothing was measured. Percentiles are upper bounds of time buckets. */
export type SearchTimes = { samples: number; mean: number; p50: number; p90: number; p99: number; max: number } | null;
type SearchTally = { total: number; mean: number; max: number } | null;
export interface SearchCost {
	latency_ms: SearchTimes; pool_wait_ms: SearchTimes; statement_time_ms: SearchTimes;
	statements: SearchTally; shells: SearchTally; searches: SearchTally; rows: SearchTally;
}
export type SearchOutcomes = Record<"complete" | "partial_with_rows" | "partial_without_rows" | "failed" | "abandoned" | "refused", number>;
export interface SearchSummary {
	requests: number;
	searched_radius_share?: Record<"complete" | "partial", Record<"none" | "under_25_percent" | "25_to_50_percent" | "50_to_75_percent" | "75_to_100_percent" | "all", number>>;
	/** The denominator leaves out refused requests. */
	completion: { complete: number; denominator: number; rate: number | null };
	outcomes: SearchOutcomes;
	stops: Record<string, number>;
	cost: SearchCost;
}
export interface SearchGroup {
	kind: string;
	/** A word when the shape is not known. */
	shape: string | { filters: string[]; order: string; radius_ly: string; limit: string };
	strategies: string[];
	stop: string;
	requests: number;
	outcomes: SearchOutcomes;
	cost: SearchCost;
}
interface SearchSection { totals: SearchSummary; kinds: (SearchSummary & { kind: string })[]; groups: SearchGroup[]; groups_omitted: number }
export interface SearchRequestsFeed extends Feed {
	window?: { from_unix: number; until_unix: number; process_started_unix: number };
	samples?: { dropped_since_start: number; turned_away: number; without_shape: number };
	foreground?: SearchSection;
	background?: SearchSection;
	comparisons?: SearchComparisons;
}
/** Incomplete searches that ran again with more time, by how the second run ended. */
export interface SearchComparison {
	comparisons: number;
	/** The second run was cut off too, so a longer one could change more. */
	is_lower_bound: boolean;
	best_result: Record<"still_nothing" | "same" | "same_with_other_details" | "appeared" | "replaced", number>;
	listed_results: Record<"new" | "gone" | "with_other_details" | "more", SearchTally> & { lists_at_the_limit: number };
	all_matches: { counted: number; missing_from_the_first: SearchTally };
	searched_radius_share: { first: number | null; again: number | null };
	not_farther: number;
	cost: Record<"first" | "again_from_the_start" | "beyond_the_first", { time_ms: SearchTimes; statement_time_ms: SearchTimes; statements: SearchTally; shells: SearchTally }>
		& { not_slower: number };
}
export interface SearchComparisons {
	status: string;
	since_unix?: number;
	policy?: { one_in: number; first_time_ms: number; time_ms: number; most_per_hour: number; most_total: number };
	sampling?: Record<"incomplete" | "other_stop" | "private" | "not_drawn" | "total_reached" | "hour_full" | "queue_full" | "taken" | "missed", number>;
	ended?: Record<"expired" | "yielded" | "canceled" | "failed" | "data_changed" | "completed" | "cut_off_again", number>;
	completed?: SearchComparison;
	cut_off_again?: SearchComparison;
}

export class ReaderRefused extends Error {
	constructor() {
		super("Reader authentication was refused.");
	}
}

export class FeedHttpError extends Error {
	constructor(readonly status: number, readonly code?: string, /** All that the server said, for a refused change. */ readonly answer?: unknown) {
		super("Feed unavailable.");
	}
}

/** The path of a commander's data. The API answers for its only commander if none is named. */
export function forCommander(path: string, commander?: string) {
	return commander === undefined ? path
		: `${path}${path.includes("?") ? "&" : "?"}commander=${encodeURIComponent(commander)}`;
}

/** Use "strict" for a generated wire contract that distinguishes JSON numbers from strings. */
export async function readJson<T>(path: string, signal: AbortSignal, token?: string, stringKeys?: ReadonlySet<string> | "strict"): Promise<T> {
	const response = await fetch(path, {
		signal,
		credentials: "same-origin",
		cache: "no-store",
		redirect: "error",
		headers: token ? { authorization: `Bearer ${token}` } : undefined,
	});
	const code = response.ok ? undefined : await response.json().then(body => body?.error, () => undefined);
	// The session is good, and only this feed is for administrators.
	if ((response.status === 401 || response.status === 403) && code !== "admin_required") throw new ReaderRefused();
	if (!response.ok) throw new FeedHttpError(response.status, code);
	const text = await response.text();
	return stringKeys === "strict" ? JSON.parse(text) as T : parseExact<T>(text, stringKeys);
}

export function parseExact<T>(text: string, stringKeys?: ReadonlySet<string>): T {
	// Commander identifiers need the legacy parser's behavior even on engines
	// that do not expose the original primitive to a JSON reviver.
	if (stringKeys) {
		const tokens = /("(?:[^"\\]|\\.)*")(?:(\s*:\s*)(-?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?))?|(-?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?)/g;
		return JSON.parse(text.replace(tokens, (token, key, colon, keyedNumber, bareNumber) => {
			const number = keyedNumber ?? bareNumber;
			if (number && /^-?\d+$/.test(number)
				&& ((key && stringKeys.has(JSON.parse(key))) || !Number.isSafeInteger(Number(number)))) {
				return (key ? key + colon : "") + JSON.stringify(number);
			}
			return token;
		}));
	}
	return JSON.parse(text, (_key: string, value: unknown, context?: { source?: string }) =>
		typeof value === "number" && context?.source !== undefined
			&& /^-?\d+$/.test(context.source) && !Number.isSafeInteger(value) ? context.source : value);
}

export async function expandCoverageGrids(feed: CoverageFeed) {
	for (const snapshot of [feed.snapshots?.import, feed.snapshots?.store]) {
		if (![2, 3].includes(Number(snapshot?.data.schema))) continue;
		for (const grid of [snapshot?.data.galaxy_grid, snapshot?.data.detail_grid]) {
			if (!grid?.cells_gzip) continue;
			const bytes = Uint8Array.from(atob(grid.cells_gzip), char => char.charCodeAt(0));
			const stream = new Blob([bytes]).stream().pipeThrough(new DecompressionStream("gzip"));
			grid.cells = parseExact<DensityGrid["cells"]>(await new Response(stream).text());
			delete grid.cells_gzip;
		}
	}
}

export type Revision = number | string;
export interface Credentials {
	token?: string;
	/** The chosen commander, if the API has several. */
	commander?: string;
	/** Nobody has linked a commander, so the API has nobody to answer for. */
	isWithoutCommander?: boolean;
	/** The account's ID, if the API has accounts. */
	account?: string;
	/** Different for everything that a refusal, another account or another commander makes stale. */
	revision: Revision;
	/** The page gives way to the sign-in or a notice. `note` is what the person still has to know. */
	onRefused?: (note?: string) => void;
	/** False for a signed-in user who is not an administrator. */
	canMaintain?: boolean;
}

class TemporaryFeedError extends Error {
	constructor(readonly feed: Feed) {
		super(statusLabel(feed.status));
	}
}

/** The feed with the density map. Users who may not read the coverage report get only its map. */
export const mapFeed = ({ canMaintain }: Credentials) => canMaintain === false ? "density" : "coverage";

/** Polls a dashboard feed while `enabled`; a disabled feed keeps the data it has. */
export function useFeed<T extends Feed>(path: string, { token, revision, onRefused }: Credentials, enabled = true) {
	const query = useQuery({
		queryKey: [path, revision],
		enabled,
		queryFn: async ({ signal }) => {
			const feed = await readJson<T>(`/v1/dashboard/galaxy/${path}`, signal, token);
			// Keep the last sample and its mounted controls during transient failures.
			if (feed.status === "busy" || feed.status === "unavailable") throw new TemporaryFeedError(feed);
			if (path === "imports" && (feed as ImportFeed).local?.status === "busy") throw new TemporaryFeedError(feed);
			if (path === "eddn-status" || path === "imports") feed.received_at_ms = Date.now();
			if (path === "coverage" || path === "density") await expandCoverageGrids(feed as CoverageFeed);
			return feed;
		},
		refetchInterval: query => query.state.error instanceof ReaderRefused ? false : 5000,
		refetchOnWindowFocus: query => !(query.state.error instanceof ReaderRefused),
		refetchOnReconnect: query => !(query.state.error instanceof ReaderRefused),
		refetchIntervalInBackground: false,
	});
	const refused = query.error instanceof ReaderRefused;
	useEffect(() => {
		if (refused) onRefused?.();
	}, [refused, onRefused]);
	const failed = query.error instanceof TemporaryFeedError ? query.error.feed as T : undefined;
	return {
		data: query.data ?? failed,
		status: failed && (failed as ImportFeed).local?.status === "busy" ? "Checkpoint scan busy" : query.error?.message,
	};
}

export const statusLabel = (status: string) => ({
	available: "Available", migration_required: "Migration required",
	permission_required: "Permission required", not_configured: "Database not configured", busy: "Feed busy",
	unavailable: "Feed unavailable", missing: "Missing",
	no_worker_status: "No worker status in database",
})[status] ?? status;

export function number(value?: Numeric | null, digits = 2) {
	if (value == null) return "—";
	const exact = String(value);
	if (/^-?\d+$/.test(exact)) return BigInt(exact).toLocaleString();
	return Number(exact).toLocaleString(undefined, { maximumFractionDigits: digits });
}

export function bytes(value: Numeric) {
	let size = Number(value);
	const units = ["B", "KiB", "MiB", "GiB", "TiB", "PiB", "EiB"];
	let unit = 0;
	while (size >= 1024 && unit < units.length - 1) {
		size /= 1024;
		unit++;
	}
	return `${number(size, 1)} ${units[unit]}`;
}

export function time(value?: Numeric | null) {
	if (value == null) return "—";
	const date = new Date(Number(value) * 1000);
	return Number.isFinite(date.getTime()) ? date.toISOString().replace("T", " ").replace(/\.\d{3}Z$/, " UTC") : "—";
}
