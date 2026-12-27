/** The panel and the map of a trip that the commander follows. The answers come from the server's own code. */
import { expect, test } from "bun:test";
import { act } from "react";
import { overview } from "../src/next/explorer/expedition/draw";
import {
	placeOf, routeOf, stopsLeft, stopsOf, stopWord, titlesOf, type ExpeditionsFeed, type Observed, type PublicChange, type TripProgress,
} from "../src/next/explorer/expedition/progress";
import { origin, systemsAnswer } from "./expedition-fixtures";
import { activeExpedition, finishedExpedition, noExpeditions, pastExpeditions, uncheckedExpedition } from "./expedition-progress-fixtures";
import { buildPyramid } from "./explorer-fixtures";
import { explorer, fixtureSystems } from "./explorer-page";
import { estimatesAnswer, gapsAnswer, neighborhood } from "./potential-fixtures";

type Options = Partial<Parameters<typeof explorer>[1]>;
type Page = Parameters<Parameters<typeof explorer>[2]>[0];
const active = activeExpedition.selected!, id = active.id;
const path = "/explorer?m=2d&t=15,0,30&d=300";

async function trip(options: Options, scenario: (page: Page & {
	panel: () => Element | undefined; status: () => string; button: (label: string) => HTMLButtonElement; stops: () => string[]; unfold: () => Promise<void>; menu: () => Promise<HTMLButtonElement | undefined>;
}) => Promise<void>, at = path) {
	await explorer(at, { explorer: { status: "available", pyramid: buildPyramid(fixtureSystems) }, ...options }, async page => {
		const panel = () => page.all("h2").find(({ textContent }) => textContent === "Expedition")?.closest("section") ?? undefined;
		await scenario({
			...page, panel, status: () => panel()!.querySelector("[role=status]")!.textContent!,
			button: label => page.all("button").find(({ textContent }) => textContent === label) as HTMLButtonElement,
			stops: () => [...panel()!.querySelectorAll("ol[aria-label^=Stops] > li")].map(stop => `${stop.querySelector("button")!.textContent} · ${stop.getAttribute("data-word")}`),
			unfold: async () => { await page.click(panel()!.querySelector("[aria-label='Unfold the expedition']")!); },
			menu: async () => {
				await page.click(page.all(".explorer-toolbar button").find(({ textContent }) => textContent === "Fly to")!);
				return page.all(".explorer-toolbar button").find(({ textContent }) => textContent?.startsWith("Expedition")) as HTMLButtonElement | undefined;
			},
		});
	});
}

const counts = (changes: readonly PublicChange[]) => {
	const sum = new Map<string, number>();
	for (const { what, outcome, reason, count } of changes) sum.set(`${what} ${outcome} ${reason}`, (sum.get(`${what} ${outcome} ${reason}`) ?? 0) + count);
	return Object.fromEntries([...sum].sort(([a], [b]) => a.localeCompare(b)));
};

test("the stops, the map and the totals of a trip agree", () => {
	for (const { selected } of [activeExpedition, finishedExpedition, uncheckedExpedition]) {
		const { stops, on_plan, progress } = selected as TripProgress;
		expect(counts(stops.flatMap(({ changes }) => changes))).toEqual(counts(on_plan.changes));
		for (const key of ["arrivals", "systems_visited", "systems_honked", "systems_surveyed", "bodies_found", "planets_mapped", "game_undiscovered"] satisfies (keyof Observed)[]) {
			expect([key, stops.reduce((sum, { observed }) => sum + (observed?.[key] ?? 0), 0)]).toEqual([key, on_plan.observed[key]]);
		}
		const words = stops.map(stopWord), { marks, legs } = routeOf(selected!);
		expect(words.filter(word => word === "done")).toHaveLength(progress.done);
		expect(words.filter(word => word === "skipped")).toHaveLength(progress.skipped);
		expect(marks.map(({ label }) => label)).toEqual(titlesOf(stops).map((title, i) => `${title} · ${words[i]}`));
		expect(marks.map(({ address }) => address)).toEqual(stops.map(({ address }) => address!));
		// The lines lead through what is left, and the trail shows where they were. This journal has no positions, so they begin at the next stop.
		expect(selected!.place!.position_ly).toBeNull();
		expect(legs.map(({ to }) => to.position)).toEqual(selected!.is_active ? stopsLeft(selected!).slice(1).map(placeOf) : []);
	}
	expect(routeOf(active).marks.map(({ label }) => label)).toEqual([
		"Stop 1 · done", "Stop 2 · skipped", "Stop 3 · honked", "Fuel · done", "Stop 4 · plotted only", "Stop 5 · not visited", "Return · not visited",
	]);
	// The one that is only honked was not passed, and comes before what lies ahead.
	expect(stopsLeft(active)[0].name).toBe("Synthuea East 1");
	expect(overview(active.stops.map(placeOf)).distance).toBeGreaterThan(60);
});

test("an active trip shows by itself, folded, and keeps observations and public additions apart", async () => {
	await trip({ expeditions: () => Response.json(activeExpedition) }, async ({ panel, status, unfold, stops, waitFor, window, button, search, menu, click, key, fetched }) => {
		await waitFor(panel);
		expect(status()).toBe("2 of 7 stops done · 4 left · 1 skipped");
		expect(panel()!.querySelector("[aria-expanded]")!.getAttribute("aria-expanded")).toBe("false");
		// Nobody asked for it, so it does not take the focus.
		expect(window.document.activeElement?.textContent).not.toBe("Expedition");
		await unfold();
		expect(stops()).toEqual([
			"Stop 1: Synthuea North 1 · done", "Stop 2: Synthuea North 2 · skipped", "Stop 3: Synthuea East 1 · honked", "Fuel: Synthuea Lantern · done",
			"Stop 4: Synthuea East 2 · plotted only", "Stop 5: Synthuea East 3 · not visited", "Return: Synthuea Start · not visited",
		]);
		expect(panel()!.textContent).toContain("Next stop");
		const said = panel()!.textContent!;
		const part = (from: string, to: string, records = said.slice(said.indexOf("What you observed"))) => records.slice(records.indexOf(from), records.indexOf(to));
		expect([...panel()!.querySelectorAll("tbody tr")].map(row => [...row.children].map(({ textContent }) => textContent))).toEqual([
			["Systems visited", "4", "1"], ["Arrivals", "4", "1"], ["Honked", "2", "1"], ["All bodies found", "1", "0"], ["Stars and planets found", "6", "1"], ["Planets mapped", "1", "0"],
		]);
		const confirmed = part("Confirmed public additions", "Cannot be attributed");
		expect(confirmed).toContain("Confirmed public additionsBody count for 1 system, 2 stars or planets.");
		expect(confirmed).toContain("The report times match your journal. The catalog doesn’t identify who sent them.");
		expect(confirmed).toContain("Not in the public records yet: 1 star or planet.");
		expect(confirmed).toContain("Public before the trip: 4 systems, body count for 1 system, 2 stars or planets.");
		const open = part("Cannot be attributed", "What the game said");
		expect(open).toContain("The public report doesn’t match the time or count in your journal.");
		expect(open).toContain("Somebody else may have reported it.");
		expect(part("What the game said", "What this proves")).toContain("5 bodies marked undiscovered at scan time, 1 planet marked unmapped before mapping. These flags don’t guarantee first discovery or mapping credit.");
		expect(said).toContain("That is no visit.");
		expect(said).toContain("2 arrivals · honked · 3 of 3 bodies found · 1 planet mapped.");
		expect(said).not.toMatch(/first discover(?:ed|er) by you|you discovered/i);
		// Nothing about the trip gets into the address or stays in the browser.
		expect(JSON.stringify(search())).not.toMatch(/Synthuea|9000000/);
		expect(JSON.stringify({ ...window.localStorage })).not.toMatch(/Synthuea|9000000/);

		await key("Escape");
		expect(panel()).toBeUndefined();
		const asked = fetched.length;
		await click((await menu())!);
		await waitFor(panel);
		expect(window.document.activeElement?.textContent).toBe("Expedition");
		expect(panel()!.querySelector("[aria-expanded]")!.getAttribute("aria-expanded")).toBe("true");
		expect(button("Finish")).toBeDefined();
		expect(fetched.length - asked).toBeLessThan(4);
	});
});

test("without a comparison nothing is credited, and a gap in the journal is said", async () => {
	await trip({ maintain: false, expeditions: () => Response.json(uncheckedExpedition) }, async ({ panel, unfold, waitFor, button }) => {
		await waitFor(panel);
		await unfold();
		const said = panel()!.textContent!;
		for (const part of ["The public catalog was not checked yet.", "Some of what you did may be missing here: the newest records are not read yet.", "Confirmed public additionsNone so far.", "The catalog was not checked for this.",
			"Only an administrator can start or change an expedition."]) expect(said).toContain(part);
		for (const label of ["Finish", "Skip", "Delete…"]) expect(button(label)).toBeUndefined();
	});
});

test("a server that keeps no trips has no entry for them, and one without a trip says how to start", async () => {
	await trip({}, async ({ panel, menu, fetched, waitFor }) => {
		await waitFor(() => fetched.some(({ path }) => path.startsWith("/v1/dashboard/commander/expeditions")));
		expect(await menu()).toBeUndefined();
		expect(panel()).toBeUndefined();
	});
	await trip({ expeditions: url => Response.json(url.searchParams.has("expedition") ? finishedExpedition : pastExpeditions) }, async ({ panel, menu, click, waitFor, status, button }) => {
		await click((await menu())!);
		await waitFor(() => panel() && status() === "No expedition is active.");
		expect(panel()!.textContent).toContain("Start one now, from where you are.");
		await click(button("Synthuea North 1 to Synthuea Start"));
		await waitFor(() => status().startsWith("Finished · 2 of 7 stops done"));
		expect(button("Resume").disabled).toBe(false);
		expect(button("Skip")).toBeUndefined();
	});
});

test("a planned trip can be started, changed, finished, resumed and deleted", async () => {
	let kept: ExpeditionsFeed = noExpeditions, refuse: Response | undefined;
	const changes: Record<string, unknown>[] = [];
	const skipped = structuredClone(activeExpedition);
	Object.assign(skipped.selected!.stops[4], { is_skipped: true });
	Object.assign(skipped.selected!.progress, { remaining: 3, skipped: 2 });
	const after: Record<string, ExpeditionsFeed> = { start: activeExpedition, skip: skipped, finish: finishedExpedition, resume: activeExpedition, delete: noExpeditions };
	await trip({
		maintain: true,
		commander: () => ({ confirmed_location: { system_name: origin.name, system_address: origin.address, star_pos_ly: [0, 0, 0], observation: { observed_at: "2026-12-01T00:00:00Z" } } }),
		stars: body => (body.filter as { star_classes?: string[] }).star_classes?.includes("neutron_star") ? Response.json({ rows: [] }) : Response.json(systemsAnswer(body)),
		estimates: true,
		potential: (kind, body) => Response.json(kind === "boxel-gaps" ? gapsAnswer(body, neighborhood) : estimatesAnswer(body, neighborhood)),
		expeditions: (url, body) => {
			if (body) {
				const { request_id, ...rest } = body;
				expect(request_id).toMatch(/^[0-9a-f]{32}$/);
				changes.push(rest);
				if (refuse) return refuse;
				kept = after[String(body.action)];
				return Response.json(kept);
			}
			// Without an ID, only an active trip is in the answer.
			return Response.json(url.searchParams.has("expedition") || kept.selected?.is_active ? kept : { ...kept, selected: null });
		},
	}, async ({ panel, status, button, waitFor, click, all, setRange, window, get, stops }) => {
		await waitFor(() => get(".explorer-potential > [role=status]")?.textContent?.startsWith("About") && button("Plan expedition"));
		await click(button("Plan expedition"));
		const field = (label: string) => window.document.getElementById(all("label").find(({ textContent }) => textContent === label)!.getAttribute("for")!) as unknown as HTMLInputElement;
		for (const [label, value] of [["Jump range, ly", "20"], ["Jumps per tank", "4"], ["Most jumps", "5"]]) await setRange(field(label), value);
		await act(async () => { get(".explorer-panels form")!.dispatchEvent(new window.Event("submit", { bubbles: true, cancelable: true }) as unknown as Event); });
		await waitFor(() => button("Start this expedition"));
		expect(changes).toEqual([]);

		refuse = Response.json({ error: "expedition_active" }, { status: 409 });
		await click(button("Start this expedition"));
		await waitFor(() => get(".explorer-panels")!.textContent!.includes("Another expedition is active. Finish it first."));
		expect(panel()).toBeUndefined();
		refuse = undefined;
		await click(button("Start this expedition"));
		await waitFor(panel);
		const { stops: sent, ...rest } = changes[1] as { stops: { kind: string; address: string; name: string; position_ly: number[]; note?: string }[] };
		expect(rest).toEqual({ action: "start" } as never);
		// Addresses stay text, because they can be larger than a safe integer.
		expect(sent[0]).toMatchObject({ kind: "lead", address: "90000000201", name: "Synthuea East 1" });
		expect(sent[0].note).toContain("missing from the records");
		expect(status()).toBe("2 of 7 stops done · 4 left · 1 skipped");
		expect(window.document.activeElement?.textContent).toBe("Expedition");
		expect(all("h2").some(({ textContent }) => textContent === "Plan expedition")).toBe(false);

		const stop = [...panel()!.querySelectorAll("ol[aria-label^=Stops] > li")][4];
		await click([...stop.querySelectorAll("button")].find(({ textContent }) => textContent === "Skip")!);
		await waitFor(() => status().endsWith("2 skipped"));
		expect(changes.at(-1)).toEqual({ action: "skip", expedition: id, stop: 4, name: "Synthuea East 2", skipped: true });
		expect(stops()[4]).toBe("Stop 4: Synthuea East 2 · skipped");

		refuse = new Response("gateway", { status: 502 });
		await click(button("Finish"));
		await waitFor(() => panel()!.querySelector("[role=alert]"));
		expect(panel()!.querySelector("[role=alert]")!.textContent).toContain("nobody knows whether this was saved");
		refuse = undefined;
		await click(button("Finish"));
		await waitFor(() => status().startsWith("Finished · "));
		expect(changes.at(-1)).toEqual({ action: "finish", expedition: id });
		await click(button("Resume"));
		await waitFor(() => status().startsWith("2 of 7"));

		// Deleting loses the comparison, so it takes two steps.
		await click(button("Delete…"));
		expect(changes.at(-1)!.action).toBe("resume");
		await click(button("Keep it"));
		await click(button("Delete…"));
		await click(button("Delete for good"));
		await waitFor(() => status() === "No expedition is active.");
		expect(changes.at(-1)).toEqual({ action: "delete", expedition: id });
		expect(panel()!.textContent).not.toContain("Synthuea");
	}, `${path}&layer=potential`);
});

test("another commander never sees the trip of the first one, not even from a late answer", async () => {
	let late: (() => void) | undefined, slow = false;
	const posts: string[] = [];
	await trip({
		commanders: ["vesper", "marlow"],
		expeditions: async (url, body) => {
			const commander = url.searchParams.get("commander");
			if (body) posts.push(`${commander} ${body.action}`);
			if (commander === "marlow") return Response.json(noExpeditions);
			if (body && slow) await new Promise<void>(done => { late = done; });
			return Response.json(activeExpedition);
		},
	}, async ({ panel, unfold, waitFor, button, click, setSelect, window, text, fetched }) => {
		await waitFor(panel);
		await unfold();
		expect(text()).toContain("Synthuea North 1");
		slow = true;
		await click(button("Finish"));
		await waitFor(() => late);
		const select = window.document.querySelector(".commander-select select") as unknown as HTMLSelectElement;
		await setSelect(select, "marlow");
		expect(panel()).toBeUndefined();
		expect(text()).not.toContain("Synthuea");
		await act(async () => { late!(); await Bun.sleep(30); });
		expect(panel()).toBeUndefined();
		expect(text()).not.toContain("Synthuea");
		// The change went to the commander whose trip it was.
		expect(posts).toEqual(["vesper finish"]);
		expect(fetched.filter(({ path }) => path.includes("/expeditions")).every(({ path }) => /commander=(vesper|marlow)/.test(path))).toBe(true);
		slow = false;
		await setSelect(select, "vesper");
		await waitFor(panel);
	});
});

test("a plan keeps the order, the kinds and the reasons of its stops", () => {
	const place = { address: "18446744073709551615", position: { x: 1.5, y: -2, z: 3 } };
	const leg = { distanceLy: 1, jumps: 1, unverified: false, sinceFuel: 1, assumesFuel: false, detour: 0 };
	expect(stopsOf([
		{ ...leg, kind: "lead", to: place, lead: { ...place, finds: { bodies: 2, noTotal: false, details: 0, unmapped: 0, footfalls: 0 } } },
		{ ...leg, kind: "return", to: { name: "Synthuea Start", position: { x: 0, y: 0, z: 0 } } },
	])).toEqual([
		{ kind: "lead", address: "18446744073709551615", name: "System 18446744073709551615", position_ly: [1.5, -2, 3], note: "2 bodies missing from the records" },
		{ kind: "return", address: null, name: "Synthuea Start", position_ly: [0, 0, 0] },
	]);
});
