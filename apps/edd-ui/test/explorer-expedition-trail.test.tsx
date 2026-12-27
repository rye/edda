/** A trip whose aim changes on the way, and its trail in the panel, on the map and on the Commander page. */
import { expect, test } from "bun:test";
import { projection } from "../src/next/explorer/camera";
import { drawRoute } from "../src/next/explorer/expedition/draw";
import { expeditionsPath, joinTrail, placeOf, routeOf, stopsLeft, stopWord, type ExpeditionsFeed, type TrailFeed, type TrailStep } from "../src/next/explorer/expedition/progress";
import { awayText, foundText, isGood, legText, playedText, stepText, todoText, tripTitle, wayBack } from "../src/next/explorer/expedition/trail";
import { activeExpedition, changedExpedition, changedTrail, noExpeditions, pastExpeditions } from "./expedition-progress-fixtures";
import { buildPyramid } from "./explorer-fixtures";
import { explorer, fixtureSystems } from "./explorer-page";
import { openCommander } from "./commander-page";

type Options = Partial<Parameters<typeof explorer>[1]>;
type Page = Parameters<Parameters<typeof explorer>[2]>[0];
const trip = changedExpedition.selected!, id = trip.id;

/** A change without its ID, which is a new one each time. */
function withoutId({ request_id, ...rest }: Record<string, unknown>) {
	expect(request_id).toMatch(/^[0-9a-f]{32}$/);
	return rest;
}

async function opened(options: Options, scenario: (page: Page & { panel: () => Element | undefined; button: (label: string) => HTMLButtonElement; changes: Record<string, unknown>[] }) => Promise<void>, at = "/explorer?m=2d&t=30,0,30&d=110&trip=open") {
	const changes: Record<string, unknown>[] = [];
	await explorer(at, {
		explorer: { status: "available", pyramid: buildPyramid(fixtureSystems) }, maintain: true, trail: () => Response.json(changedTrail),
		expeditions: (_, body) => { if (body) changes.push(withoutId(body)); return Response.json(changedExpedition); }, ...options,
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

test("the way back goes on toward the start, also when a part of it was flown already", () => {
	const at = (n: number): TrailStep => ({ address: String(n), leg: 0, by: "jump", position_ly: [n, 0, 0] });
	const out = Array.from({ length: 200 }, (_, i) => at(i + 1));
	const numbers = (steps: TrailStep[]) => wayBack(steps, steps.at(-1)!.address, 64).map(({ address }) => Number(address));
	const first = numbers(out);
	expect([first[0], first.at(-1), first.length]).toEqual([199, 136, 64]);
	const flown = [...out, ...first.map(at)], second = numbers(flown);
	expect([second[0], second.at(-1), second.length]).toEqual([135, 72, 64]);
	const third = numbers([...flown, ...second.map(at)]), last = numbers([...flown, ...second.map(at), ...third.map(at)]);
	expect([third[0], third.at(-1), last]).toEqual([71, 8, [7, 6, 5, 4, 3, 2, 1]]);
	// A detour from the way out isn't flown again, and neither is a circle.
	expect(numbers([1, 2, 3, 2, 4].map(at))).toEqual([2, 1]);
	expect(numbers([1, 2, 3, 1].map(at))).toEqual([]);
});

test("only the end of a trail that is new is put in its place", () => {
	const step = (address: string, bodies = 0): TrailStep => ({ address, leg: 0, by: "jump", bodies });
	const feed = (first: number, omitted: number, ...steps: TrailStep[]): TrailFeed => ({ schema_version: 1, expedition: id, through: "9", first, omitted, steps });
	const known = feed(0, 0, step("1"), step("2"), step("3"));
	const names = (trail?: TrailFeed) => trail?.steps.map(({ address, bodies }) => `${address} ${bodies}`);
	expect(names(joinTrail(known, feed(2, 0, step("3", 5), step("4"))))).toEqual(["1 0", "2 0", "3 5", "4 0"]);
	expect(names(joinTrail(known, feed(3, 0)))).toEqual(["1 0", "2 0", "3 0"]);
	// All of it, and one whose oldest part is no longer sent.
	expect(names(joinTrail(known, feed(0, 0, step("7"))))).toEqual(["7 0"]);
	const later = joinTrail(known, feed(3, 1, step("4")))!;
	expect([names(later), later.first]).toEqual([["2 0", "3 0", "4 0"], 1]);
	expect(names(joinTrail(later, feed(4, 2, step("5"))))).toEqual(["3 0", "4 0", "5 0"]);
	expect(joinTrail(known, feed(4, 0, step("5")))).toBeUndefined();
	expect(joinTrail({ ...known, expedition: "other" }, feed(3, 0))).toBeUndefined();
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
			changes.push(withoutId(body));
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
		expect(panel()!.querySelector("[role=alert]")!.textContent).toContain("An expedition can have 64 stops ahead. Skip some that are left");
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

test("the trail grows by what is new, is read again after a new aim, and stays if that fails", async () => {
	let kept: ExpeditionsFeed = changedExpedition, answer: () => Response = () => Response.json(changedTrail);
	const asked: (string | null)[] = [];
	const news = { ...changedTrail, through: "40", first: 8, steps: [{ ...changedTrail.steps[2], address: "7", name: "Synthuea New" }] };
	await opened({
		trail: url => { asked.push(url.searchParams.get("after")); return answer(); },
		expeditions: (_, body) => Response.json(body?.action === "change_aim" ? kept = { ...kept, selected: { ...kept.selected!, legs: [...kept.selected!.legs, { ...kept.selected!.legs[1], aim: "free" }] } }
			: body ? kept = { ...kept, selected: { ...kept.selected!, trail_through: "40" } } : kept),
	}, async ({ panel, button, click, waitFor }) => {
		const names = () => [...panel()!.querySelectorAll("ol[aria-label^=Trail] > li > div button:first-child")].map(({ textContent }) => textContent);
		await waitFor(() => names().length === 8);
		answer = () => Response.json(news);
		// Any answer that has more of the trail does.
		await click(button("Skip Synthuea Bend 5"));
		await waitFor(() => names().length === 9);
		expect(names().slice(0, 2)).toEqual(["Synthuea New", "Synthuea Bend 4"]);
		expect(asked).toEqual([null, changedTrail.through]);
		answer = () => new Response(null, { status: 500 });
		await click(button("Change aim"));
		await click(button("Free flight"));
		await waitFor(() => panel()!.textContent!.includes("The trail is from before."));
		// All of it, because the new leg divides it anew.
		expect(asked.at(-1)).toBeNull();
		expect(names()).toHaveLength(9);
	});
});

test("a change without an answer goes out again with the same ID", async () => {
	const ids: unknown[] = [];
	let answers = [Response.json({ error: "store_read_timeout" }, { status: 503 }), Response.json({ error: "store_read_busy" }, { status: 503 })];
	await opened({
		expeditions: (_, body) => {
			if (!body) return Response.json(changedExpedition);
			ids.push(body.request_id);
			return answers.shift() ?? Response.json(changedExpedition);
		},
	}, async ({ button, click, panel, waitFor }) => {
		const said = () => panel()!.querySelector("[role=alert]")?.textContent ?? "";
		await waitFor(() => button("Skip Synthuea Bend 5"));
		await click(button("Skip Synthuea Bend 5"));
		await waitFor(() => said().includes("nobody knows whether this was saved until the expedition is read again"));
		await click(button("Skip Synthuea Bend 5"));
		await waitFor(() => said().includes("The change was not accepted."));
		await click(button("Skip Synthuea Bend 5"));
		await waitFor(() => !said());
		expect(new Set(ids).size).toBe(1);
		// Now it is known, so another press means one more.
		await click(button("Skip Synthuea Bend 5"));
		await waitFor(() => ids.length === 4);
		expect(ids[3]).not.toBe(ids[0]);
	});
});

test("the keyboard keeps its place when a stop is skipped", async () => {
	let kept: ExpeditionsFeed = changedExpedition, go: (() => void) | undefined;
	await opened({
		expeditions: async (_, body) => {
			if (!body) return Response.json(kept);
			await new Promise<void>(done => { go = done; });
			const stops = kept.selected!.stops.map((stop, i) => i === body.stop ? { ...stop, is_skipped: body.skipped as boolean } : stop);
			return Response.json(kept = { ...kept, selected: { ...kept.selected!, stops } });
		},
	}, async ({ button, click, window, waitFor }) => {
		const focused = () => { const { activeElement } = window.document; return activeElement?.getAttribute("aria-label") ?? activeElement?.textContent; };
		const skip = async (label: string) => {
			go = undefined;
			button(label).focus();
			await click(button(label));
			await waitFor(() => go);
			expect(focused()).toBe(label);
			go!();
		};
		await waitFor(() => button("Skip Synthuea Bend 5"));
		await skip("Skip Synthuea Bend 5");
		await waitFor(() => focused() === "Skip Synthuea Start");
		// The last one takes the button away.
		await skip("Skip Synthuea Start");
		await waitFor(() => focused() === "Expedition");
	});
});

test("an earlier trip that was deleted somewhere else leads back to the active one", async () => {
	await opened({
		expeditions: url => url.searchParams.has("expedition") ? Response.json({ error: "expedition_not_found" }, { status: 404 })
			: Response.json({ ...changedExpedition, expeditions: [...changedExpedition.expeditions, { ...pastExpeditions.expeditions[0], id: "gone" }] }),
	}, async ({ button, click, panel, waitFor }) => {
		await waitFor(() => button("Synthuea North 1 to Synthuea Start"));
		await click(button("Synthuea North 1 to Synthuea Start"));
		await waitFor(() => panel()!.textContent!.includes("That expedition is no longer there."));
		await waitFor(() => panel()!.textContent!.includes("Next stop"));
	});
});

test("sales that are no longer listed make the sum a lower limit", async () => {
	const sold = (sold: object) => ({ ...changedExpedition, selected: { ...trip, total: { ...trip.total, sold } } });
	await opened({ expeditions: () => Response.json(sold({ sales: 256, credits: 12_000_000, may_lack_sales: true })) }, async ({ panel, waitFor }) => {
		await waitFor(() => panel()!.textContent!.includes("Sold on the way: at least 12M Cr. Your older sales are no longer listed."));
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
