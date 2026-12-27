/** The whole dashboard on the Commander page, with reads that a test can change while it is open. */
import { setSystemTime } from "bun:test";
import { notifyManager, QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createMemoryHistory, RouterProvider } from "@tanstack/react-router";
import { Window } from "happy-dom";
import { act } from "react";
import { commanderPaths, type CommanderReads } from "../src/next/commander-api";
import { patience } from "../src/next/private-reads";
import { dashboardRouter } from "../src/next/shell";
import { richCommander } from "./commander-fixtures";

type Name = keyof CommanderReads;
type Rows = { page?: { rows: unknown[]; next_offset: number | string | null } };
/** `ships?view=modules` is the read `fittedModules`. The other parameters only page or name a ship. */
const key = (url: URL) => `${url.pathname}?${url.searchParams.get("view") ?? ""}`;
const names = new Map(Object.entries(commanderPaths).map(([name, path]) => [key(new URL(path, "http://fixture.test")), name as Name]));

/** The answer to a private read, one page of it if it is a list. Undefined for another path. */
export function commanderReply(reads: CommanderReads, path: string) {
	const url = new URL(path, "http://fixture.test"), name = names.get(key(url));
	if (!name) return undefined;
	const read = reads[name] as Rows, offset = Number(url.searchParams.get("offset") ?? 0), end = offset + Number(url.searchParams.get("limit") ?? 100);
	return { name, body: read.page ? { ...read, page: { ...read.page, offset, rows: read.page.rows.slice(offset, end), next_offset: end < read.page.rows.length ? end : null } } : read };
}

interface Extras {
	/** Runs before the page opens. */
	before?: (window: Window) => void;
	/** Who is signed in. The server has no accounts without it. */
	account?: () => string;
	/** Answers with a status. */
	server?: (path: string, method: string, body: Record<string, any>) => { status: number; body: unknown } | undefined | Promise<{ status: number; body: unknown } | undefined>;
}
export async function openCommander(address = "/commander", change: (reads: CommanderReads) => void = () => {}, broken = new Map<Name | "all", number | [number, string]>(), /** What another path answers. */ others: (path: string, init?: RequestInit) => object | undefined = () => undefined, { before, account, server: serverAnswer }: Extras = {}) {
	const window = new Window({ url: `http://fixture.test${address}` });
	before?.(window);
	const page = {
		window, reads: structuredClone(richCommander), requests: [] as string[], /** The bodies of requests that had one. */ sent: [] as string[], spoken: [] as string[], copied: [] as string[],
		/** What a read answers instead: a status, or a status with an error code. */
		broken,
	};
	/** The server answers this many private reads at once, for as long as `delay`, and refuses the others, as the real one. */
	const server = { places: 2, delay: 0, busy: 0, most: 0, refused: 0 };
	change(page.reads);
	// A refused read is tried again at once, so that no test waits for it.
	patience.wait = 1;
	const streams = new Set<ReadableStreamDefaultController<Uint8Array>>();
	const line = (message: object) => new TextEncoder().encode(`data: ${JSON.stringify(message)}\n\n`);
	const answer = (path: string, init?: RequestInit) => {
		const url = new URL(path, "http://fixture.test"), reply = commanderReply(page.reads, path);
		if (url.pathname === "/dashboard/session") return Response.json({ trusted_devices: !account, accounts: Boolean(account) });
		if (url.pathname === "/v1/account" && account) return Response.json({ account: { id: account(), email: "one@example.com", name: "Tester", is_admin: false }, can: {}, session: account(), recently_verified: true, sends_mail: false, passkeys: [], sessions: [] });
		if (reply) {
			const failure = page.broken.get(reply.name) ?? page.broken.get("all");
			if (failure) return Response.json({ error: typeof failure === "number" ? "unavailable" : failure[1] }, { status: typeof failure === "number" ? failure : failure[0] });
			// The API writes identifiers as numbers of any size.
			return new Response(JSON.stringify(reply.body).replace(/"(system_address)":"(-?\d+)"/g, '"$1":$2'));
		}
		if (url.pathname === "/v1/dashboard/events" || url.pathname === "/v1/dashboard/announcements") return new Response(new ReadableStream<Uint8Array>({
			start(controller) {
				controller.enqueue(line({ type: "ready", latest_sequence: 1 }));
				if (url.pathname.endsWith("/events")) streams.add(controller);
				init?.signal?.addEventListener("abort", () => { streams.delete(controller); controller.close(); }, { once: true });
			},
		}), { headers: { "content-type": "text/event-stream" } });
		const other = others(url.pathname, init);
		return other instanceof Response || other instanceof Promise ? other as Response | Promise<Response> : other ? Response.json(other) : Response.json({ error: "missing" }, { status: 404 });
	};
	class Utterance { constructor(readonly text: string) {} }
	Object.assign(window, { speechSynthesis: { resume() {}, cancel() {}, speak: ({ text }: Utterance) => { page.spoken.push(text); } } });
	const clocks = new Set<() => void>(), { setInterval, clearInterval } = globalThis;
	const globals = {
		// The clock of the page, which moves on only when a test says so.
		setInterval: (callback: () => void, time: number) => { if (time !== 30_000) return setInterval(callback, time); clocks.add(callback); return callback; },
		clearInterval: (timer: never) => { if (!clocks.delete(timer)) clearInterval(timer); },
		window, document: window.document, localStorage: window.localStorage, sessionStorage: window.sessionStorage, navigator: { userAgent: "test", clipboard: { writeText: async (text: string) => { page.copied.push(text); } } },
		IS_REACT_ACT_ENVIRONMENT: true, scrollTo: () => {}, SpeechSynthesisUtterance: Utterance,
		fetch: async (path: string, init?: RequestInit) => {
			page.requests.push(path);
			if (typeof init?.body === "string") page.sent.push(init.body);
			const found = await serverAnswer?.(path, init?.method ?? "GET", typeof init?.body === "string" ? JSON.parse(init.body) : {});
			if (found) return Response.json(found.body, { status: found.status });
			if (!path.startsWith("/v1/dashboard/commander/")) return answer(path, init);
			if (server.busy >= server.places) { server.refused++; return Response.json({ error: "commander_reader_busy" }, { status: 503 }); }
			server.most = Math.max(server.most, ++server.busy);
			try { await Bun.sleep(server.delay); return answer(path, init); } finally { server.busy--; }
		},
	};
	const previous = Object.fromEntries(Object.keys(globals).map(name => [name, Object.getOwnPropertyDescriptor(globalThis, name)]));
	for (const [name, value] of Object.entries(globals)) Object.defineProperty(globalThis, name, { value, writable: true, configurable: true });
	notifyManager.setScheduler(queueMicrotask);
	const client = new QueryClient({ defaultOptions: { queries: { retry: false, gcTime: 0 } } });
	const router = dashboardRouter(createMemoryHistory({ initialEntries: [address] }));
	const { createRoot } = await import("react-dom/client");
	const mount = document.body.appendChild(document.createElement("div"));
	const root = createRoot(mount);
	const settle = (time = 20) => act(async () => { await Bun.sleep(time); });
	await act(async () => root.render(<QueryClientProvider client={client}><RouterProvider router={router} /></QueryClientProvider>));
	await settle(50);

	const all = <T extends Element = HTMLElement>(selector: string) => [...mount.querySelectorAll<T>(selector)];
	return Object.assign(page, {
		mount, router, client, settle, all, server,
		/** The text of the page below the header. */
		text: () => mount.querySelector("main")!.textContent!,
		find(selector: string, text: string) {
			const found = all(selector).find(element => element.textContent?.includes(text));
			if (!found) throw new Error(`No ${selector} says ${text}`);
			return found;
		},
		async click(element: Element) {
			await act(async () => { element.dispatchEvent(new window.MouseEvent("click", { bubbles: true, cancelable: true }) as unknown as Event); });
			await settle();
		},
		async type(input: Element, value: string) {
			await act(async () => {
				Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, "value")!.set!.call(input, value);
				input.dispatchEvent(new window.Event("input", { bubbles: true }) as unknown as Event);
			});
		},
		/** The value under a label in a row of facts or stats. */
		fact: (label: string) => all("dt, main span").find(element => element.textContent === label)?.nextElementSibling?.textContent,
		/** Moves the time, and reads everything again. */
		async wait(until: number) {
			setSystemTime(until);
			await act(async () => clocks.forEach(renew => renew()));
			await this.refresh();
		},
		/** Waits for something, but not forever. */
		async until(holds: () => boolean) { for (let tries = 0; tries < 200 && !holds(); tries++) await settle(5); },
		async refresh() {
			await act(async () => { await client.refetchQueries({ queryKey: ["commander"] }); });
			await settle();
		},
		/** Events as the stream has them, for many at once. */
		send(event: object) { for (const stream of streams) stream.enqueue(line({ type: "event", event })); },
		/** The game writes to the journal. */
		async write(kind: string, payload: object = {}) {
			await act(async () => { for (const stream of streams) stream.enqueue(line({ type: "event", event: { kind, payload } })); await Bun.sleep(20); });
		},
		asked: (name: Name) => page.requests.filter(path => names.get(key(new URL(path, "http://fixture.test"))) === name).length,
		async close() {
			await act(async () => root.unmount());
			client.clear();
			notifyManager.setScheduler(callback => setTimeout(callback, 0));
			for (const [name, descriptor] of Object.entries(previous)) descriptor ? Object.defineProperty(globalThis, name, descriptor) : Reflect.deleteProperty(globalThis, name);
			await window.happyDOM.close();
		},
	});
}
export type CommanderPage = Awaited<ReturnType<typeof openCommander>>;
