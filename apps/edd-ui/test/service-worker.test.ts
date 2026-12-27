import { beforeEach, expect, test } from "bun:test";
import { runInNewContext } from "node:vm";

const origin = "http://fixture.test";
const [build, other] = ["/next/0123456789abcdef/", "/next/fedcba9876543210/"];
const source = await Bun.file(new URL("../src/next/sw.js", import.meta.url)).text();
const script = source.replace('"/next/"', JSON.stringify(build));
type Request = { url: string; method: string; mode: string };

let listeners: Map<string, (event: unknown) => void>;
let stored: Map<string, string>;
let deleted: string[];
let added: string[];
let modes: unknown[];
let network: (request: Request) => Promise<unknown>;

beforeEach(() => {
	listeners = new Map();
	stored = new Map([[`${origin}/`, "cached shell"], [`${origin}${build}app.js`, "cached app"], [`${origin}/manifest.webmanifest`, "cached manifest"]]);
	deleted = [];
	added = [];
	modes = [];
	network = () => Promise.reject(new TypeError("offline"));
	const cache = {
		addAll: async (requests: ({ url: string; cache?: string } | string)[]) => {
			for (const request of requests) {
				added.push(new URL(typeof request === "string" ? request : request.url, origin).pathname);
				modes.push(typeof request === "string" ? undefined : request.cache);
			}
		},
		keys: async () => [...stored.keys()].map(url => ({ url })),
		put: async (request: Request, response: { body: string }) => { stored.set(request.url, response.body); },
	};
	runInNewContext(script, {
		URL, Request: class { constructor(url: URL, init: object) { Object.assign(this, { url: url.href }, init); } },
		fetch: (request: Request) => network(request),
		caches: {
			open: async () => cache,
			keys: async () => ["edd-react-shell-v2", "edd-react-shell-v3", "edd-dashboard-v1"],
			delete: async (name: string) => deleted.push(name),
			match: async (request: string | Request) => stored.get(typeof request === "string" ? request : request.url),
		},
		self: {
			location: { origin }, clients: { claim: async () => {} },
			addEventListener: (name: string, listener: (event: unknown) => void) => listeners.set(name, listener),
		},
	});
});

/** Returns the worker's answer, or undefined when the request goes straight to the network. */
function get(path: string, mode = "navigate", method = "GET") {
	let answer: Promise<unknown> | undefined;
	listeners.get("fetch")!({
		request: { url: new URL(path, origin).href, mode, method },
		respondWith: (response: Promise<unknown>) => { answer = response; },
	});
	return answer;
}
async function lifecycle(name: string, data?: unknown) {
	let done: Promise<unknown> | undefined;
	listeners.get(name)!({ data, waitUntil: (work: Promise<unknown>) => { done = work; } });
	await done;
}

test("installs only paths that answer without a redirect and drops earlier shells", async () => {
	await lifecycle("install");
	expect(added).toContain("/");
	expect(added).toContain(`${build}app.js`);
	expect(added).toContain(`${build}app.css`);
	expect(added).not.toContain(`${build}part.js`);
	// The page has downloaded them already, so they come from the browser's cache.
	expect(modes.every(mode => mode === undefined)).toBe(true);
	for (const path of ["/backfill", "/events", "/ingest", "/storage", "/backend"]) expect(added).not.toContain(path);
	await lifecycle("activate");
	expect(deleted).toEqual(["edd-react-shell-v2", "edd-react-shell-v3"]);
});

test("serves the cached shell offline for every page, earlier paths and queries", async () => {
	for (const path of ["/", "/galaxy?system=1", "/explorer", "/commander", "/system/1?tab=bodies", "/station/18446744073709551615", "/backend", "/backend/", "/backend/events", "/backend/ingest/",
		"/backend/later-section?x=1", "/events", "/backfill", "/ingest?x=1", "/storage"]) {
		expect([path, await get(path)]).toEqual([path, "cached shell"]);
	}
	expect(await get(`${build}app.js`, "cors")).toBe("cached app");
	expect(await get("/manifest.webmanifest", "cors")).toBe("cached manifest");
	stored.clear();
	expect(get("/backend/events")).rejects.toThrow("offline");
});

test("leaves private reads, the legacy dashboard and writes to the network", () => {
	for (const path of ["/v1/dashboard/events", "/v1/dashboard/eddn?scope=all", "/v1/galaxy/systems", "/health", "/dashboard", "/dashboard/session", "/system/sol", "/station/"]) {
		for (const mode of ["cors", "navigate"]) expect(get(path, mode)).toBeUndefined();
	}
	expect(get("/backend/events", "cors")).toBeUndefined();
	expect(get("/backend/events", "navigate", "POST")).toBeUndefined();
	expect(get("http://other.test/backend/events")).toBeUndefined();
});

const answer = { status: 200, type: "basic", redirected: false, body: "new", clone() { return this; } };

test("passes redirects through and caches neither them nor pages", async () => {
	const before = new Map(stored);
	const redirect = { status: 0, type: "opaqueredirect", redirected: false };
	network = async () => redirect;
	expect(await get("/events?x=1")).toBe(redirect);
	network = async () => answer;
	// The kept page is the one that belongs to the kept scripts.
	for (const path of ["/", "/backend/events"]) expect(await get(path)).toBe(answer);
	expect(stored).toEqual(before);
});

test("keeps the parts of its own build, and asks the network for what can change", async () => {
	network = async () => answer;
	expect(await get(`${build}app.js`, "cors")).toBe("cached app");
	expect(await get(`${build}chunk-a.js`, "cors")).toBe(answer);
	expect(stored.get(`${origin}${build}chunk-a.js`)).toBe("new");
	network = async () => ({ ...answer, status: 404 });
	await get(`${build}chunk-b.js`, "cors");
	expect(stored.has(`${origin}${build}chunk-b.js`)).toBe(false);
	network = async () => ({ ...answer, body: "new manifest" });
	await get("/manifest.webmanifest", "cors");
	expect(stored.get(`${origin}/manifest.webmanifest`)).toBe("new manifest");
});

test("a page of another build gets its files from the cache of that build, or else from the network", async () => {
	network = async () => answer;
	expect(await get(`${other}app.js`, "cors")).toBe(answer);
	expect(stored.has(`${origin}${other}app.js`)).toBe(false);
	stored.set(`${origin}${other}app.js`, "cached other app");
	expect(await get(`${other}app.js`, "cors")).toBe("cached other app");
});

test("an idle page gets the parts that are still missing", async () => {
	await lifecycle("message", "something else");
	expect(added).toEqual([]);
	await lifecycle("message", "parts");
	expect(added).toEqual([`${build}part.js`]);
	stored.set(`${origin}${build}part.js`, "cached part");
	await lifecycle("message", "parts");
	expect(added).toEqual([`${build}part.js`]);
});
