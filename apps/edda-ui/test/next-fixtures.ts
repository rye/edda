import type { CoverageFeed, ImportFeed, Phase, QueryPerformanceFeed, TimingFeed } from "../src/next/feeds";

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
				text: "SELECT name\nFROM edda_galaxy.synthetic WHERE id = $1", components: ["edda-synthetic"], ad_hoc: false,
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
	return { coverage, imports, "write-timing": timing, "query-performance": queryPerformance };
}

/** The `Origin` a browser sends with a same-origin POST from a page served with `Referrer-Policy: no-referrer`. */
export function postOrigin(init: RequestInit, origin: string) {
	const hidden = (init.mode ?? "cors") !== "cors" && (init.referrerPolicy || "no-referrer") === "no-referrer";
	return hidden ? "null" : origin;
}
