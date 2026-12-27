/** A trip whose aim changes on the way, and its trail in the panel, on the map and on the Commander page. */
import { expect, test } from "bun:test";
import { projection } from "../src/next/explorer/camera";
import { drawRoute } from "../src/next/explorer/expedition/draw";
import { expeditionsPath, placeOf, routeOf, stopsLeft, stopWord, type ExpeditionsFeed, type TrailStep } from "../src/next/explorer/expedition/progress";
import { awayText, foundText, isGood, legText, playedText, stepText, todoText, tripTitle, wayBack } from "../src/next/explorer/expedition/trail";
import { activeExpedition, changedExpedition, changedTrail, noExpeditions, pastExpeditions } from "./expedition-progress-fixtures";
import { buildPyramid } from "./explorer-fixtures";
import { explorer, fixtureSystems } from "./explorer-page";
import { openCommander } from "./commander-page";

type Options = Partial<Parameters<typeof explorer>[1]>;
type Page = Parameters<Parameters<typeof explorer>[2]>[0];
const trip = changedExpedition.selected!, id = trip.id;

async function opened(options: Options, scenario: (page: Page & { panel: () => Element | undefined; button: (label: string) => HTMLButtonElement; changes: Record<string, unknown>[] }) => Promise<void>, at = "/explorer?m=2d&t=30,0,30&d=110&trip=open") {
	const changes: Record<string, unknown>[] = [];
	await explorer(at, {
		explorer: { status: "available", pyramid: buildPyramid(fixtureSystems) }, maintain: true, trail: () => Response.json(changedTrail),
		expeditions: (_, body) => { if (body) changes.push(body); return Response.json(changedExpedition); }, ...options,
	}, async page => {
		const panel = () => page.all("h2").find(({ textContent }) => textContent === "Expedition")?.closest("section") ?? undefined;
		await page.waitFor(panel);
		await scenario({ ...page, panel, changes, button: label => page.all("button").find(button => (button.getAttribute("aria-label") ?? button.textContent)?.startsWith(label)) as HTMLButtonElement });
	});
}

test("a new aim leaves the old stops out, and the next stop comes from the new leg", () => {
	expect(trip.legs.map(legText)).toEqual(["Payday, 4 jumps, about 3.6M Cr", "First Light, 2 jumps, about 9.5M Cr"]);
	expect(trip.stops.map(stop => `${stop.leg} ${stop.name} ${stopWord(stop)}`)).toEqual([
		"0 Synthuea North 1 done", "0 Synthuea North 2 left out", "0 Synthuea East 1 honked", "0 Synthuea East 2 left out", "0 Synthuea East 3 left out", "1 Synthuea Bend 5 not visited", "1 Synthuea Start not visited",
	]);
	const left = stopsLeft(trip);
	expect(left.map(({ name }) => name)).toEqual(["Synthuea Bend 5", "Synthuea Start"]);
	expect(awayText(trip, left[0])).toBe("20.6 ly away");
	expect(awayText({ place: { ...trip.place!, address: left[0].address! } }, left[0])).toBe("You are here");
	expect(todoText(left[0])).toBe("Honk, then find every body. Planned for: no record of how many bodies there are.");
	expect(todoText(trip.stops[2])).toBe("Honked. 10 bodies left to find.");
	// The plan begins where the commander is, and has nothing of the earlier leg.
	const route = routeOf(trip);
	expect(route.start).toEqual({ x: 38, y: 2, z: 47 });
	expect(route.legs.map(({ to }) => to.position)).toEqual(left.map(placeOf));
	expect(route.marks.map(({ label }) => label)).toEqual(["Stop 1 · not visited", "Return · not visited"]);
	expect(tripTitle({ ...trip, stops: 0, first_stop: null, last_stop: null })).toBe("Payday, then First Light");
});

test("a trail says what was found, and leads back through each system once", () => {
	const { steps } = changedTrail;
	expect(stepText(steps[2])).toEqual([]);
	expect(stepText(steps[5])).toEqual(["honked, 1 body"]);
	expect(stepText(steps[6])).toEqual(["2 of 7 bodies scanned (1 undiscovered)", "1 planet mapped (1 not mapped before)"]);
	expect(stepText(steps[7])).toEqual(["1 of 9 bodies scanned (1 undiscovered)", "walked on 1 body (1 without footprints before)", "2 samples"]);
	expect(foundText({ bodies: 0, mapped: 0 })).toEqual([]);
	expect(steps.map(isGood)).toEqual([false, true, false, false, false, false, true, true]);
	expect([0, 59, 600, 3600, 3900].map(playedText)).toEqual(["under a minute", "under a minute", "10 min", "1 h", "1 h 5 min"]);

	const back = wayBack(steps, "90000000504", 64);
	expect(back.map(({ name }) => name)).toEqual(["Synthuea Bend 3", "Synthuea Bend 2", "Synthuea East 1", "Synthuea Bend 1", "Synthuea North 1", "Synthuea Start"]);
	expect(back[0]).toEqual({ kind: "waypoint", address: "90000000503", name: "Synthuea Bend 3", position_ly: [52, 6, 31] });
	expect(wayBack(steps, undefined, 2).map(({ name }) => name)).toEqual(["Synthuea Bend 4", "Synthuea Bend 3"]);
	expect(wayBack([{ address: "7", leg: 0, by: "jump" }], undefined, 64)).toEqual([]);
});

test("the map draws where the commander went, and only there", () => {
	const drawn: { line: number; dash: number[]; alpha: number; color: string }[] = [];
	let lines = 0, dash: number[] = [];
	const ctx = {
		beginPath: () => { lines = 0; }, moveTo: () => {}, lineTo: () => { lines++; }, arc: () => {}, fill: () => {}, setLineDash: (next: number[]) => { dash = next; }, globalAlpha: 1, strokeStyle: "",
		stroke() { if (lines) drawn.push({ line: lines, dash, alpha: this.globalAlpha, color: this.strokeStyle }); },
	};
	const at = (x: number, by: TrailStep["by"], more: Partial<TrailStep> = {}): TrailStep => ({ address: String(x), leg: 0, by, position_ly: [x, 0, 0], ...more });
	const view = projection({ mode: "2d", distance: 100, yaw: 0, pitch: 0, target: { x: 20, y: 0, z: 0 } }, { width: 800, height: 600 });
	const draw = (trail: TrailStep[]) => {
		drawn.length = 0;
		const marks = drawRoute(ctx as unknown as CanvasRenderingContext2D, view, { legs: [], marks: [], trail });
		return { marks, lines: drawn.filter(({ color }) => color !== "#050403") };
	};
	const { marks, lines: seen } = draw([at(0, "began"), at(10, "jump", { credits: 2_000_000 }), at(20, "other"), at(30, "began"), at(40, "jump")]);
	expect(seen.map(({ line, dash }) => [line, dash.length > 0])).toEqual([[1, false], [1, true], [1, false]]);
	expect(seen[0].alpha).toBeLessThan(seen[2].alpha);
	// What was good is on top, and a press finds it first.
	expect(marks.map(({ address }) => address)).toEqual(["0", "20", "30", "40", "10"]);
	// A gap in what is known makes no line across it.
	expect(draw([at(0, "began"), { address: "9", leg: 0, by: "jump" }, at(20, "jump")]).lines).toEqual([]);
	// Systems that are nearly at one point share a mark.
	expect(draw(Array.from({ length: 50 }, (_, i) => at(20 + i / 1000, "jump"))).marks.length).toBeLessThan(3);
});

test("the panel has the next stop first, then what the trip brought and its trail", async () => {
	await opened({}, async ({ panel, waitFor, all, click, search, fetched }) => {
		await waitFor(() => panel()!.querySelector("ol[aria-label^=Trail]"));
		const said = panel()!.textContent!, order = ["0 of 2 stops done · 2 left", "Next stop · 20.6 ly away", "Synthuea Bend 5", "Then Synthuea Start", "Change aim", "So far", "13M Cr", "Not sold yet", "Payday, 4 jumps", "First Light, 2 jumps", "Trail", "Synthuea Bend 4", "Stops in order", "Compared with the public records", "Finish"];
		let from = 0;
		for (const part of order) {
			const at = said.indexOf(part, from);
			expect([part, at >= from]).toEqual([part, true]);
			from = at;
		}
		expect(said).toContain("3 left out when the aim changed");
		const names = [...panel()!.querySelectorAll("ol[aria-label^=Trail] > li")].map(row => row.querySelector("button")?.textContent ?? row.textContent);
		expect(names).toEqual(["First Light", "Synthuea Bend 4", "Synthuea Bend 3", "Synthuea Bend 2", "Payday", "Synthuea Bend 2", "Synthuea East 1", "Synthuea Bend 1", "Synthuea North 1", "Synthuea Start"]);
		expect(fetched.filter(({ path }) => path.includes("/trail")).map(({ path }) => path)).toEqual([`/v1/dashboard/commander/expeditions/trail?expedition=${id}`]);
		await click(all("ol[aria-label^=Trail] button").find(({ textContent }) => textContent === "Synthuea East 1")!);
		expect(search().system).toBe("90000000201");
		// The button of the toolbar closes it, and a reload doesn't bring it back.
		const toggle = all(".explorer-toolbar > button").find(button => button.getAttribute("aria-label") === "Expedition")!;
		expect(toggle.getAttribute("aria-pressed")).toBe("true");
		await click(toggle);
		expect(panel()).toBeUndefined();
		expect(search().trip).toBeUndefined();
	});
});

test("the aim changes with one press, with or without the stops that are left", async () => {
	await opened({}, async ({ button, click, changes, panel, waitFor }) => {
		await waitFor(() => button("Change aim"));
		await click(button("Change aim"));
		expect(panel()!.textContent).toContain("The 2 stops that are left will be left out.");
		await click(button("Payday"));
		await waitFor(() => changes.length === 1 && !button("Scenic Route"));
		expect(changes[0]).toEqual({ action: "change_aim", expedition: id, aim: "payday", keep: false });
		await click(button("Change aim"));
		await click(panel()!.querySelector("input[type=checkbox]")!);
		await click(button("Free flight"));
		await waitFor(() => changes.length === 2);
		expect(changes[1]).toEqual({ action: "change_aim", expedition: id, aim: "free", keep: true });
	});
});

test("a stop is added from the map, skipped, and the trail leads back", async () => {
	await opened({ readSystems: () => Response.json({ systems: [] }) }, async ({ button, click, changes, panel, waitFor, all }) => {
		await waitFor(() => button("Add a stop") && button("Back the way I came"));
		await click(button("Add a stop"));
		expect(panel()!.textContent).toContain("Select a system on the map");
		await click(all("ol[aria-label^=Trail] button").find(({ textContent }) => textContent === "Synthuea East 1")!);
		await waitFor(() => button("Go there next"));
		await click(button("Go there next"));
		await waitFor(() => changes.length === 1);
		expect(changes[0]).toEqual({ action: "add_stops", expedition: id, next: true, stops: [{ kind: "lead", address: "90000000201", name: expect.any(String), position_ly: [36, 0, 0] }] });

		await click(button("Skip Synthuea Bend 5"));
		await waitFor(() => changes.length === 2);
		expect(changes[1]).toEqual({ action: "skip", expedition: id, stop: 5, name: "Synthuea Bend 5", skipped: true });

		await click(button("Back the way I came"));
		expect(panel()!.textContent).toContain("6 stops, from Synthuea Bend 3 back to Synthuea Start. They replace the 2 stops that you have left.");
		await click(button("Go back this way"));
		await waitFor(() => changes.length === 3);
		expect(changes[2]).toMatchObject({ action: "change_aim", expedition: id, aim: "first_light" });
		expect((changes[2].stops as { name: string }[]).map(({ name }) => name)).toEqual(wayBack(changedTrail.steps, "90000000504", 64).map(({ name }) => name));
	});
});

test("a trip starts without a stop, and the refusal of a change is said", async () => {
	let kept: ExpeditionsFeed = noExpeditions, refuse: string | undefined;
	const changes: unknown[] = [];
	await opened({
		expeditions: (_, body) => {
			if (!body) return Response.json(kept);
			changes.push(body);
			if (refuse) return Response.json({ error: refuse }, { status: 409 });
			return Response.json(kept = changedExpedition);
		},
	}, async ({ button, click, panel, waitFor }) => {
		await waitFor(() => button("Payday"));
		await click(button("Payday"));
		await waitFor(() => panel()!.textContent!.includes("Next stop"));
		expect(changes).toEqual([{ action: "start", aim: "payday" }]);
		refuse = "expedition_full";
		await click(button("Change aim"));
		await click(button("Survey"));
		await waitFor(() => panel()!.querySelector("[role=alert]"));
		expect(panel()!.querySelector("[role=alert]")!.textContent).toContain("no room for more stops");
	});
});

test("who may not change a trip still sees all of it, and a trail that cannot be read is no empty one", async () => {
	await opened({ maintain: false, trail: () => new Response(null, { status: 500 }) }, async ({ button, panel, waitFor }) => {
		await waitFor(() => panel()!.textContent!.includes("The trail could not be read."));
		expect(panel()!.textContent).toContain("Next stop");
		for (const label of ["Change aim", "Add a stop", "Skip", "Back the way", "Finish"]) expect(button(label)).toBeUndefined();
	});
	await opened({ maintain: false, expeditions: () => Response.json(noExpeditions) }, async ({ button, panel, waitFor }) => {
		await waitFor(() => panel()!.textContent!.includes("Nothing is under way."));
		expect(button("Payday")).toBeUndefined();
	});
});

test("the trail of another trip never shows", async () => {
	await opened({ expeditions: () => Response.json(activeExpedition) }, async ({ panel, waitFor, fetched }) => {
		await waitFor(() => fetched.some(({ path }) => path.includes("/trail")));
		await Bun.sleep(20);
		expect(panel()!.textContent).not.toContain("Synthuea Bend");
	});
	expect(pastExpeditions.selected).toBeNull();
});

test("Commander, Travel has the next stop and opens the trip on the map", async () => {
	const at = "/commander?tab=travel";
	const page = await openCommander(at, undefined, undefined, path => path === expeditionsPath ? changedExpedition : undefined);
	try {
		await page.until(() => page.text().includes("Open your trip"));
		expect(page.text()).toContain("Payday, 4 jumps, about 3.6M Cr; then First Light, 2 jumps, about 9.5M Cr");
		expect(page.text()).toContain("Next: Synthuea Bend 5");
		const link = [...page.window.document.querySelectorAll("a")].find(({ textContent }) => textContent === "Open your trip")!;
		expect(link.getAttribute("href")).toBe("/explorer?trip=open");
	} finally { await page.close(); }
});
