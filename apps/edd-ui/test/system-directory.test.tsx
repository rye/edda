import { notifyManager, QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createMemoryHistory, RouterProvider } from "@tanstack/react-router";
import { expect, test } from "bun:test";
import { Window } from "happy-dom";
import { act } from "react";
import { dashboardRouter } from "../src/next/shell";
import { feedFixtures } from "./next-fixtures";

const address = "18446744073709551615";
const first = { address: "99", name: "Aster", position_ly: [-30, 2, -10], updated_at: null };
const second = { address, name: "Aster Reach", position_ly: [10, 2, 10], updated_at: "2026-01-01T00:00:00Z" };
const systems = "/v1/galaxy/systems";
const answer = (systems: object[], search_complete = true) => Response.json({ systems, search_complete });

async function dashboard(path: string, scenario: (fixture: {
	get: <T extends Element>(selector: string) => T | null;
	waitFor: (condition: () => unknown) => Promise<void>;
	type: (value: string) => Promise<void>;
	key: (name: string, target?: EventTarget, modifiers?: Pick<KeyboardEventInit, "ctrlKey" | "metaKey">) => Promise<void>;
	pointer: (canvas: Element, event: string, x: number, y: number) => Promise<void>;
	window: Window;
	router: ReturnType<typeof dashboardRouter>;
}) => Promise<void>, directory: (url: URL, signal: AbortSignal) => Response | Promise<Response>) {
	const window = new Window({ url: `http://fixture.test${path}` });
	window.HTMLCanvasElement.prototype.getContext = () => null;
	const fixture = feedFixtures();
	if (path === "/backend/backfill") {
		Object.assign(fixture.coverage.snapshots!.store!.data.detail_grid!, { width: 16, origin_x: -160 });
	}
	const globals = {
		window, document: window.document, localStorage: window.localStorage,
		IS_REACT_ACT_ENVIRONMENT: true, scrollTo: () => {},
		fetch: async (path: string, init: RequestInit) => {
			const url = new URL(path, "http://fixture.test");
			if (url.pathname.startsWith("/v1/galaxy/")) return directory(url, init.signal!);
			if (url.pathname === "/dashboard/session") return Response.json({ trusted_devices: true });
			const feed = fixture[url.pathname.split("/").at(-1) as keyof typeof fixture];
			return feed ? Response.json(feed) : new Response(null, { status: 404 });
		},
	};
	const previous = Object.fromEntries(Object.keys(globals).map(key => [key, Object.getOwnPropertyDescriptor(globalThis, key)]));
	for (const [key, value] of Object.entries(globals)) {
		Object.defineProperty(globalThis, key, { value, writable: true, configurable: true });
	}
	notifyManager.setScheduler(queueMicrotask);
	const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
	const router = dashboardRouter(createMemoryHistory({ initialEntries: [path] }));
	const { createRoot } = await import("react-dom/client");
	const mount = document.createElement("div");
	document.body.append(mount);
	const root = createRoot(mount);
	const get = <T extends Element>(selector: string) => mount.querySelector<T>(selector);
	const waitFor = async (condition: () => unknown) => {
		for (let attempt = 0; attempt < 150 && !condition(); attempt++) {
			await act(async () => { await Bun.sleep(10); });
		}
		expect(Boolean(condition())).toBe(true);
	};
	try {
		await act(async () => root.render(<QueryClientProvider client={client}><RouterProvider router={router} /></QueryClientProvider>));
		await scenario({
			get, waitFor, window, router,
			type: value => act(async () => {
				const input = get<HTMLInputElement>('[role="combobox"]')!;
				Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, "value")!.set!.call(input, value);
				input.dispatchEvent(new window.Event("input", { bubbles: true }) as unknown as Event);
			}),
			key: (key, target = document.body, modifiers = {}) => act(async () => {
				target.dispatchEvent(new window.KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...modifiers }) as unknown as Event);
			}),
			pointer: (canvas, name, x, y) => act(async () => {
				canvas.dispatchEvent(new window.PointerEvent(name, {
					bubbles: true, pointerId: 1, clientX: x, clientY: y, pointerType: "mouse",
				}) as unknown as Event);
			}),
		});
	} finally {
		await act(async () => root.unmount());
		client.clear();
		notifyManager.setScheduler(callback => setTimeout(callback, 0));
		for (const [key, descriptor] of Object.entries(previous)) {
			if (descriptor) Object.defineProperty(globalThis, key, descriptor);
			else Reflect.deleteProperty(globalThis, key);
		}
		await window.happyDOM.close();
	}
}

const body = (body_id: number, kind?: string, more?: object) => ({ body_id, name: `Aster Reach ${body_id}`, kind, ...more });

// Two bodies and the barycenter that they orbit are known of the four that the game counts.
function detail(more?: object) {
	return Response.json({
		...second, population: 9007199254740991, allegiance: "independent", body_count: 4,
		stations: [{ id: "1", name: "Fixture Port", type: "coriolis", updated_at: null }, { id: "2", name: "Fixture Base", type: null, updated_at: null }],
		bodies: [body(0, "barycenter"), body(1, "star", { class: "K" }), body(2, "planet", { class: "water_world" })],
		...more,
	});
}

test("debounces system search, drops late replies and selects a keyboard result on the map", async () => {
	const queries: { q: string; signal: AbortSignal; reply: (response: Response) => void }[] = [];
	await dashboard("/backend/backfill", async ({ get, key, type, waitFor, window, router }) => {
		await waitFor(() => get('[role="combobox"]'));
		const input = get<HTMLInputElement>('[role="combobox"]')!;
		await key("k", undefined, { metaKey: true });
		expect(window.document.activeElement as unknown).toBe(input);
		await act(async () => input.blur());
		await key("/");
		expect(window.document.activeElement as unknown).toBe(input);
		await type("As");
		expect(queries).toHaveLength(0);
		await type("Ast");
		await waitFor(() => queries.length === 1);
		expect(queries[0].q).toBe("Ast");
		await type("Aster");
		expect(get('[role="option"]')).toBeNull();
		expect(get('[role="listbox"]')).toBeNull();
		expect(input.getAttribute("aria-expanded")).toBe("false");
		expect(get('.system-search-popover [role="status"]')?.textContent).toBe("Searching systems…");
		await waitFor(() => queries.length === 2);
		expect(queries[0].signal.aborted).toBe(true);
		await act(async () => queries[1].reply(answer([first, second], false)));
		await waitFor(() => get('[role="option"]'));
		expect(input.getAttribute("aria-controls")).toBe(get('[role="listbox"]')!.id);
		expect(input.getAttribute("aria-expanded")).toBe("true");
		expect(get('[role="listbox"]')!.textContent).toContain("Age unknown");
		expect(get('.system-search-popover [role="status"]')?.textContent).toBe("2 systems found. Type more of the name to narrow the list.");
		expect(get('[role="listbox"]')!.textContent).toContain("X -30 · Y 2 · Z -10 ly");
		await act(async () => queries[0].reply(answer([{ ...first, name: "Stale result" }])));
		expect(get('[role="listbox"]')!.textContent).not.toContain("Stale result");
		await key("Escape", input);
		expect(get('[role="listbox"]')).toBeNull();
		await key("ArrowDown", input);
		await waitFor(() => get('[role="option"]'));
		await key("ArrowUp", input);
		expect(get('[aria-selected="true"]')?.textContent).toContain(second.name);
		await key("ArrowDown", input);
		expect(get('[aria-selected="true"] strong')?.textContent).toBe(first.name);
		await key("ArrowDown", input);
		await key("Enter", input);
		await waitFor(() => get('[aria-label="System inspector"]')?.textContent?.includes("Independent"));
		expect(router.history.location.href).toBe(`/galaxy?system=${address}`);
		const marker = get<HTMLElement>('.galaxy-density .system-marker')!;
		expect(marker.style.left).toBe("280px");
		expect(marker.style.top).toBe("280px");
		expect(get('.galaxy-density .density-stats')!.textContent).not.toStartWith("1.00×");
		const inspector = get('[aria-label="System inspector"]')!;
		expect(inspector.querySelector('a[href^="/search?mode=stations"]')?.getAttribute("href")).toBe(`/search?mode=stations&system=${address}`);
		expect(inspector.querySelector('a[href^="/search?system"]')?.getAttribute("href")).toBe(`/search?system=${address}`);
		expect(inspector.textContent).toContain("9,007,199,254,740,991");
		expect(inspector.textContent).toContain("X 10 · Y 2 · Z 10 ly");
		expect(inspector.querySelector("time")?.getAttribute("datetime")).toBe("2026-01-01T00:00:00.000Z");
		expect([...inspector.querySelectorAll("summary")].map(summary => summary.textContent))
			.toEqual(["Stations · 2", "Bodies · 2 of 4 recorded"]);
		expect(get('[aria-label="System inspector"] details')?.hasAttribute("open")).toBe(false);
	}, (url, signal) => {
		if (url.pathname === `/v1/galaxy/system/${address}`) return detail();
		const q = url.searchParams.get("q");
		if (!q) return Response.json({ error: "invalid_system_query" }, { status: 400 });
		expect(url.searchParams.get("limit")).toBe("20");
		return new Promise(resolve => queries.push({ q, signal, reply: resolve }));
	});
});

test("zero cannot be used as a nearby search center", async () => {
	await dashboard("/galaxy?system=0", async ({ get, waitFor }) => {
		await waitFor(() => get('[aria-label="System inspector"] .system-facts'));
		expect(get('[aria-label="System inspector"] a')).toBeNull();
	}, () => Response.json({ error: "invalid_system_query" }, { status: 400 }));
});

test("an invalid selected address offers no searches", async () => {
	await dashboard("/galaxy?system=18446744073709551616", async ({ get, waitFor }) => {
		await waitFor(() => get('[aria-label="System inspector"]')?.textContent?.includes("Invalid system address."));
		expect(get('[aria-label="System inspector"] a')).toBeNull();
	}, () => Response.json({ error: "invalid_system_query" }, { status: 400 }));
});

test("clicking a cell sends its exact box and keeps snapshot evidence above the ordered list", async () => {
	const bounds: URLSearchParams[] = [];
	await dashboard("/galaxy", async ({ get, waitFor, pointer, router }) => {
		const selector = '.galaxy-density canvas';
		await waitFor(() => get(selector)?.getAttribute("aria-describedby") && get('[role="combobox"]'));
		const canvas = get(selector)!;
		await pointer(canvas, "pointerdown", 250, 240);
		await pointer(canvas, "pointermove", 275, 260);
		await pointer(canvas, "pointerup", 275, 260);
		expect(get('[aria-label="Systems in cell"]')).toBeNull();
		await act(async () => get<HTMLButtonElement>('.galaxy-density .controls button')!.click());
		await pointer(canvas, "pointerdown", 250, 240);
		await pointer(canvas, "pointerup", 250, 240);
		await waitFor(() => get('[aria-label="Systems in cell"] li button'));
		expect(Object.fromEntries(bounds[0])).toEqual({ x0: "-20", z0: "0", x1: "0", z1: "20", limit: "50" });
		const cell = get('[aria-label="Systems in cell"]')!;
		expect(cell.querySelector(".system-facts")?.textContent).toContain("Snapshot");
		expect([...cell.querySelectorAll("li strong")].map(row => row.textContent)).toEqual([second.name, first.name]);
		await act(async () => cell.querySelector<HTMLButtonElement>("li button")!.click());
		await waitFor(() => get('[aria-label="System inspector"]')?.textContent?.includes("Independent"));
		// The galaxy page keeps its header search, selects in place and links to the explorer at the selection.
		expect(router.history.location.pathname).toBe("/galaxy");
		expect(get("main")!.className).toBe("");
		expect(get('.site-header [role="combobox"]')).not.toBeNull();
		expect(get(".explorer-link a")!.getAttribute("href")).toBe(`/explorer?system=${address}`);
	}, url => {
		if (url.pathname === `/v1/galaxy/system/${address}`) return detail();
		if (url.searchParams.has("x0")) {
			bounds.push(url.searchParams);
			return answer([second, first]);
		}
		return new Response(null, { status: 400 });
	});
});

test("a system deep link restores the full address, details and marker", async () => {
	await dashboard(`/galaxy?system=${address}`, async ({ get, waitFor }) => {
		await waitFor(() => get('[aria-label="System inspector"] h2')?.textContent === second.name);
		expect(get('[aria-label="System inspector"]')!.textContent).toContain(address);
		const marker = get<HTMLElement>('.galaxy-density .system-marker')!;
		expect([marker.style.left, marker.style.top]).toEqual(["280px", "280px"]);
		expect(get('[aria-label="System inspector"]')!.textContent).toContain("Water world");
		expect(get('[aria-label="System inspector"]')!.textContent).toContain("Aster Reach 0Barycenter");
	}, url => url.pathname === `/v1/galaxy/system/${address}` ? detail() : new Response(null, { status: 400 }));
});

for (const [what, record, summary] of [
	["all stations", { known_stations: 2 }, "2"],
	["the stations that didn't fit in the answer", { known_stations: 1590 }, "2 of 1,590"],
	["no stations", { known_stations: 0, stations: null }, "Unknown"],
] as const) test(`the inspector counts ${what}`, async () => {
	await dashboard(`/galaxy?system=${address}`, async ({ get, waitFor }) => {
		await waitFor(() => get('[aria-label="System inspector"] details'));
		expect(get('[aria-label="System inspector"] summary')!.textContent).toBe(`Stations · ${summary}`);
	}, url => url.pathname === `/v1/galaxy/system/${address}` ? detail(record) : new Response(null, { status: 400 }));
});

for (const [what, record, summary] of [
	["fewer bodies than reported", { body_count: 26, bodies: Array.from({ length: 12 }, (_, at) => body(at, "planet")) }, "12 of 26 recorded"],
	["every body, barycenters and a belt cluster", { body_count: 26, bodies: [
		...Array.from({ length: 2 }, (_, at) => body(at, "star")), ...Array.from({ length: 24 }, (_, at) => body(at + 2, "planet")),
		body(50, "barycenter"), body(51, "barycenter"), body(52, undefined, { name: "Aster Reach A Belt Cluster 1" }),
	] }, "26"],
	["more bodies than reported", { body_count: 1, bodies: [body(1, "star"), body(2, "planet")] }, "2"],
	["no body, and no count", { body_count: null, bodies: null }, "Unknown"],
	["no body of those reported", { body_count: 3, bodies: null }, "0 of 3 recorded"],
] as const) test(`the inspector counts ${what}`, async () => {
	await dashboard(`/galaxy?system=${address}`, async ({ get, waitFor }) => {
		await waitFor(() => get('[aria-label="System inspector"] details'));
		expect([...get('[aria-label="System inspector"]')!.querySelectorAll("summary")].at(-1)!.textContent).toBe(`Bodies · ${summary}`);
	}, url => url.pathname === `/v1/galaxy/system/${address}` ? detail(record) : new Response(null, { status: 400 }));
});

test("an absent directory hides search and cell inspection while coverage still renders", async () => {
	const reads: string[] = [];
	await dashboard(`/galaxy?system=${address}`, async ({ get, waitFor, key }) => {
		await waitFor(() => reads.length && get('.galaxy-density canvas'));
		await key("k", undefined, { metaKey: true });
		expect(reads).toEqual([systems]);
		expect(get('[role="combobox"]')).toBeNull();
		expect(get('[aria-label="System inspector"]')).toBeNull();
		expect(get('.galaxy-density .density-stats')?.textContent).toContain("systems in view");
	}, url => {
		reads.push(url.pathname);
		return new Response(null, { status: 404 });
	});
});
