import { expect, test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";
import { OutcomesCard } from "../src/next/backend/eddn-outcomes";
import { assess, FEED_STALE_SECONDS, remember, type History } from "../src/next/eddn-health";
import { readOutcomes, share, summarize, why } from "../src/next/eddn-outcomes";
import { parseExact, type EddnStatusFeed, type EddnWorker } from "../src/next/feeds";
import { handledOnly, kind, origin, outcomes, statusFeed, worker, type WorkerState } from "./eddn-fixtures";

const now = origin * 1000;
/** A history of its own, because the page's is shared by every test in the process. */
const seen = (workers: EddnWorker[] = []) => remember(new Map() as History, workers);
const text = (markup: string) => markup.replace(/<[^>]+>/g, " ").replaceAll("&#x27;", "'").replaceAll("&lt;", "<").replaceAll("&gt;", ">").replace(/\s+/g, " ");
const card = (feed?: EddnStatusFeed, { error, at = now }: { error?: string; at?: number } = {}) =>
	renderToStaticMarkup(<OutcomesCard result={assess(seen(feed?.workers), { feed, error, now: at })} />);
const show = (column: unknown, extra: WorkerState = {}) => card(statusFeed([worker({ ...extra, outcomes: column })]));
const ready = (column: unknown) => {
	const { outcomes: value, unavailable } = readOutcomes(column);
	if (!value) throw new Error(unavailable);
	return value;
};
const groups = (column: unknown) => Object.fromEntries(ready(column).groups.map(({ label, count }) => [label, count]));

test("messages are grouped in plain words and lead with whether anything is wrong", () => {
	expect(groups(outcomes())).toEqual({
		Handled: 990_000n, "Not for live data": 4988n, Unsupported: 4500n, "Waiting for a known system": 500n, Rejected: 12n,
	});
	const shown = text(show(outcomes()));
	expect(shown).toContain("12 messages were rejected and need a look. 4,500 messages are of a kind Edda cannot use yet. 500 messages wait until Edda knows their system.");
	expect(shown).toContain("5,012 messages (12 MiB) are kept for a later replay and are not lost.");
	expect(shown).not.toContain("can discard");
	expect(shown).not.toMatch(/dropped|As of the last report|Not in these totals|may be missing/);

	const normal = summarize(ready(outcomes({ counts: { rejected: 0 }, held: 5000 })));
	expect(normal).toMatchObject({ headline: "Nothing is wrong here: no message was rejected.", attention: false });
	expect(summarize(ready(outcomes({ counts: { ...handledOnly, rejected: 1 }, held: 1 })))).toMatchObject({
		headline: "1 message was rejected and needs a look.", rest: "", attention: true, kept: "1 message (12 MiB) is kept for a later replay and is not lost.",
	});
});

test("only rejected messages are marked, and not by color alone", () => {
	expect(show(outcomes())).toContain("outcome-warning");
	expect(show(outcomes({ counts: { rejected: 0 } }))).not.toContain("outcome-warning");
	// The kinds that need a look come first, and the rest keep the worker's order.
	const rows = text(show(outcomes())).split("Last seen")[1];
	expect(["Scan", "codexentry/1", "CodexEntry", "commodity/3"].map(name => rows.indexOf(name)).every((at, index, all) => at > (all[index - 1] ?? 0))).toBe(true);
});

test("the warning ends once no rejected message is kept", () => {
	const rejected = (held: number, rest: object = {}) => outcomes({ kinds: [kind(), kind({ classification: "rejected", messages: 12, held })], ...rest });
	expect(summarize(ready(rejected(3)))).toMatchObject({ headline: "3 messages were rejected and need a look.", attention: true });
	expect(text(show(rejected(3)))).toContain("replay --classification rejected lists their errors");
	for (const column of [rejected(0), rejected(12, { held: 0 })]) {
		expect(summarize(ready(column))).toMatchObject({ headline: "Nothing is wrong here: no rejected message needs a look any longer.", attention: false });
		expect(show(column)).not.toMatch(/outcome-warning|lists their errors/);
		expect(groups(column).Rejected).toBe(12n);
	}
	// A full list that ends with kept messages may omit a rejected kind. One that reaches a kind without any cannot.
	const full = (last: number) => Array.from({ length: 64 }, (_, index) => kind({ schema: `fixture-${index}/1`, held: index < 63 ? 100 : last }));
	expect(summarize(ready(outcomes({ kinds: full(1) }))).attention).toBe(true);
	expect(summarize(ready(outcomes({ kinds: full(0) }))).attention).toBe(false);
});

test("a worker with nothing unhandled says so and lists no unhandled kinds", () => {
	const shown = text(show(outcomes({ counts: handledOnly, held: 0, held_bytes: 0, kinds: [kind({ classification: "applied", held: 0 })] })));
	expect(shown).toContain("Nothing is wrong here: every message was handled or is not for live data.");
	expect(shown).not.toMatch(/Unhandled kinds|are kept for|cannot use yet\. \d|can discard/);
	const empty = text(show(outcomes({
		tracked_from: null, held: 0, held_bytes: 0, kinds: [], counts: { ...handledOnly, applied: 0, duplicate: 0, ignored: 0, test_message: 0, ignored_outside_scope: 0 },
	})));
	expect(empty).toContain("No outcome has been recorded yet.");
	expect(empty).not.toContain("Nothing is wrong");
	expect(empty).not.toContain("%");
	expect(shown).not.toContain(" 0%");
});

test("totals that cannot be read say why and show no figures", () => {
	const { counts, ...rest } = outcomes();
	const { rejected: _, ...incomplete } = counts!;
	const cases: [unknown, string][] = [
		[undefined, "Apply migration 0061"],
		[null, "The worker publishes no outcome totals."],
		[outcomes({ version: 2 }), "in version 2, which this page does not know"],
		...[{}, [], "x", 7, true, { spool: { bytes: 1 } }, outcomes({ version: undefined }), rest, { ...rest, counts: null }, { ...rest, counts: [] },
			{ ...rest, counts: incomplete }, outcomes({ counts: { applied: -1 } }), outcomes({ counts: { applied: "many" } }),
			outcomes({ counts: { applied: { toString: 1 } as never } }), outcomes({ held: undefined }), outcomes({ held_bytes: 1.5 }),
			outcomes({ untracked: null as never }), outcomes({ kinds: undefined }), outcomes({ kinds: {} as never }), outcomes({ kinds: [null as never] }),
			outcomes({ kinds: [kind({ messages: "x" })] }), outcomes({ kinds: [kind({ classification: null as never })] }),
		].map((value): [unknown, string] => [value, "not in a form this page can read"]),
	];
	for (const [column, reason] of cases) {
		expect(readOutcomes(column).unavailable).toContain(reason);
		const shown = text(show(column));
		expect(shown).toContain("Unavailable.");
		expect(shown).toContain(reason);
		expect(shown.replace(/migration 0061|version 2/, "")).not.toMatch(/\d/);
	}
});

test("without a worker the card points to the health card instead of repeating it", () => {
	expect(text(card())).toContain("Waiting for the first status report.");
	for (const shown of [card(undefined, { error: "Feed unavailable" }), card(statusFeed([])), ...["not_configured", "migration_required", "no_worker_status"].map(status => card({ status }))]) {
		expect(text(shown)).toContain("Unavailable. There is no worker status to read. EDDN capture health, above, says why.");
		expect(shown).not.toContain("<dl");
	}
});

test("an old report keeps its figures and says when they are from", () => {
	for (const shown of [show(outcomes(), { sampleAge: 720 }),
		card(statusFeed([worker({ outcomes: outcomes() })]), { error: "Feed unavailable", at: now + (FEED_STALE_SECONDS + 1) * 1000 })]) {
		expect(text(shown)).toMatch(/As of the last report, (12 minutes|36 seconds) ago/);
		expect(text(shown)).toContain("990,000");
	}
	expect(text(card(statusFeed([worker({ outcomes: outcomes() })]), { error: "Feed unavailable", at: now + FEED_STALE_SECONDS * 1000 }))).not.toContain("As of");
});

test("large numbers and strings are exact", () => {
	const column = parseExact(`{"version":1,"tracked_from":"9007199254740993","untracked":9007199254740995,"held":"7","held_bytes":9007199254740993,
		"counts":${JSON.stringify({ ...outcomes({ counts: handledOnly }).counts, applied: 0 }).replace('"applied":0', '"applied":9007199254740993')},"kinds":[]}`);
	expect(ready(column)).toMatchObject({ trackedFrom: 9007199254740993n, untracked: 9007199254740995n, held: 7n });
	expect(groups(column).Handled).toBe(9007199254740993n + 290_000n);
	expect(text(show(column))).toContain("Not in these totals: 9,007,199,254,740,995 messages in the spool without a recorded outcome.");
	expect(ready(outcomes({ version: "1" })).total).toBe(1_000_000n);
});

test("a small share never reads as none, and a large one never as all", () => {
	expect(share(1n, 1_000_000n)).toBe("under 0.1%");
	expect(share(999_999n, 1_000_000n)).toBe("99.9%");
	expect([share(0n, 5n), share(0n, 0n), share(5n, 5n)]).toEqual(["0%", "0%", "100%"]);
	expect(show(outcomes()).match(/<span class="outcome-(?!key)[^>]*style/g)).toHaveLength(5);
});

test("a full list of kinds may be incomplete and never changes a total", () => {
	const kinds = (count: number) => Array.from({ length: count }, (_, index) => kind({ schema: `fixture-${index}/1`, messages: 1_000_000, held: 1_000_000 }));
	const full = outcomes({ kinds: kinds(64) });
	expect(groups(full)).toEqual(groups(outcomes()));
	expect(summarize(ready(full))).toEqual(summarize(ready(outcomes())));
	expect(text(show(full))).toContain("The worker lists at most 64 kinds, those with the most kept messages, so some may be missing here.");
	expect(text(show(outcomes({ kinds: kinds(63) })))).not.toContain("may be missing");
	// Discarded messages leave no held kind, so a full list can omit every unhandled one.
	expect(text(show(outcomes({ kinds: [kind({ classification: "applied" })] })))).toContain("The worker's list of kinds does not include them.");
});

test("fewer messages may be kept than were not handled", () => {
	expect(summarize(ready(outcomes({ held: 40 }))).kept)
		.toBe("40 messages (12 MiB) are kept for a later replay and are not lost. Some unhandled messages are no longer kept; an operator can discard them.");
	const none = summarize(ready(outcomes({ held: 0, held_bytes: 0 }))).kept;
	expect(none).toContain("None of these is kept");
	expect(none).not.toContain("not lost");
});

test("names, reasons and classes this page does not know appear verbatim", () => {
	const error = `bad <value> ${"x".repeat(244)}`;
	const markup = show(outcomes({
		counts: { merged: 7, retired: 0, constructor: 3 },
		kinds: [kind({ schema: null, event: null }), kind({ schema: "(other)", event: null }),
			kind({ classification: "rejected", reason: error }), kind({ classification: "merged", reason: "twin_message" })],
	}));
	const shown = text(markup);
	expect(markup).not.toContain("<value>");
	expect(shown).toContain(`Rejected: ${error}`);
	expect(shown).toContain("merged: twin_message");
	expect(shown).toContain("Other kinds — Unsupported schema");
	expect(shown).toContain("— — Unsupported schema");
	expect(shown).toContain("10 messages have an outcome this page does not know.");
	expect(groups(outcomes({ counts: { merged: 7, retired: 0 } }))).toMatchObject({ merged: 7n, Handled: 990_000n });
	expect(groups(outcomes({ counts: { retired: 0 } }))).not.toHaveProperty("retired");
	expect(summarize(ready(outcomes({ counts: { ...handledOnly, merged: 7 } }))).headline).toBe("No message was rejected.");
	expect(why({ classification: "ignored", reason: "older_observation" })).toBe("Nothing to store: older than what is stored");
	expect(why({ classification: "deferred_unlocated_or_ambiguous", reason: "outcome_unknown" })).toContain("a replay settles it");
	expect(why({ classification: "ignored", reason: "new_reason" })).toBe("Nothing to store: new_reason");
});

test("handled kinds and raw class names stay behind the disclosure", () => {
	const [open, details] = show(outcomes()).split("<details>");
	expect(text(open)).not.toContain("FSDJump");
	expect(text(details)).toContain("FSDJump");
	expect(text(details)).toContain("deferred_unlocated_or_ambiguous");
	expect(text(open)).not.toContain("deferred_unlocated_or_ambiguous");
});

test("the card describes the worker that the health card shows, by name when several are live", () => {
	const healthy = worker({ host: "worker-a", outcomes: outcomes({ counts: handledOnly }) });
	const failing = worker({ host: "worker-b", savedAge: 600, outcomes: outcomes({ counts: { rejected: 77 }, kinds: [kind({ classification: "rejected", messages: 77, held: 77 })] }) });
	const feed = statusFeed([healthy, failing]);
	const result = assess(seen(feed.workers), { feed, now });
	expect(result.worker?.host).toBe("worker-b");
	const shown = text(card(feed));
	expect(shown).toContain("Showing worker-b:/spool , the same worker as above.");
	expect(shown).toContain("77 messages were rejected");
	expect(text(card(statusFeed([healthy])))).not.toContain("Showing");
});

test("health is still judged when the worker runs without a quota", () => {
	const feed = statusFeed([worker({ outcomes: outcomes({ spool: { bytes: 450, quota_bytes: null, file_bytes: 4096, oldest_sequence: null, oldest_at: null } }) })]);
	const result = assess(seen(feed.workers), { feed, now });
	expect(result.verdict).toBe("healthy");
	expect(result.spool).toBeUndefined();
	expect(text(card(feed))).toContain("990,000");
});
