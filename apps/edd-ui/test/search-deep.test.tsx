import { environmentManager, notifyManager, QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createMemoryHistory, RouterProvider } from "@tanstack/react-router";
import { expect, test } from "bun:test";
import { Window } from "happy-dom";
import { act } from "react";
import type { DeepSearch } from "../src/next/search-deep";
import { dashboardRouter } from "../src/next/shell";
import { postOrigin } from "./next-fixtures";

const deepPath = "/v1/dashboard/deep-searches";
const panel = ".search-deep";
const at = new Date(Date.now() - 3_600_000).toISOString();
const row = (name: string, sell_price: number) => ({
	id: name, name: `${name} Port`, type: "orbis", system: { address: "18446744073709551615", name: `${name} System`, position_ly: [1, 2, 3] },
	distance_ly: 12, arrival_ls: 320, pads: { small: 4, medium: 2, large: 1 }, largest_pad: "large",
	updated_at: at, docked_at: at, market_at: at, modules_at: null, ships_at: null, commodity: "Gold", buy_price: 0, sell_price, supply: 0, demand: 500,
});
const partial = (unavailable?: string) => ({ rows: [row("Near", 100)], search_complete: false, searched_radius_ly: 100, ...unavailable && { continuation: { unavailable } } });
const view = { mode: "commodities", commodity: "Gold", side: "sell", radius_ly: 1000 };
const search = (fields: Partial<DeepSearch> = {}): DeepSearch => ({
	id: "a".repeat(32), kind: "markets", commander: "one", view, state: "running", reason: null, problem: null, ahead_in_queue: null,
	created_at: at, finished_at: null, expires_at: null, data_at: at, worked_seconds: 40, most_seconds: 600, radius_ly: 1000, searched_radius_ly: 400, rows: 1, can_resume: false, ...fields,
});

interface Call { path: string; method: string; body?: Record<string, unknown> }
interface Page {
	/** Everything about background searches, except for reads of the list. */
	calls: Call[];
	reads: () => number;
	all: (selector: string) => HTMLElement[];
	text: (selector: string) => string;
	click: (label: string) => Promise<void>;
	waitFor: (condition: () => unknown) => Promise<void>;
}

async function page({ admin = true, accounts = true, answer = partial("data_changed"), list, reply = () => new Response(null, { status: 404 }) }: {
	admin?: boolean; accounts?: boolean; answer?: object; list: () => Response; reply?: (call: Call) => Response;
}, scenario: (page: Page) => Promise<void>) {
	const window = new Window({ url: "http://fixture.test/search?commodity=Gold&side=sell&radius_ly=1000" });
	const calls: Call[] = [];
	let reads = 0;
	const globals = {
		window, document: window.document, localStorage: window.localStorage, IS_REACT_ACT_ENVIRONMENT: true, scrollTo: () => {},
		fetch: async (target: string, init: RequestInit = {}) => {
			const { pathname: path, origin } = new URL(target, "http://fixture.test");
			if (path === "/dashboard/session") return Response.json({ trusted_devices: !accounts, accounts });
			if (path === "/v1/account") return Response.json({
				account: { id: "p", email: "pilot@example.test", name: "Pilot", is_admin: admin }, can: { manage_people: admin, maintain: admin },
				session: "s", recently_verified: true, sends_mail: false, moved: null, passkeys: [], sessions: [],
			});
			if (path === "/v1/dashboard/commanders") return Response.json({ commanders: [{ id: "one", name: "One", is_available: true }] });
			if (path.endsWith("/galaxy/terms")) return Response.json({ terms: ["Gold"] });
			if (path.endsWith("/galaxy/markets")) return Response.json(answer);
			if (!path.startsWith(deepPath)) return new Response(null, { status: 404 });
			const method = init.method ?? "GET";
			if (path === deepPath && method === "GET") {
				reads++;
				return list();
			}
			if (method === "POST") expect(postOrigin(init, origin)).toBe(origin);
			const call = { path, method, body: init.body ? JSON.parse(String(init.body)) : undefined };
			calls.push(call);
			return reply(call);
		},
	};
	const previous = Object.fromEntries(Object.keys(globals).map(key => [key, Object.getOwnPropertyDescriptor(globalThis, key)]));
	for (const [key, value] of Object.entries(globals)) Object.defineProperty(globalThis, key, { value, writable: true, configurable: true });
	notifyManager.setScheduler(queueMicrotask);
	// Otherwise nothing is asked for again after a while.
	const wasServer = environmentManager.isServer();
	environmentManager.setIsServer(() => false);
	const client = new QueryClient({ defaultOptions: { queries: { retry: false, gcTime: 0 } } });
	const router = dashboardRouter(createMemoryHistory({ initialEntries: ["/search?commodity=Gold&side=sell&radius_ly=1000"] }));
	const { createRoot } = await import("react-dom/client");
	const mount = document.createElement("div");
	document.body.append(mount);
	const root = createRoot(mount);
	const all = (selector: string) => [...mount.querySelectorAll<HTMLElement>(selector)];
	const waitFor: Page["waitFor"] = async condition => {
		const met = () => { try { return Boolean(condition()); } catch { return false; } };
		for (let attempt = 0; attempt < 400 && !met(); attempt++) await act(async () => { await Bun.sleep(10); });
		expect(Boolean(condition())).toBe(true);
	};
	try {
		await act(async () => root.render(<QueryClientProvider client={client}><RouterProvider router={router} /></QueryClientProvider>));
		await waitFor(() => all(".search-found tbody tr").length === 1);
		await scenario({
			calls, reads: () => reads, all, waitFor,
			text: selector => all(selector)[0].textContent!.replace(/\s+/g, " ").trim(),
			click: label => act(async () => {
				const target = all("button").find(({ textContent }) => textContent === label);
				if (!target) throw new Error(`No button "${label}"`);
				target.click();
			}),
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
const lists = (...searches: DeepSearch[]) => Response.json({ status: "available", searches, limits: { work_seconds: 600, keep_days: 7, resume_seconds: 600 } });
const offer = "Search in the background";

test("an administrator has a partial search go on in the background and follows it", async () => {
	let searches: DeepSearch[] = [];
	await page({
		list: () => lists(...searches),
		reply: ({ method }) => {
			if (method === "GET") return Response.json({ ...searches[0], answer: { rows: [row("Far", 900), row("Near", 100)], search_complete: true, searched_radius_ly: 1000 } });
			searches = [search({ state: "queued", searched_radius_ly: 0, rows: 0, ahead_in_queue: 0, data_at: null })];
			return Response.json({ ...searches[0], is_new: true }, { status: 202 });
		},
	}, async ({ all, calls, click, text, waitFor }) => {
		await waitFor(() => all("button").some(({ textContent }) => textContent === offer));
		expect(all(panel)).toHaveLength(0);
		await click(offer);
		await waitFor(() => all(`${panel} li`).length === 1);
		expect(calls).toHaveLength(1);
		const { method, path, body } = calls[0];
		expect([method, path, body!.kind, body!.view]).toEqual(["POST", deepPath, "markets", { mode: "commodities", side: "sell", commodity: "Gold", radius_ly: 1000 }]);
		// It is the same search, and the server finds the commander's position.
		expect(body!.request).toMatchObject({ radius_ly: 1000, filter: { commodity: "Gold", side: "sell" } });
		expect(text(`${panel} [role=status]`)).toContain("You can leave this page.");
		expect(text(`${panel} li`)).toContain("Starting soon.");
		expect(text(`${panel} h3`)).toContain("Gold");

		searches = [search()];
		await waitFor(() => all(`${panel} [role=meter]`).length === 1);
		expect(all(`${panel} [role=meter]`)[0].getAttribute("aria-valuetext")).toBe("400 of 1,000 ly");
		searches = [search({ state: "complete", searched_radius_ly: 1000, rows: 2, finished_at: at, expires_at: at })];
		await waitFor(() => text(`${panel} li`).includes("Complete. 2 results in the whole 1,000 ly."));
		await click("Show results");
		await waitFor(() => all(`${panel} tbody tr`).length === 2);
		expect(text(`${panel} tbody tr`)).toContain("Far Port");
		expect(text(`${panel} li`)).toContain("Results use a snapshot from 1 hour ago. Run again to include newer reports.");
		expect(calls[1]).toEqual({ method: "GET", path: `${deepPath}/${searches[0].id}`, body: undefined });
	});
});

test("a stopped search says why, what it covers, and what can be done", async () => {
	for (const [reason, can_resume, words] of [
		["canceled", true, "You stopped it."],
		["data_changed", false, "The database has changed since"],
		["restarted", false, "The server restarted."],
		["time_limit", false, "The search reached its time limit."],
	] as const) {
		const stopped = search({ state: "stopped", reason, can_resume, finished_at: at, expires_at: at });
		await page({ list: () => lists(stopped), reply: ({ method }) => method === "DELETE" ? new Response(null, { status: 204 }) : Response.json(stopped) }, async ({ all, calls, click, text, waitFor }) => {
			await waitFor(() => all(`${panel} li`).length === 1);
			expect(text(`${panel} li`)).toContain("Searched only 400 of 1,000 ly.");
			expect(text(`${panel} li`)).toContain(words);
			expect(text(`${panel} li`).includes("Resume from the last completed radius")).toBe(can_resume);
			expect(text(`${panel} li`)).toContain("There may be better ones farther out.");
			const buttons = all(`${panel} button`).map(({ textContent }) => textContent);
			expect(buttons).toEqual(["Show results", ...can_resume ? ["Resume"] : [], "Run again", "Delete"]);
			for (const [label, method, end] of [...can_resume ? [["Resume", "POST", "/resume"]] : [], ["Run again", "POST", "/rerun"], ["Delete", "DELETE", ""]]) {
				await waitFor(() => all(`${panel} button:disabled`).length === 0);
				await click(label);
				await waitFor(() => calls.at(-1)?.method === method && calls.at(-1)?.path === `${deepPath}/${stopped.id}${end}`);
			}
		});
	}
});

test("a running search can be stopped, and a refusal is explained", async () => {
	await page({ list: () => lists(search()), reply: () => Response.json({ error: "deep_search_queue_full" }, { status: 429 }) }, async ({ all, calls, click, text, waitFor }) => {
		await waitFor(() => all(`${panel} li`).length === 1);
		expect(all(`${panel} button`).map(({ textContent }) => textContent)).toEqual(["Show results", "Stop"]);
		await click("Stop");
		await waitFor(() => calls.length === 1);
		expect(calls[0].path).toEndWith("/stop");
		await click(offer);
		await waitFor(() => text(`${panel} [role=status]`).startsWith("Too many background searches are waiting."));
	});
});

test("others are offered nothing, and the page doesn't ask for them", async () => {
	const list = () => lists(search());
	for (const who of [{ admin: false }, { accounts: false }]) {
		await page({ ...who, list }, async ({ all, reads }) => {
			expect(reads()).toBe(0);
			expect(all(panel)).toHaveLength(0);
			expect(all("button").filter(({ textContent }) => textContent === offer)).toHaveLength(0);
		});
	}
	// The server has none, or is too old to know about them.
	for (const none of [() => Response.json({ status: "disabled", searches: [] }), () => new Response(null, { status: 404 })]) {
		await page({ list: none }, async ({ all, reads, waitFor }) => {
			await waitFor(() => reads() === 1);
			expect(all(panel)).toHaveLength(0);
			expect(all("button").filter(({ textContent }) => textContent === offer)).toHaveLength(0);
		});
	}
	// The background would not help either.
	for (const answer of [partial("relative_time"), partial("private_evidence"), partial("unsupported_search"), { rows: [row("Near", 100)], search_complete: true, searched_radius_ly: 1000 }]) {
		await page({ answer, list }, async ({ all, waitFor }) => {
			await waitFor(() => all(`${panel} li`).length === 1);
			expect(all("button").filter(({ textContent }) => textContent === offer)).toHaveLength(0);
		});
	}
});

test("a search for colonies from before it had a tab keeps its name and its results", async () => {
	const saved = search({
		kind: "systems", state: "complete", searched_radius_ly: 1000,
		view: { mode: "systems", colonizable: true, survey: "overview", rocky: true, claim_faction: "Synthetic Company", departure_power: "yuri_grom", radius_ly: 1000 },
	});
	const found = { address: "9", name: "Target", distance_ly: 2, position_ly: [1, 2, 3], departure: { name: "Source", address: "77", distance_ly: 9, claim_station: { id: "35", name: "Claim Port" } } };
	await page({ list: () => lists(saved), reply: () => Response.json({ ...saved, answer: { rows: [found], search_complete: true, searched_radius_ly: 1000 } }) }, async ({ all, click, text, waitFor }) => {
		await waitFor(() => all(`${panel} li`).length === 1);
		expect(text(`${panel} h3`)).toBe("Systems · Survey including unknown footfalls · Potential colony sites only · Synthetic Company · yuri_grom · Require a landable rocky world");
		await click("Show results");
		await waitFor(() => all(`${panel} .search-results`).length === 1);
		expect(text(`${panel} .search-results`)).toContain("Claim Port");
	});
});
