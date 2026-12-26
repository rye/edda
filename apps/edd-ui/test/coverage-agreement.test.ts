import { expect, test } from "bun:test";
import { importsFeed, scenarios } from "../preview/imports-fixtures";
import { effectsOf } from "../src/next/backend/dumps";
import { coverageAt, coverageOf, day, dayNames, daysIn, headline, lastCutoff, lastDays } from "../src/next/coverage-days";
import { barsOf, summary } from "../src/next/coverage-timeline";
import type { ImportFeed } from "../src/next/feeds";
import { buildTimeline, chainOf } from "../src/next/timeline-data";

const hour = 3_600_000;
const noon = Date.parse("2026-03-20T12:00:00Z");
const feedAt = (scenario: typeof scenarios[number], now = noon) => importsFeed(scenario, now) as ImportFeed;

for (const scenario of scenarios.filter(scenario => scenario !== "unknown")) {
	test(`the headline, the boxes, the sentence and the chart agree: ${scenario}`, () => {
		const feed = feedAt(scenario);
		// The page can stay open while the worker is silent, so later times have to agree too.
		for (const now of [noon, noon + 9.9 * hour, noon + 10.1 * hour, noon + 3 * day, noon + 40 * day]) {
			const [spansh] = chainOf(feed);
			const days = lastDays(spansh!, now);
			const timeline = buildTimeline(feed, undefined, lastCutoff(now));
			const range: [number, number] = [days[0].end - day, days[29].end];
			const bars = barsOf(timeline, { segments: [], gaps: [], note: "" }, range, now, at => (at - range[0]) / day * 30).filter(({ row }) => row === "covered");
			const missing = days.filter(({ state }) => state !== "covered").map(({ end }) => end);
			expect(daysIn(bars.filter(({ look }) => look === "missing").map(({ start, end }) => [start, end]))).toEqual(missing);
			const green = bars.filter(({ look }) => look === "covered");
			for (const { end, state } of days) expect([end, green.some(bar => bar.start <= end - 2 * hour && bar.end >= end - 2 * hour)]).toEqual([end, state === "covered"]);
			const line = headline(days), text = summary(timeline);
			expect(line).toContain(missing.length === 30 ? "None" : missing.length ? dayNames(missing) : "fully covered");
			// The sentence can say more, about the time before the 30 days.
			if (!missing.length) expect(text).not.toMatch(/except|missing/);
			else if (missing.length < 30 && scenario !== "short") for (const [from, until] of coverageAt(spansh, now)!.gaps) expect(text).toContain(dayNames(daysIn([[from, until]])));
		}
	});
}

test("what is missing at the end is missing everywhere", () => {
	const feed = feedAt("failed"), [spansh] = chainOf(feed);
	expect(headline(lastDays(spansh!, noon))).toBe("12 days are missing: Mar 6 to 9 and 11 to 18");
	const timeline = buildTimeline(feed, undefined, lastCutoff(noon));
	expect(summary(timeline)).toBe("Covered from the very beginning to Mar 10, except Mar 6 to 9. Mar 11 to 18 are missing.");
	expect(timeline.gaps.map(({ label }) => label)).toEqual(["Missing", "Missing"]);
});

test("a dump that would leave days missing needs a longer one first, and works after it", () => {
	const feed = feedAt("failed"), coverage = coverageOf(chainOf(feed)[0]), dumps = feed.spansh_dumps!;
	const alone = effectsOf(dumps, coverage);
	expect(alone.month).toMatchObject({ refused: false, needs: undefined });
	expect([alone.week, alone.day].map(effect => [effect!.refused, effect!.needs])).toEqual([[true, "month"], [true, "month"]]);
	const both = effectsOf(dumps, coverage, new Set(["month"]));
	expect([both.week!.refused, both.day!.refused]).toEqual([false, false]);
	// Without a long one, a one-day dump cannot follow a 7-day dump that is refused itself.
	expect(effectsOf(dumps, coverage, new Set(["week"])).day!.refused).toBe(true);
	// One that waits in the queue makes way like one that is chosen.
	expect(effectsOf(dumps.map(dump => dump.tier === "month" ? { ...dump, state: "queued" } : dump), coverage).week!.refused).toBe(false);
	// When nothing reaches the end of coverage, nothing helps.
	const old = effectsOf(dumps, { ...coverage!, end: coverage!.end - 40 * day });
	expect((["month", "week", "day"] as const).map(tier => [old[tier]!.refused, old[tier]!.needs])).toEqual([[true, undefined], [true, undefined], [true, undefined]]);
});

test("a dump says which days it brings", () => {
	const brings = (scenario: typeof scenarios[number]) => {
		const feed = feedAt(scenario), effects = effectsOf(feed.spansh_dumps!, coverageOf(chainOf(feed)[0]));
		return (["month", "week", "day"] as const).map(tier => dayNames(effects[tier]!.brings!));
	};
	expect(brings("covered")).toEqual(["", "", ""]);
	expect(brings("later-gap")).toEqual(["Mar 15 and 16", "Mar 15 and 16", ""]);
	expect(brings("fresh")).toEqual(["Mar 19", "Mar 19", "Mar 19"]);
});
