import { environmentManager, notifyManager, QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createMemoryHistory, RouterProvider } from "@tanstack/react-router";
import { expect, test } from "bun:test";
import { Window } from "happy-dom";
import { act } from "react";
import { start } from "../src/server";
import { dashboardRouter } from "../src/next/shell";

for (const trusted of [true, false]) {
	test(`live events survive React navigation in ${trusted ? "trusted" : "token"} mode`, async () => {
		let connections = 0;
		const authorizations: (string | null)[] = [];
		const upstream = Bun.serve({
			hostname: "127.0.0.1", port: 0,
			fetch(request, server) {
				server.timeout(request, 0);
				if (new URL(request.url).pathname !== "/v1/dashboard/events") return new Response(null, { status: 404 });
				connections++;
				authorizations.push(request.headers.get("authorization"));
				return new Response(new ReadableStream({
					start(controller) {
						const frame = 'data: {"type":"ready","latest_sequence":9007199254740993}\r\n\r\n'
							+ 'data: {"type":"event","event":{"kind":"FixtureJump","payload":{"StarSystem":"Fixture system"}}}\r\n\r\n';
						controller.enqueue(new TextEncoder().encode(frame));
					},
				}), { headers: { "content-type": "text/event-stream" } });
			},
		});
		const ui = await start({
			hostname: "127.0.0.1", port: 0, dashboardDir: import.meta.dir, upstream: upstream.url, trustedDevices: trusted,
		});
		const window = new Window({ url: new URL("/events", ui.server.url).href });
		if (!trusted) window.localStorage.setItem("edda.readerToken", "fixture");
		const httpFetch = fetch;
		const globals = {
			window, document: window.document, localStorage: window.localStorage, IS_REACT_ACT_ENVIRONMENT: true,
			scrollTo: () => {},
			fetch: (path: string, init: RequestInit) => httpFetch(new URL(path, ui.server.url), init),
		};
		const previous = Object.fromEntries(Object.keys(globals).map(key =>
			[key, Object.getOwnPropertyDescriptor(globalThis, key)]));
		const wasServer = environmentManager.isServer();
		for (const [key, value] of Object.entries(globals)) {
			Object.defineProperty(globalThis, key, { value, writable: true, configurable: true });
		}
		environmentManager.setIsServer(() => false);
		notifyManager.setScheduler(queueMicrotask);
		const client = new QueryClient({ defaultOptions: { queries: { retry: false, gcTime: 0 } } });
		const router = dashboardRouter(createMemoryHistory({ initialEntries: ["/events"] }));
		const { createRoot } = await import("react-dom/client");
		const mount = document.createElement("div");
		document.body.append(mount);
		const root = createRoot(mount);
		try {
			await act(async () => root.render(<QueryClientProvider client={client}><RouterProvider router={router} /></QueryClientProvider>));
			for (let attempt = 0; attempt < 100 && !mount.textContent?.includes("FixtureJump"); attempt++) {
				await act(async () => { await Bun.sleep(10); });
			}
			expect(mount.textContent).toContain("FixtureJump");
			expect(mount.textContent).toContain("9007199254740993");
			const header = mount.querySelector("header");
			expect(header?.querySelector('[aria-current="page"]')?.textContent).toBe("Live events");
			await act(async () => { await router.navigate({ to: "/backfill" }); });
			expect(mount.textContent).not.toContain("FixtureJump");
			await act(async () => { await router.navigate({ to: "/galaxy" }); });
			await act(async () => { await router.navigate({ to: "/events" }); });
			expect(mount.textContent).toContain("FixtureJump");
			expect(mount.querySelector("header")).toBe(header);
			expect(connections).toBe(1);
			expect(authorizations).toEqual([trusted ? null : "Bearer fixture"]);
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
			await ui.close();
			await upstream.stop(true);
		}
	}, 15000);
}
