import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, describe, expect, test } from "bun:test";
import { createMemoryHistory, createRootRoute, createRouter, RouterContextProvider } from "@tanstack/react-router";
import { Window } from "happy-dom";
import { act, type ReactNode } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { Alerts } from "../src/next/backend/alerts";
import { BackfillView } from "../src/next/backend/backfill";
import { HealthCard } from "../src/next/backend/eddn-health";
import { OtherOutcomesCards, OutcomesCard } from "../src/next/backend/eddn-outcomes";
import { RequestImports } from "../src/next/backend/coverage";
import { OverviewView, SpanshSummary } from "../src/next/backend/overview";
import { review, spanshAlerts, stateLabel, type Alert } from "../src/next/backend/maintenance";
import { sections } from "../src/next/backend/sections";
import { assess } from "../src/next/eddn-health";
import type { EddnWorker, ImportFeed, MaintenanceStatus } from "../src/next/feeds";
import { handledOnly, kind, origin, outcomes, statusFeed, worker } from "./eddn-fixtures";

const now = origin * 1000;
const clean = outcomes({ held: 0, held_bytes: 0, counts: handledOnly, kinds: [] });
const rejecting = outcomes({ kinds: [kind({ classification: "rejected", messages: 3, held: 3 })] });
const status = (extra: Partial<MaintenanceStatus> = {}): MaintenanceStatus => ({
	phase: "idle", tier: "day", etag: '"synthetic"', last_modified: "2025-12-31T22:00:00Z", bytes: 1_572_864, ordinal: 1234,
	next_poll: "2026-01-01T06:00:00Z", last_error: null, lease_holder: "holder",
	chain_state: { chain: { baseline_status: "anchored", covered_until: "2025-12-31T21:59:00Z", gaps: [] } }, ...extra,
});
const feed = (maintenance?: MaintenanceStatus, extra: Partial<ImportFeed> = {}): ImportFeed =>
	({ status: "available", sampled_at_unix: origin, received_at_ms: now, maintenance, imports: [], ...extra });
const health = (...workers: EddnWorker[]) => assess(new Map(), { feed: statusFeed(workers), now });
const healthy = health(worker({ outcomes: clean }));
const ids = (alerts: Alert[]) => alerts.map(({ id, level }) => `${level} ${id}`);
const rebootstrap = "maintain --rebootstrap month --once";
const bootstrap = "maintain --bootstrap month --once";
const brokenError = (command = rebootstrap) => `broken Spansh coverage chain; no rolling tier bridges it. Run ${command}`;
const broken = (recovery_command?: string, extra: Partial<MaintenanceStatus> = {}) => status({ phase: "error", chain_state: { broken_chain: {
	previous_end: "2025-11-20T00:00:00Z", month_start: "2025-11-23T00:00:00Z", recovery_command,
} }, ...extra });
/** Rendered with a router, so links work. Nothing is fetched. */
const linked = (view: ReactNode) => {
	const router = createRouter({ routeTree: createRootRoute(), history: createMemoryHistory() });
	return renderToStaticMarkup(<QueryClientProvider client={new QueryClient()}>
		<RouterContextProvider router={router}>{view}</RouterContextProvider>
	</QueryClientProvider>);
};
const text = (html: string) => html.replace(/<[^>]+>/g, " ").replace(/\s+/g, " ");

describe("review", () => {
	test("says nothing needs attention only when both reports are current and clean", () => {
		expect(review({ result: healthy, imports: feed(status()), now }))
			.toEqual({ headline: "The live feed and Spansh updates need no attention", pending: false, alerts: [] });
	});

	test("is pending while loading, and a known fault still shows", () => {
		const loading = assess(new Map(), { now });
		expect(review({ result: loading, now })).toEqual({ headline: "Checking…", pending: true, alerts: [] });
		expect(review({ result: healthy, now })).toMatchObject({ headline: "Checking…", pending: true });
		expect(review({ result: loading, imports: feed(broken()), now }).headline).toBe("1 item needs attention");
	});

	test("a missing, refused or old report is unknown and never clean", () => {
		const cases: [ImportFeed | undefined, string | undefined, string][] = [
			[undefined, "Feed unavailable.", "cannot be checked"], [{ status: "permission_required" }, undefined, "cannot be checked"],
			[feed(), undefined, "No report"], [feed(status(), { received_at_ms: now - 31_000 }), undefined, "out of date"],
		];
		for (const [imports, importStatus, title] of cases) {
			const { headline, alerts } = review({ result: healthy, imports, importStatus, now });
			expect(headline).toBe("Not everything can be checked");
			expect(alerts).toMatchObject([{ level: "unknown", title: expect.stringContaining(title) }]);
		}
		// Only this browser's clock judges the age, so a server clock that differs changes nothing.
		for (const skew of [-3600, 3600]) {
			expect(review({ result: healthy, imports: feed(status({ next_poll: null }), { sampled_at_unix: origin + skew }), now }).alerts).toEqual([]);
		}
		// One failed poll does not outdate a recent report.
		expect(review({ result: healthy, imports: feed(status()), importStatus: "Feed unavailable.", now }).alerts).toEqual([]);
		expect(ids(review({ result: health(), imports: feed(status()), now }).alerts)).toEqual(["unknown feed"]);
		expect(ids(review({ result: health(worker()), imports: feed(status()), now }).alerts)).toEqual(["unknown outcomes:worker-a:/spool"]);
	});

	test("a healthy feed still shows its warnings", () => {
		const result = health(worker({ outcomes: { ...clean, spool: { bytes: 75, quota_bytes: 100 } } }));
		expect(result.verdict).toBe("healthy");
		const { headline, alerts } = review({ result, imports: feed(status()), now });
		expect(headline).toBe("1 item needs attention");
		expect(alerts).toMatchObject([{ level: "warning", title: "Live galaxy feed has a warning", details: result.notes }]);
	});

	test("kept rejections link to their reasons and give no command; discarded ones are quiet", () => {
		const input = { result: health(worker({ outcomes: rejecting })), imports: feed(status()), now };
		const { alerts } = review(input);
		expect(alerts).toEqual([{ id: "rejected:worker-a:/spool", level: "warning", links: ["rejections"], title: "Rejected messages are kept",
			details: ["3 messages were rejected and need a look.", "Worker worker-a:/spool."] }]);
		const html = linked(<OverviewView {...input} />);
		expect(html).toMatch(/href="\/backend\/ingest"[^>]*>See why messages were rejected</);
		expect(html).not.toMatch(/class="command"|eddington galaxy|Copy command/);
		const discarded = health(worker({ outcomes: outcomes({ held: 0, held_bytes: 0, kinds: [] }) }));
		expect(review({ result: discarded, imports: feed(status()), now }).alerts).toEqual([]);
		const old = health(worker({ outcomes: rejecting, sampleAge: 720, savedAge: 721 }));
		expect(review({ result: old, imports: feed(status()), now }).alerts.map(alert => alert.details[0]))
			.toContain("As of the last report: 3 messages were rejected and need a look.");
	});

	test("another live worker's faults are not hidden behind the shown one", () => {
		const result = health(worker({ savedAge: 600, outcomes: clean }), worker({ host: "worker-b", savedAge: 600, outcomes: rejecting }));
		expect(ids(review({ result, imports: feed(status()), now }).alerts))
			.toEqual(["urgent feed", "urgent feed:worker-b:/spool", "warning rejected:worker-b:/spool"]);
	});

	test("a healthy second worker keeps its own warnings", () => {
		const second = worker({ host: "worker-b", outcomes: { ...clean, spool: { bytes: 75, quota_bytes: 100 } } });
		const result = health(worker({ outcomes: clean }), second);
		expect(result).toMatchObject({ verdict: "healthy", notes: [], worker: { host: "worker-a" }, others: [{ verdict: "healthy" }] });
		const { headline, alerts } = review({ result, imports: feed(status()), now });
		expect(headline).toBe("1 item needs attention");
		expect(alerts).toEqual([{ id: "feed:worker-b:/spool", level: "warning", links: ["ingest"], title: "Another feed worker has a warning",
			details: ["Worker worker-b:/spool.", expect.stringContaining("the spool is 75% full")] }]);
		expect(text(renderToStaticMarkup(<HealthCard result={result} />))).toMatch(/worker-b:\/spool · Healthy .*the spool is 75% full/);
	});

	test("a healthy second worker without readable outcomes is unknown, not clean", () => {
		for (const missing of [undefined, null, { version: 2 }]) {
			const second = { ...worker({ host: "worker-b" }), outcomes: missing as EddnWorker["outcomes"] };
			const result = health(worker({ outcomes: clean }), second);
			expect(result.verdict).toBe("healthy");
			const { headline, alerts } = review({ result, imports: feed(status()), now });
			expect(headline).toBe("Not everything can be checked");
			expect(alerts).toMatchObject([{ id: "outcomes:worker-b:/spool", level: "unknown", details: [expect.any(String), "Worker worker-b:/spool."] }]);
			expect(text(renderToStaticMarkup(<OtherOutcomesCards result={result} />))).toMatch(/captured by worker-b:\/spool .*Unavailable\./);
		}
	});

	test("ingest explains the kept rejections of every live worker that has them", () => {
		const reason = (event: string) => outcomes({ counts: { ...handledOnly, rejected: 3 }, held: 3, kinds: [kind({ event, classification: "rejected", messages: 3, held: 3 })] });
		const result = health(worker({ savedAge: 600, outcomes: reason("Docked") }), worker({ host: "worker-b", outcomes: reason("Scan") }),
			worker({ host: "worker-c", outcomes: clean }), worker({ host: "worker-d", sampleAge: 600, savedAge: 601, outcomes: reason("Location") }));
		expect(result.worker?.host).toBe("worker-a");
		expect(text(renderToStaticMarkup(<OutcomesCard result={result} />))).toContain("Docked");
		const markup = renderToStaticMarkup(<OtherOutcomesCards result={result} />);
		expect(markup.match(/<section/g)).toHaveLength(1);
		expect(text(markup)).toMatch(/captured by worker-b:\/spool .*3 messages were rejected and need a look\..*Scan Rejected/);
		expect(text(markup)).not.toMatch(/worker-[acd]|As of the last report/);
	});

	test("another worker without a current report differs from one whose capture is not confirmed", () => {
		const stale = worker({ host: "worker-b", sampleAge: 600, savedAge: 601, outcomes: clean });
		const unconfirmed = { ...worker({ host: "worker-c", outcomes: clean }), listener: null };
		const found = (result: ReturnType<typeof health>) => review({ result, imports: feed(status()), now }).alerts.map(({ level, title }) => `${level} ${title}`);
		expect(found(health(worker({ outcomes: clean }), stale))).toEqual(["unknown Another feed worker has no current report"]);
		expect(found(health(worker({ outcomes: clean, savedAge: 600 }), unconfirmed)))
			.toContain("unknown Another feed worker is reporting, but its capture is not confirmed");
		// This page's own old response says nothing about the other worker.
		const elapsed = assess(new Map(), { feed: statusFeed([worker({ outcomes: clean }), worker({ host: "worker-b", outcomes: clean })]), now: now + 600_000 });
		expect(found(elapsed)).toEqual(["unknown Live galaxy feed: Unknown"]);
	});

	test("a resumed page waits for a current Spansh report before it calls the old one unknown", () => {
		const input = { result: healthy, imports: feed(status(), { received_at_ms: now - 60_000 }), now };
		expect(review({ ...input, resumed: true })).toEqual({ headline: "Checking…", pending: true, alerts: [] });
		expect(ids(review(input).alerts)).toEqual(["unknown spansh-unknown"]);
		expect(ids(review({ ...input, resumed: true, importStatus: "Feed unavailable." }).alerts)).toEqual(["unknown spansh-unknown"]);
	});

	test("a busy worker is never called clean, because its report has no time", () => {
		const imports = feed(status({ phase: "importing", next_poll: null }));
		expect(review({ result: healthy, imports, now })).toMatchObject({ headline: expect.stringContaining("was busy at the last report"), alerts: [] });
		expect(text(renderToStaticMarkup(<SpanshSummary data={imports} />))).toContain("cannot confirm that the worker is still running");
		expect(ids(spanshAlerts(feed(status({ phase: "importing", next_poll: null, lease_holder: null }))))).toEqual(["unknown unconfirmed"]);
	});

	test("urgent items come first, then warnings, then what is unknown", () => {
		const imports = feed(broken(rebootstrap), { received_at_ms: now - 60_000 });
		const { headline, alerts } = review({ result: health(worker({ outcomes: rejecting })), imports, now });
		expect(ids(alerts)).toEqual(["urgent chain", "warning rejected:worker-a:/spool", "unknown spansh-unknown"]);
		expect(headline).toBe("2 items need attention");
	});
});

test("manual requests wait for a fresh imports response even if the worker looked ready", () => {
	const imports = feed(status(), { spansh_worker_ready: true, spansh_dumps: [{ tier: "day", state: "ready", can_request: true, requested_at: null }] });
	const show = (age: number) => linked(<RequestImports imports={imports} now={now + age} />);
	expect(show(0)).toContain("Import latest 1-day dump");
	expect(show(0)).not.toContain("Requests need a current imports feed");
	expect(show(31_000)).toContain("Requests need a current imports feed");
	expect(show(31_000)).toMatch(/<button[^>]*disabled[^>]*>Import latest 1-day dump/);
});

describe("Spansh alerts", () => {
	const alerts = (maintenance: MaintenanceStatus) => spanshAlerts(feed(maintenance));

	test("a broken chain shows its gap before a recovery template", () => {
		const [alert, archives, ...rest] = alerts(broken(rebootstrap, { last_error: `${brokenError()}; archive recovery: synthetic` }));
		expect(rest).toEqual([]);
		expect(alert).toMatchObject({ id: "chain", level: "urgent", title: "Spansh coverage is broken", links: ["coverage", "backfill"] });
		expect(alert.details.at(-1)).toBe("Estimated gap: 2025-11-20 00:00:00 UTC to 2025-11-23 00:00:00 UTC, 3 days.");
		expect(alert.command?.text).toBe(`eddington galaxy --root "$SYNC_ROOT" ${rebootstrap}`);
		expect(alert.command?.steps[0]).toContain("On the host that runs the scheduled Spansh worker, stop that worker.");
		expect(alert.command?.steps[1]).toContain("template");
		expect(alert.command?.after?.[0]).toContain("records the gap as accepted");
		expect(archives).toMatchObject({ id: "archives", level: "warning", details: [expect.any(String), "Last reported error: synthetic"] });
		const html = linked(<Alerts alerts={[alert]} linked />);
		expect(html).toContain('href="/backend/coverage"');
		expect(html.indexOf("Estimated gap")).toBeLessThan(html.indexOf('class="command"'));
	});

	test("an empty chain is a missing starting point, not a gap", () => {
		const [alert] = alerts(status({ phase: "error", last_error: brokenError(bootstrap), chain_state: { broken_chain: {
			previous_end: null, month_start: "2025-11-23T00:00:00Z", recovery_command: bootstrap } } }));
		expect(alert.title).toBe("Spansh coverage has no starting point");
		expect(alert.details.join()).toContain("no gap to measure");
		expect(alert.command?.text).toBe(`eddington galaxy --root "$SYNC_ROOT" ${bootstrap}`);
		expect(alert.command?.after?.[0]).not.toContain("accepted");
	});

	test("only the exact known commands are offered", () => {
		for (const command of [undefined, "", `${rebootstrap}; synthetic`, `${rebootstrap}\n`, "maintain --allow-full --once", "synthetic"]) {
			const [alert] = alerts(broken(command));
			expect(alert.command).toBeUndefined();
			expect(alert.details.join()).toContain("maintenance.json");
			if (command) expect(alert.details.join()).not.toContain(command);
		}
	});

	test("a retained broken chain stays a warning without recovery while the worker is busy", () => {
		const chain = { baseline_status: "anchored", covered_until: "2025-11-20T00:00:00Z", gaps: [] };
		for (const phase of ["polling", "downloading", "held", "importing"]) {
			// A new cycle clears `broken_chain`, but not the error.
			for (const chain_state of [{ chain }, { chain, broken_chain: { recovery_command: rebootstrap } }]) {
				const found = alerts(status({ phase, next_poll: null, last_error: brokenError(), chain_state }));
				expect(ids(found)).toEqual(["warning chain"]);
				expect(found[0].title).toContain("as of the last finished check");
				expect(found[0].details.join()).toContain("Covered until 2025-11-20 00:00:00 UTC");
				expect(found[0].command).toBeUndefined();
			}
		}
		// The dump check is over, but archive recovery still runs.
		expect(alerts(broken(rebootstrap, { next_poll: null }))[0].command).toBeUndefined();
		expect(alerts(broken(rebootstrap, { next_poll: null, lease_holder: null }))[0].command).toBeDefined();
	});

	test("an interrupted cycle keeps the earlier error but offers no recovery", () => {
		const stopped = { phase: "stopped", lease_holder: null, next_poll: null };
		const chain = { baseline_status: "anchored", covered_until: "2025-11-20T00:00:00Z", gaps: [] };
		for (const chain_state of [{ chain }, { chain, broken_chain: { recovery_command: rebootstrap } }]) {
			const found = alerts(status({ ...stopped, last_error: brokenError(), chain_state }));
			expect(ids(found)).toEqual(["warning chain", "warning stopped"]);
			expect(found[0].title).toContain("as of the last finished check");
			expect(found[0].details.join()).toContain("stopped in the middle of a cycle");
			expect(found.some(({ command }) => command)).toBe(false);
			expect(found[1].details.join()).toContain("Start it on its host");
		}
		expect(alerts(status({ ...stopped, last_error: "first; archive recovery: second" })).map(({ id, details }) => [id, details.at(-1)]))
			.toEqual([["stopped", "Error from before the interrupted step: first"], ["archives", "Error from before the interrupted step: second"]]);
	});

	test("a broken chain hides neither a stopped schedule nor gaps nobody accepted", () => {
		const gap = { from: "2025-10-01T00:00:00Z", until: "2025-10-03T00:00:00Z" };
		const found = alerts(broken(rebootstrap, { lease_holder: null, next_poll: null, last_error: brokenError(), chain_state: {
			chain: { baseline_status: "unanchored", covered_until: "2025-11-20T00:00:00Z", gaps: [gap] },
			broken_chain: { previous_end: "2025-11-20T00:00:00Z", month_start: "2025-11-23T00:00:00Z", recovery_command: rebootstrap },
		} }));
		expect(ids(found)).toEqual(["urgent chain", "warning gaps", "warning stopped"]);
		expect(found[0].command).toBeDefined();
		expect(found[1].details).toEqual(["2025-10-01 00:00:00 UTC to 2025-10-03 00:00:00 UTC, 2 days"]);
		expect(found[2].details).toEqual(["No worker holds the schedule. Follow the recovery steps before you start it again."]);
	});

	test("recovery needs a current report and a monthly dump", () => {
		expect(spanshAlerts(feed(broken(rebootstrap)), false)[0].command).toBeUndefined();
		const [alert] = alerts(status({ phase: "error", chain_state: { broken_chain: {
			previous_end: "2025-11-20T00:00:00Z", month_start: null, recovery_command: rebootstrap } } }));
		expect(alert.command).toBeUndefined();
		expect(alert.details.join()).toContain("no newer monthly dump");
	});

	test("archive recovery errors are separate from Spansh errors, also those of an earlier cycle", () => {
		expect(ids(alerts(status({ phase: "error", last_error: "archive recovery: synthetic" })))).toEqual(["warning archives"]);
		const both = alerts(status({ phase: "error", last_error: "first; part; archive recovery: second" }));
		expect(both.map(({ id, details }) => [id, details.at(-1)])).toEqual([["error", "Last reported error: first; part"], ["archives", "Last reported error: second"]]);
		const [busy] = alerts(status({ phase: "polling", next_poll: null, last_error: "synthetic" }));
		expect(busy).toMatchObject({ title: "The last finished Spansh check failed", details: ["Error from before the worker's current step: synthetic"] });
		expect(text(renderToStaticMarkup(<SpanshSummary data={feed(status({ phase: "importing", tier: "archive" }))} />))).toMatch(/Importing .*Current update · EDDN archive/);
	});

	test("only gaps that nobody accepted are alerts", () => {
		const gap = { from: "2025-12-01T00:00:00Z", until: "2025-12-03T00:00:00Z" };
		const chain = { baseline_status: "anchored", gaps: [gap] };
		expect(alerts(status({ chain_state: { chain } })))
			.toMatchObject([{ id: "gaps", links: ["coverage", "backfill"], details: ["2025-12-01 00:00:00 UTC to 2025-12-03 00:00:00 UTC, 2 days"] }]);
		expect(alerts(status({ chain_state: { chain, accepted_gaps: [{ start: gap.from, end: gap.until }] } }))).toEqual([]);
	});

	test("errors, a stopped schedule and an overdue check are alerts; a hold is not", () => {
		expect(alerts(status({ phase: "error", last_error: "synthetic" }))).toMatchObject([{ id: "error", details: ["Last reported error: synthetic"] }]);
		expect(ids(alerts(status({ phase: "stopped", lease_holder: null, next_poll: null })))).toEqual(["warning stopped"]);
		expect(alerts(status({ next_poll: "2025-12-31T23:50:00Z" }))).toEqual([]);
		expect(alerts(status({ next_poll: "2025-12-31T21:00:00Z" })))
			.toMatchObject([{ id: "overdue", details: [expect.stringContaining("3 hours late. It was due at 2025-12-31 21:00:00 UTC")] }]);
		expect(alerts(status({ phase: "held", next_poll: null }))).toEqual([]);
	});

	test("states read as words", () => {
		const gone = { lease_holder: null, next_poll: null };
		for (const [extra, label] of [[{}, "Waiting for the next check"], [gone, "Not running"], [{ phase: "stopped", ...gone }, "Stopped in the middle of a cycle"], [{ phase: "error", ...gone }, "Stopped after an error"],
			[{ phase: "importing" }, "Importing"], [{ phase: "error" }, "Last cycle reported an error"],
			[{ phase: "polling", next_poll: null }, "Checking for updates"], [{ next_poll: null }, "Finishing the current cycle"], [{ phase: "held" }, "Import on hold"], [{ phase: "later" }, "later"]] as const) {
			expect(stateLabel(status(extra))).toBe(label);
		}
	});
});

test("an idle worker shows its last update, and an importing one its current update", () => {
	for (const view of [(data: ImportFeed) => <SpanshSummary data={data} />, (data: ImportFeed) => <BackfillView imports={data} />]) {
		const idle = text(renderToStaticMarkup(view(feed(status()))));
		expect(idle).toMatch(/Last update .*Daily/);
		expect(idle).not.toMatch(/Current update|Importing/);
		expect(text(renderToStaticMarkup(view(feed(status({ phase: "importing" })))))).toMatch(/Current update .*Daily/);
	}
});

test("Backfill says when the report is missing, old or still on its way", () => {
	const shown = (input: Parameters<typeof BackfillView>[0]) => text(renderToStaticMarkup(<BackfillView now={now} {...input} />));
	expect(shown({})).toContain("Checking…");
	expect(shown({ importStatus: "Feed unavailable." })).toContain("Spansh updates cannot be checked");
	expect(shown({ imports: feed() })).toContain("No report from scheduled Spansh updates");
	const old = feed(broken(rebootstrap), { received_at_ms: now - 60_000 });
	expect(shown({ imports: old })).toMatch(/out of date.*1 minute ago|out of date.*60 seconds ago/);
	expect(shown({ imports: old })).not.toContain("SYNC_ROOT");
	expect(shown({ imports: old, resumed: true })).toContain("Checking…");
	const html = linked(<BackfillView now={now} imports={feed(broken(rebootstrap))} linked />);
	expect(html).toContain('href="/backend/coverage"');
	expect(html).not.toContain('href="/backend/backfill"');
});

test("Backfill uses readable units, times and durations", () => {
	const shown = text(renderToStaticMarkup(<BackfillView imports={feed(status(), { database_bytes: 1_073_741_824, imports: [{
		root: "/synthetic", scope_hash: "scope", source: "dump", classification: "active", first_observed_at: "2025-12-31T00:00:00+00:00",
		latest: { observed_at: "2026-01-01T00:00:00+00:00", ordinal: 10, complete: false, eta_seconds: 7200 },
	}] })} />));
	for (const part of ["1.5 MiB", "Database size at last report · 1 GiB", "About 2 hours left", "2025-12-31 00:00:00 UTC → 2026-01-01 00:00:00 UTC",
		"Recently active", "Records read", "Connected to a baseline"]) expect(shown).toContain(part);
	expect(shown).not.toMatch(/Ordinal|\d{4}-\d\d-\d\dT/);
});

test("Status says that the database size is from the last report", () => {
	const html = linked(<OverviewView result={healthy} imports={feed(status(), { database_bytes: 1_073_741_824 })} now={now} />);
	expect(text(html)).toContain("Size at last report · 1 GiB");
});

test("Live events mentions voice", () => {
	expect(sections.find(section => section.id === "events")?.description).toContain("voice");
});

describe("copying a command", () => {
	const names = ["window", "document", "navigator", "IS_REACT_ACT_ENVIRONMENT"];
	const previous = names.map(name => [name, Object.getOwnPropertyDescriptor(globalThis, name)] as const);
	afterEach(() => {
		for (const [name, descriptor] of previous) {
			if (descriptor) Object.defineProperty(globalThis, name, descriptor);
			else Reflect.deleteProperty(globalThis, name);
		}
	});

	for (const works of [true, false]) test(works ? "copies the exact text" : "says how to copy it without a clipboard", async () => {
		const window = new Window();
		const copied: string[] = [];
		const clipboard = works ? { writeText: async (value: string) => { copied.push(value); } } : undefined;
		for (const [name, value] of Object.entries({ window, document: window.document, navigator: { userAgent: "synthetic", clipboard }, IS_REACT_ACT_ENVIRONMENT: true })) {
			Object.defineProperty(globalThis, name, { value, writable: true, configurable: true });
		}
		const { createRoot } = await import("react-dom/client");
		const mount = document.createElement("div");
		const root = createRoot(mount);
		await act(async () => root.render(<Alerts alerts={spanshAlerts(feed(broken(rebootstrap)))} />));
		const command = mount.querySelector(".command")!.textContent!;
		await act(async () => mount.querySelector("button")!.click());
		expect(copied).toEqual(works ? [command] : []);
		expect(mount.querySelector('[role="status"]')?.textContent).toBe(works ? "Command copied" : "Clipboard unavailable. Select the command and copy it.");
		await act(async () => root.unmount());
		await window.happyDOM.close();
	});
});
