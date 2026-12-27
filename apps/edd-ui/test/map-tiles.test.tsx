import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, expect, test } from "bun:test";
import { Window } from "happy-dom";
import { act } from "react";
import type { Root } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { sessionContext } from "../src/next/access";
import { MapTilesView } from "../src/next/backend/map-tiles";
import { differences, findings, phaseOf, reasonText, type TilesFeed } from "../src/next/backend/tiles";
import { tilesFeed, tileScenarios, type TileScenario } from "./tiles-fixtures";

const now = Date.now();
const view = (feed?: TilesFeed, error?: string, canMaintain = true) => <QueryClientProvider client={new QueryClient()}>
	<sessionContext.Provider value={{ revision: 0, canMaintain }}><MapTilesView feed={feed} error={error} /></sessionContext.Provider></QueryClientProvider>;
const text = (scenario: TileScenario) => renderToStaticMarkup(view(tilesFeed(scenario, now))).replace(/<[^>]+>/g, " ").replace(/&#x27;/g, "'").replace(/\s+/g, " ");

test.each<[TileScenario, string | undefined, string[]]>([
	["tiles-none", "none", ["No map is published yet", "Build a new map", "Nothing is estimated for this choice yet"]],
	["tiles-live", "none", ["89,700,000", "27,807,000 (31%)", "Go back to it"]],
	["tiles-older", "none", ["lacks the 3D volume and the layer of unscanned systems", "Not in this format"]],
	["tiles-old", "none", ["3 more old maps take 5 GiB", "Map 8, with data from", "after the next build has begun"]],
	["tiles-removing", "running", ["Removing an old map."]],
	["tiles-measured", "none", ["About 3.2 hours to read", "15 GiB of 74 GiB that may be used", "Estimate again"]],
	["tiles-measuring", "running", ["Estimating time and space.", "Cancel"]],
	["tiles-building", "running", ["Step 1 of 5: reading all systems", "37%, about 2 hours left in this step", "Stop the build"]],
	["tiles-waiting", "waiting", ["Waiting", "waits for an import", "Stop the build"]],
	["tiles-ready", "ready", ["Ready to publish", "90,400,000", "+0.8%", "Publish", "Discard"]],
	["tiles-first", "ready", ["Ready to publish", "older format, so look at the numbers", "the live map has 1"]],
	["tiles-problems", "ready", ["Check the problems", "71,300,000 instead of 89,700,000", "unscanned (100%)"]],
	["tiles-failed", "stopped", ["The build failed three times", "Step 4 of 5", "62% done", "Continue"]],
	["tiles-stopped", "stopped", ["Stopped", "37% done", "Continue", "Discard"]],
	["tiles-elsewhere", "stuck", ["Needs a decision", "made somewhere else", "Discard"]],
	["tiles-publishing", "running", ["Publishing the new map", "cannot be stopped"]],
	["tiles-automatic", "none", ["The next one starts in"]],
	["tiles-full", "none", ["not enough free disk space"]],
	["tiles-off", "none", ["The maintenance service is not running"]],
	["tiles-migration", undefined, ["The database was not migrated"]],
])("%s says what there is to know and to do", (scenario, phase, expected) => {
	const { job } = tilesFeed(scenario, now);
	expect(job && phaseOf(job)).toBe(phase as never);
	const page = text(scenario);
	for (const words of expected) expect(page).toContain(words);
});

test("nothing that the page cannot do now is offered", () => {
	const isOffered = (scenario: TileScenario, label: string) => renderToStaticMarkup(view(tilesFeed(scenario, now))).includes(`>${label}</button>`);
	expect(isOffered("tiles-stopped", "Continue")).toBe(true);
	for (const [scenario, label] of [["tiles-ready", "Go back to it"], ["tiles-ready", "Build a new map"], ["tiles-removing", "Stop the build"], ["tiles-elsewhere", "Continue"],
		["tiles-publishing", "Stop the build"], ["tiles-measuring", "Stop the build"], ["tiles-building", "Discard"]] as const) expect(isOffered(scenario, label)).toBe(false);
});

test("someone without the permission sees nothing of it", () => {
	for (const scenario of tileScenarios) expect(renderToStaticMarkup(view(tilesFeed(scenario, now), undefined, false))).toBe("");
});

test("an unknown count is not zero, and unknown codes still get a sentence", () => {
	const fresh = { systems: 10, tiles: 2, payload_bytes: 5, left_out: 0, unscanned: 4 };
	const unscanned = (live?: typeof fresh | Omit<typeof fresh, "unscanned"> & { unscanned: null }) => differences(fresh, live).find(({ id }) => id === "unscanned");
	expect(unscanned({ ...fresh, unscanned: null })).toMatchObject({ fresh: "4 (40%)", live: "Not in this format", change: undefined });
	expect(unscanned({ ...fresh, unscanned: 0 })).toMatchObject({ live: "0 (0%)", change: "+4" });
	expect(unscanned()?.live).toBeUndefined();
	expect(findings(["something_new"], fresh)).toMatchObject([{ warning: true }]);
	expect(reasonText("something_new")).toContain("log of the maintenance service");
});

let window: Window, root: Root | undefined, mount: HTMLDivElement;
let sent: unknown[], respond: () => Response;
const globals = ["window", "document", "HTMLElement", "navigator", "fetch", "IS_REACT_ACT_ENVIRONMENT"] as const;
let previous: Record<string, PropertyDescriptor | undefined>;

beforeEach(() => {
	window = new Window({ url: "http://fixture.test" });
	sent = [];
	respond = () => Response.json({ status: "queued" }, { status: 202 });
	previous = Object.fromEntries(globals.map(name => [name, Object.getOwnPropertyDescriptor(globalThis, name)]));
	const values = { window, document: window.document, HTMLElement: window.HTMLElement, navigator: window.navigator, IS_REACT_ACT_ENVIRONMENT: true,
		fetch: async (_: string, options: RequestInit) => { sent.push(JSON.parse(String(options.body))); return respond(); } };
	for (const [name, value] of Object.entries(values)) Object.defineProperty(globalThis, name, { value, configurable: true, writable: true });
	mount = window.document.body.appendChild(window.document.createElement("div")) as unknown as HTMLDivElement;
});
afterEach(async () => {
	await act(async () => root?.unmount());
	root = undefined;
	for (const [name, descriptor] of Object.entries(previous)) {
		if (descriptor) Object.defineProperty(globalThis, name, descriptor);
		else Reflect.deleteProperty(globalThis, name);
	}
	await window.happyDOM.close();
});

const open = async (scenario: TileScenario) => {
	const { createRoot } = await import("react-dom/client");
	root = createRoot(mount);
	await act(async () => root!.render(view(tilesFeed(scenario, now))));
};
const button = (label: string) => [...mount.querySelectorAll("button")].find(({ textContent }) => textContent === label);
const press = async (label: string) => { await act(async () => button(label)!.click()); };

test.each<[TileScenario, string[], object]>([
	["tiles-live", ["Build a new map"], { tiles: "build", unscanned_check: "bodies", apply: true }],
	["tiles-live", ["Estimate time and space"], { tiles: "measure", unscanned_check: "bodies", apply: true }],
	["tiles-live", ["Go back to it", "Go back"], { tiles: "roll_back", generation: "12", apply: true }],
	["tiles-building", ["Stop the build"], { tiles: "stop", apply: true }],
	["tiles-stopped", ["Continue"], { tiles: "build", unscanned_check: "bodies", apply: true }],
	["tiles-stopped", ["Discard", "Discard it"], { tiles: "discard", generation: "13", apply: true }],
	["tiles-ready", ["Publish", "Publish it"], { tiles: "publish", generation: "13", apply: true }],
	["tiles-old", ["Remove", "Remove it"], { tiles: "remove", generation: "9", apply: true }],
	["tiles-problems", ["Publish", "Publish it anyway"], { tiles: "publish", generation: "13", apply: true }],
])("%s: %p asks the service once, after a confirmation where it matters", async (scenario, labels, expected) => {
	await open(scenario);
	for (const label of labels) {
		expect(sent).toEqual([]);
		await press(label);
	}
	expect(sent).toEqual([expected]);
	// Until the feed shows the request, nothing else can be asked.
	for (const name of ["Build a new map", "Publish", "Discard", "Continue"]) expect(button(name)?.disabled ?? true).toBe(true);
});

test("a confirmation can be taken back, and the keyboard stays where it was", async () => {
	await open("tiles-stopped");
	await press("Discard");
	expect(mount.querySelector("[role=group]")).toBe(window.document.activeElement as never);
	await press("Cancel");
	expect(window.document.activeElement).toBe(button("Discard") as never);
	expect(sent).toEqual([]);
});

test("a map that old pages may need says so before it is removed", async () => {
	await open("tiles-old");
	await press("Remove");
	expect(mount.querySelector("[role=group]")!.textContent).toContain("opened before the last update");
	await press("Cancel");
	const buttons = [...mount.querySelectorAll("button")].filter(({ textContent }) => textContent === "Remove");
	expect(buttons.map(button => button.getAttribute("aria-label"))).toEqual(["Remove map 9", "Remove map 8"]);
	await act(async () => buttons[1]!.click());
	expect(mount.querySelector("[role=group]")!.textContent).not.toContain("opened before the last update");
	expect(sent).toEqual([]);
});

test("automatic builds are chosen with one press", async () => {
	await open("tiles-live");
	await act(async () => (mount.querySelector("input[value='14']") as HTMLInputElement).click());
	expect(sent).toEqual([{ tiles: "schedule", every_days: 14, apply: true }]);
	expect(mount.textContent).toContain("Automatic builds are on.");
});

test.each([
	[409, { error: "request_pending" }, "another administrator"], [409, { error: "request_unavailable" }, "is not running"],
	[403, {}, "Sign in again"], [400, {}, "different versions"], [503, {}, "Nobody knows whether"],
])("an answer of %p says what became of the request", async (status, body, expected) => {
	respond = () => Response.json(body, { status });
	await open("tiles-live");
	await press("Build a new map");
	expect(mount.textContent).toContain(expected);
	expect(button("Build a new map")!.disabled).toBe(false);
});

test("nothing is offered while the service is away or the space is short, except the choice for later", async () => {
	await open("tiles-off");
	expect(button("Build a new map")!.disabled).toBe(true);
	expect(button("Go back to it")!.disabled).toBe(true);
	expect(mount.querySelector("fieldset")!.disabled).toBe(false);
	await act(async () => root!.unmount());
	await open("tiles-full");
	expect(button("Build a new map")!.disabled).toBe(true);
	expect(button("Estimate again")!.disabled).toBe(false);
});
