import { environmentManager, focusManager, notifyManager, QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createMemoryHistory, RouterProvider } from "@tanstack/react-router";
import { expect, test } from "bun:test";
import { Window } from "happy-dom";
import { act } from "react";
import { forCommander } from "../src/next/feeds";
import { dashboardRouter } from "../src/next/shell";
import { start } from "../src/server";
import { emptyCommander } from "./commander-fixtures";
import { commanderReply } from "./commander-page";

const event = (commander: string) => `event: edda\ndata: ${JSON.stringify({ type: "ready", latest_sequence: 1 })}\n\n`
	+ `event: edda\ndata: ${JSON.stringify({ type: "event", event: { id: commander, sequence: 2, kind: "FSDJump", observed_at: null,
		received_at_unix: 1, replay: false, payload: { event: "FSDJump", StarSystem: `${commander} jump` } } })}\n\n`;

/** Serves `commanders`. Refuses a request for a commander's data that names none, as the API does. */
function api(commanders: object[] | undefined) {
	const seen: string[] = [];
	const state = { refuse: false, down: false };
	const server = Bun.serve({
		hostname: "127.0.0.1", port: 0,
		fetch(request) {
			const { pathname, searchParams } = new URL(request.url);
			if (state.down) return new Response(null, { status: 502 });
			if (state.refuse) return new Response(null, { status: 403 });
			if (pathname === "/v1/dashboard/commanders") {
				return commanders ? Response.json({ commanders }) : new Response(null, { status: 404 });
			}
			if (pathname === "/v1/dashboard/search/galaxy/systems") {
				return Response.json({ rows: [{ name: `${searchParams.get("commander")} find`, address: "1", distance_ly: 1 }] });
			}
			const own = pathname.startsWith("/v1/dashboard/commander/") || pathname.startsWith("/v1/dashboard/events")
				|| pathname === "/v1/dashboard/eddn";
			if (!own) return new Response(null, { status: 404 });
			const commander = searchParams.get("commander");
			seen.push(`${pathname} ${commander}`);
			if ((commanders?.length ?? 1) > 1 && !commander) return Response.json({ error: "commander_required" }, { status: 400 });
			if (pathname.endsWith("/context")) return Response.json({ ...emptyCommander.context, confirmed_location: { system_name: `${commander} home` } });
			if (pathname === "/v1/dashboard/events") {
				const body = new ReadableStream({ start(controller) { controller.enqueue(new TextEncoder().encode(event(commander!))); } });
				return new Response(body, { headers: { "content-type": "text/event-stream" } });
			}
			return Response.json(commanderReply(emptyCommander, request.url)?.body ?? {});
		},
	});
	return { server, seen, state };
}

async function open(upstream: ReturnType<typeof api>, { path = "/commander", token }: { path?: string; token?: string }, run: (page: {
	mount: HTMLElement; window: Window; pick: (id: string) => Promise<void>; go: (to: string) => Promise<void>; until: (check: () => boolean) => Promise<void>;
}) => Promise<void>) {
	const ui = await start({
		hostname: "127.0.0.1", port: 0, dashboardDir: import.meta.dir, upstream: upstream.server.url, trustedDevices: token === undefined,
	});
	const window = new Window({ url: new URL(path, ui.server.url).href });
	if (token) window.localStorage.setItem("edda.readerToken", token);
	const httpFetch = fetch;
	const globals = {
		window, document: window.document, localStorage: window.localStorage, location: window.location,
		IS_REACT_ACT_ENVIRONMENT: true, scrollTo: () => {},
		fetch: (path: string, init: RequestInit) => httpFetch(new URL(path, ui.server.url), init),
	};
	const previous = Object.fromEntries(Object.keys(globals).map(key => [key, Object.getOwnPropertyDescriptor(globalThis, key)]));
	for (const [key, value] of Object.entries(globals)) {
		Object.defineProperty(globalThis, key, { value, writable: true, configurable: true });
	}
	notifyManager.setScheduler(queueMicrotask);
	const wasServer = environmentManager.isServer();
	environmentManager.setIsServer(() => false);
	const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
	const router = dashboardRouter(createMemoryHistory({ initialEntries: [path] }));
	const { createRoot } = await import("react-dom/client");
	const mount = document.createElement("div");
	document.body.append(mount);
	const root = createRoot(mount);
	try {
		await act(async () => root.render(<QueryClientProvider client={client}><RouterProvider router={router} /></QueryClientProvider>));
		await run({
			mount, window,
			pick: id => act(async () => {
				const select = mount.querySelector<HTMLSelectElement>(".commander-select select")!;
				select.value = id;
				select.dispatchEvent(new window.Event("change", { bubbles: true }) as unknown as Event);
			}),
			go: to => act(async () => { await router.navigate({ to }); }),
			async until(check) {
				for (let attempt = 0; attempt < 1000 && !check(); attempt++) await act(async () => { await Bun.sleep(10); });
				expect(check()).toBe(true);
			},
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
		await ui.close();
		await upstream.server.stop(true);
	}
}

test("a path names a commander only if one is chosen", () => {
	expect(forCommander("/a")).toBe("/a");
	expect(forCommander("/a", "one")).toBe("/a?commander=one");
	expect(forCommander("/a?b=1", "x:y")).toBe("/a?b=1&commander=x%3Ay");
});

test("the chosen commander applies to every page, and nothing of the other one stays", async () => {
	const upstream = api([
		{ id: "broken", name: "Broken", is_available: false },
		{ id: "one", name: "First", is_available: true },
		{ id: "two", name: "Second", is_available: true },
	]);
	await open(upstream, {}, async ({ mount, window, pick, go, until }) => {
		const text = () => mount.textContent ?? "";
		const select = () => mount.querySelector<HTMLSelectElement>(".commander-select select")!;
		await until(() => text().includes("one home"));
		expect(select().value).toBe("one");
		expect([...select().options].map(option => option.textContent)).toEqual(["Broken (unavailable)", "First", "Second"]);
		await go("/backend/events");
		await until(() => text().includes("one jump"));
		await pick("two");
		await until(() => text().includes("two jump"));
		expect(text()).not.toContain("one jump");
		upstream.seen.length = 0;
		await go("/backend/ingest");
		await go("/commander");
		await until(() => text().includes("two home"));
		expect(text()).not.toContain("one home");
		expect(window.localStorage.getItem("eddington.commander")).toBe("two");
		// The page shows its first feed before it has asked for the others.
		await until(() => upstream.seen.length > 4);
		expect(upstream.seen.filter(line => !line.endsWith(" two"))).toEqual([]);
	});
}, 30000);

test.each([["one commander", [{ id: "one", name: "First", is_available: true }]], ["an API without the list", undefined]])(
	"%s needs no choice", async (_name, commanders) => {
		const upstream = api(commanders);
		await open(upstream, {}, async ({ mount, until }) => {
			await until(() => mount.textContent!.includes("null home"));
			expect(mount.querySelector(".commander-select")).toBeNull();
			expect(upstream.seen.every(line => line.endsWith(" null"))).toBe(true);
		});
	}, 30000);

const two = [{ id: "one", name: "First", is_available: true }, { id: "two", name: "Second", is_available: true }];

test("a search keeps its commander after a switch and a refusal", async () => {
	const upstream = api(two);
	const token = "synthetic-reader-token-for-tests";
	await open(upstream, { path: "/search?mode=systems&q=a", token }, async ({ mount, window, pick, go, until }) => {
		const text = () => mount.textContent ?? "";
		await until(() => text().includes("one find"));
		await pick("two");
		await until(() => text().includes("two find"));
		await pick("one");
		await until(() => text().includes("one find"));
		upstream.state.refuse = true;
		await go("/commander");
		await until(() => text().includes("authentication was refused"));
		upstream.state.refuse = false;
		await go("/search?mode=systems&q=a");
		await act(async () => {
			const input = mount.querySelector<HTMLInputElement>("form.auth input[type=password]")!;
			Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, "value")!.set!.call(input, token);
			input.dispatchEvent(new window.Event("input", { bubbles: true }) as unknown as Event);
		});
		await act(async () => {
			mount.querySelector("form.auth")!.dispatchEvent(new window.Event("submit", { bubbles: true, cancelable: true }) as unknown as Event);
		});
		await until(() => /(one|two|null) find/.test(text()));
		expect(mount.querySelector<HTMLSelectElement>(".commander-select select")!.value).toBe("one");
		expect(text()).toContain("one find");
		expect(text()).not.toContain("two find");
	});
}, 30000);

test("pages stay while the API is down, and follow a list that changes", async () => {
	const list = two.slice(0, 1);
	const upstream = api(list);
	upstream.state.down = true;
	await open(upstream, {}, async ({ mount, window, until }) => {
		await until(() => !!mount.querySelector("h1"));
		expect(mount.querySelector(".commander-select")).toBeNull();
		const look = () => act(async () => {
			window.document.dispatchEvent(new window.Event("visibilitychange"));
			focusManager.onFocus();
		});
		upstream.state.down = false;
		await look();
		await until(() => mount.textContent!.includes("null home"));
		list.push(two[1]);
		await look();
		await until(() => mount.textContent!.includes("one home"));
		expect(mount.querySelector<HTMLSelectElement>(".commander-select select")!.value).toBe("one");
	});
}, 30000);
