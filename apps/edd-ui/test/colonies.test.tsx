// The Colonies section of the Commander page, with a made-up system and construction site.
import { afterEach, expect, test } from "bun:test";
import { act } from "react";
import { colony, colonyDepot, colonyRecord, colonySite, emptyColony, emptyColonyRecord } from "../preview/colonies";
import { newPlan, newStep, type Plan } from "../src/next/colony/plan";
import { browserKey } from "../src/next/commander/colonies/keep";
import type { Kept } from "../src/next/commander/colonies/keep";
import { openCommander } from "./commander-page";

type Page = Awaited<ReturnType<typeof openCommander>>;
let page: Page | undefined;
const market = { rows: [{ id: "3700000099", name: "Calloway Dock", system: { address: "7207301546731", name: "Velloran Reach" }, distance_ly: 21.44, supply: 41_306, market_at: "2026-06-29T10:00:00Z", largest_pad: "large" }], search_complete: true };
const answers = (path: string): object | undefined => path.endsWith("/read-systems") ? { systems: [colonyRecord] } : path.endsWith("/galaxy/markets") ? market : path.endsWith("/commander/construction") ? { ...colonyDepot, sites: [colonySite] } : path === "/v1/galaxy/systems" ? { systems: [], search_complete: true } : undefined;
const emptyAnswers = (path: string) => path.endsWith("/read-systems") ? { systems: [emptyColonyRecord] } : answers(path);
const start = `/commander?tab=colonies&system=${colony.address}`;
const planned = (...steps: Plan["steps"]): Plan => ({ ...newPlan(colony), id: "one", steps });

afterEach(async () => { await page?.close(); page = undefined; });
async function open(address: string, plan?: Plan, others = answers) {
	// The server has no accounts, so the browser keeps the plans.
	return page = await openCommander(address, undefined, undefined, path => path === "/v1/dashboard/colony-plans" ? { kept: "browser", most: 100 } : others(path),
		{ before: window => { if (plan) window.localStorage.setItem(browserKey, JSON.stringify([{ revision: "first", plan }])); } });
}
const main = () => document.querySelector("main")!;
const text = () => main().textContent!.replace(/\s+/g, " ");
const all = (selector: string) => [...main().querySelectorAll<HTMLElement>(selector)];
async function until(condition: () => unknown) {
	for (let attempt = 0; attempt < 200 && !condition(); attempt++) await act(async () => { await Bun.sleep(5); });
	expect(Boolean(condition()), text().slice(0, 1500)).toBeTrue();
}
async function press(words: string) {
	const find = () => all("button, a, summary").find(one => one.textContent!.replace(/\s+/g, " ").trim().startsWith(words));
	await until(find);
	await act(async () => find()!.click());
}
async function choose(label: string, value: string) {
	const field = all("select, input").find(one => ((one as HTMLInputElement).labels?.[0]?.textContent ?? one.getAttribute("aria-label") ?? "").startsWith(label)) as HTMLInputElement;
	expect(field, label).toBeDefined();
	await act(async () => {
		Object.getOwnPropertyDescriptor(Object.getPrototypeOf(field), "value")!.set!.call(field, value);
		field.dispatchEvent(new (window as never as { Event: typeof Event }).Event(field.tagName === "SELECT" ? "change" : "input", { bubbles: true }));
	});
}
const order = () => all("ol > li summary strong").map(({ textContent }) => textContent);
/** A browser that has no room, until the answer is called. */
function noRoom() {
	const { localStorage } = globalThis, set = (value: unknown) => { (globalThis as { localStorage: unknown }).localStorage = value; };
	set({ getItem: (key: string) => localStorage.getItem(key), setItem: () => { throw new Error("full"); } });
	return () => set(localStorage);
}
const kept = async () => (JSON.parse(localStorage.getItem(browserKey) ?? "[]") as Kept[])[0]?.plan;

test("a link to a system offers goals, and one of them starts a plan that can be paid", async () => {
	await open(`/commander?tab=colonies&system=${emptyColony.address}`, undefined, emptyAnswers);
	await until(() => text().includes("Steel and CMM composites"));
	expect(text()).not.toContain("Already in this system");
	expect(text()).toContain("Civilian Outpost at body 2");
	await press("Start with these 3");
	await until(() => order().length === 3);
	expect(order()).toEqual(["Civilian Outpost", "Civilian Planetary Outpost", "Refinery Hub"]);
	expect(text()).toContain("Civilian Planetary Outpost will likely sell steel and CMM composites.");
	expect(text()).not.toContain("can't be paid");
	expect(await kept()).toMatchObject({ system: emptyColony, goal: "steel" });
	expect(text()).toContain("First port, free");
	// The same link opens the plan that is there now.
	await act(async () => { await page!.router.navigate({ to: "/commander", search: { tab: "colonies", system: emptyColony.address } as never }); });
	await until(() => order().length === 3);
});

test("a standing outpost is the first port, and a goal suggests only the rest", async () => {
	await open(start);
	await until(() => text().includes("Add these 2, Steel"));
	expect(text()).toContain("Probably a Civilian Outpost, at body 2");
	expect(text()).not.toContain("Civilian Outpost at body 2");
	await press("Add these 2, Steel");
	await until(() => order().length === 3);
	expect(order()).toEqual(["Calder Reach", "Civilian Planetary Outpost", "Refinery Hub"]);
	expect((await kept())!.steps).toMatchObject([{ building: "civilian_outpost", body: 5, market: "3700000021", state: "built" }, { state: "planned" }, { state: "planned" }]);
	expect(text()).toContain("First port");
	expect(text()).not.toContain("First port, free");
	expect(text()).not.toContain("can't be paid");
	// What was guessed can be corrected.
	await press("Calder Reach");
	await choose("Building", "commercial_outpost");
	expect((await kept())!.steps[0]).toMatchObject({ building: "commercial_outpost", name: "Calder Reach", state: "built" });
	// Without it in the plan, another port is still not the first.
	await press("Remove from the plan");
	await until(() => order().length === 2);
	expect(text()).toContain("No port here is the free first one, because Calder Reach and 1 other place are in this system and not in the plan.");
	expect(text()).not.toContain("First port");
});

test("a port in space starts at the body that fits its distance, unless the player says otherwise", async () => {
	const at = (arrival_ls: number) => ({ systems: [{ ...colonyRecord, stations: [{ id: "3700000031", name: "Halden Port", type: "coriolis", arrival_ls, docked_at: "2026-06-29T10:00:00Z", services: ["dock"] }] }] });
	const row = () => all("li").find(one => one.textContent!.includes("Halden Port"))!;
	const body = () => row().querySelector<HTMLSelectElement>("[aria-label='Which body is Halden Port at?']")!;
	await open(start, undefined, path => path.endsWith("/read-systems") ? at(463.2) : answers(path));
	await until(() => text().includes("Halden Port"));
	expect(row().textContent).toContain("Coriolis Starport, at body 3 (worked out)");
	expect(body().value).toBe("7");
	await choose("Which body is Halden Port at?", "5");
	expect([body().value, row().textContent!.includes("worked out")]).toEqual(["5", false]);
	// Nobody knows is an answer as well.
	await choose("Which body is Halden Port at?", "");
	expect([body().value, row().textContent!.includes("worked out")]).toEqual(["", false]);
	await page!.close();
	// It is at body 2 or its moon, so the player has to say which.
	await open(start, undefined, path => path.endsWith("/read-systems") ? at(214.5) : answers(path));
	await until(() => text().includes("Halden Port"));
	expect([body().value, row().textContent!.includes("worked out")]).toEqual(["", false]);
	await page!.close();
	await open(start, undefined, path => path.endsWith("/read-systems") ? at(463.2) : answers(path));
	await press("Start with nothing else");
	await until(() => order().length === 1);
	expect((await kept())!.steps).toMatchObject([{ building: "coriolis", body: 7, market: "3700000031" }]);
});

test("a construction site that is the only thing there has to be named first", async () => {
	const site = { ...colonySite, identity: { ...colonySite.identity, station_name: "Orbital Construction Site: Dunmore Works" } };
	await open(start, undefined, path => path.endsWith("/read-systems") ? { systems: [{ ...colonyRecord, stations: [] }] } : path.endsWith("/commander/construction") ? { ...colonyDepot, site, sites: [site] } : answers(path));
	await until(() => text().includes("First say above which building Dunmore Works is."));
	const buttons = () => all("button").filter(one => /^(Add these|Start with)/.test(one.textContent!)) as HTMLButtonElement[];
	expect(buttons().every(({ disabled }) => disabled)).toBeTrue();
	// It is in orbit, so only what is built there is asked about.
	expect(all("[aria-label='Which building is Dunmore Works?'] option").map(({ textContent }) => textContent)).not.toContain("Refinery Hub");
	await choose("Which building is Dunmore Works?", "");
	expect(buttons().some(({ disabled }) => disabled)).toBeFalse();
	await choose("Which building is Dunmore Works?", "coriolis");
	await choose("Which body is Dunmore Works at?", "5");
	expect(text()).toContain("Dunmore Works serves this goal.");
	await press("Add these 2, Steel");
	await until(() => order().length === 3);
	expect((await kept())!.steps[0]).toMatchObject({ building: "coriolis", body: 5, market: colonySite.market_id, state: "building" });
	expect(order()[0]).toBe("Dunmore Works");
	expect(text()).not.toContain("can't be paid");
});

test("the arrow keys and a drag move a step, and the first that can't be paid is marked", async () => {
	await open("/commander?tab=colonies&plan=one", planned(newStep("civilian_outpost", 5), newStep("refinery_hub", 5), newStep("satellite", 5)));
	await until(() => order().length === 3);
	const handle = (index: number) => all("ol > li > button")[index]!;
	const key = (index: number, name: string) => act(async () => { handle(index).focus(); handle(index).dispatchEvent(new (window as never as { KeyboardEvent: typeof KeyboardEvent }).KeyboardEvent("keydown", { key: name, bubbles: true, cancelable: true })); });
	await key(1, "ArrowUp");
	expect(order()).toEqual(["Refinery Hub", "Civilian Outpost", "Satellite"]);
	expect(document.activeElement).toBe(handle(0) as never);
	expect(text()).toContain("Refinery Hub is now step 1 of 3.");
	expect(text()).toContain("Step 1 can't be paid: you lack 1 tier 2 point.");
	expect(all("ol > li").map(row => row.hasAttribute("data-stuck"))).toEqual([true, false, false]);
	await key(0, "End");
	expect(order()).toEqual(["Civilian Outpost", "Satellite", "Refinery Hub"]);
	expect(text()).not.toContain("can't be paid");

	// Rows of 60 pixels, and a pointer that goes from the third to above the first.
	all("ol > li").forEach((row, index) => { row.getBoundingClientRect = () => ({ top: 200 + index * 60, height: 60 }) as DOMRect; });
	const pointer = (type: string, clientY: number) => act(async () => { handle(2).dispatchEvent(new (window as never as { PointerEvent: typeof PointerEvent }).PointerEvent(type, { clientY, button: 0, bubbles: true })); });
	await pointer("pointerdown", 350);
	await pointer("pointermove", 205);
	expect(all("ol > li").map(row => row.dataset.drop)).toEqual(["before", undefined, undefined]);
	await pointer("pointerup", 205);
	expect(order()).toEqual(["Refinery Hub", "Civilian Outpost", "Satellite"]);
	expect((await kept())!.steps.map(({ building }) => building)).toEqual(["refinery_hub", "civilian_outpost", "satellite"]);
});

test("what stops a step is seen without opening it", async () => {
	await open("/commander?tab=colonies&plan=one", planned(newStep("civilian_outpost", 5), newStep("resort_small", 5), newStep("satellite", 5)));
	await until(() => order().length === 3);
	const row = () => all("ol > li")[1]!, words = "It needs a Satellite in the system first.";
	const seen = () => [...row().querySelectorAll("li")].filter(line => line.textContent === words && !line.closest("details:not([open])"));
	expect(seen()).toHaveLength(1);
	expect(all("ol > li")[0]!.querySelectorAll("li")).toHaveLength(0);
	await press("Tourist Settlement: Small");
	await until(() => row().querySelector("details")!.open);
	expect(seen()).toHaveLength(1);
});

test("outfitting takes one large port, and more technology is an offer", async () => {
	await open(`/commander?tab=colonies&system=${emptyColony.address}`, undefined, emptyAnswers);
	await until(() => text().includes("Then, if you like"));
	const panel = all("section").find(one => one.querySelector("h2")?.textContent === "Outfitting hub")!;
	expect([...panel.querySelectorAll("ol")].map(list => [...list.querySelectorAll("strong")].map(({ textContent }) => textContent))).toEqual([["Coriolis Starport"], ["Communications Station", "High Tech Hub", "Satellite", "Scientific Hub"]]);
	await press("Start with this one, Outfitting hub");
	await until(() => order().length === 1);
	expect(text()).toContain("Likely The only large port of a system usually opens its shipyard");
	expect(text()).toContain("With a single large port, technology counts as 35 at least.");
});

test("a text that can't be kept stays in its field, and can be tried again", async () => {
	await open("/commander?tab=colonies&plan=one", planned(newStep("civilian_outpost", 5)));
	const makeRoom = noRoom();
	await until(() => order().length === 1);
	const notes = document.querySelector<HTMLTextAreaElement>("textarea")!;
	await act(async () => {
		Object.getOwnPropertyDescriptor(Object.getPrototypeOf(notes), "value")!.set!.call(notes, "Bring steel");
		notes.dispatchEvent(new (window as never as { Event: typeof Event }).Event("input", { bubbles: true }));
	});
	// Nobody left the field. It is kept a moment after the last key.
	await until(() => text().includes("The plan for Ossa Verge isn't saved. This browser's storage is full or turned off."));
	expect(notes.value).toBe("Bring steel");
	makeRoom();
	await press("Try again");
	await until(() => !text().includes("The plan for Ossa Verge isn't saved. This browser's storage is full or turned off."));
	expect((await kept())!.notes).toBe("Bring steel");
});

test("the nearest sellers are looked up under a name that is the same in every language", async () => {
	const depot = structuredClone(colonyDepot) as { snapshot: { resources: { name: string; display_name: string }[] } };
	Object.assign(depot.snapshot.resources[0]!, { name: "steel", display_name: "Stahl" });
	await open("/commander?tab=colonies&plan=one&view=shopping", planned(newStep("civilian_surface_outpost", 5, { market: colonySite.market_id, state: "building" })), path => path.endsWith("/commander/construction") ? { ...depot, sites: [colonySite] } : answers(path));
	await until(() => text().includes("Stahl"));
	await press("Find the nearest sellers");
	await until(() => page!.sent.some(body => body.includes('"commodity":"steel"')));
	expect(page!.sent.join()).not.toContain("Stahl");
});

test("the list of buildings says what speaks against each, and adds one at the chosen body", async () => {
	await open("/commander?tab=colonies&plan=one&add=7", planned(newStep("civilian_outpost", 5)));
	await until(() => text().includes("Build at body 3"));
	const card = (name: string) => all("section > ul > li").find(one => one.querySelector("h4")!.textContent === name)!;
	expect(card("Refinery Hub").textContent).toContain("ships can't land on Ossa Verge 3");
	expect(card("Refinery Hub").querySelector("button")!.disabled).toBeTrue();
	expect(card("Coriolis Starport").textContent).toContain("You lack 2 tier 2 points at this step.");
	expect(card("Military Installation").textContent).toContain("It needs a military settlement in the system first.");
	await act(async () => card("Space Farm").querySelector("button")!.click());
	expect(text()).toContain("Space Farm is now step 2.");
	expect((await kept())!.steps.at(-1)).toMatchObject({ building: "space_farm", body: 7, state: "planned" });
	await press("Done");
	await until(() => order().length === 2);
});

test("what the player enters about a body counts, and can be taken back", async () => {
	await open("/commander?tab=colonies&plan=one&view=bodies", planned(newStep("civilian_outpost", 5)));
	await until(() => all("details summary").some(one => one.textContent === "Enter its building sites"));
	await choose("Sites in orbit", "1");
	const noted = (await kept())!.bodies;
	expect(noted).toEqual([{ id: 0, orbit: 1 }]);
	await choose("Sites in orbit", "999");
	expect((await kept())!.bodies).toEqual(noted);
	await choose("Sites in orbit", "");
	expect((await kept())!.bodies).toEqual([]);
	// A body that nobody scanned is not called one without life.
	expect(text()).toContain("Reported: nobody knows.");
	// Ships can't land on an Earth-like world, so nothing about its ground is asked.
	const asked = (body: string) => [...all("li").findLast(one => one.querySelector("strong")?.textContent === body)!.querySelector("details")!.querySelectorAll("label")].map(label => label.textContent);
	expect([asked("2").includes("Life on it"), asked("3").some(label => /Life|Geological|ground/.test(label!))]).toEqual([true, false]);
});

test("a port shows its economies with the reasons", async () => {
	await open("/commander?tab=colonies&plan=one&view=economies", planned(newStep("civilian_surface_outpost", 5), newStep("refinery_hub", 5), newStep("satellite", null)));
	await until(() => text().includes("Will likely sell"));
	expect(all("[role=meter]").map(one => [one.getAttribute("aria-label"), one.getAttribute("aria-valuetext")])).toEqual([["Refinery", "2.6, 100%"]]);
	expect(text()).toContain("Strong link from Refinery Hub+0.8");
	expect(text()).toContain("One building has no body yet");
	expect(text()).toContain("CMM Composite");
});

test("a construction site becomes a step, and its own list replaces the usual amounts", async () => {
	await open("/commander?tab=colonies&plan=one", planned(newStep("civilian_outpost", 5, { state: "built" }), newStep("civilian_surface_outpost", 5)));
	await until(() => text().includes("Dunmore Works"));
	const { id } = (await kept())!.steps[1]!;
	await choose("Which building is Dunmore Works?", `step ${id}`);
	expect((await kept())!.steps[1]).toMatchObject({ market: colonySite.market_id, state: "building" });
	await until(() => text().includes("Under construction"));
	await press("Shopping list");
	await until(() => text().includes("From the construction site itself"));
	expect(text()).toContain("16,059 t");
	await choose("Cargo space", "100");
	expect(text()).toContain("Trips161");
	await press("Find the nearest sellers");
	await until(() => all("a").filter(one => one.textContent === "Calloway Dock").length === 6);
	expect(text()).toContain("Velloran Reach, 21.4 ly, 41,306 t in stock");
	await act(async () => all("[aria-label='Copy the list as text']")[0]!.click());
	expect(page!.copied.at(-1)).toStartWith("Ossa Verge: Civilian Planetary Outpost\n5,802 t Titanium\n5,579 t CMM Composite\n");
});

test("a station that stands already can be added, and comes before what is planned", async () => {
	await open("/commander?tab=colonies&plan=one", planned(newStep("satellite", 5)));
	await press("Add Calder Reach");
	expect((await kept())!.steps).toMatchObject([{ building: "civilian_outpost", body: 5, name: "Calder Reach", market: "3700000021", state: "built" }, { building: "satellite" }]);
	expect(text()).not.toContain("Nyx Anchorage");
});

test("the list shows plans and construction sites, and a plan can be deleted", async () => {
	await open("/commander?tab=colonies", planned(newStep("satellite", 5)));
	await until(() => text().includes("Dunmore Works"));
	expect(text()).toContain("0 of 1 building done");
	expect(text()).toContain("16,059 t left");
	await press("Open its plan");
	await until(() => order().length === 1);
	await press("Delete this plan");
	await until(() => text().includes("No plans yet"));
	expect(await kept()).toBeUndefined();
	expect(text()).toContain("The plan for Ossa Verge is deleted.");
	await press("Undo");
	await until(() => text().includes("0 of 1 building done"));
	expect(await kept()).toMatchObject({ id: "one", steps: [{ building: "satellite" }] });
	expect(text()).not.toContain("is deleted");
});

test("a plan stays usable without the system, and a change that can't be saved can be taken back", async () => {
	await open("/commander?tab=colonies&plan=one", planned(newStep("civilian_outpost", 5)), path => path.endsWith("/read-systems") ? undefined : answers(path));
	await until(() => text().includes("could not be loaded, so the plan can't check what fits") && order().length === 1);
	noRoom();
	await press("Civilian Outpost");
	await press("Remove from the plan");
	await until(() => text().includes("isn't saved."));
	expect(order()).toHaveLength(0);
	await press("Undo my changes");
	await until(() => order().length === 1);
	expect(text()).not.toContain("isn't saved");
});

test("two changes at the same moment both count", async () => {
	await open("/commander?tab=colonies&plan=one", planned(newStep("civilian_outpost", 5), newStep("satellite", 5)));
	await until(() => order().length === 2);
	const notes = document.querySelector<HTMLTextAreaElement>("textarea")!, handle = all("[data-handle]")[1]!;
	// A tap on a touch screen leaves one field and presses the next button before the page is drawn again.
	await act(async () => {
		notes.focus();
		Object.getOwnPropertyDescriptor(Object.getPrototypeOf(notes), "value")!.set!.call(notes, "Bring steel");
		notes.dispatchEvent(new (window as never as { Event: typeof Event }).Event("input", { bubbles: true }));
		notes.blur();
		handle.dispatchEvent(new (window as never as { KeyboardEvent: typeof KeyboardEvent }).KeyboardEvent("keydown", { key: "ArrowUp", bubbles: true }));
	});
	expect(await kept()).toMatchObject({ notes: "Bring steel", steps: [{ building: "satellite" }, { building: "civilian_outpost" }] });
});

test("links that lead nowhere say so", async () => {
	await open("/commander?tab=colonies&plan=gone");
	await until(() => text().includes("That plan is not here any more."));
	await act(async () => { await page!.router.navigate({ to: "/commander", search: { tab: "colonies", system: "Ossa" } as never }); });
	await until(() => text().includes("That link names no system."));
});
