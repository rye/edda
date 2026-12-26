import { beforeEach, expect, test } from "bun:test";
import { runInNewContext } from "node:vm";

const origin = "http://fixture.test";
const script = await Bun.file(new URL("../src/next/sw.js", import.meta.url)).text();
type Request = { url: string; method: string; mode: string };

let listeners: Map<string, (event: unknown) => void>;
let stored: Map<string, string>;
let deleted: string[];
let added: string[];
let network: (request: Request) => Promise<unknown>;

beforeEach(() => {
	listeners = new Map();
	stored = new Map([[`${origin}/`, "cached shell"], [`${origin}/next/app.js`, "cached app"], [`${origin}/next/orrery.js`, "cached orrery"]]);
	deleted = [];
	added = [];
	network = () => Promise.reject(new TypeError("offline"));
	const cache = {
		addAll: async (requests: { url: string; redirect: string }[]) => {
			for (const { url, redirect } of requests) {
				expect(redirect).toBe("error");
				added.push(new URL(url).pathname);
			}
		},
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
async function lifecycle(name: string) {
	let done: Promise<unknown> | undefined;
	listeners.get(name)!({ waitUntil: (work: Promise<unknown>) => { done = work; } });
	await done;
}

test("installs only paths that answer without a redirect and drops earlier shells", async () => {
	await lifecycle("install");
	expect(added).toContain("/");
	expect(added).toContain("/next/app.js");
	expect(added).toContain("/next/orrery.js");
	for (const path of ["/backfill", "/events", "/ingest", "/storage", "/backend"]) expect(added).not.toContain(path);
	await lifecycle("activate");
	expect(deleted).toEqual(["edd-react-shell-v2", "edd-react-shell-v3"]);
});

test("serves the cached shell offline for every page, earlier paths and queries", async () => {
	for (const path of ["/", "/galaxy?system=1", "/explorer", "/commander", "/system/1?tab=bodies", "/station/18446744073709551615", "/backend", "/backend/", "/backend/events", "/backend/ingest/",
		"/backend/later-section?x=1", "/events", "/backfill", "/ingest?x=1", "/storage"]) {
		expect([path, await get(path)]).toEqual([path, "cached shell"]);
	}
	expect(await get("/next/app.js", "cors")).toBe("cached app");
	expect(await get("/next/orrery.js", "cors")).toBe("cached orrery");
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

test("passes redirects through and caches neither them nor pages", async () => {
	const before = new Map(stored);
	const redirect = { status: 0, type: "opaqueredirect", redirected: false };
	network = async () => redirect;
	expect(await get("/events?x=1")).toBe(redirect);
	const page = { status: 200, type: "basic", redirected: false, body: "page", clone() { return this; } };
	network = async () => page;
	expect(await get("/backend/events")).toBe(page);
	network = async () => ({ ...page, redirected: true });
	await get("/");
	expect(stored).toEqual(before);
	network = async () => ({ ...page, body: "new shell" });
	await get("/");
	expect(stored.get(`${origin}/`)).toBe("new shell");
});
