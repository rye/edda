import { expect, test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";
import { duration, QueryPerformance } from "../src/next/backend/query-performance";
import type { QueryPerformanceFeed, QueryReport } from "../src/next/feeds";
import { feedFixtures } from "./next-fixtures";

const fixture = () => feedFixtures()["query-performance"] as QueryPerformanceFeed & { report: QueryReport };
const render = (data?: QueryPerformanceFeed, status?: string) =>
	renderToStaticMarkup(<QueryPerformance data={data} status={status} />);
const withCollector = (collector: Partial<QueryReport["collector"]>) => {
	const data = fixture();
	Object.assign(data.report.collector, collector);
	return render(data);
};

test("findings name the statement, its evidence and the next step", () => {
	const html = render(fixture());
	for (const text of [
		"Slow statement", "12 completed calls took 2.5 s on average.", "Read fewer blocks with a narrower index.",
		"-9007199254740993", "mean</dt><dd>2.5 s", "read share</dt><dd>90%", "toplevel</dt><dd>true",
		"Unused index", "edda_galaxy.synthetic_index", "index size</dt><dd>1 MiB", "Critical 1", "Info 0", "times opened</dt><dd>4",
	]) expect(html).toContain(text);
	expect(html.match(/<code>SELECT name\s+FROM edda_galaxy\.synthetic WHERE id = \$1<\/code>/g)).toHaveLength(2);
});

test("statements show their cost, origin and a plan labeled as an estimate", () => {
	const html = render(fixture());
	for (const text of [
		"60%", "nested", "edda-synthetic · seen running for 4.1 s", "Component not seen", "Estimated plan from", "not measurements",
		"using <code>synthetic_index</code>", "index condition: <code>(id = $1)</code>", "The statement&#x27;s parameter types are unknown.",
	]) expect(html).toContain(text);
	expect(html).not.toContain("ad hoc");
});

test("a feed without a report says what is missing", () => {
	expect(render()).toContain("Loading…");
	expect(render({ status: "migration_required" })).toContain("Run edda-galaxy-sync migrate");
	expect(render({ status: "permission_required" })).toContain("SELECT on its query_* tables");
	for (const status of ["migration_required", "permission_required", "unavailable"]) {
		expect(render({ status })).not.toContain("No open findings");
	}
});

test("every collector state but a healthy one explains itself", () => {
	expect(withCollector({})).not.toContain('role="note"');
	for (const state of ["never_ran", "starting", "extension_missing", "extension_outdated", "not_preloaded", "permission_denied"]) {
		expect(withCollector({ state })).toContain('role="note"');
	}
	expect(withCollector({ state: "permission_denied" })).toContain("EXECUTE on the function pg_stat_statements(boolean)");
});

test("a collector that stopped is not described by its last state", () => {
	expect(withCollector({ age_seconds: 900 })).not.toContain("last reported");
	for (const state of ["collecting", "starting", "extension_missing"]) {
		const html = withCollector({ state, age_seconds: 7200 });
		expect(html).toContain("The collector last reported 2 h ago.");
		expect(html).not.toContain("first window");
	}
});

test("an unmeasured period is not reported as clean", () => {
	const data = fixture();
	data.report.findings = [];
	expect(render(data)).toContain("No open findings.");
	data.report.finding_counts = { critical: 0, warning: 0, info: 0 };
	const { collector } = data.report;
	for (const [change, text] of [
		[{ state: "extension_missing" }, "Statements are not being judged right now."],
		[{ state: "starting" }, "Statements are not being judged right now."],
		[{ age_seconds: 36_000 }, "No findings were open when the collector last reported, 10 h ago."],
		[{ skipped_rules: ["regression", "unused_index"] }, "Not judged: Slower than usual, Unused index."],
	] as const) {
		data.report.collector = { ...collector, ...change, skipped_rules: [..."skipped_rules" in change ? change.skipped_rules : []] };
		expect(render(data)).toContain(text);
		expect(render(data)).not.toContain("No open findings.<");
	}
	data.report.collector = collector;
	expect(render(data)).toContain("No open findings.<");
	data.report.windows = 0;
	expect(render(data)).toContain("Nothing has been measured yet.");
	expect(render(data)).not.toContain("No open findings.");
});

test("durations keep a readable unit", () => {
	expect([null, .25, 42.4, 1500, 90_000, 7_200_000].map(duration)).toEqual(["—", "0.25 ms", "42 ms", "1.5 s", "1.5 min", "2 h"]);
});
