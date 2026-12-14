import { notifyManager, QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { expect, test } from "bun:test";
import { Window } from "happy-dom";
import { act } from "react";
import { EddnHealth } from "../src/next/backend/eddn-health";
import type { EddnStatusFeed } from "../src/next/feeds";
import { statusFeed, worker } from "./eddn-fixtures";

test("the card ticks without requests, announces only a changed verdict and keeps its trend across sections", async () => {
	const window = new Window({ url: "http://fixture.test" });
	let feed: EddnStatusFeed = statusFeed([worker({ pending: 4000 })]);
	let reads = 0;
	let failing = false;
	let gate: Promise<void> | undefined;
	const globals = {
		window, document: window.document, IS_REACT_ACT_ENVIRONMENT: true,
		fetch: async (path: string) => {
			if (path !== "/v1/dashboard/galaxy/eddn-status") return new Response(null, { status: 404 });
			reads++;
			await gate;
			return failing ? Response.json({ status: "unavailable" }) : Response.json({ ...feed, received_at_ms: undefined });
		},
	};
	const previous = Object.fromEntries(Object.keys(globals).map(key => [key, Object.getOwnPropertyDescriptor(globalThis, key)]));
	for (const [key, value] of Object.entries(globals)) Object.defineProperty(globalThis, key, { value, writable: true, configurable: true });
	notifyManager.setScheduler(queueMicrotask);
	const client = new QueryClient({ defaultOptions: { queries: { retry: false, gcTime: 0 } } });
	const { createRoot } = await import("react-dom/client");
	const mount = document.createElement("div");
	document.body.append(mount);
	let root = createRoot(mount);
	const render = () => act(async () => {
		root.render(<QueryClientProvider client={client}><EddnHealth /></QueryClientProvider>);
		await Bun.sleep(20);
	});
	const poll = (next: EddnStatusFeed) => act(async () => {
		feed = next;
		await client.refetchQueries({ queryKey: ["eddn-status"] });
		await Bun.sleep(5);
	});
	const live = () => mount.querySelectorAll('[role="status"]');
	const figure = (label: string) => [...mount.querySelectorAll(".health-figures > div")]
		.find(row => row.querySelector("dt")?.textContent === label)?.querySelector(".figure-value")?.textContent;
	try {
		await render();
		expect(live()).toHaveLength(1);
		expect(live()[0].textContent).toBe("EDDN capture: Unknown");
		expect(mount.textContent).toContain("Measuring whether the backlog is draining");
		expect(figure("Worker reported")).toBe("5 seconds ago");
		const before = reads;
		await act(async () => { await Bun.sleep(1700); });
		expect(reads).toBe(before);
		expect(figure("Worker reported")).toMatch(/^[67] seconds ago$/);

		// Another section was open for a while; the earlier report still counts.
		await act(async () => root.unmount());
		client.clear();
		feed = statusFeed([worker({ at: 60, ack: 1_003_000, pending: 2500 })]);
		root = createRoot(mount);
		await render();
		expect(live()[0].textContent).toBe("EDDN capture: Healthy");
		expect(mount.textContent).toContain("Catching up: 2,500 messages");
		expect(mount.textContent).not.toMatch(/stale/i);

		const announced: string[] = [];
		const observer = new window.MutationObserver(() => { announced.push(live()[0].textContent!); });
		observer.observe(live()[0] as never, { childList: true, characterData: true, subtree: true });
		await poll(statusFeed([worker({ at: 75, ack: 1_004_500, pending: 1375 })]));
		expect(figure("Waiting to be processed")).toBe("1,375");
		expect(announced).toEqual([]);
		// One failed poll keeps the last report.
		failing = true;
		await poll(feed);
		expect(live()[0].textContent).toBe("EDDN capture: Healthy");
		failing = false;
		await poll(statusFeed([worker({ at: 180, ack: 1_004_500, pending: 1375, savedAge: 121 })]));
		expect(announced).toEqual(["EDDN capture: Not capturing"]);
		observer.disconnect();

		// The page was hidden for ten minutes, and the first response is slow.
		await poll(statusFeed([worker({ at: 195, ack: 1_005_000, pending: 1000 })]));
		expect(live()[0].textContent).toBe("EDDN capture: Healthy");
		const clock = Date.now;
		const jump = async (ms: number) => {
			const from = Date.now();
			Date.now = () => from + ms;
			await act(async () => { document.dispatchEvent(new window.Event("visibilitychange") as never); });
		};
		try {
			Object.defineProperty(document, "hidden", { value: true, configurable: true });
			await jump(60_000);
			expect(live()[0].textContent).toBe("EDDN capture: Healthy");
			Object.defineProperty(document, "hidden", { value: false, configurable: true });
			failing = true;
			const slow = Promise.withResolvers<void>();
			gate = slow.promise;
			await jump(540_000);
			expect(live()[0].textContent).toBe("EDDN capture: Checking…");
			expect(live()[0].getAttribute("aria-busy")).toBe("true");
			expect(mount.textContent).toContain("As of the last report, 10 minutes ago");
			gate = undefined;
			slow.resolve();
			failing = false;
			await poll(statusFeed([worker({ at: 705, ack: 1_020_000, pending: 10 })]));
			expect(live()[0].textContent).toBe("EDDN capture: Healthy");
			// A response that never comes ends in Unknown.
			await jump(600_000);
			expect(live()[0].textContent).toBe("EDDN capture: Checking…");
			await jump(4000);
			await jump(4000);
			await jump(4000);
			expect(live()[0].textContent).toBe("EDDN capture: Unknown");
		} finally {
			Date.now = clock;
		}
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
}, 15_000);
