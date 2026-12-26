import { expect, test } from "bun:test";
import { coverageAt, coverageOf, day, dayNames, earlier, headline, lastCutoff, lastDays, lostCount, lostDays, lostNames, lostSentence, piecesOf, windowName } from "../src/next/coverage-days";
import type { GenerationBounds, SpanshCoverage } from "../src/next/feeds";

const at = (text: string) => Date.parse(text);
const now = at("2026-03-20T12:00:00Z");
const cutoff = (date: string) => `2026-${date}T22:00:00Z`;
/** A dump ends a minute before its cutoff, as real ones do. */
const dump = (kind: string, end: string, start?: string, complete = true): GenerationBounds => ({
	artifact: `${kind}-${end}`, kind, complete, nominal_cutoff: cutoff(end), window_start: start ? cutoff(start) : null, effective_cutoff: complete ? `2026-${end}T21:59:00Z` : null,
});
const chain = (until: string, generations: GenerationBounds[], extra: Partial<NonNullable<SpanshCoverage["chain"]>> = {}): SpanshCoverage => ({
	generations, chain: { anchor: null, baseline_status: "unanchored", continuous_since: null, covered_until: `2026-${until}T21:59:00Z`, gaps: [], ...extra },
});
const gap = (from: string, until: string) => ({ from: `2026-${from}T21:59:00Z`, until: cutoff(until) });
const states = (coverage: SpanshCoverage, time = now) => lastDays(coverage, time).map(({ state }) => state);
const before = (coverage: SpanshCoverage, time = now) => earlier(coverageAt(coverage, time)!, lastDays(coverage, time)[0].end - day);

test("a full dump covers every day before its end, and later dumps the rest", () => {
	const coverage = chain("03-19", [dump("full", "03-12"), dump("week", "03-19", "03-12")], { baseline_status: "anchored", continuous_since: cutoff("03-12") });
	const days = lastDays(coverage, now);
	expect(days).toHaveLength(30);
	expect(new Date(days[29].end).toISOString()).toBe("2026-03-19T22:00:00.000Z");
	expect(new Set(days.map(({ state }) => state))).toEqual(new Set(["covered"]));
	expect([days[0].by, days[29].by]).toEqual([["full"], ["week"]]);
	expect(headline(days)).toBe("The last 30 days are fully covered");
	expect(before(coverage)).toMatchObject({ state: "covered", text: "Everything before Feb 18 is covered by the full import." });
	expect(piecesOf(coverageOf(coverage)!)).toEqual([{ start: undefined, end: at("2026-03-19T21:59:00Z") }]);
});

test("a gap after a full dump leaves only the gap missing", () => {
	const full = dump("full", "03-14");
	const coverage = chain("03-19", [full, dump("day", "03-17", "03-16"), dump("day", "03-18", "03-17"), dump("day", "03-19", "03-18")], {
		// The chain is no longer anchored, but the full dump is still there.
		anchor: { artifact: full.artifact, cutoff: full.nominal_cutoff, observed_data_cutoff: full.effective_cutoff }, continuous_since: cutoff("03-16"), gaps: [gap("03-14", "03-16")],
	});
	for (const one of [coverage, { ...coverage, generations: coverage.generations!.slice(1) }]) {
		const days = lastDays(one, now);
		expect(headline(days)).toBe("2 days are missing: Mar 15 and 16");
		expect(days.filter(({ state }) => state === "covered")).toHaveLength(28);
		expect(before(one).state).toBe("covered");
		expect(piecesOf(coverageOf(one)!).map(({ start }) => start === undefined)).toEqual([true, false]);
	}
});

test("a gap that a later full dump filled is not missing", () => {
	const coverage = chain("03-19", [dump("full", "03-19")], { gaps: [gap("03-01", "03-05")] });
	expect(new Set(states(coverage))).toEqual(new Set(["covered"]));
});

test("without a full dump nobody claims the time before the first import", () => {
	const month = chain("03-19", [dump("month", "03-19", "02-17")], { continuous_since: cutoff("02-17") });
	expect(headline(lastDays(month, now))).toBe("The last 30 days are fully covered");
	expect(before(month)).toMatchObject({ state: "open", text: "Nothing before Feb 18 is covered. No full import is complete." });
	const longer = chain("03-19", [dump("month", "03-18", "02-16"), dump("day", "03-19", "03-18")], { continuous_since: cutoff("02-16") });
	expect(before(longer).text).toBe("Feb 17 is covered. Nothing before Feb 17 is covered. No full import is complete.");
	const week = chain("03-19", [dump("full", "02-01", undefined, false), dump("week", "03-19", "03-12")], { continuous_since: cutoff("03-12") });
	expect(headline(lastDays(week, now))).toBe("23 days are missing: Feb 18 to Mar 12");
});

test("the day that ended last gets a day of grace, and is missing after that", () => {
	const coverage = chain("03-18", [dump("full", "03-18")], { baseline_status: "anchored" });
	const days = lastDays(coverage, now);
	expect(headline(days)).toBe("The last 30 days are fully covered");
	expect(new Date(days[29].end).toISOString()).toBe("2026-03-18T22:00:00.000Z");
	expect(headline(lastDays(coverage, at("2026-03-20T22:00:00Z")))).toBe("1 day is missing: Mar 19");
	expect(headline(lastDays(coverage, at("2026-06-20T12:00:00Z")))).toBe("None of the last 30 days are covered");
	expect(states(coverage, at("2026-03-20T21:59:59Z"))).not.toContain("missing");
});

test("part of a day and an accepted gap are missing all the same", () => {
	const part = chain("03-19", [], { anchor: { artifact: "full", cutoff: "2026-03-10T10:00:00Z" }, gaps: [{ from: "2026-03-10T10:00:00Z", until: "2026-03-10T18:00:00Z" }] });
	expect(headline(lastDays(part, now))).toBe("Part of 1 day is missing: Mar 10");
	const accepted = { ...chain("03-19", [dump("full", "03-08"), dump("day", "03-19", "03-18")], { gaps: [gap("03-08", "03-09")] }), accepted_gaps: [{ start: cutoff("03-08"), end: cutoff("03-09") }] };
	expect(lastDays(accepted, now).filter(({ accepted }) => accepted).map(({ state }) => state)).toEqual(["missing"]);
});

test("nothing is known without a chain", () => {
	expect(lastDays({}, now)).toEqual([]);
	expect(headline([])).toBe("Coverage is unknown");
	expect(coverageOf(undefined)).toBeUndefined();
});

test("days are named by the date on which they end", () => {
	expect(new Date(lastCutoff(at("2026-03-20T21:59:59Z"))).toISOString()).toBe("2026-03-19T22:00:00.000Z");
	expect(new Date(lastCutoff(at("2026-03-20T22:00:00Z"))).toISOString()).toBe("2026-03-20T22:00:00.000Z");
	expect(windowName(at(cutoff("02-17")), at(cutoff("03-19")))).toBe("Feb 18 to Mar 19");
	expect(windowName(at(cutoff("03-18")), at(cutoff("03-19")))).toBe("Mar 19");
	const ends = (...dates: string[]) => dates.map(date => at(cutoff(date)));
	expect(dayNames(ends("03-03", "03-09", "03-14", "03-15", "03-16"))).toBe("Mar 3, 9 and 14 to 16");
	expect(dayNames(ends("02-28", "03-01", "03-02"))).toBe("Feb 28 to Mar 2");
	expect(lostNames(lostDays([[at("2026-03-14T21:59:00Z"), at(cutoff("03-16"))]]))).toBe("Mar 15 and 16");
});

test("the time before the 30 days does not count as covered up to them when coverage ended earlier", () => {
	const month = chain("02-10", [dump("month", "02-10", "01-11")]);
	expect(before(month).text).toBe("Jan 12 to Feb 10 are covered. Feb 11 to 16 are missing. Nothing before Jan 12 is covered. No full import is complete.");
	const full = chain("02-10", [dump("full", "02-10")], { baseline_status: "anchored" });
	expect(before(full)).toMatchObject({ state: "missing", text: "Before Feb 17, 6 days are missing: Feb 11 to 16. The full import covers everything up to Feb 10." });
});

const span = (from: string, until: string): [number, number] => [at(`2026-${from}:00Z`), at(`2026-${until}:00Z`)];

test("missing time is named as whole days and parts of days", () => {
	// 24 minutes across the end of a day are part of both.
	const short = lostDays([span("03-14T21:48", "03-14T22:12")]);
	expect([lostNames(short), lostCount(short), lostSentence(short)]).toEqual(["part of Mar 14 and 15", "Part of 2 days is missing: Mar 14 and 15", "Part of Mar 14 and 15 is missing"]);
	const long = lostDays([span("03-14T21:59", "03-17T04:00")]);
	expect([lostNames(long), lostCount(long), lostSentence(long)]).toEqual(["Mar 15 and 16, and part of Mar 17", "2 days are missing: Mar 15 and 16, and part of Mar 17", "Mar 15 and 16, and part of Mar 17 are missing"]);
	// Two outages can take a whole day.
	expect(lostNames(lostDays([span("03-14T22:00", "03-15T12:00"), span("03-15T12:20", "03-15T22:00")]))).toBe("Mar 15");
	// The boxes show the shortest reported gap as well.
	const coverage = chain("03-19", [dump("full", "03-01")], { gaps: [{ from: "2026-03-14T21:58:00Z", until: "2026-03-14T22:03:00Z" }] });
	expect(headline(lastDays(coverage, now))).toBe("Part of 2 days is missing: Mar 14 and 15");
});

test("the state of the baseline hides no reported gap", () => {
	const gaps = [gap("03-10", "03-12")];
	for (const generations of [[dump("full", "03-01")], []]) for (const continuous_since of [cutoff("03-01"), null]) {
		expect(headline(lastDays(chain("03-19", generations, { baseline_status: "anchored", continuous_since, gaps }), now))).toBe("2 days are missing: Mar 11 and 12");
	}
});

test("a full dump covers only up to its measured end", () => {
	// Nobody knows the end of the later one.
	const unmeasured = { ...dump("full", "03-15"), effective_cutoff: null };
	const coverage = chain("03-19", [dump("full", "03-01"), unmeasured], { gaps: [gap("03-10", "03-12")] });
	expect(coverageOf(coverage)!.full).toBe(at("2026-03-01T21:59:00Z"));
	expect(headline(lastDays(coverage, now))).toBe("2 days are missing: Mar 11 and 12");
	expect(coverageOf(chain("03-19", [unmeasured, dump("day", "03-19", "03-18")]))!.full).toBeUndefined();
	// The newest report in the dump is older than its cutoff.
	const anchor = { artifact: "full", cutoff: cutoff("03-15"), observed_data_cutoff: "2026-03-10T21:59:00Z" };
	expect(headline(lastDays(chain("03-19", [], { anchor, gaps: [gap("03-10", "03-12")] }), now))).toBe("2 days are missing: Mar 11 and 12");
});

test("a day may end up to an hour early, and not more", () => {
	const until = (time: string) => { const coverage = chain("03-19", [dump("full", "03-01")]); coverage.chain!.covered_until = `2026-03-18T${time}:00Z`; return coverage; };
	const next = at("2026-03-20T22:00:00Z");
	expect(headline(lastDays(until("21:05"), next))).toBe("1 day is missing: Mar 19");
	expect(headline(lastDays(until("20:30"), next))).toBe("1 day is missing: Mar 19, and part of Mar 18");
	expect(headline(lastDays(until("11:00"), next))).toBe("1 day is missing: Mar 19, and part of Mar 18");
});

test("the run is in the time zone it was asked for", () => {
	if (process.env.EDD_TEST_ZONE) expect(new Date(now).getTimezoneOffset()).not.toBe(0);
	expect(Intl.DateTimeFormat().resolvedOptions().timeZone).toBe(process.env.EDD_TEST_ZONE ?? Intl.DateTimeFormat().resolvedOptions().timeZone);
});
