import { number, time, type SearchComparison, type SearchComparisons } from "../feeds";
import { Facts, Panel, Stat, StatStrip } from "../ui";
import { duration } from "./query-performance";
import reports from "./report.module.css";

const percent = (share?: number | null) => share == null ? "—" : `${number(share * 100, 1)}%`;

/** What incomplete searches lack. Only shown when comparisons are enabled. */
export function SearchComparisonsPanel({ data }: { data: SearchComparisons }) {
	const { policy, sampling, ended, completed, cut_off_again: again } = data;
	if (!policy || !sampling || !ended || !completed || !again) return null;
	return <Panel title="Incomplete searches with more time" note={`Since ${time(data.since_unix)}${data.status === "stopped" ? ". Stopped." : ""}`}>
		<div className={reports.stack}>
			<p className={reports.note}>{policy.one_in === 1 ? "Eligible incomplete searches" : `About one in ${number(policy.one_in)} eligible incomplete searches`} may
				run again with a {duration(policy.time_ms)} budget instead of {duration(policy.first_time_ms)}. The API takes at most {number(policy.most_per_hour)} per
				hour and {number(policy.most_total)} until it restarts. Busy periods are underrepresented. Searches that need a commander&apos;s journal are excluded.</p>
			<p className={reports.note}>Sampled requests stay in memory for a few minutes at most. The second run starts over and may benefit from cached data. Extra time is an estimate.</p>
			<Outcome title="Finished with more time" data={completed} empty="No comparison has finished yet." />
			{again.comparisons > 0 && <Outcome title="Cut off again" data={again} empty=""
				note="These are lower bounds. The best result can still change with even more time." />}
			<details>
				<summary>What was compared, and what was not</summary>
				<Facts min="15rem" facts={[
					["Incomplete searches", number(sampling.incomplete)],
					["Taken", number(sampling.taken)],
					["Not drawn", number(sampling.not_drawn)],
					["Needed a journal", number(sampling.private)],
					["Stopped for another reason", number(sampling.other_stop)],
					["Missed while counting", number(sampling.missed)],
					["Over a limit", number(sampling.hour_full + sampling.total_reached + sampling.queue_full)],
					["Gave way to a search", number(ended.yielded)],
					["No quiet moment", number(ended.expired)],
					["Data changed in between", number(ended.data_changed)],
					["Failed or canceled", number(ended.failed + ended.canceled)],
				]} />
			</details>
		</div>
	</Panel>;
}

function Outcome({ title, data, empty, note }: { title: string; data: SearchComparison; empty: string; note?: string }) {
	const { best_result: best, cost, listed_results: listed, all_matches: matches, searched_radius_share: share } = data;
	if (data.comparisons === 0) return <p className={reports.quiet}>{empty}</p>;
	return <>
		<h3>{title}</h3>
		{note && <p className={reports.note}>{note}</p>}
		<StatStrip>
			<Stat label="Comparisons" value={number(data.comparisons)} />
			<Stat label="Best result changed" value={number(best.replaced)} />
			<Stat label="First match found" value={number(best.appeared)} />
			<Stat label="Same best result" value={number(best.same + best.same_with_other_details)} />
			<Stat label="Still nothing" value={number(best.still_nothing)} />
		</StatStrip>
		<Facts min="15rem" facts={[
			["Radius searched, first and again", `${percent(share.first)}, ${percent(share.again)}`],
			["New results listed, average", number(listed.new?.mean)],
			["Lists at the result limit", number(listed.lists_at_the_limit)],
			["Matches missed, average", matches.counted > 0 ? `${number(matches.missing_from_the_first?.mean)} (counted in ${number(matches.counted)})` : "Not known"],
			["Time of the first search, average", duration(cost.first.time_ms?.mean)],
			["Time when run again from the start", duration(cost.again_from_the_start.time_ms?.mean)],
			["Time beyond the first search", duration(cost.beyond_the_first.time_ms?.mean)],
			["Database time beyond the first", duration(cost.beyond_the_first.statement_time_ms?.mean)],
			["Queries beyond the first", number(cost.beyond_the_first.statements?.mean)],
		]} />
	</>;
}
