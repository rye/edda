import { environmentManager, notifyManager, QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { expect, test } from "bun:test";
import { Window } from "happy-dom";
import { act, useContext } from "react";
import { DashboardAccess, sessionContext } from "../src/next/access";
import { useFeed } from "../src/next/feeds";

const saved = "edda.readerToken";

async function fixture(
	fetch: (path: string, init: RequestInit) => Promise<Response>,
	run: (mount: HTMLElement, poll: () => Promise<void>, activePolls: () => number) => Promise<void>,
) {
	const window = new Window();
	window.localStorage.setItem(saved, "synthetic-reader");
	const intervals = new Map<number, () => void>();
	let interval = 0;
	const globals = {
		window, document: window.document, localStorage: window.localStorage, IS_REACT_ACT_ENVIRONMENT: true, fetch,
		setInterval(callback: () => void, delay: number) {
			expect(delay).toBe(5000);
			intervals.set(++interval, callback);
			return interval;
		},
		clearInterval(id: number) { intervals.delete(id); },
	};
	const previous = Object.fromEntries(Object.keys(globals).map(key => [key, Object.getOwnPropertyDescriptor(globalThis, key)]));
	const wasServer = environmentManager.isServer();
	for (const [key, value] of Object.entries(globals)) {
		Object.defineProperty(globalThis, key, { value, writable: true, configurable: true });
	}
	environmentManager.setIsServer(() => false);
	notifyManager.setScheduler(queueMicrotask);
	try {
		const { createRoot } = await import("react-dom/client");
		const mount = document.createElement("div");
		document.body.append(mount);
		const root = createRoot(mount);
		const client = new QueryClient({ defaultOptions: { queries: { retry: false, gcTime: 0 } } });
		function Feeds() {
			const credentials = useContext(sessionContext);
			const coverage = useFeed("coverage", credentials);
			useFeed("write-timing", credentials);
			return <p data-feed data-maintain={String(credentials.canMaintain)}>{coverage.data?.status}</p>;
		}
		try {
			await act(async () => root.render(<QueryClientProvider client={client}>
				<DashboardAccess><Feeds /></DashboardAccess>
			</QueryClientProvider>));
			await run(mount, async () => act(async () => {
				for (const callback of [...intervals.values()]) callback();
			}), () => intervals.size);
		} finally {
			await act(async () => root.unmount());
			client.clear();
		}
	} finally {
		environmentManager.setIsServer(() => wasServer);
		notifyManager.setScheduler(callback => setTimeout(callback, 0));
		for (const [key, descriptor] of Object.entries(previous)) {
			if (descriptor) Object.defineProperty(globalThis, key, descriptor);
			else Reflect.deleteProperty(globalThis, key);
		}
		await window.happyDOM.close();
	}
}

for (const refusal of [401, 403]) {
	test(`session retries bootstrap and stops every feed after a ${refusal} refusal`, async () => {
		let bootstrap = 0;
		let reads = 0;
		let denied = false;
		await fixture(async (path, init) => {
			if (path === "/dashboard/session") {
				if (++bootstrap === 1) return new Response(null, { status: 403 });
				return Response.json({ trusted_devices: false });
			}
			reads++;
			expect(new Headers(init.headers).get("authorization")).toBe("Bearer synthetic-reader");
			return denied && path.endsWith("/coverage")
				? new Response(null, { status: refusal }) : Response.json({ status: "available" });
		}, async (mount, poll, activePolls) => {
			expect(mount.querySelector('[role="alert"]')?.textContent).toContain("refused");
			expect(reads).toBe(0);
			expect(activePolls()).toBe(1);
			await poll();
			expect(bootstrap).toBe(2);
			expect(reads).toBe(2);
			expect(mount.querySelector("[data-feed]")?.textContent).toBe("available");
			expect(activePolls()).toBe(2);
			denied = true;
			await poll();
			expect(reads).toBe(4);
			expect(mount.querySelector("[data-feed]")).toBeNull();
			expect(mount.querySelector("input")?.value).toBe("");
			expect(localStorage.getItem(saved)).toBeNull();
			expect(mount.querySelector('[role="alert"]')?.textContent).toContain("Enter a valid reader token");
			expect(activePolls()).toBe(0);
			await poll();
			expect(reads).toBe(4);
		});
	});
}

test("trusted access clears the saved token and omits Authorization", async () => {
	await fixture(async (path, init) => {
		if (path === "/dashboard/session") return Response.json({ trusted_devices: true });
		expect(new Headers(init.headers).has("authorization")).toBe(false);
		return Response.json({ status: "available" });
	}, async mount => {
		expect(mount.querySelector("[data-feed]")?.textContent).toBe("available");
		expect(mount.querySelector("form")).toBeNull();
		expect(localStorage.getItem(saved)).toBeNull();
	});
});

for (const refusal of [401, 403]) {
	test(`trusted access stays open after a ${refusal} refusal and retries`, async () => {
		let denied = true;
		let sessions = 0;
		await fixture(async (path, init) => {
			if (path === "/dashboard/session") {
				sessions++;
				return Response.json({ trusted_devices: true });
			}
			expect(new Headers(init.headers).has("authorization")).toBe(false);
			return denied && path.endsWith("/write-timing") ? new Response(null, { status: refusal }) : Response.json({ status: "available" });
		}, async mount => {
			expect(mount.querySelector("[data-feed]")?.textContent).toBe("available");
			expect(mount.querySelector('[role="alert"]')?.textContent).toContain("refused a request");
			expect(mount.querySelector("form")).toBeNull();
			expect(sessions).toBe(2);
			denied = false;
			await act(async () => mount.querySelector("button")!.click());
			expect(mount.querySelector('[role="alert"]')).toBeNull();
			expect(mount.querySelector("[data-feed]")?.textContent).toBe("available");
		});
	});
}

test("a feed for administrators neither ends the session nor hides the other feeds", async () => {
	await fixture(async path => {
		if (path === "/dashboard/session") return Response.json({ trusted_devices: true });
		return path.endsWith("/write-timing") ? Response.json({ error: "admin_required" }, { status: 403 })
			: Response.json({ status: "available" });
	}, async (mount, poll) => {
		await poll();
		expect(mount.querySelector("[data-feed]")?.textContent).toBe("available");
		expect(mount.querySelector('[role="alert"]')).toBeNull();
	});
});

for (const admin of [true, false]) {
	test(`accounts open the dashboard for a session, ${admin ? "with" : "without"} maintenance`, async () => {
		let signedIn = false;
		let feeds = 0;
		await fixture(async (path, init) => {
			if (path === "/dashboard/session") return Response.json({ trusted_devices: false, accounts: true });
			expect(new Headers(init.headers).has("authorization")).toBe(false);
			expect(init.credentials).toBe("same-origin");
			if (path === "/v1/account") {
				return signedIn ? Response.json({ account: { id: "1", email: "one@example.com", name: "One", is_admin: admin }, can: { manage_people: admin, maintain: admin },
					session: "1", recently_verified: true, passkeys: [], sessions: [] })
					: Response.json({ error: "signed_out" }, { status: 401 });
			}
			feeds++;
			return Response.json({ status: "available" }, { status: signedIn ? 200 : 401 });
		}, async (mount, _poll, activePolls) => {
			expect(mount.querySelector("h1")?.textContent).toBe("Sign in");
			expect(mount.querySelector("[data-feed]")).toBeNull();
			expect(feeds).toBe(0);
			expect(activePolls()).toBe(0);
			signedIn = true;
		});
		await fixture(async path => {
			if (path === "/dashboard/session") return Response.json({ trusted_devices: false, accounts: true });
			if (path === "/v1/account") {
				return signedIn ? Response.json({ account: { id: "1", email: "one@example.com", name: "One", is_admin: admin }, can: { manage_people: admin, maintain: admin },
					session: "1", recently_verified: true, passkeys: [], sessions: [] })
					: Response.json({ error: "signed_out" }, { status: 401 });
			}
			return Response.json({ status: "available" }, { status: signedIn ? 200 : 401 });
		}, async (mount, poll) => {
			expect(mount.querySelector("[data-feed]")?.textContent).toBe("available");
			expect(mount.querySelector("[data-feed]")?.getAttribute("data-maintain")).toBe(String(admin));
			signedIn = false;
			await poll();
			expect(mount.querySelector("h1")?.textContent).toBe("Sign in");
			expect(mount.querySelector("[data-feed]")).toBeNull();
		});
	});
}
