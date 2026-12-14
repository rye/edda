import { notifyManager, QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createMemoryHistory, RouterProvider } from "@tanstack/react-router";
import { afterEach, beforeEach, expect, test } from "bun:test";
import { Window } from "happy-dom";
import { act } from "react";
import type { Root } from "react-dom/client";
import { sectionSlug } from "../src/backend-paths";
import { sections } from "../src/next/backend/sections";
import { dashboardRouter } from "../src/next/shell";
import { feedFixtures } from "./next-fixtures";

// Every page opens these: the session, the directory probe and the collector stream.
const shared = ["/dashboard/session", "/v1/dashboard/events", "/v1/galaxy/systems"];
const feeds: Record<string, string[]> = {
	ingest: ["/v1/dashboard/eddn", "/v1/dashboard/eddn/capture", "/v1/dashboard/galaxy/eddn-status"],
	events: [],
	backfill: ["/v1/dashboard/galaxy/imports"],
	timing: ["/v1/dashboard/galaxy/write-timing"],
	"query-performance": ["/v1/dashboard/galaxy/query-performance"],
	snapshots: ["/v1/dashboard/galaxy/coverage"],
	storage: ["/v1/dashboard/database"],
};

let window: Window;
let root: Root | undefined;
let client: QueryClient;
let mount: HTMLDivElement;
let reads: Set<string>;
let previous: Record<string, PropertyDescriptor | undefined>;

beforeEach(() => {
	window = new Window({ url: "http://fixture.test" });
	window.HTMLCanvasElement.prototype.getContext = () => null;
	reads = new Set();
	const fixture = feedFixtures();
	const globals = {
		window, document: window.document, localStorage: window.localStorage, IS_REACT_ACT_ENVIRONMENT: true, scrollTo: () => {},
		fetch: async (path: string) => {
			const { pathname } = new URL(path, "http://fixture.test");
			reads.add(pathname);
			if (pathname === "/dashboard/session") return Response.json({ trusted_devices: true });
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

test("section ids are unique slugs in the documented order", async () => {
	const ids = sections.map(section => section.id);
	expect(ids).toEqual(["ingest", "events", "backfill", "timing", "query-performance", "snapshots", "storage"]);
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
		expect(current("Dashboard")).toEqual(["Backend"]);
		expect(current("Backend sections")).toEqual([label]);
		expect([...reads].sort()).toEqual([...shared, ...feeds[id]].sort());
		expect(mount.querySelectorAll('[data-metric="latency"]')).toHaveLength(id === "timing" ? 1 : 0);
		const link = mount.querySelector(".backend-section .caption a");
		if (id === "backfill" || id === "ingest") expect(link?.getAttribute("href")).toBe("/backend/timing");
	});
}

test("switching sections unmounts the previous one and keeps the shell", async () => {
	const router = await open("/backend/backfill?note=kept");
	expect(current("Backend sections")).toEqual(["Backfill"]);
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

test("following Backend from its first section adds no history entry", async () => {
	const router = await open("/backend/ingest");
	for (let i = 0; i < 2; i++) {
		await act(async () => {
			mount.querySelector<HTMLAnchorElement>('nav[aria-label="Dashboard"] a[href="/backend"]')!.click();
		});
		await settle();
	}
	expect(heading()).toBe("EDDN ingest");
	expect(router.history.length).toBe(2);
});

test("an unknown section names the problem and keeps both navigations", async () => {
	await open("/backend/not-a-section");
	expect(heading()).toBe("No such section");
	expect(current("Dashboard")).toEqual(["Backend"]);
	expect(current("Backend sections")).toEqual([]);
	expect(mount.querySelectorAll('nav[aria-label="Backend sections"] a')).toHaveLength(sections.length);
	expect([...reads].sort()).toEqual(shared);
});

test("the client router replaces earlier paths and keeps their query", async () => {
	const system = "18446744073709551615";
	for (const [from, to] of [["/", "/galaxy"], ["/backend", "/backend/ingest"], ["/backend/", "/backend/ingest"], ["/backfill", "/backend/backfill"],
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

test("Galaxy shows the timeline and one live density map without snapshot bookkeeping", async () => {
	await open("/galaxy");
	expect([...mount.querySelectorAll('nav[aria-label="Dashboard"] a')].map(link => link.textContent))
		.toEqual(["Galaxy", "Explorer", "Search", "Commander", "Backend"]);
	expect(current("Dashboard")).toEqual(["Galaxy"]);
	// The fixture has no EDDN status. The rest of the page is unaffected.
	expect(mount.querySelector(".coverage-timeline .caption")?.textContent).toContain("EDDN worker status unavailable");
	expect(mount.querySelector(".timeline-now")).not.toBeNull();
	expect(mount.querySelectorAll("figure.density")).toHaveLength(1);
	expect(mount.querySelector(".galaxy-density")?.textContent).toContain("Store observed ");
	expect(mount.querySelector(".explorer-link a")?.getAttribute("href")).toBe("/explorer");
	expect(mount.querySelector("[data-snapshot], .galaxy-density .metrics")).toBeNull();
	for (const text of ["Store snapshot", "Import snapshot", "Spansh coverage", "Population unknown", "Ordinal"]) {
		expect(mount.querySelector(".galaxy-density")?.textContent).not.toContain(text);
	}
	expect([...reads].sort()).toEqual([...shared, "/v1/dashboard/galaxy/coverage", "/v1/dashboard/galaxy/eddn-status", "/v1/dashboard/galaxy/imports"].sort());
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
