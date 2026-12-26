import { afterEach, beforeEach, expect, setSystemTime, test } from "bun:test";
import { Window } from "happy-dom";
import { act, type ReactNode } from "react";
import type { Root } from "react-dom/client";
import { advanceAges, CommanderView, duration } from "../src/next/commander-view";

const start = Date.parse("2026-12-20T12:00:00Z");
const prefix = "/v1/dashboard/commander/";
let window: Window;
let root: Root;
let mount: HTMLDivElement;
let replies: Record<string, unknown>;
let requests: string[];
let ticks: Set<() => void>;
let previous: Record<string, PropertyDescriptor | undefined>;

beforeEach(async () => {
	window = new Window({ url: "http://fixture.test/commander" });
	replies = {};
	requests = [];
	ticks = new Set();
	const globals = {
		window, document: window.document, localStorage: window.localStorage, IS_REACT_ACT_ENVIRONMENT: true,
		fetch: async (path: string) => {
			requests.push(path);
			const reply = replies[path.slice(prefix.length)];
			return reply === undefined ? new Response(null, { status: 503 }) : Response.json(reply);
		},
		// The age clock runs only when a test calls `tick`.
		setInterval: (callback: () => void) => { ticks.add(callback); return callback; },
		clearInterval: (callback: () => void) => { ticks.delete(callback); },
	};
	previous = Object.fromEntries(Object.keys(globals).map(key => [key, Object.getOwnPropertyDescriptor(globalThis, key)]));
	for (const [key, value] of Object.entries(globals)) {
		Object.defineProperty(globalThis, key, { value, writable: true, configurable: true });
	}
	setSystemTime(start);
	const { createRoot } = await import("react-dom/client");
	mount = document.createElement("div");
	document.body.append(mount);
	root = createRoot(mount);
});

afterEach(async () => {
	await act(async () => root.unmount());
	expect(ticks.size).toBe(0);
	setSystemTime();
	for (const [key, descriptor] of Object.entries(previous)) {
		if (descriptor) Object.defineProperty(globalThis, key, descriptor);
		else Reflect.deleteProperty(globalThis, key);
	}
	await window.happyDOM.close();
});

const render = (node: ReactNode = <CommanderView />) => act(async () => { root.render(node); await Bun.sleep(20); });
const refresh = () => act(async () => {
	document.dispatchEvent(new window.Event("visibilitychange") as unknown as Event);
	await Bun.sleep(20);
});
const tick = (seconds: number) => act(async () => {
	setSystemTime(start + seconds * 1000);
	for (const callback of ticks) callback();
});
const card = (name: string) => mount.querySelector(`section[aria-labelledby="commander-${name}"]`)!;
const status = (name: string) => card(name).querySelector('.feed-status [role="status"]')?.textContent;
const freshness = () => card("context").querySelector("[data-freshness]");
const metric = (parent: Element, label: string) => [...parent.querySelectorAll(".metrics > div")]
	.find(row => row.querySelector("dt")?.textContent === label)?.querySelector("dd")?.textContent;

const policy = { version: 1, basis: "source_observation_age", max_age_seconds: 3600 };
const context = (observation: object, rest: object = {}) => ({
	confirmed_location: { system_name: "Fixture system", observation },
	location_confidence: "last_confirmed_observation", transport_gap: false, freshness_policy: policy, ...rest,
});
const known = {
	source_age_seconds: 3500, source_age_status: "known", receipt_age_seconds: 30, receipt_age_status: "known",
	source_time_status: "reported", stale: false,
};

test("durations use at most two units", () => {
	expect([0, 59, 60, 3599, 3600, 6300, 93600, "120", -1, "text"].map(duration)).toEqual([
		"0 s", "59 s", "1 min", "59 min", "1 h 0 min", "1 h 45 min", "1 d 2 h", "2 min", "Unknown", "Unknown",
	]);
});

test("advancing ages applies the reported policy and keeps unknown values unknown", () => {
	const at = (observation: object, elapsed: number, freshness_policy: object | null = policy) =>
		advanceAges({ freshness_policy, observation: observation as Record<string, unknown> }, elapsed).observation;
	expect(at(known, 100)).toMatchObject({ source_age_seconds: 3600, receipt_age_seconds: 130, stale: false });
	expect(at(known, 101).stale).toBe(true);
	expect(at({ ...known, stale: null }, 9999).stale).toBeNull();
	for (const invalid of [null, { ...policy, version: 2 }, { ...policy, basis: "receipt_age" },
		...[0, -1, 1.5, 4294967296, true, "abc"].map(max_age_seconds => ({ ...policy, max_age_seconds }))]) {
		expect(at(known, 9999, invalid).stale).toBeNull();
		expect(at({ ...known, stale: true }, 9999, invalid).stale).toBeNull();
	}
	expect(at(known, 101, { ...policy, version: "1", max_age_seconds: "3600" }).stale).toBe(true);
	const future = { source_age_seconds: null, source_age_status: "future_timestamp", receipt_age_seconds: 5, receipt_age_status: "known", stale: null };
	expect(at(future, 10)).toEqual({ ...future, receipt_age_seconds: 15 });
});

test("a successful fetch of an old observation does not read as current", async () => {
	replies.context = context({ ...known, source_age_seconds: 183600, stale: true });
	await render();
	expect(status("context")).toBe("Last refresh succeeded");
	expect(card("context").querySelector(".feed-status")?.textContent).toContain("Fetched 0 s ago");
	expect(freshness()?.textContent).toBe("Location observed 2 d 3 h ago · received 30 s ago · stale under source-age policy");
	expect(mount.textContent).not.toContain("Current ");
	expect(freshness()?.closest("details")).toBeNull();
	expect(card("inventory").querySelector(".feed-status")?.textContent).toContain("Not fetched yet");
});

test("ages advance between refreshes and after a failed one", async () => {
	replies.context = context(known);
	await render();
	expect(freshness()?.textContent).toContain("observed 58 min ago · received 30 s ago · within source-age policy");
	const batch = requests.length;
	await tick(90);
	expect(requests).toHaveLength(batch);
	expect(card("context").querySelector(".feed-status")?.textContent).toContain("Fetched 1 min ago");
	expect(freshness()?.textContent).toContain("observed 59 min ago · received 2 min ago · within source-age policy");

	delete replies.context;
	await refresh();
	expect(requests.length).toBeGreaterThan(batch);
	await tick(7200);
	expect(status("context")).toBe("Showing last available data · Unavailable. Retrying automatically.");
	expect(card("context").querySelector(".feed-status")?.textContent).toContain("Fetched 2 h 0 min ago");
	expect(freshness()?.textContent).toContain("observed 2 h 58 min ago · received 2 h 0 min ago · stale under source-age policy");

	replies.context = context(known);
	await refresh();
	expect(card("context").querySelector(".feed-status")?.textContent).toContain("Fetched 0 s ago");
	expect(freshness()?.textContent).toContain("observed 58 min ago");
});

test("unknown clocks, an absent policy and journal gaps stay visible", async () => {
	replies.context = context({
		source_age_seconds: null, source_age_status: "future_timestamp", receipt_age_seconds: 60, receipt_age_status: "known", stale: null,
	}, { freshness_policy: null, transport_gap: true });
	await render();
	expect(freshness()?.textContent).toBe("Location observed time unknown (future timestamp) · received 1 min ago"
		+ " · staleness unknown · journal gap detected, so later movement may be missing");
	replies.context = { confirmed_location: null, location_confidence: "unknown" };
	await refresh();
	expect(freshness()?.textContent).toBe("No confirmed location, so its age is unknown · journal gaps unknown");
	// A null body is a failed read, so the last response stays.
	replies.context = null;
	await refresh();
	expect(status("context")).toBe("Showing last available data · Unavailable. Retrying automatically.");
});

const search = (value: string) => act(async () => {
	const input = card("inventory").querySelector<HTMLInputElement>('input[type="search"]')!;
	expect(input.closest("label")?.textContent).toContain("Filter materials");
	Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, "value")!.set!.call(input, value);
	input.dispatchEvent(new window.Event("input", { bubbles: true }) as unknown as Event);
});
const matchCount = () => card("inventory").querySelector('.controls [role="status"]')?.textContent;
const summaries = () => [...card("inventory").querySelectorAll("summary")].map(summary => summary.textContent);

test("the material filter counts matches and keeps zero, empty and unobserved apart", async () => {
	replies.inventory = { materials: { Raw: { carbon: 0, iron: 12 }, Manufactured: {} } };
	await render();
	expect(matchCount()).toBe("2 materials listed");
	expect(summaries()).toEqual(["Raw · Unknown", "Manufactured · Unknown · Observed empty", "Encoded · Unknown · Not observed"]);

	await search(" CARB ");
	expect(matchCount()).toBe("1 of 2 materials match");
	expect(metric(card("inventory"), "carbon")).toBe("0");
	expect(metric(card("inventory"), "iron")).toBeUndefined();

	// The filter outlives a successful, a failed and an empty refresh.
	replies.inventory = { materials: { Raw: { carbon: 3, iron: 12 }, Manufactured: { carbonfixture: 0 } } };
	await refresh();
	expect(matchCount()).toBe("2 of 3 materials match");
	expect(metric(card("inventory"), "carbon")).toBe("3");
	expect(metric(card("inventory"), "carbonfixture")).toBe("0");
	for (const failed of [undefined, null]) {
		replies.inventory = failed;
		await refresh();
		expect(status("inventory")).toContain("Showing last available data");
		expect(matchCount()).toBe("2 of 3 materials match");
	}

	await search("12");
	expect(matchCount()).toBe("0 of 3 materials match");
	expect(summaries()).toEqual(["Raw · Unknown · No match", "Manufactured · Unknown · No match", "Encoded · Unknown · Not observed"]);
	expect(card("inventory").textContent).toContain("No material in this category matches the filter.");
	await search("");
	expect(matchCount()).toBe("3 materials listed");
});

test("an unobserved inventory is not a filter without matches", async () => {
	replies.inventory = {};
	await render();
	await search("carbon");
	expect(matchCount()).toBe("No materials observed yet");
	expect(summaries().every(summary => summary?.endsWith("Not observed"))).toBe(true);
	replies.inventory = { materials: { Raw: {} } };
	await refresh();
	expect(matchCount()).toBe("0 of 0 materials match");
	expect(summaries()[0]).toBe("Raw · Unknown · Observed empty");
});

test("a collapsed empty inventory category warns when its observation goes stale", async () => {
	replies.inventory = { materials: { Raw: {} }, category_status: { Raw: known }, freshness_policy: policy };
	await render();
	expect(summaries()[0]).toBe("Raw · Unknown · Observed empty");
	await tick(101);
	expect(summaries()[0]).toBe("Raw · Unknown · Observed empty · Stale");
});
