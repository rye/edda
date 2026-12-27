import type { CoverageFeed, ImportFeed, Phase, QueryPerformanceFeed, SearchComparisons, SearchRequestsFeed, SearchSummary, TimingFeed } from "../src/next/feeds";

export function comparisonFixture(since: number): SearchComparisons {
	const times = (mean: number) => ({ samples: 2, mean, p50: mean, p90: mean, p99: mean, max: mean });
	const tally = (mean: number) => ({ total: mean * 2, mean, max: mean });
	const cost = (ms: number) => ({ time_ms: times(ms), statement_time_ms: times(ms), statements: tally(3), shells: tally(3) });
	const completed = {
		comparisons: 2, is_lower_bound: false,
		best_result: { still_nothing: 0, same: 1, same_with_other_details: 0, appeared: 0, replaced: 1 },
		listed_results: { new: tally(4), gone: tally(1), with_other_details: tally(0), more: tally(3), lists_at_the_limit: 2 },
		all_matches: { counted: 0, missing_from_the_first: null },
		searched_radius_share: { first: .25, again: 1 }, not_farther: 0,
		cost: { first: cost(4000), again_from_the_start: cost(9000), beyond_the_first: cost(5000), not_slower: 0 },
	};
	return {
		status: "available", since_unix: since,
		policy: { one_in: 20, first_time_ms: 4000, time_ms: 20_000, most_per_hour: 6, most_total: 100 },
		sampling: { incomplete: 40, other_stop: 0, private: 5, not_drawn: 30, total_reached: 0, hour_full: 1, queue_full: 1, taken: 3, missed: 0 },
		ended: { expired: 0, yielded: 1, canceled: 0, failed: 0, data_changed: 0, completed: 2, cut_off_again: 0 },
		completed, cut_off_again: { ...completed, comparisons: 0, is_lower_bound: true },
	};
}

export function feedFixtures(increment = 0) {
	const now = Math.floor(Date.now() / 1000);
	const end = Math.floor(now / 300) * 300;
	const observed_at = new Date(end * 1000).toISOString();
	const storeGrid = {
		width: 8, height: 6, cell_ly: 20, origin_x: -80, origin_z: -60,
		cells: [[0, 0, 5, 1], [3, 2, 60 + increment, 10], [4, 3, 12, 0], [5, 4, 65, 5]] as [number, number, number, number][],
	};
	const coverage: CoverageFeed = {
		status: "available", sampled_at_unix: now,
		snapshots: {
			store: { observed_at, complete: true, source: "Synthetic store", data: {
				schema: 1, systems: 142 + increment, populated: 16, people: "9007199254740993",
				detail_grid: storeGrid, galaxy_grid: { ...storeGrid, cell_ly: 400 },
				landmarks: [{ name: "Sol", x: 0, z: 0 }],
				spansh_coverage: {
					nominal_covered_until: "2026-12-12T22:00:00Z",
					chain: {
						anchor: null, baseline_status: "unanchored",
						continuous_since: "2026-12-05T21:59:00Z", covered_until: "2026-12-11T21:59:00Z",
						gaps: [{ from: "2026-11-30T21:59:00Z", until: "2026-12-05T21:59:00Z" }],
					},
				},
			} },
			import: { observed_at, complete: false, source: "Fixture catalog", ordinal: 50, data: {
				schema: 1, systems: 50, detail_grid: storeGrid,
			} },
		},
	};
	const imports: ImportFeed = {
		status: "available", sampled_at_unix: now, database_bytes: 524288,
		imports: [{ root: "fixture", scope_hash: "scope", source: "Synthetic dump", latest: {
			observed_at, ordinal: 100 + increment, selected: 30, complete: false, source_position: 50, source_total: 100, eta_seconds: 40,
		} }],
		local: { status: "available", imports: [{
			name: "synthetic.json", status: "available", ordinal: 200 + increment, complete: false,
			items_per_second: 10, restarted: true, modified_at_unix: end,
		}] },
	};
	const phase = (source_kind: string, name: string, offset: number, percentiles = true): Phase => {
		const trend = [1200, 900, 300, 0].map((age, index) => ({
			window_end: end - age, p50_micros: 25 + index * 50 + offset + increment,
			p95_micros: 1600 + offset, max_micros: 4200 + index * 110 + offset,
			rows_per_second: 200 + index * 35 + offset + increment,
			...(percentiles ? { p90_micros: 1000 + offset, p99_micros: 3400 + offset } : {}),
		}));
		return { source_kind, phase: name, latest: trend.at(-1)!, trend };
	};
	const timing: TimingFeed = {
		status: "available", sampled_at_unix: now,
		phases: [phase("import", "decode", 3), phase("import", "store", 68, false), phase("eddn", "write", 12)],
	};
	const queryPerformance: QueryPerformanceFeed = {
		status: "available", sampled_at_unix: now,
		report: {
			collector: {
				state: "collecting", detail: null, skipped_rules: [], age_seconds: 40, last_window_end: observed_at, last_window_age_seconds: 40, window_seconds: 300,
				omitted_statements: 0, last_error: null, last_error_at: null,
			},
			hours: 24, windows: 288,
			storage: { samples: 5760, stalled_samples: 12, longest_stall_samples: 3, checkpoints: 48, wal_writes: 900, wal_write_mean_ms: 1.25 },
			finding_counts: { critical: 1, warning: 1, info: 0 },
			findings: [{
				rule: "slow_statement", subject: "-9007199254740993", severity: "critical", first_seen: observed_at, last_seen: observed_at,
				occurrences: 4, evidence: { mean_ms: 2500, read_share: .9, toplevel: true },
				explanation: "12 completed calls took 2.5 s on average.", suggestion: "Read fewer blocks with a narrower index.",
				statement: "SELECT name\nFROM edda_galaxy.synthetic WHERE id = $1",
			}, {
				rule: "unused_index", subject: "edda_galaxy.synthetic_index", severity: "warning", first_seen: observed_at, last_seen: observed_at,
				occurrences: 1, evidence: { index_bytes: 1048576 },
				explanation: "No scan is recorded.", suggestion: "Check rare jobs before dropping it.", statement: null,
			}],
			statements: [{
				query_id: "-9007199254740993", toplevel: true, calls: 12 + increment, total_ms: 30000, mean_ms: 2500, max_ms: 4000, share: .6,
				read_ms: 27000, temp_written_bytes: 0, longest_running_ms: 4100, lock_wait_samples: 0, collector: false,
				text: "SELECT name\nFROM edda_galaxy.synthetic WHERE id = $1", components: ["edd-synthetic"], ad_hoc: false,
				plan: { node: "Nested Loop", rows: 5, plans: [
					{ node: "Index Scan", relation: "edda_galaxy.synthetic", index: "synthetic_index", rows: 5, index_condition: "(id = $1)" },
				] },
				plan_at: observed_at, plan_note: null,
			}, {
				query_id: "7", toplevel: false, calls: 1, total_ms: 5, mean_ms: 5, max_ms: null, share: null, read_ms: 0,
				temp_written_bytes: 2048, longest_running_ms: null, lock_wait_samples: 0, collector: false,
				text: "SELECT ?", components: [], ad_hoc: true, plan: null, plan_at: null, plan_note: "The statement's parameter types are unknown.",
			}],
		},
	};
	const times = (ms: number) => ({ samples: 9, mean: ms, p50: ms, p90: ms * 2, p99: ms * 4, max: ms * 4 });
	const tally = (mean: number) => ({ total: mean * 10, mean, max: mean * 2 });
	const cost = (ms: number) => ({
		latency_ms: times(ms), pool_wait_ms: times(1), statement_time_ms: times(ms / 2),
		statements: tally(6), shells: tally(4), searches: tally(1), rows: tally(12),
	});
	const outcomes = { complete: 6, partial_with_rows: 2, partial_without_rows: 1, failed: 1, abandoned: 0, refused: 2 };
	const summary: SearchSummary = {
		searched_radius_share: {
			complete: { none: 0, under_25_percent: 1, "25_to_50_percent": 1, "50_to_75_percent": 2, "75_to_100_percent": 2, all: 0 },
			partial: { none: 1, under_25_percent: 2, "25_to_50_percent": 0, "50_to_75_percent": 0, "75_to_100_percent": 0, all: 0 },
		},
		requests: 12, completion: { complete: 6, denominator: 10, rate: .6 }, outcomes,
		stops: { enough_rows: 6, budget_exhausted: 3, pool_timeout: 1, refused: 2 }, cost: cost(400),
	};
	const nothing = { ...outcomes, complete: 0, partial_with_rows: 0, partial_without_rows: 0, failed: 0, refused: 0 };
	const searches: SearchRequestsFeed = {
		status: "available", sampled_at_unix: now,
		window: { from_unix: end - 7200, until_unix: now, process_started_unix: end - 7200 },
		samples: { dropped_since_start: 3, turned_away: 4, without_shape: 0 },
		foreground: {
			totals: summary, kinds: [{ ...summary, kind: "carrier-materials" }], groups_omitted: 5,
			groups: [{
				kind: "systems", shape: { filters: ["name_prefix", "population"], order: "distance", radius_ly: "50-100", limit: "11-20" },
				strategies: ["names", "walk"], stop: "budget_exhausted", requests: 3, outcomes: { ...nothing, partial_with_rows: 2, partial_without_rows: 1 }, cost: cost(4000),
			}, { kind: "bodies", shape: "unreadable", strategies: [], stop: "refused", requests: 2, outcomes: { ...nothing, refused: 2 }, cost: { ...cost(1), latency_ms: null } }],
		},
		background: {
			totals: { ...summary, requests: 0, completion: { complete: 0, denominator: 0, rate: null }, outcomes: nothing, stops: {} },
			kinds: [], groups: [], groups_omitted: 0,
		},
	};
	return { coverage, imports, "write-timing": timing, "query-performance": queryPerformance, "search-requests": searches };
}

/** The `Origin` a browser sends with a same-origin POST from a page served with `Referrer-Policy: no-referrer`. */
export function postOrigin(init: RequestInit, origin: string) {
	const hidden = (init.mode ?? "cors") !== "cors" && (init.referrerPolicy || "no-referrer") === "no-referrer";
	return hidden ? "null" : origin;
}
