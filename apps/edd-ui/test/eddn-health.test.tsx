import { describe, expect, test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";
import type { CaptureSnapshot } from "../src/next/capture-status";
import { HealthCard } from "../src/next/backend/eddn-health";
import { assess, duration, remember, workerKey, type History } from "../src/next/eddn-health";
import type { EddnWorker } from "../src/next/feeds";
import { origin, statusFeed, worker, type WorkerState } from "./eddn-fixtures";

const now = origin * 1000;
const observe = (states: WorkerState[]) => {
	const workers = states.map(worker);
	const history = workers.reduce((history, next) => remember(history, [next]), new Map() as History);
	return { history, feed: statusFeed([workers.at(-1)!]) };
};
/** Assesses the last state after observing each one in turn. */
const judge = (...states: WorkerState[]) => {
	const { history, feed } = observe(states);
	return assess(history, { feed, now });
};
/** Two reports 60 s apart with the given rates, ending with `pending` waiting. */
const moving = (pending: number, arrival: number, processing: number, extra: WorkerState = {}) => judge(
	{ ack: 1_000_000, pending: pending - (arrival - processing) * 60, ...extra },
	{ at: 60, ack: 1_000_000 + processing * 60, pending, ...extra },
);
const capture = (extra: Partial<CaptureSnapshot> = {}): CaptureSnapshot => ({
	running: true, connected: true, last_frame_at: null, channel_depth_bytes: 0, dropped_messages: 0,
	loss_events: 0, failed: false, last_error: null, restarts: 0, next_retry_at: null, ...extra,
});

test("a feed without a usable worker is unknown and says what to check", () => {
	for (const [status, text] of [["not_configured", "no database"], ["migration_required", "eddington galaxy migrate"],
		["no_worker_status", "No EDDN worker has reported"], ["unavailable", "can read edda_galaxy.eddn_worker_status"], ["busy", "not answering"]]) {
		const result = assess(new Map(), { feed: { status }, now });
		expect([status, result.verdict]).toEqual([status, "unknown"]);
		expect(result.reason).toContain(text);
	}
	expect(assess(new Map(), { now }).reason).toBe("Waiting for the first status report.");
	expect(assess(new Map(), { error: "Feed unavailable.", now }).reason).toContain("not answering");
	expect(assess(new Map(), { feed: statusFeed([]), now }).reason).toContain("No EDDN worker has reported");
	const { listener: _, ...silent } = worker();
	for (const listener of [undefined, null]) {
		const result = assess(new Map(), { feed: statusFeed([{ ...silent, listener }]), now });
		expect(result).toMatchObject({ verdict: "unknown", reason: expect.stringContaining("no listener report") });
	}
	for (const broken of [{ ack: "x" }, { captured_through: "1" }, { sample_age_seconds: null }] as unknown as Partial<EddnWorker>[]) {
		expect(assess(new Map(), { feed: statusFeed([{ ...worker(), ...broken }]), now }).verdict).toBe("unknown");
	}
});

test("a worker report is trusted up to 90 seconds", () => {
	for (const [sampleAge, verdict] of [[89, "healthy"], [90, "healthy"], [90.001, "unknown"], [91, "unknown"]] as const) {
		expect([sampleAge, judge({ sampleAge, savedAge: 95 }).verdict]).toEqual([sampleAge, verdict]);
	}
	expect(judge({ sampleAge: 720, savedAge: 721 }).reason)
		.toBe("The worker last reported 12 minutes ago, so the capture state is not known. It may have stopped.");
});

test("ages keep counting after a response, and an old response is not trusted", () => {
	const { history, feed } = observe([{ sampleAge: 70, savedAge: 71 }]);
	const at = (seconds: number) => assess(history, { feed, now: now + seconds * 1000 });
	expect(at(20)).toMatchObject({ verdict: "healthy", sampleAge: 90, savedAge: 91 });
	expect(at(21)).toMatchObject({ verdict: "unknown", reason: expect.stringContaining("worker last reported 91 seconds ago") });
	const fresh = observe([{}]);
	expect(assess(fresh.history, { feed: fresh.feed, error: "Feed unavailable.", now: now + 30_000 }).verdict).toBe("healthy");
	expect(assess(fresh.history, { feed: fresh.feed, error: "Feed unavailable.", now: now + 31_000 }))
		.toMatchObject({ verdict: "unknown", reason: expect.stringContaining("This page last received a status 31 seconds ago") });
	// A browser clock that steps back never makes a report younger.
	expect(at(-60)).toMatchObject({ sampleAge: 70 });
});

test("a resumed page checks before it calls an old response unknown", () => {
	const { history, feed } = observe([{}]);
	const later = now + 600_000;
	expect(assess(history, { feed, resumed: true, now: later })).toMatchObject({ verdict: "unknown", checking: true, stale: true, reason: "Waiting for a current status report." });
	expect(assess(history, { feed, now: later }).checking).toBeFalsy();
	expect(assess(history, { feed, resumed: true, error: "Feed unavailable.", now: later }).checking).toBeFalsy();
	expect(assess(history, { feed, resumed: true, now }).checking).toBeFalsy();
	expect(assess(new Map(), { feed: { status: "not_configured", received_at_ms: now }, resumed: true, now: later }).checking).toBeFalsy();
	expect(assess(new Map(), { now }).checking).toBe(true);
});

test("capture is not running once nothing was saved for over 120 seconds", () => {
	for (const [savedAge, verdict] of [[119, "healthy"], [120, "healthy"], [120.001, "not-capturing"], [121, "not-capturing"]] as const) {
		expect([savedAge, judge({ savedAge }).verdict]).toEqual([savedAge, verdict]);
	}
	const { reason } = judge({ savedAge: 600 });
	expect(reason).toContain("No message has been saved for 10 minutes.");
	expect(reason).toContain("game server maintenance also quiets EDDN");
});

test("a listener that never saved a message is judged by the earliest start this page saw", () => {
	expect(judge({ savedAge: null, listenerStarted: -115 })).toMatchObject({ verdict: "unknown", reason: expect.stringContaining("just connected") });
	expect(judge({ savedAge: null, listenerStarted: -116 })).toMatchObject({ verdict: "not-capturing", reason: expect.stringContaining("has not saved any message in the 2 minutes") });
	// A silent connection is replaced about every 120 s, and each one reports a new start.
	let history: History = new Map();
	const verdicts = Array.from({ length: 30 }, (_, poll) => {
		const at = poll * 15;
		const next = worker({ at, savedAge: null, ack: 1000, pending: 0, listenerStarted: Math.floor(at / 120) * 120 });
		history = remember(history, [next]);
		return assess(history, { feed: statusFeed([next]), now }).verdict;
	});
	expect(verdicts.indexOf("not-capturing")).toBe(8);
	expect(verdicts.lastIndexOf("unknown")).toBe(7);
	// A rising count proves that messages are being saved after all.
	const saved = worker({ at: 450, savedAge: null, ack: 1000, pending: 400, listenerStarted: 420 });
	expect(assess(remember(history, [saved]), { feed: statusFeed([saved]), now })).toMatchObject({ verdict: "healthy", savedBound: "under" });
});

test("a hosted capture failure decides the verdict unless messages are still being saved, and expires", () => {
	const failed = capture({ failed: true, last_error: "queue quota reached" });
	const reason = "Capture on this server failed: queue quota reached.";
	const saving = observe([{}]);
	expect(assess(saving.history, { feed: saving.feed, capture: failed, now })).toMatchObject({ verdict: "healthy", notes: [reason] });
	expect(assess(saving.history, { feed: saving.feed, capture: capture(), now }).notes).toEqual([]);
	expect(assess(saving.history, { feed: saving.feed, capture: null, now }).notes).toEqual([]);
	const silent = observe([{ savedAge: 600 }]);
	expect(assess(silent.history, { feed: silent.feed, capture: failed, now }))
		.toMatchObject({ verdict: "not-capturing", reason, notes: [expect.stringContaining("No message has been saved for 10 minutes")] });
	// A worker report that is no longer current says nothing about saving.
	const stale = observe([{ sampleAge: 720, savedAge: 721 }]);
	expect(assess(stale.history, { feed: stale.feed, capture: failed, now })).toMatchObject({ verdict: "not-capturing", reason });
	const unconfigured = (age: number) => assess(new Map(), { feed: { status: "not_configured" }, capture: failed, captureReceivedAt: now - age * 1000, now });
	expect(unconfigured(0)).toMatchObject({ verdict: "not-capturing", reason, notes: [expect.stringContaining("has no database")] });
	expect(unconfigured(30).verdict).toBe("not-capturing");
	expect(unconfigured(31)).toMatchObject({ verdict: "unknown", reason: expect.stringContaining("has no database"), notes: [] });
});

describe("clocks that differ", () => {
	const rising = (at: number, savedAge: number) => ({ at, ack: 1_000_000 + at * 25, savedAge });

	test("a listener clock behind the database does not hide a rising message count", () => {
		const result = judge(rising(0, 1000), rising(15, 1000));
		expect(result).toMatchObject({ verdict: "healthy", savedAge: 20, savedBound: "under" });
		// The count stopped rising: the last proof of a saved message grows old.
		expect(judge(rising(0, 1000), rising(15, 1000), { ...rising(15, 1100), at: 115 }).verdict).toBe("healthy");
		expect(judge(rising(0, 1000), rising(15, 1000), { ...rising(15, 1101), at: 116 }).verdict).toBe("not-capturing");
		// A rise over a long gap does not show when the messages were saved.
		expect(judge(rising(0, 1000), rising(121, 1000)).verdict).toBe("not-capturing");
	});

	test("a listener clock far ahead gives no age, so the message count decides", () => {
		for (const [savedAge, shown] of [[-30, 0], [-5, 0], [-30.5, undefined], [-300, undefined]] as const) {
			expect([savedAge, judge({ savedAge }).savedAge]).toEqual([savedAge, shown]);
		}
		expect(judge({ savedAge: -30 }).verdict).toBe("healthy");
		expect(judge({ savedAge: -300 })).toMatchObject({ verdict: "unknown", reason: expect.stringContaining("clock does not match") });
		expect(judge(rising(0, -300), rising(15, -300))).toMatchObject({ verdict: "healthy", savedAge: 20, savedBound: "under" });
	});

	test("a count that never moves is not capturing, even once a fast clock claims a recent message", () => {
		const verdicts = [0, 60, 120, 121, 200, 290, 310, 400].map(at => {
			const states = Array.from({ length: Math.floor(at / 15) }, (_, poll) => ({ at: poll * 15, savedAge: poll * 15 - 300 }));
			return judge(...states, { at, savedAge: at - 300 }).verdict;
		});
		expect(verdicts).toEqual(["unknown", "unknown", "unknown", ...Array(5).fill("not-capturing")]);
		expect(judge({ savedAge: 5 }, { at: 121, savedAge: 5 })).toMatchObject({ verdict: "not-capturing", savedBound: "over", reason: expect.stringContaining("No message has been saved for over 2 minutes") });
	});
});

describe("several workers", () => {
	const states: Record<string, WorkerState> = { healthy: {}, unknown: { pending: 6000 }, behind: { spool: { bytes: 95, quota_bytes: 100 } }, "not-capturing": { savedAge: 600 } };
	const pair = (a: WorkerState, b: WorkerState) => [worker({ host: "worker-a", ...a }), worker({ host: "worker-b", ...b })];

	test("the worst live verdict is shown, whichever worker reported last", () => {
		const order = ["healthy", "unknown", "behind", "not-capturing"];
		for (const [a, first] of order.entries()) for (const [b, second] of order.entries()) {
			const workers = pair(states[first], states[second]);
			for (const listed of [workers, workers.toReversed()]) {
				const result = assess(new Map(), { feed: statusFeed(listed), now });
				expect([first, second, result.verdict, result.worker?.host]).toEqual([first, second, order[Math.max(a, b)], b > a ? "worker-b" : "worker-a"]);
				expect(result).toMatchObject({ live: 2, others: [{ verdict: order[Math.min(a, b)] }] });
			}
		}
	});

	test("each worker keeps its own trend, and alternating reports do not flip the verdict", () => {
		let history: History = new Map();
		const poll = (at: number) => {
			const workers = [worker({ at, ack: 1_000_000 + at * 25 }), worker({ at: at - 1, host: "worker-b", ack: 500 + at * 5, pending: 3000 + at * 20 })];
			if (at % 20) workers.reverse();
			history = remember(history, workers);
			return assess(history, { feed: statusFeed(workers), now });
		};
		const results = [0, 10, 20, 30, 40].map(poll);
		expect(results.map(result => result.verdict)).toEqual(["unknown", "unknown", "behind", "behind", "behind"]);
		expect(new Set(results.map(result => result.worker?.host))).toEqual(new Set(["worker-b"]));
		expect(remember(history, [worker({ at: 40, ack: 1_001_000 }), worker({ at: 39, host: "worker-b", ack: 700, pending: 3800 })])).toBe(history);
		expect([...remember(history, [worker({ at: 40, ack: 1_001_000 })]).keys()]).toEqual([workerKey(worker())]);
	});

	test("a worker without a current report is judged only when none is live", () => {
		const old = { sampleAge: 91, savedAge: 92 };
		expect(assess(new Map(), { feed: statusFeed(pair(old, {})), now }))
			.toMatchObject({ verdict: "healthy", live: 1, worker: { host: "worker-b" }, others: [{ verdict: undefined, sampleAge: 91 }] });
		expect(assess(new Map(), { feed: statusFeed(pair(old, { sampleAge: 5000, savedAge: 5001 })), now }))
			.toMatchObject({ verdict: "unknown", stale: true, live: 0, worker: { host: "worker-a" } });
		// Other workers' ages keep counting between responses.
		expect(assess(new Map(), { feed: statusFeed(pair({}, {})), now: now + 7000 }).others![0].sampleAge).toBe(12);
	});
});

describe("backlog", () => {
	test("under 60 seconds of traffic is healthy whatever its direction", () => {
		// 25 messages/s until a rate is measured.
		expect(judge({ pending: 1499 })).toMatchObject({ verdict: "healthy", backlog: { age: 59.96 } });
		expect(judge({ pending: 1500 })).toMatchObject({ verdict: "unknown", reason: "Measuring whether the backlog is draining: 1,500 messages (about 60 seconds) waiting." });
		expect(moving(1199, 20, 0).verdict).toBe("healthy");
		expect(moving(1200, 20, 10)).toMatchObject({ verdict: "behind", backlog: { age: 60, trend: { direction: "growing" } } });
	});

	test("a measured rate below 5 per second falls back to the normal rate", () => {
		expect(moving(300, 5, 2).backlog?.age).toBe(60);
		expect(moving(300, 4.9, 2).backlog?.age).toBe(12);
	});

	test("draining within 30 minutes is catching up", () => {
		const result = moving(7400, 25, 85);
		expect(result).toMatchObject({ verdict: "healthy", backlog: { trend: { direction: "draining", arrival: 25, processing: 85 } } });
		expect(result.reason).toBe("Catching up: 7,400 messages (about 5 minutes) waiting, done in about 2 minutes.");
		expect(moving(18_000, 25, 35).verdict).toBe("healthy");
		expect(moving(18_060, 25, 35)).toMatchObject({ verdict: "behind", reason: expect.stringContaining("shrinking but needs about 30 minutes to clear") });
	});

	test("a slowly draining backlog says that it is shrinking", () => {
		expect(moving(89_100, 25, 40).reason).toBe("89,100 messages (about 59 minutes) waiting. The backlog is shrinking but needs about 99 minutes to clear.");
	});

	test("growing or steady is falling behind", () => {
		expect(moving(6000, 25, 10).reason).toBe("6,000 messages (about 4 minutes) waiting, and the backlog is growing.");
		expect(moving(6000, 25, 25).reason).toBe("6,000 messages (about 4 minutes) waiting, and the backlog is not shrinking.");
		// Shrinking by less than 2% of the arrival rate counts as steady.
		expect(moving(6000, 50, 50.5).backlog?.trend).toMatchObject({ direction: "steady" });
		expect(moving(6000, 50, 51).backlog?.trend).toMatchObject({ direction: "draining", clears: 6000 });
	});

	test("a trend needs 20 seconds of distinct reports", () => {
		const start = { ack: 1_000_000, pending: 5000 };
		const later = (at: number) => ({ at, ack: 1_000_000 + at * 100, pending: 5000 - at * 75 });
		expect(judge(start, start, start).verdict).toBe("unknown");
		expect(judge(start, later(19)).verdict).toBe("unknown");
		expect(judge(start, later(20))).toMatchObject({ verdict: "healthy", reason: expect.stringContaining("Catching up") });
	});

	test("the trend covers only the last two minutes", () => {
		// Grew for two minutes, then drained. Reports older than the window drop out.
		const states = [0, 30, 60, 90, 120, 150, 180, 210, 240].map(at => {
			const pending = at <= 120 ? at * 50 : 6000 - (at - 120) * 30;
			return { at, ack: 1_000_000 + at * 25 - pending, pending };
		});
		const { history, feed } = observe(states);
		expect(history.get(workerKey(worker()))!.map(sample => sample.at - origin)).toEqual([120, 150, 180, 210, 240]);
		expect(assess(history, { feed, now }).backlog?.trend).toMatchObject({ direction: "draining", clears: 80 });
	});

	test("a restart or a sequence moving backward begins a new trend", () => {
		const before = { ack: 1_000_000, pending: 100, drops: 5 };
		const after = { at: 90, ack: 1_000_100, pending: 2400, drops: 5 };
		expect(judge(before, after).verdict).toBe("behind");
		// A reconnect moves the listener's start but not its counters.
		expect(judge(before, { ...after, listenerStarted: 85 })).toMatchObject({ verdict: "behind", recentDrops: { count: 0n } });
		for (const reset of [{ started: 85 }, { drops: 4 }, { ack: 999_000 }, { at: -5 }]) {
			const result = judge(before, { ...after, ...reset });
			expect([reset, result.verdict]).toEqual([reset, "unknown"]);
			expect(result.backlog?.trend).toBeUndefined();
		}
	});

});

test("only drops that increase while watching are a fault", () => {
	expect(judge({ drops: 500 }, { at: 15, drops: 500 })).toMatchObject({ verdict: "healthy", drops: 500n, recentDrops: { count: 0n, seconds: 15 } });
	expect(judge({ drops: 500 }, { at: 15, drops: 512 }))
		.toMatchObject({ verdict: "behind", reason: "12 messages were lost before being saved in the last 15 seconds." });
	// An increase leaves the window after two minutes.
	expect(judge({ drops: 0 }, { at: 15, drops: 1 }, { at: 136, ack: 1_003_000, drops: 1 }).verdict).toBe("healthy");
	// A restarted listener counts from zero again.
	expect(judge({ drops: 500 }, { at: 15, drops: 3, listenerStarted: 10 }).verdict).toBe("healthy");
});

test("spool usage warns from 70%, is critical from 90% and stops capture at 100%", () => {
	const spool = (bytes: number) => judge({ spool: { bytes, quota_bytes: 1000, file_bytes: 5000 } });
	expect(spool(450)).toMatchObject({ verdict: "healthy", notes: [], spool: { usage: 0.45 } });
	expect(spool(699).notes).toEqual([]);
	expect(spool(700)).toMatchObject({ verdict: "healthy", notes: ["Warning: the spool is 70% full. Normal usage is 40–50%, and capture stops when it is full."] });
	expect(spool(899)).toMatchObject({ verdict: "healthy", notes: [expect.stringContaining("89% full")] });
	expect(spool(900)).toMatchObject({ verdict: "behind", reason: "The spool is 90% full, and capture stops when it is full.", notes: [] });
	expect(spool(999)).toMatchObject({ verdict: "behind", reason: expect.stringContaining("99% full") });
	for (const bytes of [1000, 1200]) expect(spool(bytes)).toMatchObject({ verdict: "not-capturing", reason: expect.stringContaining("The spool is full") });
	const silent = (bytes: number) => judge({ savedAge: 600, spool: { bytes, quota_bytes: 1000 } }).reason;
	expect(silent(899)).toContain("game server maintenance");
	expect(silent(970)).toBe("No message has been saved for 10 minutes. The spool is 97% full, which is the likely cause: it refuses messages that would exceed its quota.");
	for (const absent of [undefined, null, {}, { bytes: 900 }, { bytes: 900, quota_bytes: 0 }, { bytes: 900, quota_bytes: null }]) {
		expect(judge({ spool: absent })).toMatchObject({ verdict: "healthy", notes: [], spool: undefined });
	}
	expect(assess(new Map(), { feed: statusFeed([{ ...worker(), outcomes: null }]), now }).spool).toBeUndefined();
});

test("several faults give one verdict and list the rest", () => {
	const result = judge({ pending: 2000, drops: 1 }, { at: 60, ack: 1_000_600, pending: 6000, drops: 2, spool: { bytes: 95, quota_bytes: 100 } });
	expect(result.verdict).toBe("behind");
	expect([result.reason, ...result.notes]).toEqual(["1 message was lost before being saved in the last 60 seconds.",
		expect.stringContaining("backlog is growing"), expect.stringContaining("95% full")]);
	// A known fault is not hidden while the backlog is being measured.
	expect(judge({ pending: 6000, spool: { bytes: 95, quota_bytes: 100 } }).verdict).toBe("behind");
});

test("durations read naturally", () => {
	expect([0, 1, 59.6, 119, 120, 7199, 7200, 172_800].map(duration))
		.toEqual(["0 seconds", "1 second", "60 seconds", "119 seconds", "2 minutes", "120 minutes", "2 hours", "2 days"]);
});

describe("card", () => {
	const text = (markup: string) => markup.replace(/<[^>]+>/g, " ").replace(/&#x27;/g, "'").replace(/\s+/g, " ");
	function render(states: WorkerState[], extra: { capture?: CaptureSnapshot; others?: EddnWorker[] } = {}) {
		const { history, feed } = observe(states);
		feed.workers!.push(...extra.others ?? []);
		return renderToStaticMarkup(<HealthCard result={assess(history, { feed, capture: extra.capture, now })} capture={extra.capture} />);
	}

	test("shows exactly one verdict as text, with its own icon shape and reason", () => {
		const cases: [string, string, string][] = [
			["Healthy", "the worker is keeping up", render([{}])],
			["Falling behind", "the backlog is growing", render([{ pending: 100 }, { at: 60, pending: 9000 }])],
			["Not capturing", "No message has been saved for 10 minutes", render([{ savedAge: 600 }])],
			["Unknown", "The worker last reported 12 minutes ago", render([{ sampleAge: 720, savedAge: 721 }])],
		];
		const shapes = cases.map(([label, reason, markup]) => {
			const live = markup.match(/<span role="status".*?<\/span>.*?<\/span>/)![0];
			expect(text(live).trim()).toBe(`EDDN capture: ${label}`);
			expect(text(markup)).toContain(reason);
			for (const [other] of cases) if (other !== label) expect(text(markup)).not.toContain(other);
			return markup.match(/<svg.*?<\/svg>/)![0];
		});
		expect(new Set(shapes).size).toBe(4);
	});

	test("explains each number in visible text", () => {
		const shown = text(render([{ drops: 500, pending: 40 }, { at: 60, ack: 1_001_500, pending: 12, drops: 500, spool: { bytes: 450, quota_bytes: 1000, file_bytes: 4096 } }]));
		expect(shown).toContain("Last saved message 6 seconds ago Under a minute is normal.");
		expect(shown).toContain("Waiting to be processed 12 Under a second of traffic. Steady: 25 arriving and 25 processed per second.");
		expect(shown).toContain("Lost on receive 500 None in the last 60 seconds.");
		// What each number counts is one click away, and needs no hover.
		const meanings = shown.slice(shown.indexOf("What the numbers count"));
		for (const meaning of ["When EDDN last delivered a message that was saved.", "Saved messages the worker has not stored in the database yet.",
			"Messages dropped because the receive buffer was full, since the listener started. Messages missed while disconnected are not counted."]) expect(meanings).toContain(meaning);
		expect(shown).toContain("Worker reported 5 seconds ago");
		expect(shown).toContain("Spool usage 45%");
		expect(shown).not.toMatch(/stale/i);
		expect(text(render([{}]))).not.toContain("Spool");
	});

	test("keeps the exact time in the title and raw counters in a closed section", () => {
		const markup = render([{}], { others: [worker({ host: "worker-b", sampleAge: 259_200, pending: 12 })] });
		expect(markup).toContain('title="2025-12-31 23:59:59 UTC"');
		expect(markup).toContain("<details><summary>Details</summary>");
		expect(markup).not.toContain("<details open");
		const details = text(markup.slice(markup.indexOf("<details>")));
		for (const part of ["Worker worker-a:/spool", "Processed through 1,000,000", "Saved through 1,000,010", "Receive buffer 2 KiB of 64 MiB",
			"Connected since 2025-12-31 00:00:00 UTC", "worker-b:/spool · No current report · reported 3 days ago with 12 waiting"]) expect(details).toContain(part);
	});

	test("names the judged worker and the other verdicts when several are live", () => {
		const shown = text(render([{}], { others: [worker({ host: "worker-b", savedAge: 600 })] }));
		expect(shown).toContain("Showing worker-b:/spool , the one of 2 live workers that most needs attention.");
		expect(shown).toContain("worker-a:/spool · Healthy · reported 5 seconds ago with 10 waiting");
		expect(text(render([{}]))).not.toContain("live workers");
	});

	test("an old report is labeled as one and makes no live claims", () => {
		const markup = render([{ pending: 9000 }, { at: 60, ack: 1_001_000, pending: 6000, sampleAge: 10_800, savedAge: 10_806 }]);
		const shown = text(markup);
		expect(shown).toContain("As of the last report, 3 hours ago");
		expect(shown).toContain("Last saved message 6 seconds before");
		expect(shown).toContain("Was waiting to be processed 6,000");
		expect(shown).not.toMatch(/Draining|arriving|of traffic|in the last/);
		expect(text(render([{}]))).not.toContain("As of the last report");
	});

	test("earlier losses are called earlier until this page has watched for 20 seconds", () => {
		const earlier = "Lost earlier; checking whether it is still happening.";
		expect(text(render([{ drops: 500 }]))).toContain(earlier);
		expect(text(render([{ drops: 500 }, { at: 19, drops: 500 }]))).toContain(earlier);
		const watched = text(render([{ drops: 500 }, { at: 20, drops: 500 }]));
		expect(watched).toContain("None in the last 20 seconds.");
		expect(watched).not.toContain(earlier);
		expect(text(render([{ drops: 500 }, { at: 10, drops: 503 }]))).toContain("3 in the last 10 seconds.");
		expect(text(render([{}]))).not.toContain(earlier);
	});

	test("shows hosted capture only when the API hosts it", () => {
		expect(render([{}])).not.toContain("Capture on this server");
		const shown = text(render([{}], { capture: capture({ last_error: "synthetic failure", restarts: 2 }) }));
		expect(shown).toContain("Capture on this server Connection Connected");
		expect(shown).toContain("Last error: synthetic failure");
	});
});
