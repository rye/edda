import { focusManager, notifyManager, QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createMemoryHistory, RouterProvider } from "@tanstack/react-router";
import { afterEach, beforeEach, expect, test } from "bun:test";
import { Window } from "happy-dom";
import { act } from "react";
import type { Root } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { lastCutoff } from "../src/next/coverage-days";
import { CoverageView } from "../src/next/backend/coverage";
import { SpanshSummary } from "../src/next/backend/overview";
import { sectionSlug } from "../src/backend-paths";
import { sections } from "../src/next/backend/sections";
import type { ImportFeed, SpanshDump } from "../src/next/feeds";
import { dashboardRouter } from "../src/next/shell";
import { feedFixtures } from "./next-fixtures";

// Every page opens these: the session, the directory probe and the collector stream.
const shared = ["/dashboard/session", "/v1/dashboard/commanders", "/v1/dashboard/events", "/v1/galaxy/systems"];
const feeds: Record<string, string[]> = {
	coverage: ["/v1/dashboard/galaxy/coverage", "/v1/dashboard/galaxy/eddn-status", "/v1/dashboard/galaxy/imports"],
	status: ["/v1/dashboard/eddn/capture", "/v1/dashboard/galaxy/eddn-status", "/v1/dashboard/galaxy/imports"],
	ingest: ["/v1/dashboard/eddn", "/v1/dashboard/eddn/capture", "/v1/dashboard/galaxy/eddn-status"],
	events: [],
	backfill: ["/v1/dashboard/galaxy/imports"],
	timing: ["/v1/dashboard/galaxy/write-timing"],
	"query-performance": ["/v1/dashboard/galaxy/query-performance"],
	snapshots: ["/v1/dashboard/galaxy/coverage"],
	storage: ["/v1/dashboard/database"],
};

const person = (is_admin: boolean) => ({
	account: { id: "1", name: "Fixture Person", email: "person@example.test", is_admin }, passkeys: [], sessions: [], session: "1",
	recently_verified: false, sends_mail: false, moved: null, can: { manage_people: is_admin, maintain: is_admin },
});

let window: Window;
let root: Root | undefined;
let client: QueryClient;
let mount: HTMLDivElement;
/** The commander context feed's body, as text so that addresses keep every digit. */
let context: string | undefined;
let reads: Set<string>;
let commands: unknown[];
/** What the imports feed says about manual requests, if the dashboard has them. */
let manual: { ready: boolean; requests: SpanshDump[]; coveredUntil?: number; maintenance?: object | null } | undefined;
/** The signed-in person, if the server has accounts. */
let account: ReturnType<typeof person> | "signed out" | undefined;
let answer: () => Response | undefined;
/** What the server says about how it lets people in, instead of the usual answer. */
let session: (() => Promise<Response>) | undefined;
let previous: Record<string, PropertyDescriptor | undefined>;

beforeEach(() => {
	window = new Window({ url: "http://fixture.test" });
	window.HTMLCanvasElement.prototype.getContext = () => null;
	context = undefined;
	reads = new Set();
	commands = [];
	manual = undefined;
	account = undefined;
	session = undefined;
	answer = () => undefined;
	const fixture = feedFixtures();
	const globals = {
		window, document: window.document, localStorage: window.localStorage, IS_REACT_ACT_ENVIRONMENT: true, scrollTo: () => {},
		fetch: async (path: string, init: RequestInit = {}) => {
			const { pathname } = new URL(path, "http://fixture.test");
			reads.add(pathname);
			if (manual && pathname === "/v1/dashboard/galaxy/imports") return Response.json({
				...fixture.imports, maintenance: manual.maintenance === null ? undefined : { phase: "idle", lease_holder: "owner", next_poll: "2027-01-01T01:00:00Z",
					chain_state: { chain: { baseline_status: "anchored", covered_until: new Date(manual.coveredUntil ?? Date.now()).toISOString(), gaps: [] } }, ...manual.maintenance },
				spansh_dumps: manual.requests, spansh_worker_ready: manual.ready,
			});
			if (pathname === "/v1/dashboard/maintenance" && init.method === "POST") {
				const body = JSON.parse(String(init.body));
				commands.push(body);
				return answer() ?? Response.json({ status: "queued", tier: body.spansh }, { status: 202 });
			}
			if (pathname === "/dashboard/session" && session) return session();
			if (pathname === "/dashboard/session") return Response.json({ trusted_devices: true, accounts: account !== undefined });
			if (pathname === "/v1/account") return account === "signed out" ? new Response(null, { status: 401 }) : Response.json(account);
			if (pathname === "/v1/dashboard/galaxy/density") return Response.json(fixture.coverage);
			if (pathname === "/v1/dashboard/commander/context" && context) return new Response(context);
			const feed = fixture[pathname.split("/").at(-1) as keyof typeof fixture];
			return feed ? Response.json(feed) : new Response(null, { status: 404 });
		},
	};
	previous = Object.fromEntries(Object.keys(globals).map(key => [key, Object.getOwnPropertyDescriptor(globalThis, key)]));
	for (const [key, value] of Object.entries(globals)) {
		Object.defineProperty(globalThis, key, { value, writable: true, configurable: true });
	}
	notifyManager.setScheduler(queueMicrotask);
	client = new QueryClient({ defaultOptions: { queries: { retry: false, gcTime: 0 } } });
});

afterEach(async () => {
	await act(async () => root?.unmount());
	root = undefined;
	client.clear();
	notifyManager.setScheduler(callback => setTimeout(callback, 0));
	for (const [key, descriptor] of Object.entries(previous)) {
		if (descriptor) Object.defineProperty(globalThis, key, descriptor);
		else Reflect.deleteProperty(globalThis, key);
	}
	await window.happyDOM.close();
});

const settle = () => act(async () => { await Bun.sleep(60); });
const heading = () => mount.querySelector("h1")?.textContent;
const current = (nav: string) => [...mount.querySelectorAll(`nav[aria-label="${nav}"] [aria-current="page"]`)].map(link => link.textContent);

async function open(path: string) {
	const history = createMemoryHistory({ initialEntries: ["/explorer", path] });
	const router = dashboardRouter(history);
	const { createRoot } = await import("react-dom/client");
	mount = document.createElement("div");
	document.body.append(mount);
	root = createRoot(mount);
	await act(async () => root!.render(<QueryClientProvider client={client}><RouterProvider router={router} /></QueryClientProvider>));
	await settle();
	return router;
}

const located = (address: string) => `{
	"confirmed_location": { "system_name": "Fixture Reach", "system_address": ${address}, "observation": {
		"source_age_seconds": 183600, "source_age_status": "known", "receipt_age_seconds": 7200, "receipt_age_status": "known", "stale": true
	} },
	"freshness_policy": { "version": 1, "basis": "source_observation_age", "max_age_seconds": 3600 },
	"location_confidence": "incomplete_prefix", "transport_gap": true
}`;
const locationCard = () => mount.querySelector('[aria-labelledby="commander-context"]')!;
function expectUncertainty() {
	const freshness = locationCard().querySelector('[data-freshness="location"]')!;
	expect(freshness.textContent).toContain("observed 2 d 3 h ago · received 2 h 0 min ago · stale under source-age policy · journal gap detected");
	expect(freshness.closest("details")).toBeNull();
	expect(locationCard().querySelector(".metrics")?.textContent).toContain("Location confidenceIncomplete");
}

test("Commander opens the explorer and a station search at the exact confirmed system", async () => {
	for (const address of ["9007199254740993", "18446744073709551615"]) {
		for (const [index, href] of [`/system/${address}`, `/explorer?system=${address}`, `/search?mode=stations&system=${address}`].entries()) {
			context = located(address);
			const router = await open("/commander");
			expectUncertainty();
			const links = [...locationCard().querySelectorAll("a")];
			expect(links.map(link => [link.textContent, link.getAttribute("href")])[index]).toEqual([["Open system page", "Explore system", "Find nearby stations"][index], href]);
			expect(links).toHaveLength(3);
			await act(async () => links[index].click());
			await settle();
			expect(router.state.location.pathname).toBe(href.split("?")[0]);
			if (index) expect(new URLSearchParams(router.state.location.searchStr).get("system")).toBe(address);
			await act(async () => root!.unmount());
			root = undefined;
			mount.remove();
		}
	}
});

test("Commander offers no shortcut without a valid system address", async () => {
	for (const address of ["null", "0", "-5", '""', '"007"', '"Fixture"', "18446744073709551616"]) {
		context = located(address);
		await open("/commander");
		expectUncertainty();
		expect([address, locationCard().querySelectorAll("a").length]).toEqual([address, 0]);
		await act(async () => root!.unmount());
		root = undefined;
		mount.remove();
	}
	context = '{ "confirmed_location": null, "location_confidence": "unknown" }';
	await open("/commander");
	expect(locationCard().textContent).toContain("No confirmed location");
	expect(locationCard().querySelectorAll("a")).toHaveLength(0);
});

test("section ids are unique slugs in the documented order", async () => {
	const ids = sections.map(section => section.id);
	expect(ids).toEqual(["coverage", "status", "ingest", "events", "backfill", "timing", "query-performance", "snapshots", "storage"]);
	expect(new Set(ids).size).toBe(ids.length);
	for (const { id, label, description } of sections) {
		expect(id).toMatch(sectionSlug);
		expect(label && description).toBeTruthy();
	}
	const readme = await Bun.file(new URL("../README.md", import.meta.url)).text();
	expect([...readme.matchAll(/^\| ([^|]+) \| `\/backend\/([^`]+)` \|/gm)].map(([, label, id]) => [id, label]))
		.toEqual(sections.map(({ id, label }) => [id, label]));
});

for (const { id, label, description } of sections) {
	test(`/backend/${id} opens ${label} and reads only its own feeds`, async () => {
		await open(`/backend/${id}`);
		expect([...mount.querySelectorAll("h1")].map(h1 => h1.textContent)).toEqual([label]);
		expect(mount.textContent).toContain(description);
		expect(current("Dashboard")).toEqual(["Maintenance"]);
		expect(current("Maintenance sections")).toEqual([label]);
		expect([...reads].sort()).toEqual([...shared, ...feeds[id]].sort());
		expect(mount.querySelectorAll('[data-metric="latency"]')).toHaveLength(id === "timing" ? 1 : 0);
		const link = mount.querySelector('main p > a[href="/backend/timing"]');
		if (id === "backfill" || id === "ingest") expect(link?.getAttribute("href")).toBe("/backend/timing");
	});
}

test("status links every section and tells an unknown schedule from an idle one", async () => {
	await open("/backend/status");
	expect(heading()).toBe("Status");
	expect(mount.textContent).toContain("No report from the import worker");
	// The summary comes before the panels, and nothing on this page changes anything.
	const summary = mount.querySelector("main section[data-tone]")!;
	expect(summary.querySelector("h2")?.textContent).toBe("Not everything can be checked");
	expect(mount.querySelector("main h2") === summary.querySelector("h2")).toBe(true);
	expect(mount.querySelector("main section button")).toBeNull();
	for (const section of sections.filter(({ id }) => id !== "status")) {
		expect(mount.querySelector(`main section a[href="/backend/${section.id}"]`)).not.toBeNull();
	}
	const data = { ...feedFixtures().imports, maintenance: {
		phase: "idle", tier: null, etag: null, last_modified: null, bytes: null, ordinal: null, lease_holder: null,
		next_poll: "2026-12-26T08:00:00Z", last_error: "Cannot fetch day", chain_state: { broken_chain: {}, latest_generations: [{
			kind: "week", complete: true, artifact: "test", nominal_cutoff: "2026-12-25T22:00:00Z",
			window_start: "2026-12-18T22:00:00Z", effective_cutoff: "2026-12-25T20:00:00Z",
		}] },
	} };
	const html = renderToStaticMarkup(<SpanshSummary data={data} status="Offline" />);
	for (const note of ["Waiting for the next check", "2026-12-26T08:00:00.000Z", "The last request failed", "import report is from"]) expect(html).toContain(note);
});

const requestable = (): SpanshDump[] => [
	{ tier: "month", state: "ready", can_request: true, requested_at: null },
	{ tier: "week", state: "completed", can_request: true, requested_at: "2026-12-24T00:00:00Z" },
	{ tier: "day", state: "ready", can_request: true, requested_at: null },
];
const choices = () => [...mount.querySelectorAll<HTMLInputElement>('input[type="checkbox"]')];
const button = (name: string) => [...mount.querySelectorAll<HTMLButtonElement>("main button")].find(({ textContent }) => textContent === name)!;
const click = (...elements: HTMLElement[]) => act(async () => { for (const element of elements) element.click(); });
const activity = (tier: string) => mount.querySelector(`[data-import="${tier}"]`)?.textContent ?? "";
const announced = () => [...mount.querySelectorAll('main [role="status"]')].map(({ textContent }) => textContent).join(" ");
const refetch = async () => {
	await act(async () => { await client.invalidateQueries({ queryKey: ["imports"] }); });
	await settle();
};

test("several imports go out with one button, once each, and count as queued before the feed shows them", async () => {
	manual = { ready: true, requests: requestable() };
	await open("/backend/coverage");
	expect(commands).toEqual([]);
	expect(button("Import selected").disabled).toBe(true);
	// The order of the clicks does not matter: the longest goes first.
	for (const index of [2, 0, 1]) await click(choices()[index]);
	expect(choices().map(({ checked }) => checked)).toEqual([true, true, true]);
	await act(async () => button("Import selected").focus());
	await click(button("Import selected"), button("Import selected"));
	await settle();
	// The button is disabled now, so the keyboard goes on from the answer.
	expect(document.activeElement?.textContent).toContain("in the queue");
	expect(commands).toEqual(["month", "week", "day"].map(spansh => ({ spansh, apply: true })));
	await refetch();
	expect(choices().map(({ disabled, checked }) => [disabled, checked])).toEqual(Array(3).fill([true, false]));
	expect(announced()).toContain("The 30-day import and the 7-day import and the 1-day import are in the queue.");
	expect([activity("month"), activity("week")]).toEqual([expect.stringContaining("Starts as soon as the worker is free"), expect.stringContaining("Starts after the 30-day import")]);
	await click(...choices());
	expect(button("Import selected").disabled).toBe(true);
	expect(commands).toHaveLength(3);
});

const found = (extra: Partial<NonNullable<SpanshDump["latest"]>> = {}): NonNullable<SpanshDump["latest"]> => {
	const cutoff = Math.floor((Date.now() - 8 * 3_600_000) / 86_400_000) * 86_400_000;
	const iso = (at: number) => new Date(at).toISOString();
	return { artifact: "a", published_at: iso(Date.now() - 3_600_000), window_start: iso(cutoff - 30 * 86_400_000), window_end: iso(cutoff), bytes: 1, checked_at: iso(Date.now()), imported: false, imported_at: null, ...extra };
};

test("each change is announced, and what went wrong comes with the next safe step", async () => {
	manual = { ready: true, requests: requestable() };
	await open("/backend/coverage");
	await click(choices()[0]);
	await click(button("Import selected"));
	await settle();
	const progress = { phase: "importing", source_position: 400, source_total: 1000, eta_seconds: 5400, observed_at: new Date().toISOString() } as const;
	for (const [state, reason, text, next] of [
		["running", null, "40%, about 90 minutes left", undefined],
		["completed", null, "is imported", undefined], ["failed", "download_failed", "nothing was imported", "Try again"], ["failed", "a_later_code", "the cause is not known here", "Try again"],
		["failed", "no_baseline", "The first import runs on the server", undefined], ["expired", null, "did not take it in time", "Try again"], ["interrupted", null, "goes on where it was", "Try again"],
	] as const) {
		manual.requests = [{ tier: "month", state, can_request: state !== "running", requested_at: "2026-12-25T00:00:00Z", reason, latest: found({ imported: state === "completed" }), progress: state === "running" ? progress : null }, ...requestable().slice(1)];
		await refetch();
		expect([state, reason, activity("month")]).toEqual([state, reason, expect.stringContaining(text)]);
		expect(announced()).toContain({ running: "Importing", completed: "Imported", failed: "Failed", expired: "Not started", interrupted: "Stopped" }[state]);
		expect([...mount.querySelectorAll('[data-import="month"] button')].map(({ textContent }) => textContent)).toEqual(next ? [next] : []);
		expect(activity("month")).not.toContain(reason ?? "—");
		expect(choices()[0].disabled).toBe(state === "running" || state === "completed");
	}
	// A dump that leaves a gap offers the longest one instead.
	manual.requests = [{ ...requestable()[0], requested_at: "2026-12-26T00:00:00Z" }, requestable()[1], { tier: "day", state: "failed", reason: "gap", can_request: true, requested_at: "2026-12-25T00:00:00Z" }];
	await refetch();
	await click(button("Import 30 days instead"));
	await settle();
	expect(commands.at(-1)).toEqual({ spansh: "month", apply: true });
});

const dayMs = 86_400_000;
/** The dumps of each length that end at the same time. */
const latestDumps = (extra: Partial<SpanshDump>[] = []): SpanshDump[] => requestable().map((dump, index) => {
	const latest = found();
	return { ...dump, state: "ready", requested_at: null, latest: { ...latest, window_start: new Date(Date.parse(latest.window_end!) - [30, 7, 1][index] * dayMs).toISOString() }, ...extra[index] };
});
const cards = () => choices().map(choice => choice.closest("label")!.textContent!);

test("a dump that would leave days missing says what it needs before anyone asks for it, and goes out after that", async () => {
	manual = { ready: true, requests: latestDumps([{}, { state: "failed", reason: "gap", requested_at: "2026-12-25T00:00:00Z" }]) };
	manual.coveredUntil = Date.parse(manual.requests[0].latest!.window_end!) - 9 * dayMs;
	await open("/backend/coverage");
	expect(choices().map(({ disabled }) => disabled)).toEqual([false, true, true]);
	expect(cards()[0]).toContain("Fills ");
	for (const card of cards().slice(1)) {
		expect(card).toContain("Needs the 30-day import first");
		expect(card).not.toMatch(/Fills|Adds|covered already/);
	}
	expect(activity("week")).toContain("This dump needs the 30-day import first.");
	// With the longer one, the shorter ones work too.
	await click(choices()[0]);
	expect(choices().map(({ disabled }) => disabled)).toEqual([false, false, false]);
	expect(cards()[1]).toContain("Fills ");
	await click(choices()[1]);
	// Without it, the choice of a shorter one does not count.
	await click(choices()[0]);
	expect(choices().map(({ checked }) => checked)).toEqual([false, false, false]);
	expect(button("Import selected").disabled).toBe(true);
	await click(choices()[0]);
	// If the longer one is not accepted, the shorter one is not sent.
	answer = () => Response.json({ error: "request_unavailable" }, { status: 409 });
	await click(button("Import selected"));
	await settle();
	expect(commands).toEqual([{ spansh: "month", apply: true }]);
	expect(announced()).toContain("The 7-day import was not requested.");
	answer = () => undefined;
	await click(button("Import selected"));
	await settle();
	expect(commands.slice(1).map(command => (command as { spansh: string }).spansh)).toEqual(["month", "week"]);
});

test("when no dump reaches the end of coverage, each says so and Status has the next step", async () => {
	manual = { ready: true, requests: latestDumps([{ state: "failed", reason: "gap", requested_at: "2026-12-25T00:00:00Z" }]) };
	manual.coveredUntil = Date.parse(manual.requests[0].latest!.window_end!) - 45 * dayMs;
	await open("/backend/coverage");
	expect(choices().map(({ disabled }) => disabled)).toEqual([true, true, true]);
	for (const card of cards()) expect(card).toContain("Starts after the end of coverage. Status has the steps");
	expect(mount.querySelector("main h2")?.textContent).toBe("None of the last 30 days are covered");
	expect(activity("month")).toContain("Status has the steps for a new start.");
	expect(mount.querySelector('[data-import="month"] a')?.getAttribute("href")).toBe("/backend/status");
	expect(mount.querySelector('[data-import="month"] button')).toBeNull();
});

test("a download shows how much has arrived, and no made-up percentage", async () => {
	manual = { ready: true, requests: requestable() };
	await open("/backend/coverage");
	const [GiB, latest] = [1024 ** 3, found({ bytes: 4 * 1024 ** 3 })];
	const show = async (sizes: object) => {
		manual!.requests = [{ ...requestable()[0], state: "running", can_request: false, requested_at: "2026-12-25T00:00:00Z", latest, progress: { phase: "downloading", ...sizes } }, ...requestable().slice(1)];
		await refetch();
		return activity("month");
	};
	// Before the first update, and with a worker that does not report it.
	for (const sizes of [{}, { bytes_received: null, bytes_total: 4 * GiB }]) {
		const text = await show(sizes);
		expect(text).toContain("Downloading 4 GiB.");
		expect(text).not.toContain("%");
		expect(mount.querySelector('[data-import="month"] [role="meter"]')).toBeNull();
	}
	expect(await show({ bytes_received: 1 * GiB, bytes_total: 4 * GiB })).toContain("1 GiB of 4 GiB, 25%");
	expect(mount.querySelector('[data-import="month"] [role="meter"]')!.getAttribute("aria-valuenow")).toBe("25");
	expect(cards()[0]).toContain("Downloading, 1 GiB of 4 GiB");
	expect(await show({ bytes_received: 4 * GiB, bytes_total: 4 * GiB })).toContain("The worker verifies the download");
	expect(cards()[0]).toContain("Verifying the download");
	expect(activity("month")).not.toContain("%");
});

test("only the very dump that was imported before is unavailable, and it says so", async () => {
	const imported_at = new Date(Date.now() - 5.1 * 3_600_000).toISOString();
	const latest = found({ imported: true, imported_at });
	const old = { ...latest, published_at: new Date(Date.now() - 30 * 3_600_000).toISOString() };
	manual = { ready: true, requests: requestable().map((dump, index) => ({ ...dump, latest: [latest, old, found()][index] })) };
	await open("/backend/coverage");
	expect(choices().map(({ disabled }) => disabled)).toEqual([true, false, false]);
	const cards = choices().map(choice => choice.closest("label")!.textContent!);
	expect(cards[0]).toContain("Already imported 5 hours ago");
	// Dumps come out every day, so one that was found longer ago may have a successor.
	expect(cards[1]).toContain("A newer one may be out");
	expect(cards[2]).toContain("This dump isn't imported");
});

test("a refused or unconfirmed request stays possible, says why, and stops the rest", async () => {
	manual = { ready: true, requests: requestable() };
	await open("/backend/coverage");
	for (const [status, error, text, sent] of [[409, "request_pending", "30-day import was already in the queue", 2],
		[409, "request_unavailable", "worker is stopped", 2], [503, "fixture", "Nobody knows whether the 30-day import was requested", 1]] as const) {
		commands.length = 0;
		answer = () => (commands.at(-1) as { spansh: string }).spansh === "month" ? Response.json({ error }, { status }) : Response.json({ error: "request_unavailable" }, { status: 409 });
		for (const choice of choices().slice(0, 2)) if (!choice.checked) await click(choice);
		await click(button("Import selected"));
		await settle();
		expect(announced()).toContain(text);
		expect(commands).toHaveLength(sent);
		expect(choices()[0].disabled).toBe(false);
	}
	expect(announced()).toContain("The 7-day import was not requested.");
});

test("a worker whose lease expired takes no request although its status row looks idle", async () => {
	manual = { ready: false, requests: requestable().map(item => ({ ...item, can_request: false })) };
	await open("/backend/coverage");
	expect(choices().map(({ disabled }) => disabled)).toEqual([true, true, true]);
	expect(mount.textContent).toContain("The import worker is not running");
});

const silent = () => requestable().map(item => ({ ...item, can_request: false }));
const scheduled = { phase: "importing", source_position: 1200, source_total: 1000, eta_seconds: 60, observed_at: new Date().toISOString() } as const;

test("an earlier worker that is busy is not called stopped, and nobody is told to start it", async () => {
	manual = { ready: false, requests: silent().map((dump, index) => index === 1 ? { ...dump, progress: scheduled } : dump), maintenance: { phase: "importing", tier: "week", next_poll: null } };
	await open("/backend/coverage");
	const says = (...texts: string[]) => { for (const text of texts) expect(mount.querySelector("main")!.textContent).toContain(text); };
	says("The import worker is busy", "Imports can be requested when the worker is done.");
	expect(mount.textContent).not.toMatch(/not running|Start it/);
	// Without progress, only its last report says so.
	Object.assign(manual, { requests: silent(), maintenance: { phase: "polling", next_poll: null } });
	await refetch();
	says("was busy at its last report", "Imports can be requested when the worker is done.");
	manual.maintenance = { phase: "idle", next_poll: null };
	await refetch();
	says("was busy at its last report");
	manual.maintenance = { phase: "stopped", lease_holder: null, next_poll: null };
	await refetch();
	says("The import worker is not running. Start it on the server.");
	manual.maintenance = { chain_state: null };
	await refetch();
	says("Nothing is imported yet that these dumps could extend.");
	// Nobody can tell the two causes apart.
	manual.maintenance = null;
	await refetch();
	says("Either none has run yet, or the dashboard's database login cannot read edda_galaxy.maintenance_status.");
	expect(mount.textContent).not.toContain("not running");
});

test("a dump that cannot be requested while the worker is ready says why", async () => {
	manual = { ready: true, requests: requestable().map((dump, index) => ({ ...dump, can_request: index > 0 })) };
	await open("/backend/coverage");
	expect(choices().map(({ disabled }) => disabled)).toEqual([true, false, false]);
	expect(cards().map(card => card.includes("doesn't support this one yet"))).toEqual([true, false, false]);
});

test("the card and the list say the same about what the schedule imports, without the times of an older request", async () => {
	const old = { started_at: "2026-01-02T00:00:00Z", requested_at: "2026-01-02T00:00:00Z", finished_at: "2026-01-02T01:00:00Z" };
	manual = { ready: true, requests: requestable() };
	await open("/backend/coverage");
	for (const [phase, card, word] of [["importing", "Is being imported now", "Importing"], ["held", "Is on hold on the server", "On hold"], ["checking", "The newest one is being looked up", "Starting"], ["downloading", "Is being downloaded now", "Downloading"]] as const) {
		// The last request was completed long ago, or one waits while the schedule is at it.
		for (const state of ["completed", "queued"] as const) {
			manual.requests = [{ ...requestable()[0], ...old, state, can_request: false, progress: { ...phase === "importing" && scheduled, phase } }, ...requestable().slice(1)];
			await refetch();
			expect([phase, state, cards()[0]]).toEqual([phase, state, expect.stringContaining(card)]);
			expect(cards()[0]).not.toContain("Waits");
			expect(choices()[0].disabled).toBe(true);
			expect([phase, mount.querySelector('[data-import="month"] header')!.textContent]).toEqual([phase, `30-day import${word}`]);
		}
	}
	// It cannot be more than done.
	manual.requests = [{ ...requestable()[0], ...old, state: "running", can_request: false, progress: scheduled }, ...requestable().slice(1)];
	await refetch();
	expect(activity("month")).toContain("100%");
	expect(mount.querySelector('[data-import="month"] time')?.getAttribute("datetime")).toBe("2026-01-02T00:00:00.000Z");
});

test("a request that the server does not understand was not sent into the dark", async () => {
	manual = { ready: true, requests: requestable() };
	await open("/backend/coverage");
	answer = () => Response.json({ error: "invalid_request" }, { status: 400 });
	for (const choice of choices().slice(0, 2)) await click(choice);
	await click(button("Import selected"));
	await settle();
	expect(announced()).toContain("did not understand the request for the 30-day import, and nothing was requested");
	expect(announced()).not.toContain("did not answer");
	expect(commands).toHaveLength(1);
});

for (const status of [401, 403]) for (const accounts of [true, false]) test(`after a ${status} everyone sees that nothing was requested, ${accounts ? "with" : "without"} accounts`, async () => {
	if (accounts) account = person(true);
	manual = { ready: true, requests: requestable() };
	await open("/backend/coverage");
	answer = () => {
		if (accounts) account = status === 401 ? "signed out" : person(false);
		return Response.json({ error: "refused" }, { status });
	};
	await click(choices()[0]);
	await click(button("Import selected"));
	await settle();
	const note = () => [...document.querySelectorAll('[role="alert"]')].map(({ textContent }) => textContent).join(" ");
	expect(note()).toContain("Nothing was requested for the 30-day import");
	await act(async () => { [...document.querySelectorAll("button")].find(({ textContent }) => textContent === "Close")!.click(); });
	expect(note()).not.toContain("Nothing was requested");
});

test("a dump that ended early is not called missing, and older missing days are not called fine", async () => {
	const at = (cutoff: number, hours: number) => new Date(cutoff + hours * 3_600_000).toISOString();
	const latest = lastCutoff(Date.now()), full = { artifact: "full", cutoff: at(latest, -24 * 45) };
	const generation = { artifact: "day", kind: "day", complete: true, nominal_cutoff: at(latest, 0), effective_cutoff: at(latest, -2), window_start: at(latest, -24) };
	const chain = { anchor: full, baseline_status: "unanchored", covered_until: at(latest, -2), gaps: [] as object[] };
	manual = { ready: true, requests: requestable(), maintenance: { chain_state: { chain, generations: [generation] } } };
	await open("/backend/coverage");
	const says = () => mount.querySelector("main")!.textContent!;
	expect(says()).toContain("Its dump is imported, but the newest report in it is from");
	expect(says()).not.toContain("not imported yet");
	chain.gaps = [{ from: at(latest, -24 * 40), until: at(latest, -24 * 38) }];
	await refetch();
	expect(mount.querySelector("main h2")?.textContent).toBe("The last 30 days are covered, but older days are missing");
	expect(mount.querySelector("main [data-tone]")?.getAttribute("data-tone")).toBe("warn");
	expect(says()).not.toContain("Nothing is missing");
	// A dump from which nothing came does not count.
	chain.gaps = [];
	manual.maintenance = { chain_state: { chain, generations: [] } };
	await refetch();
	expect(says()).toContain("its dump is not imported yet");
	expect(mount.querySelector("main [data-tone]")?.getAttribute("data-tone")).toBe("ok");
});

test("nothing can be requested while the last answer is old or the server does not answer", async () => {
	const feed = (age: number): ImportFeed => ({ ...feedFixtures().imports, spansh_dumps: requestable(), spansh_worker_ready: true, received_at_ms: Date.now() - age,
		maintenance: { phase: "idle", chain_state: { chain: { baseline_status: "anchored", covered_until: "2026-12-30T22:00:00Z", gaps: [] } } } as never });
	const show = (age: number, error?: string) => {
		const html = renderToStaticMarkup(<QueryClientProvider client={client}><CoverageView imports={feed(age)} importError={error} /></QueryClientProvider>);
		return [html.match(/<input[^>]*disabled/g)?.length ?? 0, html] as const;
	};
	expect(show(0)[0]).toBe(0);
	for (const [disabled, html] of [show(180_000), show(0, "Feed unavailable.")]) {
		expect(disabled).toBe(3);
		expect(html).toContain("nothing can be imported");
		// What was known stays.
		expect(html).toContain("covered");
	}
	expect(show(180_000)[1]).toContain("The server last answered 3 minutes ago");
});

test("the days can be read one by one with the arrow keys, and each says what covers it", async () => {
	manual = { ready: true, requests: requestable() };
	await open("/backend/coverage");
	const row = [...mount.querySelectorAll<HTMLButtonElement>('[aria-label^="The last 30 days"] button')];
	expect(row).toHaveLength(30);
	expect(row.filter(({ tabIndex }) => tabIndex === 0)).toHaveLength(1);
	await act(async () => row[29].focus());
	const text = () => mount.querySelector("#coverage-day")!.textContent!;
	const last = text();
	await act(async () => row[29].dispatchEvent(new window.KeyboardEvent("keydown", { key: "ArrowLeft", bubbles: true }) as unknown as Event));
	expect(document.activeElement).toBe(row[28]);
	expect(text()).not.toBe(last);
	// New data must not move the focus.
	await refetch();
	expect(document.activeElement).toBe(row[28]);
});

test("switching sections unmounts the previous one and keeps the shell", async () => {
	const router = await open("/backend/backfill?note=kept");
	expect(current("Maintenance sections")).toEqual(["Import worker"]);
	const header = mount.querySelector("header");
	reads.clear();
	await act(async () => { await router.navigate({ to: "/backend/timing" }); });
	await settle();
	expect(heading()).toBe("Write speed");
	expect(mount.querySelector('main [aria-label="Read so far"]')).toBeNull();
	expect(mount.querySelector("header")).toBe(header);
	expect([...reads]).toEqual(feeds.timing);
	// One chart covers both sources and names EDDN.
	expect(mount.querySelector('[aria-label="decode p99"]')).not.toBeNull();
	expect(mount.querySelector('[aria-label="eddn · write p99"]')?.getAttribute("aria-pressed")).toBe("true");
});

test("following Maintenance from its first section adds no history entry", async () => {
	const router = await open("/backend/coverage");
	for (let i = 0; i < 2; i++) {
		await act(async () => {
			mount.querySelector<HTMLAnchorElement>('nav[aria-label="Dashboard"] a[href="/backend"]')!.click();
		});
		await settle();
	}
	expect(heading()).toBe("Coverage & imports");
	expect(router.history.length).toBe(2);
});

test("an unknown section names the problem and keeps both navigations", async () => {
	await open("/backend/not-a-section");
	expect(heading()).toBe("No such section");
	expect(current("Dashboard")).toEqual(["Maintenance"]);
	expect(current("Maintenance sections")).toEqual([]);
	expect(mount.querySelectorAll('nav[aria-label="Maintenance sections"] a')).toHaveLength(sections.length);
	expect([...reads].sort()).toEqual(shared);
});

test("the client router replaces earlier paths and keeps their query", async () => {
	const system = "18446744073709551615";
	for (const [from, to] of [["/", "/explorer"], ["/galaxy", "/explorer"], ["/backend", "/backend/coverage"], ["/backend/", "/backend/coverage"], ["/backfill", "/backend/backfill"],
		["/events", "/backend/events"], ["/ingest", "/backend/ingest"], ["/storage", "/backend/storage"]]) {
		const router = await open(`${from}?system=${system}&note=a`);
		const { pathname, search } = new URL(router.history.location.href, "http://fixture.test");
		expect([from, pathname]).toEqual([from, to]);
		expect(Object.fromEntries(new URLSearchParams(search))).toEqual({ system, note: "a" });
		// The redirect replaces its entry, so Back leaves it.
		expect(router.history.length).toBe(2);
		await act(async () => root!.unmount());
		root = undefined;
		mount.remove();
	}
});

test("Coverage & imports shows the timeline and the import buttons, and opens first", async () => {
	manual = { ready: true, requests: requestable() };
	await open("/backend");
	expect(heading()).toBe("Coverage & imports");
	expect(choices()).toHaveLength(3);
	// The headline, the choices and the chart, in this order.
	expect([...mount.querySelectorAll("main h2")].map(({ textContent }) => textContent)).toEqual([expect.stringMatching(/covered|missing/), "Import the latest dumps", "Where it comes from"]);
	// The fixture has no EDDN status. The rest of the page is unaffected.
	expect(mount.querySelector("main")!.textContent).toContain("The live feed is unknown.");
});

const links = () => [...mount.querySelectorAll('nav[aria-label="Dashboard"] a')].map(link => link.textContent);
const density = "/v1/dashboard/galaxy/density";
const maintenanceFeeds = () => [...reads].filter(path => /^\/v1\/dashboard\/(?:eddn|database|galaxy|maintenance)/.test(path)
	&& path !== "/v1/dashboard/galaxy/explorer" && path !== density);

test("without accounts everyone may open Maintenance", async () => {
	await open("/commander");
	expect(links()).toEqual(["Galaxy", "Search", "Commander", "Maintenance"]);
});

test("an administrator gets Maintenance and Account", async () => {
	account = person(true);
	await open("/explorer");
	expect(maintenanceFeeds()).toEqual(["/v1/dashboard/galaxy/coverage"]);
	expect(reads.has(density)).toBe(false);
	await act(async () => root!.unmount());
	root = undefined;
	mount.remove();
	const router = await open("/commander");
	expect(links()).toEqual(["Galaxy", "Search", "Commander", "Maintenance", "Account"]);
	await act(async () => mount.querySelector<HTMLAnchorElement>('nav[aria-label="Dashboard"] a[href="/backend"]')!.click());
	await settle();
	expect(router.state.location.pathname).toBe("/backend/coverage");
	expect(heading()).toBe("Coverage & imports");
	expect(maintenanceFeeds().sort()).toEqual(feeds.coverage);
});

test("a normal user reaches no maintenance page by navigation or address, and requests none of its feeds", async () => {
	account = person(false);
	for (const path of ["/commander", "/explorer", "/galaxy", "/backend", "/backend/not-a-section", "/ingest", ...sections.map(({ id }) => `/backend/${id}`)]) {
		await open(path);
		expect([path, links()]).toEqual([path, ["Galaxy", "Search", "Commander", "Account"]]);
		expect(mount.querySelector('nav[aria-label="Maintenance sections"], a[href^="/backend"]')).toBeNull();
		// Without tiles, the map draws the density feed, which has nothing else about the installation.
		if (path === "/explorer") {
			expect(reads.has(density)).toBe(true);
			expect(mount.querySelector(".explorer-notice")?.textContent).toBe("The detailed map could not be loaded. This is a coarser one, without heights or single systems.");
		}
		if (/^\/(?:backend|ingest)/.test(path)) expect([path, heading()]).toEqual([path, "Administrators only"]);
		expect([path, maintenanceFeeds()]).toEqual([path, []]);
		await act(async () => root!.unmount());
		root = undefined;
		mount.remove();
	}
});

test("Maintenance stays away until the server says who may open it", async () => {
	for (const unknown of [() => new Promise<Response>(() => {}), async () => new Response(null, { status: 503 })]) {
		session = unknown;
		await open("/explorer");
		expect(links()).toEqual(["Galaxy", "Search", "Commander"]);
		await act(async () => root!.unmount());
		root = undefined;
		mount.remove();
		client.clear();
	}
});

test("a changed permission is noticed when the window gets the focus and when Maintenance opens", async () => {
	account = person(true);
	const router = await open("/backend/coverage");
	expect(heading()).toBe("Coverage & imports");
	account = person(false);
	await act(async () => {
		focusManager.setFocused(false);
		focusManager.setFocused(true);
	});
	await settle();
	focusManager.setFocused(undefined);
	expect(heading()).toBe("Administrators only");
	expect(links()).toEqual(["Galaxy", "Search", "Commander", "Account"]);
	await act(async () => router.navigate({ to: "/commander" }));
	account = person(true);
	await act(async () => router.navigate({ to: "/backend" }));
	await settle();
	expect(heading()).toBe("Coverage & imports");
	expect(links()).toContain("Maintenance");
});

test("nobody who is signed out sees the navigation", async () => {
	account = "signed out";
	await open("/backend");
	expect(heading()).toBe("Sign in");
	expect(links()).toEqual([]);
	expect(maintenanceFeeds()).toEqual([]);
});

test("Snapshots shows both cards with metrics, coverage, gaps and maps", async () => {
	await open("/backend/snapshots");
	const card = (kind: string) => mount.querySelector(`[data-snapshot="${kind}"]`)!;
	for (const text of ["Everything stored", "Population unknown", "Covered until", "Continuous since", "1 gap"]) {
		expect(card("store").textContent).toContain(text);
	}
	expect(card("import").textContent).toContain("Records read50");
	expect(mount.querySelectorAll("[data-snapshot] figure.density canvas")).toHaveLength(2);
});
