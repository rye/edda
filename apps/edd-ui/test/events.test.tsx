import { environmentManager, notifyManager, QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createMemoryHistory, RouterProvider } from "@tanstack/react-router";
import { expect, test } from "bun:test";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Window } from "happy-dom";
import { act } from "react";
import { start } from "../src/server";
import { dashboardRouter } from "../src/next/shell";

for (const trusted of [true, false]) {
	test(`live events survive React navigation in ${trusted ? "trusted" : "token"} mode`, async () => {
		let connections = 0;
		let cancellations = 0;
		let copied = "";
		let interrupt: (() => void) | undefined;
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
							+ 'data: {"type":"event","event":{"kind":"FixtureJump","payload":{"StarSystem":"Fixture system","Count":3,"ID":9007199254740993}}}\r\n\r\n';
						controller.enqueue(new TextEncoder().encode(frame + (connections > 1 ? 'data: {"type":"lagged","dropped":2}\n\n' : "")));
						interrupt = () => controller.close();
					},
					cancel() { cancellations++; },
				}), { headers: { "content-type": "text/event-stream" } });
			},
		});
		const directory = await mkdtemp(join(tmpdir(), "edd-ui-events-"));
		const readerTokenFile = join(directory, "reader.token");
		await Bun.write(readerTokenFile, "synthetic-events-reader-token");
		const ui = await start({
			hostname: "127.0.0.1", port: 0, dashboardDir: import.meta.dir, upstream: upstream.url, trustedDevices: trusted, readerTokenFile,
		});
		const window = new Window({ url: new URL("/backend/events", ui.server.url).href });
		if (!trusted) window.localStorage.setItem("edda.readerToken", "synthetic-events-reader-token");
		const httpFetch = fetch;
		const globals = {
			window, document: window.document, localStorage: window.localStorage, IS_REACT_ACT_ENVIRONMENT: true,
			scrollTo: () => {},
			navigator: { userAgent: "headless fixture", clipboard: { async writeText(value: string) { copied = value; } } },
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
		const router = dashboardRouter(createMemoryHistory({ initialEntries: ["/backend/events"] }));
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
			expect(mount.textContent).toContain("Speech unavailable in this browser");
			expect([...mount.querySelectorAll("button")].find(button => button.textContent === "Test voice")?.disabled).toBe(true);
			await act(async () => mount.querySelector<HTMLButtonElement>('[aria-label="Event list"] button')!.click());
			expect(mount.querySelector("[data-event-detail]")?.textContent).toContain("9007199254740993");
			await act(async () => [...mount.querySelectorAll("button")].find(button => button.textContent === "Copy JSON")!.click());
			expect(JSON.parse(copied)).toMatchObject({ Count: 3, ID: "9007199254740993" });
			const header = mount.querySelector("header");
			expect(header?.querySelector('[aria-current="page"]')?.textContent).toBe("Maintenance");
			for (const to of ["/backend/backfill", "/galaxy", "/backend/events", "/commander", "/events"]) {
				await act(async () => {
					await router.navigate({ to });
					await Bun.sleep(100);
				});
				expect(mount.textContent?.includes("FixtureJump")).toBe(to.endsWith("/events"));
			}
			expect(mount.textContent).toContain("FixtureJump");
			expect(mount.querySelector("header")).toBe(header);
			expect(connections).toBe(1);
			expect(cancellations).toBe(0);
			// The browser holds no token in trusted mode, so the server sends its own.
			expect(authorizations).toEqual(["Bearer synthetic-events-reader-token"]);
			if (!trusted) {
				const input = mount.querySelector<HTMLInputElement>('form.auth input[type="password"]')!;
				await act(async () => {
					Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, "value")!.set!.call(input, "synthetic-rotated-reader-token");
					input.dispatchEvent(new window.Event("input", { bubbles: true }) as unknown as Event);
				});
				await act(async () => [...mount.querySelectorAll("button")].find(button => button.textContent === "Connect")!.click());
				for (let attempt = 0; attempt < 100 && (connections < 2 || cancellations < 1); attempt++) {
					await act(async () => { await Bun.sleep(10); });
				}
				expect(cancellations).toBe(1);
				expect(connections).toBe(2);
				expect(authorizations).toEqual(["Bearer synthetic-events-reader-token", "Bearer synthetic-rotated-reader-token"]);
				await act(async () => [...mount.querySelectorAll("button")].find(button => button.textContent === "Forget token")!.click());
				for (let attempt = 0; attempt < 100 && cancellations < 2; attempt++) await Bun.sleep(10);
				expect(cancellations).toBe(2);
				expect(connections).toBe(2);
			} else {
				await act(async () => {
					interrupt!();
					for (let attempt = 0; attempt < 50 && connections === 1; attempt++) {
						await Bun.sleep(10);
						if (connections > 1) throw new Error("Collector retried without backoff");
					}
				});
				expect(mount.textContent).toContain("Reconnecting in 1s. What happens until then is not shown here.");
				for (let attempt = 0; attempt < 200 && !mount.textContent?.includes("Events came faster than this browser could take them"); attempt++) {
					await act(async () => { await Bun.sleep(10); });
				}
				expect(connections).toBe(2);
				expect(mount.textContent).toContain("The connection was lost and is back. What happened in between is not shown here.");
				expect(mount.textContent).toContain("Events came faster than this browser could take them");
			}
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
			await rm(directory, { recursive: true, force: true });
		}
	}, 15000);
}
