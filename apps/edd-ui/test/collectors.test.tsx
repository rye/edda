import { environmentManager, notifyManager, QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createMemoryHistory, RouterProvider } from "@tanstack/react-router";
import { expect, test } from "bun:test";
import { Window } from "happy-dom";
import { act } from "react";
import { dashboardRouter } from "../src/next/shell";

interface Call { path: string; method: string; body: Record<string, unknown> | undefined }

const waiting = { name: "game-pc", is_known: false };
const collector = {
	id: "c1", name: "game-pc", approved_by: "One", approved_at_unix: 1, last_used_at_unix: null, is_revoked: false,
	commanders: [
		{ frontier_id: "F1", name: "Jameson", commander: "local", is_accepted: null },
		{ frontier_id: "F2", name: "Second", commander: null, is_accepted: null },
	],
};

/** Opens a page of the dashboard for a signed-in user whose passkey was just checked. */
async function open(path: string, run: (page: {
	mount: HTMLElement; calls: Call[]; click: (label: string) => Promise<void>; type: (text: string) => Promise<void>;
}) => Promise<void>, answer: (call: Call) => Response | undefined = () => undefined, isRecent = () => true, isAdmin = false) {
	const window = new Window({ url: `https://app.example.com${path}` });
	const calls: Call[] = [];
	const globals = {
		window, document: window.document, localStorage: window.localStorage, location: window.location, history: window.history,
		addEventListener: window.addEventListener.bind(window), removeEventListener: window.removeEventListener.bind(window),
		IS_REACT_ACT_ENVIRONMENT: true, scrollTo: () => {}, confirm: () => true,
		fetch: async (path: string, init: RequestInit = {}) => {
			const call = { path: String(path), method: init.method ?? "GET", body: init.body ? JSON.parse(String(init.body)) : undefined };
			if (call.path === "/dashboard/session") return Response.json({ trusted_devices: false, accounts: true });
			if (call.path === "/v1/account") {
				return Response.json({ account: { id: "1", email: "one@example.com", name: "One", is_admin: isAdmin }, can: { manage_people: isAdmin, maintain: isAdmin },
					session: "1", recently_verified: isRecent(), sends_mail: false, passkeys: [], sessions: [] });
			}
			if (!call.path.startsWith("/v1/account/")) return new Response(null, { status: 404 });
			calls.push(call);
			const answered = answer(call);
			if (answered) return answered;
			if (call.path === "/v1/account/collectors") return Response.json({ collectors: [collector] });
			if (call.path === "/v1/account/pairing") {
				return call.body?.code === "BCDF-GHJK" ? Response.json(waiting) : Response.json({ error: "code_invalid" }, { status: 404 });
			}
			return new Response(null, { status: 204 });
		},
	};
	const previous = Object.fromEntries(Object.keys(globals).map(key => [key, Object.getOwnPropertyDescriptor(globalThis, key)]));
	for (const [key, value] of Object.entries(globals)) {
		Object.defineProperty(globalThis, key, { value, writable: true, configurable: true });
	}
	notifyManager.setScheduler(queueMicrotask);
	const wasServer = environmentManager.isServer();
	environmentManager.setIsServer(() => false);
	const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
	const { createRoot } = await import("react-dom/client");
	const mount = document.createElement("div");
	document.body.append(mount);
	const root = createRoot(mount);
	const settle = () => act(async () => { await Bun.sleep(30); });
	try {
		const router = dashboardRouter(createMemoryHistory({ initialEntries: [path.split("#")[0]] }));
		await act(async () => root.render(<QueryClientProvider client={client}><RouterProvider router={router} /></QueryClientProvider>));
		await settle();
		await run({
			mount, calls,
			async click(label) {
				const button = [...mount.querySelectorAll("button")].find(each => (each.getAttribute("aria-label") ?? each.textContent) === label);
				expect(button, label).toBeDefined();
				await act(async () => button!.click());
				await settle();
			},
			async type(text) {
				const input = mount.querySelector<HTMLInputElement>("form input[maxlength='16']")!;
				await act(async () => {
					Object.getOwnPropertyDescriptor(Object.getPrototypeOf(input), "value")!.set!.call(input, text);
					input.dispatchEvent(new window.Event("input", { bubbles: true }) as unknown as Event);
				});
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
	}
}

test("the code names the collector, and nothing is approved before the user does", async () => {
	// Whoever approves has to type the code, whatever the link says.
	await open("/pair#BCDF-GHJK", async ({ mount, calls, click, type }) => {
		expect(calls).toEqual([]);
		await type("BCDF-GHJK");
		await click("Find");
		expect(mount.textContent).toContain("Let game-pc upload game events?");
		expect(calls.map(call => call.path)).toEqual(["/v1/account/pairing"]);
		await click("Pair game-pc");
		expect(calls.find(call => call.path.endsWith("/answer"))?.body).toEqual({ code: "BCDF-GHJK", approve: true });
		expect(mount.querySelector('[role="status"]')?.textContent).toContain("game-pc is paired");
		expect(mount.querySelector("form")).toBeNull();
	});
});

test("a wrong code is explained, a typed one works, and the user can refuse", async () => {
	await open("/pair", async ({ mount, calls, click, type }) => {
		expect(calls).toEqual([]);
		await type("XXXX-XXXX");
		await click("Find");
		expect(mount.querySelector('[role="alert"]')?.textContent).toContain("No collector is waiting");
		await type("BCDF-GHJK");
		await click("Find");
		expect(mount.querySelector('[role="alert"]')).toBeNull();
		await click("Refuse");
		expect(calls.at(-1)?.body ?? calls.at(-2)?.body).toEqual({ code: "BCDF-GHJK", approve: false });
		expect(mount.querySelector('[role="status"]')?.textContent).toContain("was not paired");
	});
});

test("the same code can be looked up again after an error", async () => {
	let isDown = true;
	await open("/pair", async ({ mount, click, type }) => {
		await type("BCDF-GHJK");
		await click("Find");
		expect(mount.querySelector('[role="alert"]')).not.toBeNull();
		isDown = false;
		await click("Find");
		expect(mount.textContent).toContain("Let game-pc upload game events?");
	}, () => isDown ? Response.json({ error: "accounts_unavailable" }, { status: 503 }) : undefined);
});

test("a passkey check that is too old by now can be repeated", async () => {
	let isRecent = true;
	const refuse = (call: Call) => call.method !== "GET" && !isRecent ? Response.json({ error: "verify_again" }, { status: 403 }) : undefined;
	await open("/account", async ({ mount, click }) => {
		const locked = () => mount.querySelector<HTMLButtonElement>('button[aria-label="Revoke game-pc"]')!.disabled;
		expect(locked()).toBe(false);
		isRecent = false;
		await click("Add Second");
		expect(mount.textContent).toContain("Confirm it's you again, then repeat this.");
		expect(locked()).toBe(true);
	}, refuse, () => isRecent);
});

test("the account page adds new commanders and revokes a collector", async () => {
	await open("/account", async ({ mount, calls, click }) => {
		expect(mount.textContent).toContain("Second (F2) is new.");
		expect(mount.textContent).not.toContain("Jameson (F1) is new.");
		await click("Add Second");
		await click("Decline Second");
		await click("Revoke game-pc");
		const changes = calls.filter(call => call.method !== "GET");
		expect(changes).toEqual([
			{ path: "/v1/account/collectors/c1/commanders", method: "POST", body: { frontier_id: "F2", accept: true } },
			{ path: "/v1/account/collectors/c1/commanders", method: "POST", body: { frontier_id: "F2", accept: false } },
			{ path: "/v1/account/collectors/c1", method: "DELETE", body: undefined },
		]);
	});
});

const person = (id: string, name: string, change: object = {}) => ({
	id, name, email: `${name.toLowerCase()}@example.com`, is_admin: false, is_disabled: false, is_verified: false,
	passkeys: "1", is_ready: true, link_expires_at_unix: null, ...change,
});

test("administrators manage other people, and pass on links that the server can't send", async () => {
	const link = "https://app.example.com/enroll#secret";
	const people = [person("1", "One", { is_admin: true }), person("2", "Two"), person("3", "Three", { is_disabled: true })];
	await open("/account", async ({ mount, calls, click }) => {
		const rows = [...mount.querySelectorAll("tr")].filter(row => row.textContent?.includes("@example.com"));
		const buttons = rows.map(row => [...row.querySelectorAll("button")].filter(button => !button.disabled).map(button => button.textContent));
		expect(buttons).toEqual([
			["Create recovery link"],
			["Create recovery link", "Make administrator", "Sign out", "Disable"],
			["Make administrator", "Enable"],
		]);
		await click("Disable");
		await click("Enable");
		await click("Make administrator");
		expect(mount.innerHTML).not.toContain(link);
		await click("Create recovery link");
		expect(mount.querySelector<HTMLInputElement>("input[readonly]")?.value).toBe(link);
		expect(calls.filter(call => call.method === "POST")).toEqual([
			{ path: "/v1/account/people/2", method: "POST", body: { change: "disable" } },
			{ path: "/v1/account/people/3", method: "POST", body: { change: "enable" } },
			{ path: "/v1/account/people/2", method: "POST", body: { change: "make_admin" } },
			{ path: "/v1/account/people/1/link", method: "POST", body: undefined },
		]);
	}, call => call.path === "/v1/account/people" ? Response.json({ people, moving_to: null })
		: call.path.endsWith("/link") ? Response.json({ link }, { status: 201 }) : undefined, () => true, true);
});

test("ordinary users don't see other people", async () => {
	await open("/account", async ({ mount, calls }) => {
		expect(mount.textContent).toContain("Collectors");
		expect(mount.textContent).not.toContain("People");
		expect(calls.some(call => call.path.includes("people"))).toBe(false);
	});
});
