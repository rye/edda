// Made-up states of the imports, one for each picture of Coverage & imports.
import type { Feed, GenerationBounds, ImportFeed, SpanshDump } from "../src/next/feeds";

const hour = 3_600_000, day = 24 * hour;
const iso = (at: number) => new Date(at).toISOString();
const windows = { day: 1, week: 7, month: 30 } as const;
type Tier = keyof typeof windows;
const sizes = { day: 412_000_000, week: 2_260_000_000, month: 7_340_000_000 };

/** The last 22:00 UTC whose dump is out at `now`. */
export const lastDump = (now: number) => {
	const cutoff = Math.floor((now + 2 * hour) / day) * day - 2 * hour;
	return now - cutoff > 7 * hour ? cutoff : cutoff - day;
};

/** `ago` is how many days before the last dump it ends. */
const generation = (kind: "full" | Tier, end: number, ago: number, imported = 6): GenerationBounds => {
	const cutoff = end - ago * day;
	return { artifact: `${kind}-${ago}`, kind, complete: true, nominal_cutoff: iso(cutoff), effective_cutoff: iso(cutoff - 60_000), observed_data_cutoff: iso(cutoff - 60_000),
		window_start: kind === "full" ? null : iso(cutoff - windows[kind] * day), imported_at: iso(cutoff + imported * hour) };
};
const dump = (tier: Tier, end: number, extra: Partial<SpanshDump> = {}, imported?: number): SpanshDump => ({
	tier, state: "ready", can_request: true, requested_at: null, started_at: null, finished_at: null, reason: null, progress: null,
	latest: { artifact: `${tier}-0`, published_at: iso(end + 6.6 * hour), bytes: sizes[tier], window_start: iso(end - windows[tier] * day), window_end: iso(end),
		checked_at: iso(end + 7 * hour), imported: imported !== undefined, imported_at: imported === undefined ? null : iso(imported) },
	...extra,
});

export const scenarios = ["covered", "fresh", "gap", "later-gap", "older-gap", "part", "no-full", "short", "active", "downloading", "everything", "failed", "broken", "stale", "absent", "busy", "unsupported", "unknown", "forbidden"] as const;
export type Scenario = typeof scenarios[number];

/** The imports feed in one state, or an answer without a feed. */
export function importsFeed(scenario: Scenario, now: number): ImportFeed | Feed {
	const end = lastDump(now), last = generation("day", end, 0);
	const days = (...ago: number[]) => ago.map(ago => generation("day", end, ago));
	const chain = (generations: GenerationBounds[], gaps: [number, number][] = [], full?: GenerationBounds): NonNullable<ImportFeed["maintenance"]>["chain_state"] => ({
		scope_hash: "scope", generations, latest_generations: [],
		chain: { anchor: full ? { artifact: full.artifact, cutoff: full.nominal_cutoff, observed_data_cutoff: full.observed_data_cutoff } : null,
			baseline_status: full && !gaps.length ? "anchored" : "unanchored", covered_until: last.effective_cutoff,
			continuous_since: iso(gaps.length ? end - gaps.at(-1)![1] * day : full ? Date.parse(full.effective_cutoff!) : end - 30 * day),
			gaps: gaps.map(([from, until]) => ({ from: iso(end - from * day), until: iso(end - until * day) })) },
	});
	const full = generation("full", end, 33, 20);
	const older = [generation("month", end, 8), generation("week", end, 3)];
	const feed: ImportFeed = {
		status: "available", sampled_at_unix: Math.floor(now / 1000), database_bytes: 1.9e11, spansh_worker_ready: true,
		imports: [
			{ root: "/data/spansh", scope_hash: "scope", source: "week-0", classification: "active", first_observed_at: iso(now - .7 * hour), latest: {
				observed_at: iso(now - 9_000), ordinal: 1_260_000, selected: 1_244_000, outside: 0, deferred: 310, skipped_future_patches: 0, items_per_second: 1_850, complete: false,
				source_position: 904_000_000, source_total: 2_260_000_000, eta_seconds: 1_020 } },
			{ root: "/data/spansh", scope_hash: "scope", source: "day-0", classification: "complete", first_observed_at: iso(now - 5 * hour), latest: {
				observed_at: iso(now - 4.8 * hour), ordinal: 241_000, selected: 240_600, outside: 0, deferred: 41, skipped_future_patches: 0, items_per_second: 2_020, complete: true,
				source_position: 412_000_000, source_total: 412_000_000, eta_seconds: 0 } },
		],
		maintenance: { phase: "idle", tier: "day", etag: null, last_modified: null, bytes: null, ordinal: null, next_poll: iso(now + 5.4 * hour), last_error: null, lease_holder: "worker",
			chain_state: chain([full, ...older, ...days(2, 1, 0)], [], full) },
		spansh_dumps: [dump("month", end), dump("week", end), dump("day", end, { state: "completed", requested_at: iso(now - 5 * hour), finished_at: iso(now - 4.8 * hour) }, now - 4.8 * hour)],
	};
	const maintenance = feed.maintenance!;
	switch (scenario) {
		case "covered": return feed;
		// A new dump is out, and the worker has not looked for it yet.
		case "fresh":
			maintenance.chain_state = chain([full, ...older, ...days(2, 1)], [], full);
			maintenance.chain_state!.chain!.covered_until = generation("day", end, 1).effective_cutoff;
			feed.spansh_dumps = [dump("month", end), dump("week", end), dump("day", end)];
			return feed;
		// The first import was a short one.
		case "short":
			maintenance.chain_state = chain([generation("week", end, 1), ...days(0)]);
			maintenance.chain_state!.chain!.continuous_since = iso(end - 8 * day);
			return feed;
		// The usual gap: a full dump, a pause of two days, and dumps since then.
		case "later-gap": {
			const recent = generation("full", end, 5, 20);
			maintenance.chain_state = chain([recent, ...days(2, 1, 0)], [[5, 3]], recent);
			return feed;
		}
		// Everything lately is there, and three days before that are not.
		case "older-gap": {
			const earlier = generation("full", end, 41, 20);
			maintenance.chain_state = chain([earlier, ...older, ...days(2, 1, 0)], [[41, 38]], earlier);
			return feed;
		}
		// A short outage across 22:00 UTC, and one within a day.
		case "part": maintenance.chain_state = chain([full, ...older, ...days(2, 1, 0)], [[6 + 1 / 120, 6 - 1 / 120], [3.5, 3.2]], full); return feed;
		case "gap": maintenance.chain_state = chain([full, generation("month", end, 14), generation("week", end, 5), ...days(4, 3, 2, 1, 0)], [[14, 12]], full); return feed;
		case "no-full": maintenance.chain_state = chain([generation("month", end, 1), ...days(0)]); return feed;
		case "active":
			maintenance.phase = "importing";
			maintenance.tier = "month";
			maintenance.next_poll = null;
			feed.spansh_dumps = [
				dump("month", end, { state: "running", can_request: false, requested_at: iso(now - .9 * hour), started_at: iso(now - .8 * hour),
					progress: { phase: "importing", ordinal: 5_200_000, source_position: 2_930_000_000, source_total: 7_340_000_000, eta_seconds: 4_300, observed_at: iso(now - 9_000) } }),
				dump("week", end, { state: "queued", can_request: false, requested_at: iso(now - .9 * hour + 1000) }),
				dump("day", end, { state: "failed", requested_at: iso(now - 3 * hour), started_at: iso(now - 3 * hour), finished_at: iso(now - 2.9 * hour), reason: "download_failed" }),
			];
			return feed;
		case "downloading":
			maintenance.phase = "downloading";
			maintenance.tier = "month";
			maintenance.next_poll = null;
			feed.spansh_dumps = feed.spansh_dumps!.map(({ tier }, index) => dump(tier, end, { state: index ? "queued" : "running", can_request: false, requested_at: iso(now - hour / 15 + index * 1000),
				...!index && { started_at: iso(now - hour / 15), progress: { phase: "downloading", bytes_received: 2_770_000_000, bytes_total: 7_340_000_000 } } }));
			return feed;
		case "everything":
			maintenance.chain_state = chain([full, ...older, generation("month", end, 0), generation("week", end, 0), ...days(2, 1, 0)], [], full);
			feed.spansh_dumps = (["month", "week", "day"] as const).map((tier, index) => dump(tier, end, { state: index ? "completed" : "unchanged", requested_at: iso(now - 6 * hour), finished_at: iso(now - (5 - index) * hour) }, now - (5 - index) * hour));
			return feed;
		case "failed":
			maintenance.chain_state = chain([full, generation("month", end, 14), generation("day", end, 9)], [[14, 10]], full);
			maintenance.chain_state!.chain!.covered_until = iso(end - 9 * day);
			feed.spansh_dumps = [
				dump("month", end, { state: "failed", requested_at: iso(now - 2 * hour), finished_at: iso(now - 1.7 * hour), reason: "no_space" }),
				dump("week", end, { state: "failed", requested_at: iso(now - 4 * hour), finished_at: iso(now - 3.9 * hour), reason: "gap" }),
				dump("day", end, { state: "interrupted", requested_at: iso(now - 9 * hour), finished_at: iso(now - 8 * hour) }),
			];
			return feed;
		// Coverage ended before the oldest dump that can still be had.
		case "broken": {
			const previous_end = iso(end - 41 * day);
			maintenance.phase = "error";
			maintenance.last_error = "broken Spansh coverage chain; no rolling tier bridges it. Run maintain --rebootstrap month --once";
			maintenance.chain_state = { ...chain([generation("month", end, 41)]), broken_chain: { previous_end, month_start: iso(end - 30 * day), recovery_command: "maintain --rebootstrap month --once" } };
			Object.assign(maintenance.chain_state!.chain!, { covered_until: previous_end, continuous_since: iso(end - 71 * day) });
			feed.imports = [];
			feed.spansh_dumps = [dump("month", end, { state: "failed", requested_at: iso(now - 2 * hour), finished_at: iso(now - 1.9 * hour), reason: "gap" }), dump("week", end), dump("day", end)];
			return feed;
		}
		case "stale": return feed;
		case "absent":
			Object.assign(maintenance, { lease_holder: null, next_poll: null });
			feed.spansh_worker_ready = false;
			feed.spansh_dumps = feed.spansh_dumps!.map(dump => ({ ...dump, can_request: false }));
			return feed;
		// A worker from before the queue takes requests only between its checks.
		case "busy":
			Object.assign(maintenance, { phase: "importing", tier: "week", next_poll: null });
			feed.spansh_worker_ready = false;
			feed.spansh_dumps = [dump("month", end, { can_request: false }), dump("week", end, { can_request: false,
				progress: { phase: "importing", ordinal: 1_260_000, source_position: 904_000_000, source_total: 2_260_000_000, eta_seconds: 1_020, observed_at: iso(now - 9_000) } }), dump("day", end, { can_request: false }, now - 4.8 * hour)];
			return feed;
		// That worker does not know the 30-day dump.
		case "unsupported": feed.spansh_dumps = feed.spansh_dumps!.map(dump => dump.tier === "month" ? { ...dump, can_request: false, latest: null } : dump); return feed;
		case "unknown": return { status: "unavailable", sampled_at_unix: Math.floor(now / 1000) };
		case "forbidden": delete feed.spansh_dumps; delete feed.spansh_worker_ready; return feed;
	}
}
