import { environmentManager, notifyManager, QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createMemoryHistory, RouterProvider } from "@tanstack/react-router";
import { expect, test } from "bun:test";
import { Window } from "happy-dom";
import { act } from "react";
import { dashboardRouter } from "../src/next/shell";
import { start } from "../src/server";
import { postOrigin } from "./next-fixtures";

test("storage refreshes and only applies the exact previewed settings in token mode", async () => {
	const token = "synthetic-storage-reader-token";
	const requests: unknown[] = [];
	let reads = 0;
	const upstream = Bun.serve({
		hostname: "127.0.0.1", port: 0,
		async fetch(request, server) {
			const path = new URL(request.url).pathname;
			if (!["/v1/dashboard/database", "/v1/dashboard/maintenance"].includes(path)) return new Response(null, { status: 404 });
			if (request.headers.get("authorization") !== `Bearer ${token}`) return new Response(null, { status: 401 });
			if (path.endsWith("/database")) return Response.json({
				status: "available",
				database: { name: `Fixture database ${++reads}`, size_bytes: 2048, maintenance_user: "fixture", connections: 1 },
				tables: [["galaxy", "system", 1024], ["galaxy", "body", 512], ["edda_galaxy", "body", 256]].map(([schema, name, size]) => ({
					schema, name, description: `What ${name} holds`, can_maintain: schema === "galaxy", table_bytes: size, index_bytes: 0, total_bytes: size,
					live_rows_estimate: 0, dead_rows_estimate: 0,
				})),
			});
			if (request.method !== "POST" || request.headers.get("origin") !== server.url.origin ||
				request.headers.get("content-type")?.split(";")[0] !== "application/json") return new Response(null, { status: 403 });
			const body = await request.json() as { action: string; apply: boolean };
			requests.push(body);
			if (body.action === "analyze") return Response.json({ error: "maintenance_busy" }, { status: 429 });
			return Response.json({ status: body.apply ? "completed" : "preview", effect: "Fixture effect" });
		},
	});
	const ui = await start({
		hostname: "127.0.0.1", port: 0, dashboardDir: import.meta.dir, upstream: upstream.url, trustedDevices: false,
	});
	const window = new Window({ url: new URL("/backend/storage", ui.server.url).href });
	window.localStorage.setItem("edda.readerToken", token);
	const httpFetch = fetch;
	const globals = {
		window, document: window.document, localStorage: window.localStorage,
		IS_REACT_ACT_ENVIRONMENT: true, scrollTo: () => {},
		fetch: (path: string | URL, init: RequestInit) => {
			if (typeof path !== "string" || !path.startsWith("/")) return httpFetch(path, init);
			const headers = new Headers(init.headers);
			if (init.method === "POST") headers.set("origin", postOrigin(init, ui.server.url.origin));
			return httpFetch(new URL(path, ui.server.url), { ...init, headers });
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
	const router = dashboardRouter(createMemoryHistory({ initialEntries: ["/backend/storage"] }));
	const { createRoot } = await import("react-dom/client");
	const mount = document.createElement("div");
	document.body.append(mount);
	const root = createRoot(mount);
	const button = (label: string) => [...mount.querySelectorAll("button")].find(item => item.textContent?.startsWith(label))!;
	const click = (label: string) => act(async () => button(label).click());
	async function see(value: string) {
		for (let attempt = 0; attempt < 100 && !mount.textContent?.includes(value); attempt++) {
			await act(async () => { await Bun.sleep(10); });
		}
		expect(mount.textContent).toContain(value);
	}
	async function select(index: number, value: string) {
		await act(async () => {
			const input = mount.querySelectorAll("select")[index];
			input.value = value;
			input.dispatchEvent(new window.Event("change", { bubbles: true }) as unknown as Event);
		});
	}
	try {
		const page = await httpFetch(new URL("/backend/storage", ui.server.url));
		expect(page.status).toBe(200);
		expect(await page.text()).toMatch(/\/next\/\w+\/app\.js/);
		await act(async () => root.render(<QueryClientProvider client={client}><RouterProvider router={router} /></QueryClientProvider>));
		await see("Fixture database 1");
		expect(mount.textContent).toContain("2 KiB");
		expect(mount.querySelector("tbody th")?.textContent).toBe("galaxy.systemWhat system holds");
		await click("Total size");
		expect(mount.querySelector("tbody th")?.textContent).toBe("edda_galaxy.bodyWhat body holds");
		await click("Refresh");
		await see("Fixture database 2");
		expect(button("Apply").disabled).toBe(true);
		await click("Preview");
		await see("Preview ready");
		expect([...mount.querySelectorAll("select")[1].options].map(option => option.value)).toEqual(["body", "system"]);
		await select(1, "body");
		expect(button("Apply").disabled).toBe(true);
		await click("Preview");
		await see("Preview ready");
		await click("Apply");
		await see("Operation completed");
		await see("Fixture database 3");
		expect(button("Apply").disabled).toBe(true);
		await select(0, "analyze");
		await click("Preview");
		await see("Another maintenance operation is running");
		expect(button("Apply").disabled).toBe(true);
		expect(requests).toEqual([
			{ action: "vacuum", table: "system", apply: false },
			{ action: "vacuum", table: "body", apply: false },
			{ action: "vacuum", table: "body", apply: true },
			{ action: "analyze", table: "body", apply: false },
		]);
		const crossOrigin = await httpFetch(new URL("/v1/dashboard/maintenance", ui.server.url), {
			method: "POST", headers: { authorization: `Bearer ${token}`, origin: "https://unrelated.example", "content-type": "application/json" },
			body: JSON.stringify({ action: "analyze", table: "system", apply: true }),
		});
		expect(crossOrigin.status).toBe(403);
		expect(requests).toHaveLength(4);
	} finally {
		await act(async () => root.unmount());
		client.clear();
		notifyManager.setScheduler(callback => setTimeout(callback, 0));
		environmentManager.setIsServer(() => wasServer);
		for (const [key, descriptor] of Object.entries(previous)) {
			if (descriptor) Object.defineProperty(globalThis, key, descriptor);
			else Reflect.deleteProperty(globalThis, key);
		}
		await window.happyDOM.close();
		await ui.close();
		upstream.stop(true);
	}
}, 30_000);
