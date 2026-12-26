import { afterEach, describe, expect, test } from "bun:test";
import { Window } from "happy-dom";
import { act } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { Alerts } from "../src/next/backend/alerts";
import { BackfillView } from "../src/next/backend/backfill";
import { SpanshSummary } from "../src/next/backend/overview";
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
	({ status: "available", sampled_at_unix: origin, maintenance, imports: [], ...extra });
const health = (...workers: EddnWorker[]) => assess(new Map(), { feed: statusFeed(workers), now });
const healthy = health(worker({ outcomes: clean }));
const ids = (alerts: Alert[]) => alerts.map(({ id, level }) => `${level} ${id}`);
const broken = (recovery_command?: string) => status({ phase: "error", chain_state: { broken_chain: { recovery_command } } });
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
			[feed(), undefined, "No report"], [feed(status(), { sampled_at_unix: origin - 31 }), undefined, "out of date"],
			[feed(status(), { sampled_at_unix: undefined }), undefined, "out of date"],
		];
		for (const [imports, importStatus, title] of cases) {
			const { headline, alerts } = review({ result: healthy, imports, importStatus, now });
			expect(headline).toBe("Not everything can be checked");
			expect(alerts).toMatchObject([{ level: "unknown", title: expect.stringContaining(title) }]);
		}
		// One failed poll does not outdate a recent report.
		expect(review({ result: healthy, imports: feed(status()), importStatus: "Feed unavailable.", now }).alerts).toEqual([]);
		expect(ids(review({ result: health(), imports: feed(status()), now }).alerts)).toEqual(["unknown feed"]);
		expect(ids(review({ result: health(worker()), imports: feed(status()), now }).alerts)).toEqual(["unknown outcomes"]);
	});

	test("a healthy feed still shows its warnings", () => {
		const result = health(worker({ outcomes: { ...clean, spool: { bytes: 75, quota_bytes: 100 } } }));
		expect(result.verdict).toBe("healthy");
		const { headline, alerts } = review({ result, imports: feed(status()), now });
		expect(headline).toBe("1 item needs attention");
		expect(alerts).toMatchObject([{ level: "warning", title: "Live galaxy feed has a warning", details: result.notes }]);
	});

	test("kept rejections name the host and a read-only command; discarded ones are quiet", () => {
		const { alerts } = review({ result: health(worker({ outcomes: rejecting, root: "/spool dir" })), imports: feed(status()), now });
		expect(alerts).toMatchObject([{ level: "warning", details: ["3 messages were rejected and need a look."],
			command: { steps: [expect.stringContaining("worker-a")], text: "eddington galaxy --root '/spool dir' replay --errors" } }]);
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

	test("urgent items come first, then warnings, then what is unknown", () => {
		const imports = feed(broken("maintain --rebootstrap month --once"), { sampled_at_unix: origin - 60 });
		const { headline, alerts } = review({ result: health(worker({ outcomes: rejecting })), imports, now });
		expect(ids(alerts)).toEqual(["urgent chain", "warning rejected:worker-a:/spool", "unknown spansh-unknown"]);
		expect(headline).toBe("2 items need attention");
	});
});

describe("Spansh alerts", () => {
	const alerts = (maintenance: MaintenanceStatus) => spanshAlerts(feed(maintenance), now);

	test("a broken chain gives a complete command and says where to run it", () => {
		const [alert, ...rest] = alerts({ ...broken("maintain --rebootstrap month --once"),
			last_error: "broken Spansh coverage chain; no rolling tier bridges it. Run maintain --rebootstrap month --once; archive recovery: synthetic" });
		expect(rest).toEqual([]);
		expect(alert.command?.text).toBe("eddington galaxy --root <sync-root> maintain --rebootstrap month --once");
		expect(alert.command?.steps[0]).toContain("On the host that runs the scheduled Spansh worker, stop that worker.");
		expect(alert.command?.after?.[0]).toContain("records the gap as accepted");
		expect(alert.details.at(-1)).toBe("Reported error: archive recovery: synthetic");
		expect(alerts(broken("maintain --bootstrap month --once"))[0].command?.after?.[0]).not.toContain("accepted");
		const [unnamed] = alerts(broken());
		expect(unnamed.command).toBeUndefined();
		expect(unnamed.details.join()).toContain("maintenance.json");
	});

	test("only gaps that nobody accepted are alerts", () => {
		const gap = { from: "2025-12-01T00:00:00Z", until: "2025-12-03T00:00:00Z" };
		const chain = { baseline_status: "anchored", gaps: [gap] };
		expect(alerts(status({ chain_state: { chain } })))
			.toMatchObject([{ id: "gaps", details: ["2025-12-01 00:00:00 UTC to 2025-12-03 00:00:00 UTC"] }]);
		expect(alerts(status({ chain_state: { chain, accepted_gaps: [{ start: gap.from, end: gap.until }] } }))).toEqual([]);
	});

	test("errors, a stopped schedule and an overdue check are alerts; a hold is not", () => {
		expect(alerts(status({ phase: "error", last_error: "synthetic" }))).toMatchObject([{ id: "error", details: ["Reported error: synthetic"] }]);
		expect(ids(alerts(status({ phase: "stopped", lease_holder: null, next_poll: null })))).toEqual(["warning stopped"]);
		expect(alerts(status({ next_poll: "2025-12-31T23:50:00Z" }))).toEqual([]);
		expect(alerts(status({ next_poll: "2025-12-31T21:00:00Z" })))
			.toMatchObject([{ id: "overdue", details: [expect.stringContaining("due 3 hours ago, at 2025-12-31 21:00:00 UTC")] }]);
		expect(alerts(status({ phase: "held", next_poll: null }))).toEqual([]);
	});

	test("states read as words", () => {
		const gone = { lease_holder: null, next_poll: null };
		for (const [extra, label] of [[{}, "Waiting for the next check"], [gone, "Not running"], [{ phase: "error", ...gone }, "Stopped after an error"],
			[{ phase: "importing" }, "Importing an update"], [{ phase: "held" }, "Import on hold"], [{ phase: "later" }, "later"]] as const) {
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

test("Backfill uses readable units, times and durations", () => {
	const shown = text(renderToStaticMarkup(<BackfillView imports={feed(status(), { database_bytes: 1_073_741_824, imports: [{
		root: "/synthetic", scope_hash: "scope", source: "dump", classification: "active", first_observed_at: "2025-12-31T00:00:00+00:00",
		latest: { observed_at: "2026-01-01T00:00:00+00:00", ordinal: 10, complete: false, eta_seconds: 7200 },
	}] })} />));
	for (const part of ["1.5 MiB", "Database size · 1 GiB", "About 2 hours left", "2025-12-31 00:00:00 UTC → 2026-01-01 00:00:00 UTC",
		"Recently active", "Records read", "Connected to a baseline"]) expect(shown).toContain(part);
	expect(shown).not.toMatch(/Ordinal|\d{4}-\d\d-\d\dT/);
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
		for (const [name, value] of Object.entries({ window, document: window.document, navigator: { clipboard }, IS_REACT_ACT_ENVIRONMENT: true })) {
			Object.defineProperty(globalThis, name, { value, writable: true, configurable: true });
		}
		const { createRoot } = await import("react-dom/client");
		const mount = document.createElement("div");
		const root = createRoot(mount);
		await act(async () => root.render(<Alerts alerts={spanshAlerts(feed(broken("maintain --rebootstrap month --once")), now)} />));
		const command = mount.querySelector(".command")!.textContent!;
		await act(async () => mount.querySelector("button")!.click());
		expect(copied).toEqual(works ? [command] : []);
		expect(mount.querySelector('[role="status"]')?.textContent).toBe(works ? "Command copied" : "Clipboard unavailable. Select the command and copy it.");
		await act(async () => root.unmount());
		await window.happyDOM.close();
	});
});
