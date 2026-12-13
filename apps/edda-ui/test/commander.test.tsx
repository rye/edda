import { notifyManager, QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createMemoryHistory, RouterProvider } from "@tanstack/react-router";
import { expect, test } from "bun:test";
import { Window } from "happy-dom";
import { act } from "react";
import { parseExact } from "../src/next/feeds";
import { dashboardRouter } from "../src/next/shell";
import { start } from "../src/server";

test("Commander keeps numeric identifiers as strings", () => {
	expect(parseExact('{"body_id":5,"system_address":9007199254740993,"count":0,"distance":12.25}', new Set(["body_id", "system_address"])))
		.toEqual({ body_id: "5", system_address: "9007199254740993", count: 0, distance: 12.25 });
});

test("Commander renders proxied sections, isolates failures, and navigates in the shared shell", async () => {
	let inventoryUnavailable = false;
	const replies = new Map([
		["context", '{"confirmed_location":{"system_name":"Fixture system","system_address":9007199254740993}}'],
		["inventory", '{"materials":{"Raw":{"Carbon":0},"Encoded":{}}}'],
		["opportunities", '{"system_address":9007199254740993,"opportunities":[{"body_id":5,"body_name":"Fixture opportunity","biological_signals":3}]}'],
		["body-context", '{"current_body":{"identity":{"body_id":9007199254740995},"body_name":"Fixture body"}}'],
	]);
	const upstream = Bun.serve({
		hostname: "127.0.0.1", port: 0,
		fetch(request) {
			const prefix = "/v1/dashboard/commander/";
			const path = new URL(request.url).pathname;
			const name = path.slice(prefix.length);
			const response = path.startsWith(prefix) && replies.get(name);
			if (name === "inventory" && inventoryUnavailable) return new Response(null, { status: 503 });
			return response ? new Response(response) : new Response(null, { status: 404 });
		},
	});
	const ui = await start({
		hostname: "127.0.0.1", port: 0, dashboardDir: import.meta.dir, upstream: upstream.url, trustedDevices: true,
	});
	const window = new Window({ url: new URL("/commander", ui.server.url).href });
	const httpFetch = fetch;
	const globals = {
		window, document: window.document, localStorage: window.localStorage,
		IS_REACT_ACT_ENVIRONMENT: true, scrollTo: () => {},
		fetch: (path: string, init: RequestInit) => httpFetch(new URL(path, ui.server.url), init),
	};
	const previous = Object.fromEntries(Object.keys(globals).map(key =>
		[key, Object.getOwnPropertyDescriptor(globalThis, key)]));
	for (const [key, value] of Object.entries(globals)) {
		Object.defineProperty(globalThis, key, { value, writable: true, configurable: true });
	}
	notifyManager.setScheduler(queueMicrotask);
	const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
	const router = dashboardRouter(createMemoryHistory({ initialEntries: ["/commander"] }));
	const { createRoot } = await import("react-dom/client");
	const mount = document.createElement("div");
	document.body.append(mount);
	const root = createRoot(mount);
	const section = (name: string) => mount.querySelector(`section[aria-labelledby="commander-${name}"]`)?.textContent;
	async function waitForSections(inventory: string) {
		for (let attempt = 0; attempt < 100; attempt++) {
			if (section("inventory")?.includes(inventory) && section("body-context")?.includes("Fixture body")
				&& section("context")?.includes("Fixture system") && section("opportunities")?.includes("Fixture opportunity")) break;
			await act(async () => { await Bun.sleep(10); });
		}
		expect(section("inventory")).toContain(inventory);
		expect(section("context")).toContain("Fixture system");
		expect(section("context")).toContain("9007199254740993");
		expect(section("opportunities")).toContain("Fixture opportunity");
		expect(section("body-context")).toContain("Fixture body");
		expect(section("body-context")).toContain("9007199254740995");
	}
	try {
		await act(async () => root.render(<QueryClientProvider client={client}><RouterProvider router={router} /></QueryClientProvider>));
		await waitForSections("Carbon0");
		expect(section("inventory")).toContain("Observed empty");
		expect(section("inventory")).toContain("Not observed");
		const header = mount.querySelector("header");
		expect(header?.querySelector('[aria-current="page"]')?.textContent).toBe("Commander");
		for (const to of ["/events", "/backfill", "/galaxy", "/commander"]) {
			const link = header?.querySelector<HTMLAnchorElement>(`a[href="${to}"]`);
			await act(async () => {
				link!.dispatchEvent(new window.MouseEvent("click", { bubbles: true, cancelable: true }) as unknown as Event);
			});
			expect(router.state.location.pathname).toBe(to);
			expect(mount.querySelector("header")).toBe(header);
		}
		await waitForSections("Carbon0");
		await act(async () => { await router.navigate({ to: "/events" }); });
		inventoryUnavailable = true;
		await act(async () => { await router.navigate({ to: "/commander" }); });
		await waitForSections("Unavailable. Retrying automatically.");
	} finally {
		await act(async () => root.unmount());
		client.clear();
		notifyManager.setScheduler(callback => setTimeout(callback, 0));
		for (const [key, descriptor] of Object.entries(previous)) {
			if (descriptor) Object.defineProperty(globalThis, key, descriptor);
			else Reflect.deleteProperty(globalThis, key);
		}
		await window.happyDOM.close();
		await ui.close();
		await upstream.stop(true);
	}
}, 30000);
