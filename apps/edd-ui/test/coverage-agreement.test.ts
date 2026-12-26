import { expect, test } from "bun:test";
import { importsFeed, scenarios } from "../preview/imports-fixtures";
import { effectsOf } from "../src/next/backend/dumps";
import { spanshAlerts } from "../src/next/backend/maintenance";
import { coverageAt, coverageOf, day, dayNames, earlier, headline, lastCutoff, lastDays, lostCount, lostDays, lostNames } from "../src/next/coverage-days";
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
			const days = lastDays(spansh!, now), older = earlier(coverageAt(spansh, now)!, days[0].end - day);
			const timeline = buildTimeline(feed, undefined, lastCutoff(now));
			const range: [number, number] = [days[0].end - day, days[29].end];
			const bars = barsOf(timeline, { segments: [], gaps: [], note: "" }, range, now, at => (at - range[0]) / day * 30).filter(({ row }) => row === "covered");
			const missing = days.filter(({ state }) => state !== "covered").map(({ end, state }) => ({ end, whole: state === "missing" }));
			const lost = lostDays(timeline.gaps.map(({ start, end }) => [start, end]));
			expect([...older.lost, ...missing].map(({ end, whole }) => [end, whole])).toEqual(lost.map(({ end, whole }) => [end, whole]));
			const green = bars.filter(({ look }) => look === "covered"), red = bars.filter(({ look }) => look === "missing");
			for (const { end, state } of days) {
				if (state !== "missing") expect([end, green.some(bar => bar.start < end && bar.end > end - day)]).toEqual([end, true]);
				if (state !== "partial") expect([end, red.some(bar => bar.start < end - 2 * hour && bar.end > end - day + 2 * hour)]).toEqual([end, state === "missing"]);
			}
			const line = headline(days, older.lost), text = summary(timeline);
			if (missing.length === 30) expect(line).toContain("None");
			else expect(line).toContain(missing.some(({ whole }) => whole) ? lostNames(missing) : missing.length ? dayNames(missing.map(({ end }) => end)) : older.lost.length ? "older days are missing" : "fully covered");
			if (older.lost.length) expect(older.state).not.toBe("covered");
			for (const { end } of older.lost.slice(-1)) expect(older.text).toContain(dayNames([end]).split(" ")[1]);
			// The sentence can say more, about the time before the first import.
			if (!lost.length) expect(text).not.toMatch(/except|missing/);
			else if (scenario !== "short") for (const gap of timeline.gaps) for (const { end } of lostDays([[gap.start, gap.end]]).slice(-1)) expect(text).toMatch(new RegExp(`\\b${dayNames([end]).split(" ")[1]}\\b`));
			for (const words of [line, text, older.text]) expect(words).not.toMatch(/\b0 days|except \.|: \.|: $|undefined|NaN/);
			// Status judges the same feed at the time of the report, and has its own words for a broken chain.
			const alert = spanshAlerts({ ...feed, sampled_at_unix: now / 1000 }).find(({ id }) => id === "gaps");
			if (scenario !== "broken") expect(alert?.title).toBe(lost.length ? lostCount(lost) : undefined);
		}
	});
}

test("what is missing at the end is missing everywhere", () => {
	const feed = feedAt("failed"), [spansh] = chainOf(feed);
	expect(headline(lastDays(spansh!, noon))).toBe("12 days are missing: Mar 6 to 9 and 11 to 18");
	const timeline = buildTimeline(feed, undefined, lastCutoff(noon));
	expect(summary(timeline)).toBe("Covered from the very beginning to Mar 10, except Mar 6 to 9. Mar 11 to 18 are missing.");
	expect(timeline.gaps.map(({ label }) => label)).toEqual(["Missing", "Missing"]);
	expect(spanshAlerts(feed).find(({ id }) => id === "gaps")?.title).toBe("12 days are missing: Mar 6 to 9 and 11 to 18");
});

test("days that are missing before the 30 are in the headline too", () => {
	const spansh = chainOf(feedAt("older-gap"))[0]!, days = lastDays(spansh, noon), older = earlier(coverageAt(spansh, noon)!, days[0].end - day);
	expect(headline(days, older.lost)).toBe("The last 30 days are covered, but older days are missing");
	expect(older.text).toBe("Before Feb 18, 3 days are missing: Feb 7 to 9. The full import covers everything up to Feb 6.");
});

test("missing parts of days are never called missing days", () => {
	const feed = feedAt("part"), days = lastDays(chainOf(feed)[0]!, noon);
	expect(headline(days)).toBe("Part of 3 days is missing: Mar 13, 14 and 16");
	expect(summary(buildTimeline(feed, undefined, lastCutoff(noon)))).toBe("Covered from the very beginning to Mar 19, except part of Mar 13, 14 and 16.");
	expect(spanshAlerts(feed).find(({ id }) => id === "gaps")?.title).toBe("Part of 3 days is missing: Mar 13, 14 and 16");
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
	// So does one that the schedule imports without a request.
	expect(effectsOf(dumps.map(dump => dump.tier === "month" ? { ...dump, state: "completed", progress: { phase: "importing" } } : dump), coverage).week!.refused).toBe(false);
	// When nothing reaches the end of coverage, nothing helps.
	const old = effectsOf(dumps, { ...coverage!, end: coverage!.end - 40 * day });
	expect((["month", "week", "day"] as const).map(tier => [old[tier]!.refused, old[tier]!.needs])).toEqual([[true, undefined], [true, undefined], [true, undefined]]);
});

test("a dump says which days it brings", () => {
	const brings = (scenario: typeof scenarios[number]) => {
		const feed = feedAt(scenario), effects = effectsOf(feed.spansh_dumps!, coverageOf(chainOf(feed)[0]));
		return (["month", "week", "day"] as const).map(tier => lostNames(effects[tier]!.brings!));
	};
	expect(brings("covered")).toEqual(["", "", ""]);
	expect(brings("later-gap")).toEqual(["Mar 15 and 16", "Mar 15 and 16", ""]);
	expect(brings("part")).toEqual(["part of Mar 13, 14 and 16", "part of Mar 13, 14 and 16", ""]);
	expect(brings("fresh")).toEqual(["Mar 19", "Mar 19", "Mar 19"]);
});
