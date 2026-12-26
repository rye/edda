import { expect, test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";
import { OutcomesCard } from "../src/next/backend/eddn-outcomes";
import { assess, FEED_STALE_SECONDS, remember, type History } from "../src/next/eddn-health";
import { readOutcomes, share, summarize, why } from "../src/next/eddn-outcomes";
import { parseExact, type EddnOutcomes, type EddnStatusFeed, type EddnWorker } from "../src/next/feeds";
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
const rejection = (held: number, messages = held) => kind({ schema: "journal/1", event: "Scan", classification: "rejected", messages, held });
const without = (classification: string) => outcomes().kinds!.filter(kind => kind.classification !== classification);
const groups = (column: unknown) => Object.fromEntries(ready(column).groups.map(({ label, count }) => [label, count]));

test("messages are grouped in plain words and lead with whether anything is wrong", () => {
	expect(groups(outcomes())).toEqual({
		Handled: 990_000n, "Not for live data": 4988n, Unsupported: 4500n, "Waiting for a known system": 500n, Rejected: 12n,
	});
	const shown = text(show(outcomes()));
	expect(shown).toContain("12 messages were rejected and need a look. 4,500 messages were of a kind Eddington could not use on arrival. 500 messages could not be tied to a known system, or have no certain outcome.");
	expect(shown).toContain("5,012 messages (12 MiB) are kept, not lost. They stay until a replay, for example after Eddington gains support for their kind.");
	expect(shown).not.toContain("no longer kept");
	expect(shown).not.toMatch(/dropped|As of the last report|Not in these totals|may be missing/);

	const normal = summarize(ready(outcomes({ counts: { rejected: 0 }, held: 5000, kinds: without("rejected") })));
	expect(normal).toMatchObject({ headline: "Nothing is wrong here: no message was rejected.", attention: false });
	expect(summarize(ready(outcomes({ counts: { ...handledOnly, rejected: 1 }, held: 1, kinds: [rejection(1)] })))).toMatchObject({
		headline: "1 message was rejected and needs a look.", rest: "", attention: true, kept: "1 message (12 MiB) is kept, not lost. It stays until a replay, for example after Eddington gains support for its kind.",
	});
});

test("system conflicts count as handled, and a worker without that class has none", () => {
	expect(outcomes().counts).not.toHaveProperty("identity_conflict");
	expect(groups(outcomes({ counts: { identity_conflict: 7 } })).Handled).toBe(990_007n);
	const conflict = kind({ schema: "fsssignaldiscovered/1", event: "FSSSignalDiscovered", classification: "identity_conflict", messages: 7, held: 0 });
	const shown = show(outcomes({ counts: { ...handledOnly, identity_conflict: 7 }, held: 0, kinds: [conflict] }));
	expect(text(shown)).toContain("FSSSignalDiscovered fsssignaldiscovered/1 Skipped because system details conflict");
	expect(shown).not.toMatch(/data-warning|Kinds that could not be used/);
});

test("the ingest report explains a location mismatch without displaying raw errors", () => {
	const column = outcomes({ kinds: [{ ...rejection(1), reason: "position_address_mismatch" }] });
	expect(text(show(column))).toContain("Rejected: the coordinates fall outside the region encoded by the system address");
});

test("only rejected messages are marked, and not by color alone", () => {
	expect(show(outcomes())).toContain("data-warning");
	expect(show(outcomes({ counts: { rejected: 0 }, kinds: without("rejected") }))).not.toContain("data-warning");
	// The kinds that need a look come first, and the rest keep the worker's order.
	const rows = text(show(outcomes())).split("Kept Last seen")[1];
	expect(["Scan", "Not given codexentry/1", "CodexEntry", "Not given commodity/3"].map(name => rows.indexOf(name)).every((at, index, all) => at > (all[index - 1] ?? 0))).toBe(true);
});

test("the warning covers exactly the rejected messages that are still kept", () => {
	const column = (held: number, rest: Partial<EddnOutcomes> = {}) => outcomes({ kinds: [kind(), rejection(held, 12)], held: 100 + held, ...rest });
	expect(summarize(ready(column(3)))).toMatchObject({ headline: "3 messages were rejected and need a look.", attention: true });
	expect(text(show(column(3)))).toContain("To list the errors of rejected messages, run eddington galaxy --root <spool> replay --errors");
	// The total keeps discarded messages.
	expect(summarize(ready(column(0)))).toMatchObject({ headline: "Nothing is wrong here: no rejected message is still kept.", attention: false });
	expect(show(column(0))).not.toMatch(/data-warning|the errors of/);
	expect(groups(column(0)).Rejected).toBe(12n);
	// A repeated projection can reject a message that was counted as handled.
	for (const [counts, held, start] of [[handledOnly, 1, "1 message was"], [{ rejected: 2 }, 3, "3 messages were"],
		[{ ...handledOnly, applied: 0, duplicate: 0, ignored: 0, test_message: 0, ignored_outside_scope: 0 }, 2, "2 messages were"]] as const) {
		const value = outcomes({ counts, held, kinds: [rejection(held, 0)] });
		expect(summarize(ready(value)).headline).toStartWith(`${start} rejected and need`);
		expect(show(value)).toContain("data-warning");
	}
	const uncounted = summarize(ready(outcomes({ counts: handledOnly, held: 5, kinds: [kind({ messages: 0, held: 5 })] })));
	expect(uncounted).toMatchObject({ headline: "Nothing is wrong here: no message was rejected.", attention: false });
});

test("a full list warns of rejected messages it may omit, and only then", () => {
	const full = [...Array.from({ length: 63 }, (_, index) => kind({ schema: `fixture-${index}/1` })), rejection(3)];
	const read = (held: number, kinds = full) => summarize(ready(outcomes({ kinds, held })));
	expect(read(6303)).toMatchObject({ headline: "3 messages were rejected and need a look.", attention: true });
	expect(read(6304)).toMatchObject({ headline: "At least 3 messages were rejected and need a look.", attention: true });
	const none = [...full.slice(0, 63), kind({ schema: "last/1" })];
	expect(read(6400, none)).toMatchObject({ headline: "Nothing is wrong here: no rejected message is still kept.", attention: false });
	expect(read(6401, none).headline).toStartWith("Rejected messages may need a look.");
	expect(read(6401, none).attention).toBe(true);
});

test("a worker with nothing unhandled says so and lists no unhandled kinds", () => {
	const shown = text(show(outcomes({ counts: handledOnly, held: 0, held_bytes: 0, kinds: [kind({ classification: "applied", held: 0 })] })));
	expect(shown).toContain("Nothing is wrong here: every message with a recorded outcome was handled or is not for live data.");
	expect(shown).not.toMatch(/Kinds that could not be used|not lost|on arrival\. \d|still kept/);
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
		[undefined, "Run eddington galaxy migrate"],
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
		expect(shown.replace(/version 2/, "")).not.toMatch(/\d/);
	}
});

test("without a worker the card points to the health card instead of repeating it", () => {
	expect(text(card())).toContain("Waiting for the first status report.");
	for (const shown of [card(undefined, { error: "Feed unavailable" }), card(statusFeed([])), ...["not_configured", "migration_required", "no_worker_status"].map(status => card({ status }))]) {
		expect(text(shown)).toContain("Unavailable. No worker reports, so nobody knows. The top of this page says why.");
		expect(shown).not.toContain("<dl");
	}
});

test("each figure of a kind is in its own column", () => {
	const shown = text(show(outcomes({ kinds: [kind({ messages: 321, held: 123, last_at: "2026-01-02T03:04:05Z" })] })));
	expect(shown).toMatch(/Not given codexentry\/1 Unsupported schema 321 123 /);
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
	expect(show(outcomes()).match(/<span data-outcome="[^"]+" style/g)).toHaveLength(5);
});

test("a full list of kinds may be incomplete and never changes a total", () => {
	const kinds = (count: number) => Array.from({ length: count }, (_, index) => kind({ schema: `fixture-${index}/1`, messages: 1_000_000, held: 1_000_000 }));
	const full = outcomes({ kinds: kinds(64) });
	expect(groups(full)).toEqual(groups(outcomes()));
	const { rest, kept, unhandled } = summarize(ready(outcomes()));
	expect(summarize(ready(full))).toMatchObject({ rest, kept, unhandled });
	expect(text(show(full))).toContain("The worker lists at most 64 kinds, those with the most kept messages, so some may be missing here.");
	expect(text(show(outcomes({ kinds: kinds(63) })))).not.toContain("may be missing");
	// Discarded messages leave no held kind, so a full list can omit every unhandled one.
	expect(text(show(outcomes({ kinds: [kind({ classification: "applied" })] })))).toContain("The worker's list of kinds does not include them.");
});

test("fewer messages may be kept than were not handled", () => {
	expect(summarize(ready(outcomes({ held: 40 }))).kept)
		.toBe("40 messages (12 MiB) are kept, not lost. They stay until a replay, for example after Eddington gains support for their kind. Other unhandled messages are no longer kept, for example because an operator discarded them.");
	const none = summarize(ready(outcomes({ held: 0, held_bytes: 0 }))).kept;
	expect(none).toContain("No unhandled message is still kept");
	expect(none).not.toContain("not lost");
});

test("unknown rejection reasons stay private while other unknown categories remain visible", () => {
	const error = `bad <value> ${"x".repeat(244)}`;
	const markup = show(outcomes({
		counts: { merged: 7, retired: 0, constructor: 3 },
		kinds: [kind({ schema: null, event: null }), kind({ schema: "(other)", event: null }),
			kind({ classification: "rejected", reason: error }), kind({ classification: "merged", reason: "twin_message" })],
	}));
	const shown = text(markup);
	expect(markup).not.toContain("<value>");
	expect(shown).not.toContain(error);
	expect(shown).toContain("merged: twin_message");
	expect(shown).toContain("Not given Other kinds Unsupported schema");
	expect(shown).toContain("Not given Not given Unsupported schema");
	expect(shown).toContain("10 messages have an outcome this page does not know.");
	expect(groups(outcomes({ counts: { merged: 7, retired: 0 } }))).toMatchObject({ merged: 7n, Handled: 990_000n });
	expect(groups(outcomes({ counts: { retired: 0 } }))).not.toHaveProperty("retired");
	expect(summarize(ready(outcomes({ counts: { ...handledOnly, merged: 7 }, kinds: [] }))).headline).toBe("No message was rejected.");
	expect(why({ classification: "ignored", reason: "older_observation" })).toBe("Nothing to store: older than what is stored");
	expect(why({ classification: "ignored", reason: "station_not_loaded" })).toBe("Nothing to store: sent before the game had loaded the station");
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

test("retained errors have exact message numbers and safe explanations even outside the top kinds", () => {
	const row = {
		sequence: "9007199254740993", schema: "approachsettlement/1", event: "ApproachSettlement",
		recorded_at: "2026-01-02T03:04:05Z", reason: "position_address_mismatch",
	};
	const shown = text(show(outcomes({
		kinds: [], counts: handledOnly, rejections: { held: 3, sample: [row, { ...row, sequence: "1", reason: "raw private error" }] },
	})));
	expect(shown).toContain("3 messages were rejected and need a look");
	expect(shown).toContain("Showing 2 of 3 kept rejections");
	expect(shown).toContain("ApproachSettlement approachsettlement/1 the coordinates fall outside the region encoded by the system address");
	expect(shown).toContain("9007199254740993");
	expect(shown).toContain("Unclassified error");
	expect(shown).not.toContain("raw private error");
	expect(shown).toContain("replay --errors");
	expect(show(outcomes({ rejections: { held: 1, sample: [row] } }))).not.toContain("replay --errors");
	for (const rejections of [null, { held: 1, sample: [null] }, { held: 0, sample: [row] }]) {
		const old = text(show({ ...outcomes(), rejections }));
		expect(old).toContain("12 messages were rejected");
		expect(old).not.toContain("Why messages were rejected");
	}
});
