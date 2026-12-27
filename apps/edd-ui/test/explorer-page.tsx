/** The explorer's page in a window without layout or graphics, with made-up answers from its server. */
import { notifyManager, QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createMemoryHistory, RouterProvider } from "@tanstack/react-router";
import { expect } from "bun:test";
import { Window } from "happy-dom";
import { act } from "react";
import { browserKey, type Bookmark } from "../src/next/bookmarks/api";
import { commandersPath } from "../src/next/commander-choice";
import { commanderContextPath } from "../src/next/explorer-view";
import { expeditionsPath } from "../src/next/explorer/expedition/progress";
import type { CoverageFeed, DensityGrid } from "../src/next/feeds";
import { dashboardRouter } from "../src/next/shell";
import { dayOf, fixtureMidnight, type Pyramid } from "./explorer-fixtures";

const ageReference = "2026-12-13T00:00:00Z";
// Snapshot buckets: <1 day, 1–7 days, 7–30 days, 30–90 days, 90 days–1 year, 1–3 years, 3+ years, unknown.
const galaxyGrid: DensityGrid = {
	width: 4, height: 4, cell_ly: 1000, origin_x: -2000, origin_z: -2000,
	cells: [
		[0, 0, 10, 1, [1, 1, 1, 1, 1, 2, 3, 0]],
		[2, 3, 50, 5, [0, 0, 0, 0, 10, 20, 20, 0]],
		[3, 1, 5, 0, [5, 0, 0, 0, 0, 0, 0, 0]],
	],
};

function coverage(): CoverageFeed {
	return {
		status: "available", sampled_at_unix: Math.floor(Date.now() / 1000),
		snapshots: {
			store: { observed_at: "2026-12-13T00:00:00Z", complete: true, source: "Synthetic store", data: {
				schema: 2, age_reference: ageReference, systems: 65, populated: 6, galaxy_grid: structuredClone(galaxyGrid),
			} },
		},
	};
}

export const today = dayOf(fixtureMidnight);
export const fixtureSystems = [
	{ address: 1001n, x: 100, y: 10, z: 200, seenDay: today - 800, flags: 1 },
	{ address: 1002n, x: 140, y: -5, z: 230, seenDay: today - 3, flags: 3 },
	{ address: 1003n, x: 90, y: 0, z: 150, seenDay: 65_535, flags: 0 },
	{ address: 1004n, x: 400, y: 20, z: 600, seenDay: today - 500, flags: 0 },
];

export type Explorer = { status: "not_built" | "migration_required" | "unavailable" } | { status: "available"; pyramid: Pyramid; generation?: string; format?: 1 | 2 | 3 };
export type Fetched = { path: string; signal: AbortSignal };
export type TileTraffic = { inflight: number; max: number };

export async function explorer(path: string, options: { explorer: Explorer; directory?: (url: URL) => Response | Promise<Response>; tileDelayMs?: number; busyOnce?: boolean; tile?: (key: string) => Response | Promise<Response> | undefined; stars?: (body: Record<string, unknown>) => Response; commander?: () => unknown; /** The estimates of unlisted systems are switched on in this browser. */ estimates?: boolean; maintain?: boolean; density?: boolean; /** Where everything is. Nothing has a size without it. */ boxes?: (element: Element) => readonly [x: number, y: number, width: number, height: number]; exploration?: (body: Record<string, unknown>) => Response; /** The searches for stations and materials. */ searches?: (kind: string, body: Record<string, unknown>) => Response; /** Estimates and gaps. Without it, the server does not know such searches. */ potential?: (kind: "boxel-estimates" | "boxel-gaps", body: Record<string, unknown>, signal: AbortSignal) => Response | Promise<Response>; /** The tile formats that the server knows. */ knownFormats?: readonly string[]; /** Systems by address. */ readSystems?: (body: Record<string, unknown>) => Response; /** The trips of a commander. `body` is there for a change. */ expeditions?: (url: URL, body?: Record<string, unknown>) => Response | Promise<Response>; /** Where a trip went. */ trail?: (url: URL) => Response; /** Plans a Grand Tour. */ tour?: (body: Record<string, unknown>, signal: AbortSignal) => Response | Promise<Response>; /** The ships of the commander. */ ships?: () => unknown; /** What this browser keeps. Without it, the server has none. */ bookmarks?: readonly Bookmark[]; /** IDs of the commanders, if there are several. */ commanders?: readonly string[] },
	scenario: (fixture: {
		get: <T extends Element>(selector: string) => T | null;
		all: (selector: string) => Element[];
		text: () => string;
		waitFor: (condition: () => unknown) => Promise<void>;
		dispatch: (target: EventTarget, event: unknown) => Promise<void>;
		key: (name: string, target?: Element) => Promise<void>;
		click: (target: Element) => Promise<void>;
		pointer: (target: Element, event: string, x: number, y: number) => Promise<void>;
		setRange: (input: HTMLInputElement, value: string) => Promise<void>;
		setSelect: (select: HTMLSelectElement, value: string) => Promise<void>;
		search: () => Record<string, unknown>;
		fetched: Fetched[];
		tiles: TileTraffic;
		router: ReturnType<typeof dashboardRouter>;
		client: QueryClient;
		window: Window;
	}) => Promise<void>) {
	const window = new Window({ url: `http://fixture.test${path}` });
	window.HTMLCanvasElement.prototype.getContext = () => null;
	if (options.bookmarks) window.localStorage.setItem(browserKey, JSON.stringify(options.bookmarks));
	if (options.estimates) window.localStorage.setItem("eddington.explorer.estimates", "true");
	// All windows share what their elements inherit.
	const { prototype } = window.HTMLElement, unmeasured = Object.getOwnPropertyDescriptor(prototype, "getBoundingClientRect");
	if (options.boxes) prototype.getBoundingClientRect = function () { return new window.DOMRect(...options.boxes!(this as never)); };
	const fetched: Fetched[] = [];
	const tiles: TileTraffic = { inflight: 0, max: 0 };
	const directory = options.directory ?? ((url: URL) => url.searchParams.size ? Response.json([]) : Response.json({ error: "missing_query" }, { status: 400 }));
	const globals = {
		window, document: window.document, localStorage: window.localStorage,
		IS_REACT_ACT_ENVIRONMENT: true, scrollTo: () => {},
		fetch: async (input: string, init: RequestInit) => {
			const url = new URL(input, "http://fixture.test");
			fetched.push({ path: url.pathname + url.search, signal: init.signal! });
			if (url.pathname === "/dashboard/session") return Response.json({ trusted_devices: true, accounts: options.maintain !== undefined });
			if (url.pathname === "/v1/account" && options.maintain !== undefined) return Response.json({
				account: { id: "1", name: "Fixture Person", email: "person@example.test", is_admin: options.maintain }, passkeys: [], sessions: [], session: "1",
				recently_verified: false, sends_mail: false, moved: null, can: { manage_people: options.maintain, maintain: options.maintain },
			});
			if (url.pathname === "/v1/dashboard/galaxy/coverage") return Response.json(coverage());
			if (url.pathname === "/v1/dashboard/galaxy/density" && options.density) return Response.json(coverage());
			if (url.pathname === commanderContextPath && options.commander) {
				const answer = options.commander();
				return answer instanceof Response ? answer : Response.json(answer);
			}
			if (url.pathname === expeditionsPath && options.expeditions) return options.expeditions(url, init.method === "POST" ? JSON.parse(String(init.body)) : undefined);
			if (url.pathname === `${expeditionsPath}/trail` && options.trail) return options.trail(url);
			if (url.pathname === "/v1/dashboard/search/galaxy/grand-tour" && options.tour) return options.tour(JSON.parse(String(init.body)), init.signal!);
			if (url.pathname === "/v1/dashboard/commander/ships" && options.ships) return Response.json(options.ships());
			if (url.pathname === "/v1/dashboard/bookmarks" && options.bookmarks) return Response.json({ kept: "browser", most: 1000 });
			if (url.pathname === commandersPath && options.commanders) return Response.json({ commanders: options.commanders.map(id => ({ id, name: `Fixture ${id}`, is_available: true })) });
			if (url.pathname === "/v1/dashboard/galaxy/explorer") {
				const feed = options.explorer, asked = url.searchParams.get("formats")?.split(",") ?? ["1"];
				if (options.knownFormats && !asked.every(format => options.knownFormats!.includes(format))) return Response.json({ error: "invalid_formats" }, { status: 400 });
				if (feed.status !== "available") return Response.json(feed);
				return Response.json({
					status: "available", generation: feed.generation ?? "7", format: feed.format ?? 1, started_at: "2026-12-12T10:00:00.000000Z",
					completed_at: "2026-12-12T11:00:00.000000Z", manifest: feed.pyramid.manifestJson,
				});
			}
			const tile = url.pathname.match(/^\/v1\/dashboard\/galaxy\/explorer\/tiles\/\d+\/(\d+)\/(\d+)\/(\d+)$/);
			if (tile && options.explorer.status === "available") {
				if (options.busyOnce) {
					options.busyOnce = false;
					return new Response(null, { status: 503 });
				}
				const reply = options.tile?.(`${tile[1]}/${tile[2]}/${tile[3]}`);
				if (reply) return reply;
				const bytes = options.explorer.pyramid.bytes.get(`${tile[1]}/${tile[2]}/${tile[3]}`);
				tiles.max = Math.max(tiles.max, ++tiles.inflight);
				try {
					if (options.tileDelayMs) await Bun.sleep(options.tileDelayMs);
				} finally {
					tiles.inflight--;
				}
				return bytes ? new Response(bytes.slice(0)) : new Response(null, { status: 404 });
			}
			if (url.pathname === "/v1/dashboard/search/galaxy/systems" && init.method === "POST" && options.stars) {
				return options.stars(JSON.parse(String(init.body)));
			}
			if (url.pathname === "/v1/dashboard/search/galaxy/read-systems" && init.method === "POST" && options.readSystems) {
				return options.readSystems(JSON.parse(String(init.body)));
			}
			if (url.pathname === "/v1/dashboard/search/galaxy/bodies" && init.method === "POST" && options.exploration) {
				return options.exploration(JSON.parse(String(init.body)));
			}
			const search = url.pathname.match(/^\/v1\/dashboard\/search\/galaxy\/(stations|materials)$/)?.[1];
			if (search && options.searches) return options.searches(search, JSON.parse(String(init.body)));
			const potential = url.pathname.match(/^\/v1\/dashboard\/search\/galaxy\/(boxel-estimates|boxel-gaps)$/)?.[1];
			if (potential && init.method === "POST" && options.potential) return options.potential(potential as "boxel-estimates", JSON.parse(String(init.body)), init.signal!);
			if (url.pathname.startsWith("/v1/galaxy/")) return directory(url);
			return new Response(null, { status: 404 });
		},
	};
	const previous = Object.fromEntries(Object.keys(globals).map(key => [key, Object.getOwnPropertyDescriptor(globalThis, key)]));
	for (const [key, value] of Object.entries(globals)) Object.defineProperty(globalThis, key, { value, writable: true, configurable: true });
	notifyManager.setScheduler(queueMicrotask);
	const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
	const router = dashboardRouter(createMemoryHistory({ initialEntries: [path] }));
	const { createRoot } = await import("react-dom/client");
	const mount = document.createElement("div");
	document.body.append(mount);
	const root = createRoot(mount);
	const get = <T extends Element>(selector: string) => mount.querySelector<T>(selector);
	const dispatch = (target: EventTarget, event: unknown) => act(async () => { target.dispatchEvent(event as Event); });
	try {
		await act(async () => root.render(<QueryClientProvider client={client}><RouterProvider router={router} /></QueryClientProvider>));
		await scenario({
			get, router, client, window, fetched, tiles, dispatch,
			all: selector => [...mount.querySelectorAll(selector)],
			text: () => mount.textContent ?? "",
			search: () => router.state.location.search as Record<string, unknown>,
			waitFor: async condition => {
				for (let attempt = 0; attempt < 200 && !condition(); attempt++) await act(async () => { await Bun.sleep(10); });
				expect(Boolean(condition())).toBe(true);
			},
			key: (key, target = get("canvas.explorer-map")!) =>
				dispatch(target, new window.KeyboardEvent("keydown", { key, bubbles: true, cancelable: true })),
			click: target => dispatch(target, new window.MouseEvent("click", { bubbles: true, cancelable: true })),
			pointer: (target, name, x, y) => dispatch(target, new window.PointerEvent(name, {
				bubbles: true, cancelable: true, pointerId: 1, clientX: x, clientY: y, pointerType: "mouse", button: 0,
			})),
			setRange: (input, value) => act(async () => {
				Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, "value")!.set!.call(input, value);
				input.dispatchEvent(new window.Event("input", { bubbles: true }) as unknown as Event);
				input.dispatchEvent(new window.Event("change", { bubbles: true }) as unknown as Event);
			}),
			setSelect: (select, value) => act(async () => {
				Object.getOwnPropertyDescriptor(window.HTMLSelectElement.prototype, "value")!.set!.call(select, value);
				select.dispatchEvent(new window.Event("change", { bubbles: true }) as unknown as Event);
			}),
		});
	} finally {
		await act(async () => root.unmount());
		if (unmeasured) Object.defineProperty(prototype, "getBoundingClientRect", unmeasured);
		else Reflect.deleteProperty(prototype, "getBoundingClientRect");
		client.clear();
		notifyManager.setScheduler(callback => setTimeout(callback, 0));
		for (const [key, descriptor] of Object.entries(previous)) {
			if (descriptor) Object.defineProperty(globalThis, key, descriptor);
			else Reflect.deleteProperty(globalThis, key);
		}
		await window.happyDOM.close();
	}
}
