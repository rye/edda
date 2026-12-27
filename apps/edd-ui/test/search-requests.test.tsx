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
