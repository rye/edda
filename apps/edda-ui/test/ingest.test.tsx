import { environmentManager, notifyManager, QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createMemoryHistory, RouterProvider } from "@tanstack/react-router";
import { expect, test } from "bun:test";
import { Window } from "happy-dom";
import { act } from "react";
import { start } from "../src/server";
import { captureRetryDelay } from "../src/next/capture-status";
import { applyBatch, skippedCaption } from "../src/next/ingest-view";
import { emptyEventBuffer } from "../src/next/events";
import { dashboardRouter } from "../src/next/shell";

test("capture feed retry delays double up to a minute", () => {
	expect([0, 1, 2, 6, 10].map(captureRetryDelay)).toEqual([1000, 2000, 4000, 60_000, 60_000]);
});

test("skipped messages are described as a display limit with plain causes", () => {
	expect(skippedCaption(1, { not_retained: 1 })).toBe("Not shown here: 1 message this page could not list (1 no longer kept for viewing). "
		+ "The worker had already finished with them, so this does not mean data was lost.");
	expect(skippedCaption(1200, { missing: 1190, malformed: 8, future_cause: 2 }))
		.toContain("1,200 messages this page could not list (1,190 no longer in the spool, 8 not valid JSON, 2 future_cause)");
	expect(skippedCaption(3, {})).toContain("3 messages this page could not list. The worker");
});

test("a source change or reset restarts retained events instead of duplicating them", () => {
	const event = (sequence: number) => ({ source: "eddn", sequence: String(sequence), id: `eddn:${sequence}`, kind: "FSDJump" });
	const batch = (sequences: number[], extra: object = {}) => ({
		status: "available", source_id: "a", events: sequences.map(event), skipped: 1, skip_reasons: { missing: 1 }, ...extra,
	}) as unknown as Parameters<typeof applyBatch>[1];
	const empty = { buffer: emptyEventBuffer, outside: 0, unlocated: 0, gaps: 0, reasons: {}, sample: undefined };
	const first = applyBatch(empty, batch([1, 2]));
	const next = applyBatch(first, batch([3]));
	expect(next.buffer.rows.map(row => row.envelope.sequence)).toEqual(["3", "2", "1"]);
	const changed = applyBatch(next, batch([1, 2], { source_id: "b", source_changed: true }));
	expect(changed.buffer.rows.map(row => row.envelope.sequence)).toEqual(["2", "1"]);
	const reset = applyBatch(changed, batch([2], { reset: true }));
	expect(reset.buffer.rows.map(row => row.envelope.sequence)).toEqual(["2"]);
	expect(reset.gaps).toBe(4);
	expect(reset.reasons).toEqual({ missing: 4 });
});

test("EDDN ingest shows capture health and polls only while it is open", async () => {
	const oldPage = Promise.withResolvers<Response>();
	const seen: URLSearchParams[] = [];
	let captureRequests = 0;
	let captureUnavailable = false;
	const row = (kind: string) => ({ source: "eddn", kind, payload: { StarSystem: "Fixture system" } });
	const firstCursor = "9007199254740993";
	const secondCursor = "9007199254740994";
	const available = { status: "available", through: secondCursor, pending: "0",
		filter: { scope: "nearby", location: { system_name: "Fixture system" } }, events: [] };
	const upstream = Bun.serve({
		hostname: "127.0.0.1", port: 0,
		fetch(request) {
			const { pathname, searchParams } = new URL(request.url);
			if (pathname === "/v1/dashboard/eddn/capture") {
				captureRequests++;
				if (captureUnavailable) return new Response(null, { status: 404 });
				if (captureRequests === 1) return new Response(null, { status: 503 });
				return new Response(`{"running":false,"connected":false,"failed":true,
					"last_frame_at":null,"channel_depth_bytes":9007199254740993,
					"loss_events":2,"dropped_messages":1,"restarts":3,
					"next_retry_at":"2000-01-01T01:00:00Z","last_error":"queue quota reached"}`,
					{ headers: { "content-type": "application/json" } });
			}
			if (pathname !== "/v1/dashboard/eddn") return new Response(null, { status: 404 });
			seen.push(searchParams);
			if (seen.length === 1) return Response.json({ status: "center_unavailable", events: [] });
			if (seen.length === 2) return Response.json({ ...available, next_after: firstCursor, has_more: true });
			if (searchParams.get("radius_ly") === "50" && searchParams.has("after")) return oldPage.promise;
			if (searchParams.get("after") === firstCursor) return Response.json({
				...available, next_after: secondCursor, has_more: true, events: [row("CurrentRadiusEvent")],
			});
			return Response.json({ ...available, next_after: secondCursor });
		},
	});
	const ui = await start({
		hostname: "127.0.0.1", port: 0, dashboardDir: import.meta.dir, upstream: upstream.url, trustedDevices: true,
	});
	const window = new Window({ url: new URL("/backend/ingest", ui.server.url).href });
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
			const response = await httpFetch(url, stale ? { ...init, signal: undefined } : init);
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
	const router = dashboardRouter(createMemoryHistory({ initialEntries: ["/backend/ingest"] }));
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
		expect(mount.querySelector("h1")?.textContent).toBe("EDDN ingest");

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

		expect(mount.textContent).toContain("CurrentRadiusEvent");
		expect(seen.slice(4).every(request => request.get("after") === secondCursor)).toBe(true);
		const health = () => mount.querySelector('[aria-labelledby="eddn-health-heading"]');
		const capture = () => mount.querySelector(".hosted-capture");
		await until(() => capture()?.textContent?.includes("Capture failed") === true);
		expect(captureRequests).toBeGreaterThan(1);
		expect(capture()?.hasAttribute("open")).toBe(false);
		expect(capture()?.textContent).toContain(BigInt("9007199254740993").toLocaleString());
		expect(capture()?.textContent).toContain("Restarts3");
		expect(capture()?.textContent).toContain("Next retry2000-01-01 01:00:00 UTC");
		expect(capture()?.textContent).toContain("Last error: queue quota reached");
		// A failure on this server decides the verdict even without a dashboard database.
		expect(health()?.querySelector('[role="status"]')?.textContent).toBe("EDDN capture: Not capturing");
		expect(health()?.textContent).toContain("This dashboard has no database");
		expect(health()?.textContent).toContain("Capture on this server failed: queue quota reached.");
		expect(health()?.textContent).not.toContain("Event list");
		const outcomes = health()?.nextElementSibling;
		expect(outcomes?.getAttribute("aria-labelledby")).toBe("eddn-outcomes-heading");
		expect(outcomes?.textContent).toContain("There is no worker status to read. EDDN capture health, above, says why.");
		// The page after the last event may still be on its way.
		await until(() => mount.querySelector(".list-notes")?.textContent?.includes("Event list: Up to date with the worker · 1 listed") === true);
		expect(mount.querySelector(".ingest")?.textContent).not.toMatch(/stale|Inspection gaps|Retained events/);
		captureUnavailable = true;
		await act(async () => client.refetchQueries({ queryKey: ["eddn-capture"] }));
		await until(() => capture() === null);
		const afterNotFound = captureRequests;
		await act(async () => { await Bun.sleep(1200); });
		expect(captureRequests).toBe(afterNotFound);

		await act(async () => { await router.navigate({ to: "/galaxy" }); });
		const left = seen.length;
		await act(async () => { await Bun.sleep(1300); });
		expect(seen.length).toBe(left);
		await act(async () => { await router.navigate({ to: "/backend/ingest" }); });
		await until(() => seen.length > left);
		expect(seen[left].has("after")).toBe(false);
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
