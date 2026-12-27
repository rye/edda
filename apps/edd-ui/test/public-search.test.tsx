import { environmentManager, notifyManager, QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createMemoryHistory, RouterProvider } from "@tanstack/react-router";
import { expect, test } from "bun:test";
import { Window } from "happy-dom";
import { act } from "react";
import { covers, type Offer } from "../src/next/public-search-api";
import { changes, facts, presented } from "../src/next/public-modes";
import { dashboardRouter } from "../src/next/shell";

const list = "/v1/public/search";
const gold: Offer = { kind: "markets", within_ly: 100, request: { center: [0, 0, 0], radius_ly: 40, limit: 20, filter: { commodity: "Gold", side: "buy", min_quantity: 1, price_limit: null, order: "distance", station: { include_carriers: true, min_pad: null } } } };
const empty: Offer = { kind: "systems", within_ly: 100, request: { center: [0, 0, 0], radius_ly: 60, limit: 20, filter: { name_prefix: null, max_population: 0, catalog: [] } } };
const landable: Offer = { kind: "bodies", within_ly: 10, request: { center: [0, 0, 0], radius_ly: 50, limit: 20, filter: { classes: [], landable: true, signals: [], no_footfall: false, order: "distance" } } };
const hotspots: Offer = { kind: "hotspots", within_ly: 10, request: { center: [0, 0, 0], radius_ly: 50, limit: 20, filter: { mineral: "platinum" } } };
const offers = [gold, empty, landable, hotspots];

const market = { id: "9007199254740993", name: "Calloway Dock", type: "orbis", system: { address: "9007199254740995", name: "Osk Tarrin", position_ly: [1, 2, 3] }, distance_ly: 3.7, arrival_ls: 12,
	pads: { small: 1, medium: 1, large: 1 }, largest_pad: "large", updated_at: "2026-01-01T00:00:00Z", docked_at: null, market_at: "2026-01-01T00:00:00Z", modules_at: null, ships_at: null, buy_price: 9000, supply: 12 };
const system = (name: string, position_ly: number[]) => ({ address: `${name.length}`, name, position_ly, distance_ly: 5, star_class: "K", body_count: 3, population: 0, allegiance: null, updated_at: null });
const found = (rows: object[]) => Response.json({ rows, search_complete: true, searched_radius_ly: 40, center_context: { kind: "explicit_coordinates" }, limitations: [] });
const refused = (reason: string, alternatives: Offer[]) => Response.json({ error: "public_search_refused", reason, alternatives, all_alternatives: list }, { status: 403 });
const limited = (seconds: number, alternatives?: Offer[], limit = "caller") =>
	Response.json({ error: "public_search_limited", limit, retry_after_seconds: seconds, alternatives }, { status: 429, headers: { "retry-after": String(seconds) } });

interface Call { path: string; method: string; body?: any; credentials?: string }
interface Page { mount: HTMLElement; calls: Call[]; searches: () => Call[]; click: (label: string, at?: number) => Promise<void>; type: (name: string, text: string) => Promise<void>; address: () => string; back: () => Promise<void>; settle: (ms?: number) => Promise<void> }

/** Opens a page for somebody who is not signed in, or who is if `isSignedIn`. */
async function visit(path: string, answer: (call: Call) => Response, run: (page: Page) => Promise<void>, isSignedIn = false) {
	const window = new Window({ url: `https://app.example.com${path}` });
	const calls: Call[] = [];
	const globals = {
		window, document: window.document, localStorage: window.localStorage, location: window.location, history: window.history, PublicKeyCredential: class { static parseCreationOptionsFromJSON() {} },
		addEventListener: window.addEventListener.bind(window), removeEventListener: window.removeEventListener.bind(window), IS_REACT_ACT_ENVIRONMENT: true, scrollTo: () => {},
		fetch: async (path: string, init: RequestInit = {}) => {
			const call: Call = { path: String(path), method: init.method ?? "GET", body: init.body ? JSON.parse(String(init.body)) : undefined, credentials: init.credentials };
			calls.push(call);
			if (call.path === "/dashboard/session") return Response.json({ trusted_devices: false, accounts: true });
			if (call.path === "/v1/account") return isSignedIn ? Response.json({ account: { id: "1", email: "one@example.com", name: "One", is_admin: false }, can: {}, session: "1", recently_verified: true, sends_mail: false, passkeys: [], sessions: [] }) :
				Response.json({ error: "signed_out" }, { status: 401 });
			return call.path.startsWith("/v1/public/") ? answer(call) : new Response(null, { status: 404 });
		},
	};
	const previous = Object.fromEntries(Object.keys(globals).map(key => [key, Object.getOwnPropertyDescriptor(globalThis, key)]));
	for (const [key, value] of Object.entries(globals)) Object.defineProperty(globalThis, key, { value, writable: true, configurable: true });
	notifyManager.setScheduler(queueMicrotask);
	const wasServer = environmentManager.isServer();
	environmentManager.setIsServer(() => false);
	const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
	const { createRoot } = await import("react-dom/client");
	const mount = document.createElement("div");
	document.body.append(mount);
	const root = createRoot(mount);
	const settle = (ms = 30) => act(async () => { await Bun.sleep(ms); });
	try {
		const history = createMemoryHistory({ initialEntries: [path] });
		const router = dashboardRouter(history);
		await act(async () => root.render(<QueryClientProvider client={client}><RouterProvider router={router} /></QueryClientProvider>));
		// The script of the page comes when it is first needed.
		for (let tries = 0; tries < 100 && !mount.querySelector("h1, .search-form"); tries++) await settle();
		await settle();
		await run({
			mount, calls, settle, searches: () => calls.filter(({ path, method }) => path.startsWith(`${list}/`) && method === "POST"),
			address: () => history.location.href,
			async back() { await act(async () => history.back()); await settle(); },
			async click(label, at = 0) {
				const button = [...mount.querySelectorAll<HTMLElement>("button, a")].filter(each => (each.getAttribute("aria-label") ?? each.textContent) === label)[at];
				expect(button, label).toBeDefined();
				await act(async () => button.click());
				await settle();
			},
			async type(name, text) {
				const input = mount.querySelector<HTMLInputElement>(`[name="${name}"]`)!;
				await act(async () => {
					Object.getOwnPropertyDescriptor(Object.getPrototypeOf(input), "value")!.set!.call(input, text);
					input.dispatchEvent(new window.Event("input", { bubbles: true }) as unknown as Event);
				});
			},
		});
	} finally {
		await act(async () => root.unmount());
		client.clear();
		environmentManager.setIsServer(() => wasServer);
		notifyManager.setScheduler(callback => setTimeout(callback, 0));
		for (const [key, descriptor] of Object.entries(previous)) {
			if (descriptor) Object.defineProperty(globalThis, key, descriptor);
			else Reflect.deleteProperty(globalThis, key);
		}
		await window.happyDOM.close();
	}
}
const listed = (status = "available") => Response.json({ status, searches: offers });
const status = (mount: HTMLElement) => mount.querySelector(".search-status")!;
const field = (mount: HTMLElement, name: string) => mount.querySelector<HTMLInputElement>(`[name="${name}"]`)!.value;

test("visitors see what runs before they search, and nothing runs or asks for private data by itself", async () => {
	await visit("/search?mode=commodities&commodity=Gold", () => listed(), async ({ mount, calls, searches, click }) => {
		expect(mount.textContent).toContain("Searches open to everyone");
		expect(mount.textContent).toContain("Sign in with a passkey");
		// Those about the open tab come first. No page shows hotspots.
		expect([...mount.querySelectorAll(".search-offers h3")].map(({ textContent }) => textContent)).toEqual(["Commodities near Sol", "Systems near Sol", "Exploration near Sol"]);
		expect(searches()).toEqual([]);
		await click("Run this search");
		expect(searches()).toEqual([{ path: `${list}/markets`, method: "POST", body: gold.request, credentials: "omit" }]);
		expect(calls.map(({ path }) => path).filter(path => !path.startsWith("/v1/public/"))).toEqual(["/dashboard/session", "/v1/account"]);
	});
});

test("each run button is described by the search that it runs", async () => {
	await visit("/search", () => listed(), async ({ mount }) => {
		for (const button of mount.querySelectorAll(".search-offers button")) {
			expect(mount.querySelector(`[id="${button.getAttribute("aria-describedby")}"]`)?.textContent).toMatch(/ near Sol$/);
		}
	});
});

test("a refusal offers other searches, says what they change, and keeps the question", async () => {
	const answer = ({ path, body }: Call) => path === list ? listed() : body.radius_ly === 40 ? found([market]) :
		refused("not_approved", [{ ...gold, differs: ["radius_ly", "filter.order"] }, { ...empty, differs: ["kind"] }]);
	await visit("/search?mode=commodities&commodity=Gold&radius_ly=500&buy_order=price&at=1,0,0", answer, async ({ mount, searches, click }) => {
		await click("Search");
		expect(searches().map(({ body }) => [body.center, body.radius_ly, body.filter.order])).toEqual([[[1, 0, 0], 500, "price"]]);
		expect(status(mount).textContent).toContain("not open to visitors. Waiting does not change that.");
		expect(mount.querySelector(".search-changes")?.textContent).toBe("Radius: 40 ly instead of 500 lyOrder: nearest first instead of best price first");
		expect(mount.textContent).toContain("The nearest results are not the best ones");
		expect(mount.textContent).toContain("don’t prove what is best overall");
		expect([...mount.querySelectorAll("button")].map(({ textContent }) => textContent)).not.toContain("Try again");
		expect(searches()).toHaveLength(1);

		await click("Run this instead");
		// At the place that was asked for, which this one covers.
		expect(searches().at(-1)?.body).toEqual({ ...gold.request, center: [1, 0, 0] });
		expect(mount.textContent).toContain("These results are for another search than the one in the form");
		expect(mount.querySelector(".search-results")?.textContent).toContain("Calloway Dock");
		expect(mount.querySelectorAll(".search-results a")).toHaveLength(0);
		expect([field(mount, "commodity"), field(mount, "radius_ly"), field(mount, "x")]).toEqual(["Gold", "500", "1"]);

		await click("Back to my question");
		expect(status(mount).textContent).toContain("not open to visitors");
		expect(mount.querySelector(".search-results")).toBeNull();
		expect(searches()).toHaveLength(2);
	});
});

test("a temporary limit says when to try again, and nothing repeats by itself", async () => {
	let isFull = true;
	await visit("/search?mode=commodities&commodity=Gold&at=0,0,0", ({ path }) => path === list ? listed() : isFull ? limited(1, [{ ...gold, differs: ["radius_ly"] }]) : found([market]), async ({ mount, searches, click, settle }) => {
		await click("Search");
		expect(status(mount).textContent).toContain("limit for one visitor. It fills up again by itself. You can try the same search again in 1 second.");
		const retry = () => [...mount.querySelectorAll("button")].find(({ textContent }) => textContent === "Try again");
		expect(retry()?.disabled).toBe(true);
		expect(mount.textContent).toContain("Quicker searches that run now");
		await settle(1100);
		expect(retry()?.disabled).toBe(false);
		expect(status(mount).textContent).toContain("You can try the same search again now.");
		expect(searches()).toHaveLength(1);
		isFull = false;
		await click("Try again");
		expect(searches()[1].body).toEqual(searches()[0].body);
		expect(status(mount).textContent).toContain("1 market found.");
	});
});

test("a system that was found becomes the place of a second search only when somebody asks for that", async () => {
	const answer = ({ path }: Call) => path === list ? listed() : path.endsWith("/systems") ? found([system("Near", [3, 0, 0]), system("Far away", [500, 0, 0])]) : found([]);
	await visit("/search?mode=systems", answer, async ({ mount, searches, click, address }) => {
		await click("Run this search");
		// Nothing else runs around the far one.
		expect([...mount.querySelectorAll("[aria-pressed]")].map(({ textContent }) => textContent)).toEqual(["Near"]);
		await click("Near");
		expect(searches()).toHaveLength(1);
		expect(status(mount).textContent).toContain("Nothing has run yet");
		expect(field(mount, "x")).toBe("3");
		await click("Exploration");
		expect(address()).toContain("at=3%2C0%2C0");
		await click("Run this search");
		expect(searches()[1]).toMatchObject({ path: `${list}/bodies`, body: { center: [3, 0, 0], radius_ly: 50 } });
	});
});

test("an answer belongs to its own page of the history", async () => {
	await visit("/search?mode=commodities&commodity=Gold&at=0,0,0", ({ path }) => path === list ? listed() : found([market]), async ({ mount, type, click, back, searches }) => {
		await click("Search");
		await type("commodity", "Silver");
		await click("Search");
		expect(searches()[1].body.filter.commodity).toBe("Silver");
		expect(status(mount).textContent).toContain("1 market found.");
		await back();
		expect(field(mount, "commodity")).toBe("Gold");
		expect(status(mount).textContent).toBe("");
		expect(searches()).toHaveLength(2);
	});
});

test("a place has to be three numbers, and a system by its address is not one for visitors", async () => {
	await visit("/search?mode=commodities&commodity=Gold&system=9007199254740995", () => listed(), async ({ mount, type, click, searches }) => {
		expect(mount.querySelector(".search-coordinates")?.textContent).toContain("needs an account");
		await type("y", "north");
		await click("Search");
		expect(mount.querySelector(".search-coordinates")?.textContent).toContain("Enter three numbers");
		expect(mount.querySelector("form [role=alert]")).not.toBeNull();
		expect(searches()).toEqual([]);
	});
});

test("without a search for visitors the sign-in page is as ever", async () => {
	await visit("/search", () => new Response(null, { status: 404 }), async ({ mount }) => {
		expect(mount.querySelector("h1")?.textContent).toBe("Sign in");
		expect(mount.querySelector("form")).toBeNull();
	});
	await visit("/commander", () => listed(), async ({ mount, calls }) => {
		expect(mount.querySelector("h1")?.textContent).toBe("Sign in");
		expect(calls.some(({ path }) => path.startsWith("/v1/public/"))).toBe(false);
	});
});

test("a visitor over the limit still sees that there is a search, and how to sign in", async () => {
	await visit("/search", () => limited(30, undefined, "everyone"), async ({ mount }) => {
		expect(mount.querySelector("h1")?.textContent).toBe("Search");
		expect(mount.textContent).toContain("Visitors have reached the limit for everyone together.");
		expect(mount.textContent).toContain("Sign in with a passkey");
	});
	await visit("/search", () => listed("unavailable"), async ({ mount }) => {
		expect(mount.textContent).toContain("No search is open to visitors at the moment.");
		expect(mount.textContent).not.toContain("Searches open to everyone");
	});
});

test("those who are signed in search as before, without the limits of visitors", async () => {
	await visit("/search", () => limited(30), async ({ mount, calls }) => {
		for (let tries = 0; tries < 50 && !mount.querySelector(".search-form"); tries++) await act(() => Bun.sleep(20));
		expect(mount.querySelector(".search-form")?.textContent).toContain("Your last confirmed position");
		expect(calls.some(({ path }) => path.startsWith("/v1/public/"))).toBe(false);
	}, true);
});

test("a search on offer is put in words, and shown with the columns that it needs", () => {
	expect(facts(gold.request)).toEqual([["Commodity", "Gold"], ["Side", "buy"], ["Minimum stock or demand", "1"], ["Order", "nearest first"], ["Include carriers", "yes"], ["Radius", "40 ly"], ["Most results", "20"]]);
	expect(facts({ ...landable.request, filter: { signals: [{ name: "biological", min_count: 3, include_unconfirmed: false }], max_gravity_g: .5 } }).slice(0, 2)).toEqual([["Signals", "biological, minimum count 3"], ["Maximum gravity", "0.5 g"]]);
	expect(changes({ ...gold, differs: ["center", "filter.station.min_pad"] }, { ...gold.request, center: [900, 0, 0], filter: {} }, [0, 0, 0]))
		.toEqual([{ label: "Place", from: "900 / 0 / 0", to: "Sol" }, { label: "Smallest pad", from: undefined, to: "any" }]);
	expect(presented("markets", gold.request).values).toMatchObject({ side: "buy", buy_order: "distance", limit: "20" });
	const signals = presented("bodies", { ...landable.request, filter: { signals: [{ name: "biological" }], order: "gravity" } });
	expect([signals.values.kind, signals.mode.order(signals.values).text]).toEqual(["biology", "Ordered by gravity."]);
	expect(covers(landable, [10, 0, 0])).toBe(true);
	expect(covers(landable, [10, 1, 0])).toBe(false);
});
