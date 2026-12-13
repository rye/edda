import { environmentManager, notifyManager, QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createMemoryHistory, RouterProvider } from "@tanstack/react-router";
import { expect, test } from "bun:test";
import { Window } from "happy-dom";
import { act } from "react";
import { start } from "../src/server";
import { dashboardRouter } from "../src/next/shell";

test("Ingest advances its cursor, rejects superseded pages, and retains events across routes", async () => {
	const oldPage = Promise.withResolvers<Response>();
	const seen: URLSearchParams[] = [];
	const row = (kind: string) => ({ source: "eddn", kind, payload: { StarSystem: "Fixture system" } });
	const firstCursor = "9007199254740993";
	const secondCursor = "9007199254740994";
	const available = { status: "available", through: secondCursor, pending: "0",
		filter: { scope: "nearby", location: { system_name: "Fixture system" } }, events: [] };
	const point = { window_end: 100, p99_micros: 50, max_micros: 60 };
	const upstream = Bun.serve({
		hostname: "127.0.0.1", port: 0,
		fetch(request) {
			const { pathname, searchParams } = new URL(request.url);
			if (pathname === "/v1/dashboard/galaxy/write-timing") return Response.json({
				status: "available", phases: [
					{ source_kind: "import", phase: "commit", trend: [point], latest: point },
					{ source_kind: "eddn", phase: "entity_upsert", trend: [point], latest: point },
				],
			});
			if (pathname !== "/v1/dashboard/eddn") return new Response(null, { status: 404 });
			seen.push(searchParams);
			if (seen.length === 1) return Response.json({ status: "center_unavailable", events: [] });
			if (seen.length === 2) return Response.json({ ...available, next_after: firstCursor, has_more: true });
			if (searchParams.get("radius_ly") === "50") return oldPage.promise;
			if (searchParams.get("after") === firstCursor) return Response.json({
				...available, next_after: secondCursor, has_more: true, events: [row("CurrentRadiusEvent")],
			});
			return Response.json({ ...available, next_after: secondCursor });
		},
	});
	const ui = await start({
		hostname: "127.0.0.1", port: 0, dashboardDir: import.meta.dir, upstream: upstream.url, trustedDevices: true,
	});
	const window = new Window({ url: new URL("/ingest", ui.server.url).href });
	// A saved Backfill selection should leave the Ingest defaults available.
	window.localStorage.setItem("edda-backfill-latency-series", "[]");
	const httpFetch = fetch;
	let staleDelivered = false;
	const globals = {
		window, document: window.document, localStorage: window.localStorage, IS_REACT_ACT_ENVIRONMENT: true,
		scrollTo: () => {},
		fetch: async (path: string, init: RequestInit) => {
			const url = new URL(path, ui.server.url);
			// Simulate a response that completes despite cancellation.
			const stale = url.pathname === "/v1/dashboard/eddn" && url.searchParams.get("radius_ly") === "50"
				&& url.searchParams.has("after");
			// Bun owns timing reads. Supply chart data independently of the proxied EDDN feed.
			const target = url.pathname === "/v1/dashboard/galaxy/write-timing" ? new URL(url.pathname, upstream.url) : url;
			const response = await httpFetch(target, stale ? { ...init, signal: undefined } : init);
			if (stale) staleDelivered = true;
			return response;
		},
	};
	const previous = Object.fromEntries(Object.keys(globals).map(key => [key, Object.getOwnPropertyDescriptor(globalThis, key)]));
	const wasServer = environmentManager.isServer();
	for (const [key, value] of Object.entries(globals)) {
		Object.defineProperty(globalThis, key, { value, writable: true, configurable: true });
	}
	environmentManager.setIsServer(() => false);
	notifyManager.setScheduler(queueMicrotask);
	const client = new QueryClient({ defaultOptions: { queries: { retry: false, gcTime: 0 } } });
	const router = dashboardRouter(createMemoryHistory({ initialEntries: ["/ingest"] }));
	const { createRoot } = await import("react-dom/client");
	const mount = document.createElement("div");
	document.body.append(mount);
	const root = createRoot(mount);
	async function until(condition: () => boolean) {
		for (let attempt = 0; attempt < 250 && !condition(); attempt++) {
			await act(async () => { await Bun.sleep(10); });
		}
		expect(condition()).toBe(true);
	}
	try {
		await act(async () => root.render(<QueryClientProvider client={client}><RouterProvider router={router} /></QueryClientProvider>));
		await until(() => mount.textContent!.includes("Waiting for location"));
		expect(mount.textContent).toContain("Nearby EDDN waits for a confirmed commander location.");
		expect(mount.querySelector('nav [aria-current="page"]')?.textContent).toBe("Ingest");

		await until(() => seen.length >= 3);
		expect(seen[2]?.get("after")).toBe(firstCursor);
		async function submitRadius(value: string) {
			await act(async () => {
				mount.querySelector<HTMLInputElement>('input[name="radius"]')!.value = value;
				mount.querySelector("form")!.dispatchEvent(new window.Event("submit", { bubbles: true, cancelable: true }) as unknown as Event);
			});
		}
		for (const invalid of ["0", "501", "2.5"]) await submitRadius(invalid);
		await submitRadius("100");
		await until(() => mount.textContent!.includes("CurrentRadiusEvent"));
		expect(seen[3]?.get("radius_ly")).toBe("100");
		expect(seen.map(request => request.get("radius_ly")).every(radius => radius === "50" || radius === "100")).toBe(true);
		expect(seen[3]?.get("after")).toBe(firstCursor);
		oldPage.resolve(Response.json({ ...available, next_after: "999", events: [row("SupersededEvent")] }));
		await until(() => staleDelivered && seen.length >= 5);
		expect(seen[4]?.get("after")).toBe(secondCursor);
		expect(mount.textContent).not.toContain("SupersededEvent");

		const before = seen.length;
		await act(async () => { await router.navigate({ to: "/galaxy" }); });
		await until(() => seen.length > before);
		await act(async () => { await router.navigate({ to: "/ingest" }); });
		expect(mount.textContent).toContain("CurrentRadiusEvent");
		expect(seen.slice(4).every(request => request.get("after") === secondCursor)).toBe(true);
		await until(() => mount.querySelector('[aria-label="eddn · entity_upsert p99"]') !== null);
		for (const name of ["commit p99", "eddn · entity_upsert p99"]) {
			expect(mount.querySelector(`[aria-label="${name}"]`)?.getAttribute("aria-pressed")).toBe("true");
		}
		expect(mount.querySelectorAll("svg g.source-eddn").length).toBeGreaterThan(0);
	} finally {
		oldPage.resolve(new Response());
		await act(async () => root.unmount());
		client.clear();
		environmentManager.setIsServer(() => wasServer);
		notifyManager.setScheduler(callback => setTimeout(callback, 0));
		for (const [key, descriptor] of Object.entries(previous)) {
			if (descriptor) Object.defineProperty(globalThis, key, descriptor);
			else Reflect.deleteProperty(globalThis, key);
		}
		await window.happyDOM.close();
		await ui.close();
		await upstream.stop(true);
	}
}, 45000);
