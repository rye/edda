import { afterEach, beforeEach, expect, test } from "bun:test";
import { Window } from "happy-dom";
import { act, useState } from "react";
import type { Root } from "react-dom/client";
import { emptyEventBuffer, EventWorkspace, retainEvent } from "../src/next/events";

let window: Window;
let root: Root;
let mount: HTMLDivElement;
let scrolled: Element[];
let headingBox: { top: number; bottom: number };
let buffer: typeof emptyEventBuffer;
let previous: Record<string, PropertyDescriptor | undefined>;

beforeEach(async () => {
	window = new Window({ url: "http://fixture.test/backend/events" });
	const globals = { window, document: window.document, IS_REACT_ACT_ENVIRONMENT: true };
	previous = Object.fromEntries(Object.keys(globals).map(key => [key, Object.getOwnPropertyDescriptor(globalThis, key)]));
	for (const [key, value] of Object.entries(globals)) {
		Object.defineProperty(globalThis, key, { value, writable: true, configurable: true });
	}
	scrolled = [];
	headingBox = { top: 100, bottom: 130 };
	Object.defineProperty(window.document.documentElement, "clientHeight", { value: 800 });
	Object.assign(window.HTMLHeadingElement.prototype, {
		getBoundingClientRect: () => headingBox,
		scrollIntoView(this: Element) { scrolled.push(this); },
	});
	buffer = emptyEventBuffer;
	for (const kind of ["First", "Second"]) arrive(kind);
	const { createRoot } = await import("react-dom/client");
	mount = document.createElement("div");
	document.body.append(mount);
	root = createRoot(mount);
	await render();
});

afterEach(async () => {
	await act(async () => root.unmount());
	for (const [key, descriptor] of Object.entries(previous)) {
		if (descriptor) Object.defineProperty(globalThis, key, descriptor);
		else Reflect.deleteProperty(globalThis, key);
	}
	await window.happyDOM.close();
});

function arrive(kind: string) {
	buffer = retainEvent(buffer, { kind, source: "collector", payload: { StarSystem: "Fixture system" } });
}
function Workspace({ rows }: { rows: typeof buffer.rows }) {
	const [selected, select] = useState<(typeof rows)[number] | null>(null);
	return <EventWorkspace rows={rows} selected={selected} select={select} emptyMessage="No matching events" />;
}
const render = (rows = buffer.rows) => act(async () => root.render(<Workspace rows={rows} />));
const row = (kind: string) => [...mount.querySelectorAll<HTMLButtonElement>(".event-list button")]
	.find(button => button.querySelector("strong")?.textContent === kind)!;
const heading = () => mount.querySelector<HTMLHeadingElement>(".event-detail h2")!;
const button = (label: string) => [...mount.querySelectorAll("button")].find(item => item.textContent === label)!;
const click = (target: HTMLElement) => act(async () => target.click());

test("selecting an event focuses its heading and offers a way back to the row", async () => {
	expect(document.activeElement).toBe(document.body);
	await click(row("First"));
	expect(heading().textContent).toBe("First · Collector");
	expect(document.activeElement).toBe(heading());
	expect(scrolled).toEqual([]);
	await click(button("Back to selected event"));
	expect(document.activeElement).toBe(row("First"));
	// Opening the event that is already selected moves focus again.
	await click(row("First"));
	expect(document.activeElement).toBe(heading());
	await click(row("Second"));
	expect(heading().textContent).toBe("Second · Collector");
	expect(document.activeElement).toBe(heading());
});

test("a heading outside the viewport is scrolled into view", async () => {
	headingBox = { top: 900, bottom: 930 };
	await click(row("First"));
	expect(scrolled).toEqual([heading()]);
	headingBox = { top: -40, bottom: -10 };
	await click(row("Second"));
	expect(scrolled).toHaveLength(2);
});

test("arriving events neither move focus nor scroll", async () => {
	arrive("Third");
	await render();
	expect(document.activeElement).toBe(document.body);
	headingBox = { top: 900, bottom: 930 };
	await click(row("First"));
	const target = heading();
	arrive("Fourth");
	await render();
	expect(document.activeElement).toBe(target);
	await click(button("Back to selected event"));
	arrive("Fifth");
	await render();
	expect(document.activeElement).toBe(row("First"));
	expect(scrolled).toHaveLength(1);
});

test("a selected event that left the list returns focus to the list", async () => {
	await click(row("First"));
	await render(buffer.rows.filter(item => item.envelope.kind !== "First"));
	expect(heading().textContent).toBe("First · Collector");
	expect(button("Back to selected event")).toBeUndefined();
	await click(button("Back to event list"));
	expect(document.activeElement).toBe(mount.querySelector(".event-list"));
});
