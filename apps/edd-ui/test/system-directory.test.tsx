import { notifyManager, QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createMemoryHistory, RouterProvider } from "@tanstack/react-router";
import { expect, test } from "bun:test";
import { Window } from "happy-dom";
import { act } from "react";
import { patience } from "../src/next/private-reads";
import { dashboardRouter } from "../src/next/shell";
import { richCommander } from "./commander-fixtures";
import { commanderReply } from "./commander-page";
import { feedFixtures } from "./next-fixtures";

const address = "18446744073709551615";
const first = { address: "99", name: "Aster", position_ly: [-30, 2, -10], updated_at: null };
const second = { address, name: "Aster Reach", position_ly: [10, 2, 10], updated_at: "2026-01-01T00:00:00Z" };
const systems = "/v1/galaxy/systems";
const answer = (systems: object[], search_complete = true) => Response.json({ systems, search_complete });

/** A request that is not for the directory. */
interface Call { path: string; body?: Record<string, unknown>; commander: string | null; signal: AbortSignal }
type Reply = Response | Promise<Response> | undefined;

async function dashboard(path: string, scenario: (fixture: {
	get: <T extends Element>(selector: string) => T | null;
	all: <T extends Element = HTMLElement>(selector: string) => T[];
	/** Everything that a finger or a mouse does to press the first match that has the text. */
	press: (selector: string, text?: string) => Promise<void>;
	/** Fills in a field of the bar, or chooses one of its options. */
	fill: (name: string, value: string) => Promise<void>;
	waitFor: (condition: () => unknown) => Promise<void>;
	type: (value: string) => Promise<void>;
	key: (name: string, target?: EventTarget, modifiers?: Pick<KeyboardEventInit, "ctrlKey" | "metaKey">) => Promise<void>;
	window: Window;
	router: ReturnType<typeof dashboardRouter>;
}) => Promise<void>, directory: (url: URL, signal: AbortSignal) => Response | Promise<Response>, others: (call: Call) => Reply = () => undefined) {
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
			const other = others({ path: url.pathname, body: init.body ? JSON.parse(String(init.body)) : undefined, commander: url.searchParams.get("commander"), signal: init.signal! });
			if (other) return other;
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
	const all = <T extends Element = HTMLElement>(selector: string) => [...mount.querySelectorAll<T>(selector)];
	const enter = (input: Element, value: string) => act(async () => {
		const select = input.tagName === "SELECT", owner = select ? window.HTMLSelectElement : window.HTMLInputElement;
		Object.getOwnPropertyDescriptor(owner.prototype, "value")!.set!.call(input, value);
		input.dispatchEvent(new window.Event(select ? "change" : "input", { bubbles: true }) as unknown as Event);
	});
	const waitFor = async (condition: () => unknown) => {
		for (let attempt = 0; attempt < 150 && !condition(); attempt++) {
			await act(async () => { await Bun.sleep(10); });
		}
		expect(Boolean(condition())).toBe(true);
	};
	try {
		await act(async () => root.render(<QueryClientProvider client={client}><RouterProvider router={router} /></QueryClientProvider>));
		await scenario({
			get, all, waitFor, window, router,
			type: value => enter(get('[role="combobox"]')!, value),
			fill: (name, value) => {
				const radio = all<HTMLInputElement>(`.find-form [type=radio][name="${name}"]`).find(radio => radio.value === value);
				return radio ? act(async () => radio.click()) : enter(get(`.find-form [name="${name}"]`)!, value);
			},
			press: (selector, text = "") => act(async () => {
				const target = all(selector).find(element => element.textContent!.includes(text));
				if (!target) throw new Error(`Nothing to press at ${selector} ${text}`);
				for (const type of ["pointerdown", "pointerup", "mousedown"]) {
					const event = new (type === "mousedown" ? window.MouseEvent : window.PointerEvent)(type, { bubbles: true, cancelable: true });
					// The browser moves the focus unless the page says no.
					if (target.dispatchEvent(event as unknown as Event) && type === "mousedown") (target.closest("button, input, select, [tabindex]") as HTMLElement | null)?.focus();
				}
				target.click();
			}),
			key: (key, target = document.body, modifiers = {}) => act(async () => {
				target.dispatchEvent(new window.KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...modifiers }) as unknown as Event);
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
	await dashboard("/explorer", async ({ get, key, type, waitFor, window, router }) => {
		await waitFor(() => get('[role="combobox"]'));
		const input = get<HTMLInputElement>('[role="combobox"]')!;
		await key("k", undefined, { metaKey: true });
		expect(window.document.activeElement as unknown).toBe(input);
		await act(async () => input.blur());
		// In any field, a slash is a character.
		for (const tag of ["input", "textarea", "select"]) {
			const field = document.body.appendChild(document.createElement(tag));
			await act(async () => field.focus());
			await key("/", field);
			expect(document.activeElement === field).toBe(true);
			field.remove();
		}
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
		expect(get('.system-search-popover [role="status"]')?.textContent).toBe("Searching…");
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
		expect(router.history.location.href).toStartWith("/explorer?");
		expect(new URLSearchParams(router.history.location.search).get("system")).toBe(address);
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

test("away from the map, the header search opens the page of the system", async () => {
	await dashboard("/backend/backfill", async ({ get, key, type, waitFor, router }) => {
		await waitFor(() => get('[role="combobox"]'));
		const input = get<HTMLInputElement>('[role="combobox"]')!;
		await type("Aster");
		await waitFor(() => get('[role="option"]'));
		await key("ArrowDown", input);
		await key("Enter", input);
		await waitFor(() => get("h1")?.textContent === second.name);
		expect(router.history.location.pathname).toBe(`/system/${address}`);
	}, url => url.pathname === "/v1/galaxy/systems" ? answer([second])
		: url.pathname === `/v1/galaxy/system/${address}` ? detail() : new Response(null, { status: 404 }));
});

test("zero cannot be used as a nearby search center", async () => {
	await dashboard("/explorer?system=0", async ({ get, waitFor }) => {
		await waitFor(() => get('[aria-label="System inspector"] .system-facts'));
		expect(get('[aria-label="System inspector"] a')).toBeNull();
	}, () => Response.json({ error: "invalid_system_query" }, { status: 400 }));
});

test("an invalid selected address offers no searches", async () => {
	await dashboard("/explorer?system=18446744073709551616", async ({ get, waitFor }) => {
		await waitFor(() => get('[aria-label="System inspector"]')?.textContent?.includes("Invalid system address."));
		expect(get('[aria-label="System inspector"] a')).toBeNull();
	}, () => Response.json({ error: "invalid_system_query" }, { status: 400 }));
});

test("a system deep link restores the full address and details", async () => {
	await dashboard(`/explorer?system=${address}`, async ({ get, waitFor }) => {
		await waitFor(() => get('[aria-label="System inspector"] h2')?.textContent === second.name);
		expect(get('[aria-label="System inspector"]')!.textContent).toContain(address);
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
	await dashboard(`/explorer?system=${address}`, async ({ get, waitFor }) => {
		await waitFor(() => get('[aria-label="System inspector"] details'));
		expect([...get('[aria-label="System inspector"]')!.querySelectorAll("summary")].at(-1)!.textContent).toBe(`Bodies · ${summary}`);
	}, url => url.pathname === `/v1/galaxy/system/${address}` ? detail(record) : new Response(null, { status: 400 }));
});

test("an absent directory hides search and the inspector while the page still renders", async () => {
	const reads: string[] = [];
	await dashboard(`/backend/snapshots?system=${address}`, async ({ get, waitFor, key }) => {
		await waitFor(() => reads.length && get("main canvas"));
		await key("k", undefined, { metaKey: true });
		expect(reads).toEqual([systems]);
		expect(get('[role="combobox"]')).toBeNull();
		expect(get('[aria-label="System inspector"]')).toBeNull();
	}, url => {
		reads.push(url.pathname);
		return new Response(null, { status: 404 });
	});
});

const probe = () => Response.json({ error: "invalid_system_query" }, { status: 400 });
const search = "/v1/dashboard/search/galaxy";
const words: Record<string, string[]> = { commodity: ["Gold", "Selenium"], module: ["Fuel Scoop", "Repair Limpet Controller"], ship: ["Python"] };
const sol = { address: "10477373803", name: "Sol", position_ly: [0, 0, 0], updated_at: null };
const port = { id: "128", name: "Aster Port", type: "orbis", system: { address: "99", name: "Aster" }, updated_at: "2026-01-01T00:00:00Z" };
const moon = { body_id: 7, class: "icy", name: "Aster 3 a", system: { address: "99", name: "Aster" } };
const named = (stations: object[] = [], bodies: object[] = [], search_complete = true) => Response.json({ stations, bodies, search_complete });
const lists = ({ path, body }: Call) => path === `${search}/terms` ? Response.json({ terms: words[String(body!.vocabulary)] }) : undefined;
const only = (...rows: { name: string }[]) => (url: URL) => {
	const q = url.searchParams.get("q")?.toLowerCase();
	return url.pathname !== systems ? new Response(null, { status: 404 }) : q ? answer(rows.filter(({ name }) => name.toLowerCase().startsWith(q))) : probe();
};
const bar = ".find > .system-search-field input", option = ".find-panel > [role=listbox] [role=option]", said = ".find-panel > [role=status]";
const squash = (element: Element | null) => element?.textContent!.replace(/\s+/g, " ").trim();

test("without MCP, the bar filters stations, opens the full search with them, and the search still changes and runs", async () => {
	const paths: string[] = [], searches: Call[] = [];
	await dashboard("/backend/backfill", async ({ get, all, fill, key, press, type, waitFor, router }) => {
		await waitFor(() => get(bar));
		expect(get(".find-panel")).toBeNull();
		await press(".find-filters");
		await waitFor(() => get(".find-form select"));
		expect(get(".find-filters")!.getAttribute("aria-expanded")).toBe("true");
		expect(get(".find-form")!.textContent).toContain("Choose what to look for to filter it.");
		const category = async (value: string) => act(async () => {
			const select = get<HTMLSelectElement>(".find-category select")!;
			select.value = value;
			select.dispatchEvent(new window.Event("change", { bubbles: true }) as unknown as Event);
		});
		await category("stations");
		expect(get(bar)!.getAttribute("aria-label")).toBe("Search stations");
		await press(".find-form .search-options label", "Repair");
		await fill("radius_ly", "far");
		await press(".find-actions button", "Open full search");
		// A value that cannot be used stays, with what is wrong about it.
		expect(router.state.location.pathname).toBe("/backend/backfill");
		expect(document.activeElement === get('.find-form [name="radius_ly"]')).toBe(true);
		expect(get(".find-form .search-problem")!.textContent).toContain("Enter a number");
		await fill("radius_ly", "30");
		const center = '.find-form .search-center [role="combobox"]';
		await act(async () => {
			const input = get<HTMLInputElement>(center)!;
			input.focus();
			Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, "value")!.set!.call(input, "Sol");
			input.dispatchEvent(new window.Event("input", { bubbles: true }) as unknown as Event);
		});
		// Nor does a center get lost that nobody has chosen yet.
		await press(".find-actions button", "Open full search");
		expect(get(".find-form .search-center .search-problem")!.textContent).toBe("Choose the system from the list, or clear its name.");
		await waitFor(() => get('.search-center [role="option"]'));
		// The list of the center holds systems only, and Escape closes no more than that list.
		expect(all(".search-center [role=group]")).toHaveLength(0);
		await key("Escape", get(center)!);
		expect(get('.search-center [role="option"]')).toBeNull();
		expect(get(".find-form")).not.toBeNull();
		await key("ArrowDown", get(center)!);
		await waitFor(() => get('.search-center [role="option"]'));
		await key("Enter", get(center)!);
		const chips = () => all('[aria-label="Active filters"] button').map(squash);
		expect(chips()).toEqual(["Remove Stations", "Remove Services: Repair", "Remove Radius (ly): 30", "Remove Near Sol"]);
		expect(get(".find-filters")!.getAttribute("aria-label")).toBe("Search filters, 4 set");
		expect(searches).toEqual([]);

		// The keyboard is enough to go on: Enter in the empty box opens the search.
		await act(async () => get<HTMLInputElement>(bar)!.focus());
		await key("Enter", get(bar)!);
		await waitFor(() => get(".search-form") && searches.length === 1);
		expect(router.history.location.href).toBe(`/search?mode=stations&services=Repair&radius_ly=30&system=${sol.address}`);
		expect(searches[0]).toMatchObject({ path: `${search}/stations`, body: { radius_ly: 30, limit: 20, center: [0, 0, 0], filter: { services: ["Repair"], include_carriers: false } } });
		expect(get(".find-filters")!.getAttribute("aria-label")).toBe("Search filters");
		expect(get<HTMLInputElement>('.search-form [name="services"]:checked')!.closest("label")!.textContent).toBe("Repair");
		await act(async () => {
			const radius = get<HTMLInputElement>('.search-form [name="radius_ly"]')!;
			Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, "value")!.set!.call(radius, "50");
			radius.dispatchEvent(new window.Event("input", { bubbles: true }) as unknown as Event);
		});
		expect(searches).toHaveLength(1);
		await press(".search-submit");
		await waitFor(() => searches.length === 2);
		expect(searches[1].body).toEqual({ ...searches[0].body, radius_ly: 50 });
		expect(router.history.location.href).toContain("radius_ly=50");
		expect(paths.filter(path => /mcp|openai|anthropic/i.test(path))).toEqual([]);
	}, url => url.pathname === `/v1/galaxy/system/${sol.address}` ? Response.json(sol) : only(sol)(url), call => {
		paths.push(call.path);
		if (call.path !== `${search}/stations`) return lists(call);
		searches.push(call);
		return Response.json({ rows: [], search_complete: true, searched_radius_ly: 30, center_context: { kind: "explicit_coordinates" } });
	});
});

test("filters are cleared one by one or together, and those that a category cannot use are listed first", async () => {
	await dashboard("/backend/backfill", async ({ get, all, fill, press, type, waitFor }) => {
		await waitFor(() => get(bar));
		await press(".find-filters");
		await waitFor(() => get(".find-form select"));
		const category = (value: string) => act(async () => {
			const select = get<HTMLSelectElement>(".find-category select")!;
			select.value = value;
			select.dispatchEvent(new window.Event("change", { bubbles: true }) as unknown as Event);
		});
		const active = () => all('[aria-label="Active filters"] button').map(squash);
		await category("stations");
		await press(".find-form .search-options label", "Repair");
		await fill("radius_ly", "30");
		await fill("min_pad", "large");
		await category("systems");
		expect(active()).toEqual(["Remove Systems", "Remove Radius (ly): 30"]);
		expect(squash(get(".find-unused p"))).toBe("Not for systems, so the search leaves out:");
		expect(all(".find-unused button").map(squash)).toEqual(["Remove Services: Repair", "Remove Smallest pad that will do: Large"]);
		// They are still there for a category that can use them.
		await category("stations");
		expect(get(".find-unused")).toBeNull();
		expect(active()).toHaveLength(4);
		await press('[aria-label="Active filters"] button', "Radius");
		expect(active()).toEqual(["Remove Stations", "Remove Services: Repair", "Remove Smallest pad that will do: Large"]);
		expect(document.activeElement === get(bar)).toBe(true);
		expect(get<HTMLInputElement>('.find-form [name="radius_ly"]')!.value).toBe("100");
		await type("Aster");
		await press(".find-actions button", "Clear all");
		expect(active()).toEqual([]);
		expect(get<HTMLInputElement>(bar)!.value).toBe("Aster");
		expect(get(".find-filters")!.getAttribute("aria-label")).toBe("Search filters");
		// Back at its default, a filter is none.
		await category("stations");
		await fill("radius_ly", "20");
		await fill("radius_ly", "100");
		expect(active()).toEqual(["Remove Stations"]);
	}, only(first), lists);
});

test("a name that several categories share is grouped, and each match opens its own page", async () => {
	const asked: Call[] = [];
	await dashboard("/backend/backfill", async ({ get, all, key, press, type, waitFor, router }) => {
		await waitFor(() => get(bar));
		const input = get<HTMLInputElement>(bar)!;
		await act(async () => input.focus());
		await type("Aster");
		await waitFor(() => all(option).length === 4);
		const groups = all(".find-panel [role=group]").filter(group => group.closest("[role=listbox]"));
		expect(groups.map(group => squash(document.getElementById(group.getAttribute("aria-labelledby")!)))).toEqual(["Systems", "Stations", "Bodies"]);
		expect(all(option).map(row => row.querySelector("strong")?.textContent)).toEqual(["Aster", "Aster Reach", "Aster Port", "Aster 3 a"]);
		expect(squash(get(said))).toBe("2 systems, 1 station, 1 body found");
		expect(asked.map(({ body }) => body)).toEqual([{ prefix: "Aster", limit: 5 }]);
		expect(input.getAttribute("aria-activedescendant")).toBe(all(option)[0].id);
		// The arrow keys go through all the groups and around.
		for (const at of [1, 2, 3, 0]) {
			await key("ArrowDown", input);
			expect(input.getAttribute("aria-activedescendant")).toBe(all(option)[at].id);
			expect(all(option).map(row => row.getAttribute("aria-selected") === "true").indexOf(true)).toBe(at);
		}
		await key("ArrowDown", input);
		await key("ArrowDown", input);
		await key("Enter", input);
		await waitFor(() => router.state.location.pathname === "/station/128");
		expect(get(".find-panel")).toBeNull();
		// A finger does the same as the Enter key.
		await press(bar);
		await waitFor(() => all(option).length === 4);
		await press(option, "Aster 3 a");
		await waitFor(() => router.state.location.pathname === "/system/99");
		expect(router.history.location.search).toBe("?tab=bodies");
		await press(bar);
		await waitFor(() => all(option).length === 4);
		await press(option, "Aster Reach");
		await waitFor(() => router.state.location.pathname === `/system/${address}`);
	}, only(first, second), call => {
		if (call.path !== `${search}/names`) return lists(call);
		asked.push(call);
		return named([port], [moon]);
	});
});

test("shortcuts say where they go, keep the filters that fit and name the others", async () => {
	const searches: Call[] = [];
	await dashboard("/backend/backfill", async ({ get, all, fill, key, press, type, waitFor, router }) => {
		await waitFor(() => get(bar));
		const rows = () => all(option).map(row => squash(row.querySelector("strong")));
		await press(bar);
		await type("Selenium");
		await waitFor(() => rows().length === 5);
		expect(rows()).toEqual(["Buy Selenium", "Sell Selenium", "Selenium in your inventory", "Farm Selenium", "Trade for Selenium"]);
		expect(all(option)[2].textContent).toContain("in your inventory");
		await type("selenuim");
		await waitFor(() => rows().length === 5);
		await type("Earth-like");
		await waitFor(() => rows().length === 1);
		expect(rows()).toEqual(["Earth-like world"]);
		await type("repair");
		await waitFor(() => rows().length === 3);
		expect(rows()).toEqual(["Repair Limpet Controller", "Repair", "Repair and refuel"]);
		await type("sample eng");
		await waitFor(() => rows().length === 1);
		expect(rows()).toEqual(["Sample Engineer"]);

		await press(".find-filters");
		await act(async () => {
			const select = get<HTMLSelectElement>(".find-category select")!;
			select.value = "stations";
			select.dispatchEvent(new window.Event("change", { bubbles: true }) as unknown as Event);
		});
		await press(".find-form .search-options label", "Repair");
		await fill("radius_ly", "30");
		await press('[aria-label="Active filters"] button', "Stations");
		await type("6A fuel scoop");
		await waitFor(() => rows().includes("Fuel Scoop, 6A"));
		await waitFor(() => get(bar)!.getAttribute("aria-activedescendant"));
		await key("Enter", get(bar)!);
		await waitFor(() => searches.length === 1);
		expect(searches[0].body).toEqual({ radius_ly: 30, limit: 20, filter: { services: ["Repair"], modules: [{ name: "Fuel Scoop", class: 6, rating: "A" }], include_carriers: false } });
		expect(router.history.location.href).toBe("/search?mode=stations&services=Repair&module=Fuel+Scoop&module_class=6&module_rating=A&radius_ly=30");

		// A search that has no place for the services says so before it opens.
		await press(".find-filters");
		await waitFor(() => get(".find-category select"));
		await act(async () => {
			const select = get<HTMLSelectElement>(".find-category select")!;
			select.value = "stations";
			select.dispatchEvent(new window.Event("change", { bubbles: true }) as unknown as Event);
		});
		await press(".find-form .search-options label", "Repair");
		await press('[aria-label="Active filters"] button', "Stations");
		await type("gold");
		await waitFor(() => rows().includes("Buy Gold"));
		expect(all(option)[0].textContent).toContain("Leaves out Services: Repair");
	}, only(), call => {
		if (call.path === `${search}/names`) return named();
		if (call.path === `${search}/stations`) {
			searches.push(call);
			return Response.json({ rows: [], search_complete: true, searched_radius_ly: 30, center_context: { kind: "explicit_coordinates" } });
		}
		const reply = commanderReply(richCommander, call.path);
		return reply ? Response.json(reply.body) : lists(call);
	});
});

test("late names are dropped, and Enter waits for the first match", async () => {
	const asked: { prefix: unknown; signal: AbortSignal; reply: (response: Response) => void }[] = [];
	await dashboard("/backend/backfill", async ({ get, all, key, type, waitFor, router }) => {
		await waitFor(() => get(bar));
		const input = get<HTMLInputElement>(bar)!;
		await act(async () => input.focus());
		await type("Go");
		await waitFor(() => asked.length === 1);
		await type("Gold");
		await waitFor(() => asked.length === 2 && all(option).length === 2);
		expect(asked[0].signal.aborted).toBe(true);
		// The shortcuts are there, but a station of that name would come before them.
		expect(input.getAttribute("aria-activedescendant")).toBeNull();
		await key("Enter", input);
		expect(router.state.location.pathname).toBe("/backend/backfill");
		await act(async () => asked[1].reply(named([{ ...port, name: "Gold Port" }])));
		await waitFor(() => all(option).length === 3);
		await act(async () => asked[0].reply(named([{ ...port, name: "Stale Port" }])));
		expect(all(option)[0].textContent).toContain("Gold Port");
		expect(input.getAttribute("aria-activedescendant")).toBe(all(option)[0].id);
		await key("Escape", input);
		expect(get(".find-panel")).toBeNull();
		expect(document.activeElement === input).toBe(true);
		// Leaving the bar closes it as well.
		await key("ArrowDown", input);
		await waitFor(() => get(".find-panel"));
		await act(async () => input.blur());
		expect(get(".find-panel")).toBeNull();
	}, only(), call => call.path === `${search}/names` ? new Promise(resolve => asked.push({ prefix: call.body!.prefix, signal: call.signal, reply: resolve })) : lists(call));
});

test("a source that fails is named and can be asked again, and one that the API does not have is not missed", async () => {
	let down = true, absent = false;
	await dashboard("/backend/backfill", async ({ get, all, press, type, waitFor }) => {
		await waitFor(() => get(bar));
		await press(bar);
		await type("Aster");
		await waitFor(() => get(".find-failed"));
		expect(all(option).map(row => squash(row.querySelector("strong")))).toEqual(["Aster"]);
		expect(squash(get(".find-failed"))).toBe("Could not search stations and bodies. Try again");
		down = false;
		await press(".find-failed button");
		await waitFor(() => all(option).length === 2);
		expect(get(".find-failed")).toBeNull();
		absent = true;
		await type("Aste");
		await waitFor(() => all(option).length === 1);
		expect(get(".find-failed")).toBeNull();
		expect(squash(get(said))).toBe("1 system found");
	}, only(first), call => call.path !== `${search}/names` ? lists(call) :
		absent ? new Response(null, { status: 404 }) : down ? Response.json({ error: "galaxy_unavailable" }, { status: 503 }) : named([port]));
});

test("what one commander has is never shown to another, and a refused read keeps the page", async () => {
	patience.wait = 1;
	const asked: string[] = [];
	await dashboard("/backend/backfill", async ({ get, all, press, type, waitFor }) => {
		await waitFor(() => get(".commander-select select") && get(bar));
		await press(bar);
		const mine = () => all(option).filter(row => row.textContent!.includes("in your inventory")).map(row => squash(row.querySelector("small")));
		await type("carbon");
		await waitFor(() => mine().length);
		expect(mine()).toEqual(["300 of 300 in your journal"]);
		const choose = (id: string) => act(async () => {
			const select = get<HTMLSelectElement>(".commander-select select")!;
			select.value = id;
			select.dispatchEvent(new window.Event("change", { bubbles: true }) as unknown as Event);
		});
		await choose("two");
		await press(bar);
		await waitFor(() => asked.includes("two"));
		await waitFor(() => all(option).length);
		// The other commander's journal may not be read: nothing of it, nothing of the first one, and no sign-in.
		expect(mine()).toEqual([]);
		expect(get(bar)).not.toBeNull();
		await type("sample engineer");
		await waitFor(() => squash(get(said)) === "No matches.");
		await choose("one");
		await press(bar);
		await waitFor(() => all(option).length === 1);
		expect(all(option)[0].textContent).toContain("Sample Engineer");
	}, only(), call => {
		if (call.path === "/v1/dashboard/commanders") return Response.json({ commanders: [{ id: "one", name: "One" }, { id: "two", name: "Two" }] });
		if (call.path === `${search}/names`) return named();
		const reply = commanderReply(richCommander, call.path);
		if (!reply) return lists(call);
		asked.push(call.commander!);
		return call.commander === "one" ? Response.json(reply.body) : new Response(null, { status: 401 });
	});
});
