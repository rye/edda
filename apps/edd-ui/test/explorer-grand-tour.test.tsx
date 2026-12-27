/** The planner of a Grand Tour: its form, what it asks the server, how a plan is changed, and how it becomes a trip. */
import { expect, test } from "bun:test";
import { act } from "react";
import { type GrandTour, bodyName, fullRange, minutesLeft, noEdits, readTour, taskReason, tourRoute, tourStops, usualTour, type Task } from "../src/next/explorer/expedition/tour";
import { tourStatus } from "../src/next/explorer/expedition/tour-result";
import { todoText } from "../src/next/explorer/expedition/trail";
import type { ExpeditionsFeed } from "../src/next/explorer/expedition/progress";
import { changedExpedition, changedTrail, noExpeditions } from "./expedition-progress-fixtures";
import { buildPyramid } from "./explorer-fixtures";
import { explorer, fixtureSystems } from "./explorer-page";
import { tourAnswer, tourStart } from "./tour-fixtures";

type Options = Partial<Parameters<typeof explorer>[1]>;
type Page = Parameters<Parameters<typeof explorer>[2]>[0];
type Asked = Record<string, unknown> & { rules: Record<string, unknown>; stops: { address: string; pinned: boolean }[]; dropped: string[] };
const [first, second, third] = ["90000001001", "90000001002", "90000001003"];
const loadout = { max_jump_range_ly: 60, unladen_mass: 400, fuel_capacity_main: 32 };

interface Panel extends Page {
	asked: Asked[]; changes: Record<string, unknown>[]; panel: () => Element; status: () => string; stops: () => string[];
	button: (label: string) => HTMLButtonElement; field: (label: string) => HTMLInputElement; plan: () => Promise<void>;
}
async function opened(options: Options, scenario: (page: Panel) => Promise<void>, at = "/explorer?m=2d&t=30,0,20&d=260&trip=plan") {
	const asked: Asked[] = [], changes: Record<string, unknown>[] = [], { tour = body => Response.json(tourAnswer(body)), ...others } = options;
	await explorer(at, {
		explorer: { status: "available", pyramid: buildPyramid(fixtureSystems) }, maintain: true, trail: () => Response.json(changedTrail),
		commander: () => ({ confirmed_location: { system_name: tourStart.name, system_address: tourStart.address, star_pos_ly: tourStart.at, observation: { observed_at: "2026-12-01T00:00:00Z" } } }),
		ships: () => ({ page: { total: 1, next_offset: null, rows: [{ ship_id: "7", active: true, name: "Slow Tuesday", ship_type: "type9", ship_type_name: null, loadout }] } }),
		expeditions: (_, body) => { if (body) changes.push(body); return Response.json(body ? changedExpedition : noExpeditions); },
		tour: (body, signal) => { asked.push(body as Asked); return tour(body, signal); }, ...others,
	}, async page => {
		const panel = () => page.all("h2").find(({ textContent }) => textContent === "Grand Tour")?.closest("section")!;
		const field = (label: string) => page.window.document.getElementById([...panel().querySelectorAll("label")].find(({ textContent }) => textContent === label)!.getAttribute("for")!) as unknown as HTMLInputElement;
		const status = () => panel().querySelector("[role=status]")!.textContent!;
		await page.waitFor(panel);
		await page.waitFor(() => panel().textContent!.includes("Your last confirmed position"));
		await scenario({
			...page, asked, changes, panel, field, status,
			button: label => [...panel().querySelectorAll("button")].find(button => (button.getAttribute("aria-label") ?? button.textContent)?.startsWith(label)) as HTMLButtonElement,
			stops: () => [...panel().querySelectorAll("ol[aria-label='Stops of the tour'] > li")].map(stop => stop.querySelector("button")!.textContent!),
			plan: async () => {
				await act(async () => { panel().querySelector("form")!.dispatchEvent(new page.window.Event("submit", { bubbles: true, cancelable: true }) as unknown as Event); });
				await page.waitFor(() => panel().getAttribute("aria-busy") === "false");
			},
		});
	});
}

test("the range of a full tank is worked out from what the game writes, or not at all", () => {
	expect(fullRange(loadout)).toBe(55.5);
	expect(fullRange({ ...loadout, max_jump_range_ly: "60" })).toBe(55.5);
	for (const lacks of [null, undefined, { ...loadout, unladen_mass: null }, { ...loadout, max_jump_range_ly: null }]) expect(fullRange(lacks)).toBeUndefined();
	expect(minutesLeft({ minutes: 120, played_seconds: 3000 })).toBe(70);
	expect(minutesLeft({ minutes: 30, played_seconds: 3000 })).toBe(0);
	expect(minutesLeft({ minutes: null, played_seconds: 3000 })).toBeUndefined();
});

test("each aim asks only for what it can use, and says what is missing", () => {
	const place = { address: "5", name: "Synthuea Far", position: { x: 1, y: 2, z: 3 } };
	const read = (form: Partial<typeof usualTour>, to?: typeof place) => readTour({ ...usualTour, ...form }, "30", "commander", to, noEdits);
	const body = (answer: ReturnType<typeof readTour>) => "request" in answer ? answer.request.body! : answer.problems;
	expect(body(read({}))).toEqual({
		aim: "payday", minutes: 120, sell: true, max_arrival_ls: 10000, stops: [], dropped: [],
		rules: { jump_range_ly: 30, scoopable_every: 4, avoid_remnants: true, neutron_boost: false, white_dwarf_boost: false },
	});
	expect(body(read({}, place))).toMatchObject({ to_system: "5" });
	expect(body(read({}, place))).not.toHaveProperty("sell");
	expect(body(read({ aim: "first_light", look: "footfalls", scoop: "" }))).toMatchObject({ look_for: "footfalls", sell: false });
	expect(body(read({ aim: "scenic_route" }))).toEqual({ to: "Choose where you want to go." });
	expect(body(read({ aim: "scenic_route", minutes: "" }, place))).toMatchObject({ extra_jumps: 10 });
	expect(body(read({ minutes: "" }))).toEqual({ minutes: "Enter the minutes to play." });
	expect(body(read({ minutes: "9" }))).toEqual({ minutes: "Enter a whole number from 10 to 1,440." });
	expect(body(readTour(usualTour, "", undefined, undefined, noEdits))).toEqual({ range: "Enter a jump range.", from: "Choose a system on the map to start from." });
});

test("a plan never promises a first, and becomes stops that say what to do", () => {
	const light = tourAnswer({ aim: "first_light", minutes: 60 }), pay = tourAnswer({ aim: "payday", minutes: 60, sell: true });
	const reasons = light.stops.flatMap(({ tasks }) => tasks.map(taskReason));
	expect(reasons[0]).toBe("9 of 14 bodies are missing from the public records");
	expect(reasons[1]).toBe("Known only from plotted routes, with no report from there");
	expect(reasons[2]).toContain("reported without footprints");
	expect(reasons.join()).not.toMatch(/undiscovered|will be|guarantee/i);
	expect(bodyName({ body: "Synthuea A 3 b", body_id: "9" }, "Synthuea A")).toBe("planet 3 b");
	expect(bodyName({ body: null, body_id: "9" }, "Synthuea A")).toBe("body 9");

	// Only a system where every body is to be found is a stop that counts them.
	expect(tourStops(light).map(({ kind }) => kind)).toEqual(["lead", "lead", "waypoint"]);
	const stops = tourStops(pay);
	expect(stops.map(({ kind }) => kind)).toEqual(["waypoint", "waypoint", "waypoint", "waypoint"]);
	expect(stops[0].note).toStartWith("Scan and map planet 3 (Water world · about 2.8M Cr");
	expect(stops.at(-1)!.note).toBe("Sell your data at Calloway Dock");
	const stop = changedExpedition.selected!.stops[0];
	expect(todoText({ ...stop, kind: "waypoint", note: stops.at(-1)!.note! })).toBe("Sell your data at Calloway Dock.");
	const [lead] = tourStops(tourAnswer({ aim: "first_light" }));
	expect([lead.kind, lead.note]).toEqual(["lead", "9 of 14 bodies are missing from the public records"]);
	const many = { ...pay.stops[0], tasks: Array.from({ length: 12 }, (): Task => pay.stops[0].tasks[0]) };
	expect(tourStops({ ...pay, stops: [many] })[0].note!.length).toBe(500);

	// A leg without a route is a broken line.
	const route = tourRoute({ ...pay, stops: [pay.stops[0], { ...pay.stops[1], route: null }] });
	expect(route.legs.map(({ unverified }) => unverified)).toEqual([false, false, true]);
	expect(tourStatus({ ...pay, stops: [], is_out_of_range: true })).toBe("No route was found with this jump range.");
	expect(tourStatus({ ...pay, stops: [], choices: 0 })).toBe("Nothing new to do was found near there.");
	expect(tourStatus({ ...pay, stops: [] })).toBe("Nothing fits into that.");
	expect(tourStatus({ ...pay, stops: [], choices: 0, is_best_so_far: true })).toBe("The search stopped before it found a tour.");
});

test("a player plans, pins, drops and moves stops, and each change asks for a new plan", async () => {
	await opened({}, async ({ panel, field, button, plan, asked, stops, status, click, setRange, waitFor }) => {
		await waitFor(() => field("Jump range, ly").value === "55.5");
		expect(panel().textContent).toContain("Worked out for Slow Tuesday with a full tank");
		await setRange(field("Time to play, minutes"), "90");
		await plan();
		expect(asked[0]).toMatchObject({ aim: "payday", minutes: 90, sell: true, stops: [], dropped: [], rules: { jump_range_ly: 55.5 } });
		expect(asked[0]).not.toHaveProperty("from_system");
		expect(stops()).toEqual(["1. Synthuea KL-3 d9", "2. Synthuea KL-3 d14", "3. Veyrith Sector QT-R b4-1", "4. Port Meridian"]);
		expect(status()).toStartWith("3 stops · ");
		const said = panel().textContent!;
		for (const part of ["Start this tour", "Scan and map planet 3", "gives fuel", "Sell your data at Calloway Dock", "Your pace, from 214 times", "A guess", "Of the 1 h 30 min that you have, 9 min are kept free"]) expect(said).toContain(part);

		// A pin alone changes nothing yet.
		await click(button("Pin Veyrith"));
		expect(button("Pin Veyrith").getAttribute("aria-pressed")).toBe("true");
		expect(asked).toHaveLength(1);
		await click(button("Drop Synthuea KL-3 d14"));
		await waitFor(() => asked.length === 2 && panel().getAttribute("aria-busy") === "false");
		expect([asked[1].stops, asked[1].dropped]).toEqual([[{ address: third, pinned: true }], [second]]);
		expect(stops()).toHaveLength(3);

		// The first can't come earlier, and a move keeps the whole order.
		await click(button("Earlier Veyrith"));
		expect(asked).toHaveLength(2);
		await click(button("Later Veyrith"));
		await waitFor(() => asked.length === 3 && panel().getAttribute("aria-busy") === "false");
		expect(asked[2].stops).toEqual([{ address: first, pinned: false }, { address: third, pinned: true }]);
		await click(button("Allow Synthuea KL-3 d14 again"));
		await plan();
		expect([asked[3].stops, asked[3].dropped]).toEqual([[{ address: third, pinned: true }], []]);
	});
});

test("somebody can cancel, and the plan from before stays", async () => {
	let slow = false, given: AbortSignal | undefined;
	await opened({ tour: (body, signal) => slow ? new Promise((_, refuse) => { given = signal; signal.addEventListener("abort", () => refuse(signal.reason)); }) : Response.json(tourAnswer(body)) }, async ({ panel, button, plan, stops, status, click, waitFor }) => {
		await plan();
		slow = true;
		await click(button("Drop Synthuea KL-3 d9"));
		await waitFor(() => given);
		expect(status()).toStartWith("Looking for the best tour.");
		expect(button("Start this tour")).toBeUndefined();
		await click(button("Cancel"));
		await waitFor(() => panel().getAttribute("aria-busy") === "false");
		expect(given!.aborted).toBe(true);
		expect(status()).toStartWith("3 stops");
		expect(stops()).toHaveLength(4);
	});
});

test("what went wrong is said in plain words", async () => {
	for (const [error, code, words] of [["grand_tour_busy", 503, "Another tour is being planned"], ["galaxy_query_timeout", 503, "took too long"], ["center_unavailable", 409, "Your position is unknown"]] as const)
		await opened({ tour: () => Response.json({ error }, { status: code }) }, async ({ plan, status, stops }) => {
			await plan();
			expect(status()).toContain(words);
			expect(stops()).toEqual([]);
		});
});

test("a plan that has a problem says which one", async () => {
	for (const [change, words] of [
		[{ is_over: true }, "The way there alone takes more time than you have."],
		[{ stops: [], choices: 0, is_best_so_far: true }, "There was more to look at than one search can."],
		[{ stops: [], is_out_of_range: true }, "Try a longer range or boosts, or go another way."],
	] as const)
		await opened({ tour: body => Response.json(tourAnswer(body, change as Partial<GrandTour>)) }, async ({ panel, plan }) => {
			await plan();
			expect(panel().textContent).toContain(words);
		});
});

test("a tour becomes a trip with its time, or the next leg of the one that goes on", async () => {
	await opened({}, async ({ plan, button, click, changes, waitFor, all }) => {
		await plan();
		await click(button("Start this tour"));
		await waitFor(() => all("h2").some(({ textContent }) => textContent === "Expedition"));
		expect(changes[0]).toMatchObject({ action: "start", aim: "payday", minutes: 120 });
		expect((changes[0].stops as unknown[]).length).toBe(4);
	});
	// Fifty of ninety minutes are played.
	const selected = changedExpedition.selected!, legs = selected.legs.map((leg, i) => i === selected.legs.length - 1 ? { ...leg, minutes: 90, played_seconds: 3000 } : leg);
	const active: ExpeditionsFeed = { ...changedExpedition, selected: { ...selected, legs } }, changes: Record<string, unknown>[] = [];
	await opened({ expeditions: (_, body) => { if (body) changes.push(body); return Response.json(active); } }, async ({ plan, field, asked, button, click, waitFor, panel }) => {
		await waitFor(() => field("Time to play, minutes").value === "40");
		expect(panel().textContent).toContain("What is left of the 1 h 30 min that you planned.");
		await plan();
		expect(asked[0].minutes).toBe(40);
		await click(button("Go on with this tour"));
		await waitFor(() => changes.length);
		expect(changes[0]).toMatchObject({ action: "change_aim", expedition: selected.id, aim: "payday", minutes: 40 });
	});
});

test("only an administrator can start one, and Escape closes the planner", async () => {
	await opened({ maintain: false }, async ({ plan, button, panel, key, search }) => {
		await plan();
		expect(button("Start this tour").disabled).toBe(true);
		expect(panel().textContent).toContain("Only an administrator can start an expedition.");
		await key("Escape");
		expect(panel()).toBeUndefined();
		expect(search().trip).toBeUndefined();
	});
});
