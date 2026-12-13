import type { CoverageFeed, ImportFeed, Phase, TimingFeed } from "../src/next/feeds";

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
	return { coverage, imports, "write-timing": timing };
}
