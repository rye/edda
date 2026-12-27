import { expect, test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";
import { SearchRequests } from "../src/next/backend/search-requests";
import type { SearchRequestsFeed } from "../src/next/feeds";
import { feedFixtures } from "./next-fixtures";

const fixture = () => feedFixtures()["search-requests"] as Required<SearchRequestsFeed>;
const render = (data?: SearchRequestsFeed) => renderToStaticMarkup(<SearchRequests data={data} />);

test("the report shows the rate with its denominator, and what is missing", () => {
	const html = render(fixture());
	for (const text of [
		"60%", "6 of 10", "Out of time between two queries", "carrier materials", "name prefix, population · by distance · 50-100 ly · 11-20 results",
		"names, then walk", "5 rarer groups are not listed.", "Turned away, too many at once</dt><dd>4", "Missed, since the API started</dt><dd>3",
		"2 more were not valid", "Percentiles use the upper end", "are not measured",
		"How far partial searches got", "No radius covered</dt><dd>1", "Under 25%</dt><dd>2",
	]) expect(html).toContain(text);
	expect(html).not.toContain("Background comparisons");
});

test("background comparisons have their own totals", () => {
	const data = fixture();
	data.background.totals = { ...data.foreground.totals, requests: 3, completion: { complete: 1, denominator: 3, rate: .333 } };
	const html = render(data);
	expect(html).toContain("Background comparisons");
	expect(html).toContain("6 of 10");
	expect(html).toContain("1 of 3");
});

test("comparisons are shown only if they are on, and a second cutoff is a lower bound", () => {
	const data = fixture();
	expect(render(data)).not.toContain("with more time");
	data.comparisons = { status: "disabled" };
	expect(render(data)).not.toContain("with more time");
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
	data.comparisons = {
		status: "available", since_unix: 1_790_000_000,
		policy: { one_in: 20, first_time_ms: 4000, time_ms: 20_000, most_per_hour: 6, most_total: 100 },
		sampling: { incomplete: 40, other_stop: 0, private: 5, not_drawn: 30, total_reached: 0, hour_full: 1, queue_full: 1, taken: 3, missed: 0 },
		ended: { expired: 0, yielded: 1, canceled: 0, failed: 0, data_changed: 0, completed: 2, cut_off_again: 0 },
		completed, cut_off_again: { ...completed, comparisons: 0, is_lower_bound: true },
	};
	const html = render(data);
	for (const text of ["About one in 20", "no fair sample", "Finished with more time", "25%, 100%", "Not known", "Over a limit</dt><dd>2", "Gave way to a search</dt><dd>1"])
		expect(html).toContain(text);
	expect(html).not.toContain("lower bounds");
	data.comparisons.cut_off_again!.comparisons = 1;
	expect(render(data)).toContain("These are lower bounds");
});

test("no searches and no report are not a perfect rate", () => {
	const data = fixture();
	data.foreground = data.background;
	const html = render(data);
	expect(html).toContain("0 of 0");
	expect(html).toContain("No searches yet");
	expect(html).not.toContain("How far partial searches got");
	expect(html).not.toContain(">100%<");
	expect(render({ status: "disabled" })).toContain("disable_galaxy_search_metrics");
});
