import { afterEach, beforeEach, expect, test } from "bun:test";
import { Window } from "happy-dom";
import { act, type ReactNode } from "react";
import type { Root } from "react-dom/client";
import { sessionContext } from "../src/next/access";
import { EventsSession, EventsView, SharedVoice } from "../src/next/events";

let window: Window;
let root: Root;
let mount: HTMLDivElement;
let requests: string[];
let spoken: string[];
let previous: Record<string, PropertyDescriptor | undefined>;
const announcements = "/v1/dashboard/announcements";

beforeEach(async () => {
	window = new Window({ url: "http://fixture.test/commander" });
	requests = [];
	spoken = [];
	class Utterance { constructor(readonly text: string) {} }
	Object.assign(window, {
		speechSynthesis: { resume() {}, cancel() {}, speak: (utterance: Utterance) => { spoken.push(utterance.text); } },
	});
	const globals = {
		window, document: window.document, localStorage: window.localStorage, IS_REACT_ACT_ENVIRONMENT: true,
		SpeechSynthesisUtterance: Utterance,
		fetch: async (path: string, init: RequestInit) => {
			requests.push(path);
			if (path !== announcements && path !== "/v1/dashboard/events") return new Response(null, { status: 503 });
			// Both streams stay open until the session aborts them.
			return new Response(new ReadableStream({
				start(controller) {
					controller.enqueue(new TextEncoder().encode('event: announcement\ndata: {"type":"ready","latest_sequence":1}\n\n'));
					init.signal!.addEventListener("abort", () => controller.close(), { once: true });
				},
			}), { headers: { "content-type": "text/event-stream" } });
		},
	};
	previous = Object.fromEntries(Object.keys(globals).map(key => [key, Object.getOwnPropertyDescriptor(globalThis, key)]));
	for (const [key, value] of Object.entries(globals)) {
		Object.defineProperty(globalThis, key, { value, writable: true, configurable: true });
	}
	const { createRoot } = await import("react-dom/client");
	mount = document.createElement("div");
	document.body.append(mount);
	root = createRoot(mount);
});

afterEach(async () => {
	await act(async () => root.unmount());
	for (const [key, descriptor] of Object.entries(previous)) {
		if (descriptor) Object.defineProperty(globalThis, key, descriptor);
		else Reflect.deleteProperty(globalThis, key);
	}
	await window.happyDOM.close();
});

const credentials = { token: "synthetic-reader", revision: 0 };
const render = (page: ReactNode) => act(async () => {
	root.render(<sessionContext.Provider value={credentials}>{page}</sessionContext.Provider>);
	await Bun.sleep(20);
});
const click = (target: HTMLElement) => act(async () => { target.click(); await Bun.sleep(20); });
const voice = () => mount.querySelector('[role="group"][aria-label="Voice"]');
const menu = () => mount.querySelector("button[aria-expanded]")!;
const enabled = () => [...mount.querySelectorAll("label")]
	.find(label => label.textContent?.includes("Voice announcements"))!.querySelector("input")!;
const opened = (path: string) => requests.filter(request => request === path).length;

test("the voice menu controls the session's voice and shares it with Live events", async () => {
	await render(<EventsSession><SharedVoice /></EventsSession>);
	expect(voice()?.querySelector('[role="status"]')?.textContent).toBe("Voice off");
	expect(enabled().checked).toBe(false);
	expect(opened(announcements)).toBe(0);

	await click(enabled());
	expect(voice()?.querySelector('[role="status"]')?.textContent).toBe("Voice connected");
	expect(opened(announcements)).toBe(1);
	await click([...voice()!.querySelectorAll("button")].find(button => button.textContent === "Test voice")!);
	expect(spoken).toEqual(["Eddington dashboard voice is ready."]);

	await render(<EventsSession><EventsView /></EventsSession>);
	expect(voice()).toBeNull();
	expect(enabled().checked).toBe(true);
	expect(mount.textContent).toContain("Voice connected");
	expect(opened(announcements)).toBe(1);
	expect(opened("/v1/dashboard/events")).toBe(1);

	await click(enabled());
	await render(<EventsSession><SharedVoice /></EventsSession>);
	expect(enabled().checked).toBe(false);
	expect(voice()?.querySelector('[role="status"]')?.textContent).toBe("Voice off");
	expect(opened(announcements)).toBe(1);
});

test("the voice menu is closed until someone opens it, and says if the voice is on", async () => {
	await render(<EventsSession><SharedVoice /></EventsSession>);
	expect(voice()!.closest("[hidden]") !== null).toBe(true);
	expect(menu().textContent).toBe("Voice off");
	await click(menu() as HTMLElement);
	expect(voice()!.closest("[hidden]") !== null).toBe(false);
	await click(enabled());
	expect(menu().textContent).toBe("Voice on");
	await act(async () => { document.dispatchEvent(new window.KeyboardEvent("keydown", { key: "Escape" }) as unknown as Event); });
	expect(voice()!.closest("[hidden]") !== null).toBe(true);
	expect(document.activeElement).toBe(menu());
});

test("without a session there is no voice menu", async () => {
	await render(<SharedVoice />);
	expect(mount.textContent).toBe("");
	expect(opened(announcements)).toBe(0);
});
