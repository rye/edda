import { focusManager, notifyManager, QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createMemoryHistory, RouterProvider } from "@tanstack/react-router";
import { afterEach, beforeEach, expect, test } from "bun:test";
import { Window } from "happy-dom";
import { act } from "react";
import type { Root } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { SpanshSummary } from "../src/next/backend/overview";
import { sectionSlug } from "../src/backend-paths";
import { sections } from "../src/next/backend/sections";
import type { SpanshDump } from "../src/next/feeds";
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
let manual: { ready: boolean; requests: SpanshDump[] } | undefined;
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
				...fixture.imports, maintenance: { phase: "idle", lease_holder: "owner", next_poll: "2027-01-01T01:00:00Z",
					chain_state: { chain: { covered_until: "2026-12-30T22:00:00Z", gaps: [] } } },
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
		const link = mount.querySelector('main .caption a[href="/backend/timing"]');
		if (id === "backfill" || id === "ingest") expect(link?.getAttribute("href")).toBe("/backend/timing");
	});
}

test("status links every section and tells an unknown schedule from an idle one", async () => {
	await open("/backend/status");
	expect(heading()).toBe("Status");
	expect(mount.textContent).toContain("No maintenance report");
	expect(mount.querySelector(".maintenance-alerts h2")?.textContent).toBe("Not everything can be checked");
	expect(mount.querySelector(".maintenance-grid button")).toBeNull();
	for (const section of sections.filter(({ id }) => id !== "status")) {
		expect(mount.querySelector(`.maintenance-grid a[href="/backend/${section.id}"]`)).not.toBeNull();
	}
	const data = { ...feedFixtures().imports, maintenance: {
		phase: "idle", tier: null, etag: null, last_modified: null, bytes: null, ordinal: null, lease_holder: null,
		next_poll: "2026-12-26T08:00:00Z", last_error: "Cannot fetch day", chain_state: { broken_chain: {}, latest_generations: [{
			kind: "week", complete: true, artifact: "test", nominal_cutoff: "2026-12-25T22:00:00Z",
			window_start: "2026-12-18T22:00:00Z", effective_cutoff: "2026-12-25T20:00:00Z",
		}] },
	} };
	const html = renderToStaticMarkup(<SpanshSummary data={data} status="Offline" />);
	for (const note of ["Waiting for the next check", "08:00:00 UTC", "Offline · stale", "2026-12-25 20:00:00 UTC", "No daily import reported"]) expect(html).toContain(note);
});

const requestable = (): SpanshDump[] => [
	{ tier: "month", state: "ready", can_request: true, requested_at: null },
	{ tier: "week", state: "completed", can_request: true, requested_at: "2026-12-24T00:00:00Z" },
	{ tier: "day", state: "ready", can_request: true, requested_at: null },
];
const syncButtons = () => [...mount.querySelectorAll<HTMLButtonElement>(".spansh-requests button")];
const announced = () => mount.querySelector('.spansh-requests [role="status"]')?.textContent;
const refetch = async () => {
	await act(async () => { await client.invalidateQueries({ queryKey: ["imports"] }); });
	await settle();
};

test("an accepted request is pending at once although the feed repeats an older sample", async () => {
	manual = { ready: true, requests: requestable() };
	await open("/backend/coverage");
	expect(commands).toEqual([]);
	expect(announced()).toBe("");
	for (const [index, name] of ["30-day", "7-day", "1-day"].entries()) {
		await act(async () => { syncButtons()[index].click(); syncButtons()[index].click(); });
		await settle();
		expect(syncButtons()[index].disabled).toBe(true);
		expect(announced()).toContain(`${name} import: Queued.`);
		await act(async () => syncButtons()[index].click());
	}
	await refetch();
	expect(syncButtons().map(button => button.disabled)).toEqual([true, true, true]);
	expect(commands).toEqual(["month", "week", "day"].map(spansh => ({ spansh, apply: true })));
});

test("each transition is announced and a failed, repeated or expired request explains itself", async () => {
	manual = { ready: true, requests: requestable() };
	await open("/backend/coverage");
	await act(async () => syncButtons()[0].click());
	await settle();
	for (const [state, text, can_request, reason] of [
		["running", "Backfill shows", false, null], ["failed", "would leave a gap", true, "gap"],
		["unchanged", "already imported. Imported 2026-12-26", true, null], ["failed", "log has the cause", true, "a_later_code"],
		["expired", "in time", true, null], ["interrupted", "worker stopped", true, null],
	] as const) {
		const latest = { artifact: "a", published_at: "2026-12-26T04:00:00Z", window_start: "2026-11-25T22:00:00Z", window_end: "2026-12-25T22:00:00Z",
			bytes: 1, checked_at: "2026-12-26T09:00:00Z", imported: true, imported_at: "2026-12-26T08:00:00Z" };
		manual.requests = [{ tier: "month", state, can_request, requested_at: "2026-12-25T00:00:00Z", reason, latest }, ...requestable().slice(1)];
		await refetch();
		expect(announced()).toContain(text);
		expect(mount.querySelector("#spansh-month")?.textContent).toContain(text);
		expect(syncButtons()[0].disabled).toBe(!can_request);
	}
});

test("a refused or unconfirmed request stays possible and says why", async () => {
	manual = { ready: true, requests: requestable() };
	await open("/backend/coverage");
	for (const [status, error, text] of [[409, "request_pending", "30-day import is already pending"],
		[409, "request_unavailable", "worker is stopped"], [503, "fixture", "Could not confirm"]] as const) {
		answer = () => Response.json({ error }, { status });
		await act(async () => syncButtons()[0].click());
		await settle();
		expect(announced()).toContain(text);
		expect(syncButtons()[0].disabled).toBe(false);
	}
	expect(commands).toHaveLength(3);
});

test("a worker whose lease expired takes no request although its status row looks idle", async () => {
	manual = { ready: false, requests: requestable().map(item => ({ ...item, can_request: false })) };
	await open("/backend/coverage");
	expect(syncButtons().map(button => button.disabled)).toEqual([true, true, true]);
	expect(mount.textContent).toContain("It is stopped");
});

test("switching sections unmounts the previous one and keeps the shell", async () => {
	const router = await open("/backend/backfill?note=kept");
	expect(current("Maintenance sections")).toEqual(["Backfill"]);
	const header = mount.querySelector("header");
	reads.clear();
	await act(async () => { await router.navigate({ to: "/backend/timing" }); });
	await settle();
	expect(heading()).toBe("Write timing");
	expect(mount.querySelector(".import-list")).toBeNull();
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
	expect(syncButtons()).toHaveLength(3);
	// The fixture has no EDDN status. The rest of the page is unaffected.
	expect(mount.querySelector(".coverage-timeline .caption")?.textContent).toContain("EDDN worker status unavailable");
	expect(mount.querySelector(".timeline-now")).not.toBeNull();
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
			expect(mount.querySelector(".explorer-notice")?.textContent).toMatch(/^Explorer feed unavailable\. Showing the store snapshot's .* galaxy grid/);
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
	const card = (kind: string) => mount.querySelector(`.snapshots > [data-snapshot="${kind}"]`)!;
	for (const text of ["Store snapshot", "Population unknown", "Spansh coverage", "Covered until", "Gaps (1)"]) {
		expect(card("store").textContent).toContain(text);
	}
	expect(card("import").textContent).toContain("Ordinal50");
	expect(mount.querySelectorAll(".snapshots figure.density canvas")).toHaveLength(2);
});
