// The pages of a system and a station, and what they make of the answers.
import { notifyManager, QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createMemoryHistory, RouterProvider } from "@tanstack/react-router";
import { expect, test } from "bun:test";
import { Window } from "happy-dom";
import { act } from "react";
import { answerPlace } from "../preview/places";
import type { Body, Depot, SystemRecord } from "../src/next/places/api";
import { bodyTree, belts, filters, genera, realRings, ringName, shortName, type Orbiting } from "../src/next/places/body-tree";
import { buildOf, depotBuild, isSite, percentText, totals } from "../src/next/places/construction-data";
import { influenceOf, spans } from "../src/next/places/influence-data";
import { arrival, classWords, people, serviceList, serviceLook, siteType, stationName } from "../src/next/places/names";
import { moduleGroups } from "../src/next/places/station-view";
import { inTurn, patience } from "../src/next/private-reads";
import { dashboardRouter } from "../src/next/shell";

patience.wait = 1;
const day = 86_400_000;
const system = "7207301546731", building = "3700000007", complete = "3700000012";

type Answer = { status: number; body: unknown } | undefined;
interface Asked { path: string; query: URLSearchParams; body: Record<string, unknown> }
interface Page {
	mount: HTMLElement; router: ReturnType<typeof dashboardRouter>; client: QueryClient; asked: Asked[];
	text: (selector?: string) => string; all: (selector: string) => HTMLElement[];
	waitFor: (condition: () => unknown) => Promise<void>; click: (selector: string, text?: string) => Promise<void>;
}

/** Opens a page. `change` can replace an answer of the made-up galaxy. */
async function open(path: string, scenario: (page: Page) => Promise<void>, change: (asked: Asked, usual: Answer) => Answer | Promise<Answer> = (_, usual) => usual) {
	const window = new Window({ url: `http://fixture.test${path}` });
	window.HTMLCanvasElement.prototype.getContext = () => null;
	const asked: Asked[] = [];
	const globals = {
		window, document: window.document, localStorage: window.localStorage, IS_REACT_ACT_ENVIRONMENT: true, scrollTo: () => {},
		fetch: async (target: string, init: RequestInit = {}) => {
			const url = new URL(target, "http://fixture.test");
			if (url.pathname === "/dashboard/session") return Response.json({ trusted_devices: true });
			const one = { path: url.pathname, query: url.searchParams, body: init.body ? JSON.parse(String(init.body)) : {} };
			asked.push(one);
			const found = await change(one, answerPlace(one.path, one.query, one.body));
			return found ? Response.json(found.body, { status: found.status }) : new Response(null, { status: 404 });
		},
	};
	const previous = Object.fromEntries(Object.keys(globals).map(key => [key, Object.getOwnPropertyDescriptor(globalThis, key)]));
	for (const [key, value] of Object.entries(globals)) Object.defineProperty(globalThis, key, { value, writable: true, configurable: true });
	notifyManager.setScheduler(queueMicrotask);
	const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
	const router = dashboardRouter(createMemoryHistory({ initialEntries: [path] }));
	const { createRoot } = await import("react-dom/client");
	const mount = document.createElement("div");
	document.body.append(mount);
	const root = createRoot(mount);
	const all = (selector: string) => [...mount.querySelectorAll<HTMLElement>(selector)];
	const waitFor = async (condition: () => unknown) => {
		for (let attempt = 0; attempt < 150 && !condition(); attempt++) await act(async () => { await Bun.sleep(5); });
		expect(Boolean(condition())).toBe(true);
	};
	try {
		await act(async () => root.render(<QueryClientProvider client={client}><RouterProvider router={router} /></QueryClientProvider>));
		await scenario({
			mount, router, client, asked, all, waitFor, text: (selector = "main") => mount.querySelector(selector)?.textContent ?? "",
			click: async (selector, text) => {
				const found = all(selector).find(element => text === undefined || element.textContent?.startsWith(text));
				if (!found) throw new Error(`There is no ${selector} with ${text}`);
				await act(async () => found.click());
			},
		});
	} finally {
		await act(async () => root.unmount());
		client.clear();
		notifyManager.setScheduler(callback => setTimeout(callback, 0));
		for (const [key, descriptor] of Object.entries(previous)) descriptor ? Object.defineProperty(globalThis, key, descriptor) : Reflect.deleteProperty(globalThis, key);
		await window.happyDOM.close();
	}
}
const refused = (status: number, error = "galaxy_unavailable"): Answer => ({ status, body: { error } });

test("influence holds between changes, a faction without changes is steady, and 0 means that it left", () => {
	const now = Date.UTC(2026, 5, 30), at = (days: number) => new Date(now - days * day).toISOString();
	const history = { factions_at: at(1), influence_since: at(60), influence: [
		{ faction: "Rising", changes: [{ at: at(60), influence_percent: 20 }, { at: at(40), influence_percent: 30 }, { at: at(10), influence_percent: 45 }] },
		{ faction: "Gone", changes: [{ at: at(60), influence_percent: 15 }, { at: at(20), influence_percent: 0 }] },
	] };
	const factions = [{ name: "Steady", influence_percent: 25 }, { name: "Rising", influence_percent: 45 }, { name: "Silent", influence_percent: null }];
	const { rows, series, since, until } = influenceOf(factions, history, now, 30);
	expect([since, until]).toEqual([now - 60 * day, now - day]);
	expect(rows.map(({ name, color, change, left }) => [name, color, change, left])).toEqual([
		["Rising", 1, 15, undefined], ["Steady", 2, 0, undefined], ["Silent", 3, undefined, undefined], ["Gone", 4, -15, now - 20 * day],
	]);
	const line = (id: string) => series.find(one => one.id === id)!.points.map(([time, value]) => [(now - time) / day, value]);
	expect(line("Rising")).toEqual([[30, 30], [20, 30], [10, 45], [1, 45], [0, 45]]);
	expect(line("Steady").map(([, value]) => value)).toEqual([25, 25, 25, 25, 25]);
	// Its line ends there. It does not go on at zero.
	expect(line("Gone")).toEqual([[30, 15], [20, "Not here"], [10, "Not here"], [1, "Not here"], [0, "Not here"]]);
	// Without any influence there is nothing to draw, which is not zero.
	expect(series.map(({ id }) => id)).not.toContain("Silent");
	// A clock that is ahead does not make a report from the future.
	expect(influenceOf(factions, { ...history, factions_at: at(-1) }, now).until).toBe(now - 10 * day);
	// One that left before the window is no part of it.
	expect(influenceOf(factions, history, now, 7).rows.map(({ name }) => name)).toEqual(["Rising", "Steady", "Silent"]);
});

test("a faction that arrived has no line before that, and without stored changes there are none", () => {
	const now = Date.UTC(2026, 5, 30), at = (days: number) => new Date(now - days * day).toISOString();
	const history = { factions_at: at(0), influence_since: at(20), influence: [{ faction: "New", changes: [{ at: at(5), influence_percent: 4 }] }] };
	const { series, rows } = influenceOf([{ name: "New", influence_percent: 4 }], history, now);
	expect(series[0].points[0]).toEqual([now - 20 * day, null]);
	expect(series[0].points.find(([, value]) => value !== null)).toEqual([now - 5 * day, 4]);
	expect(rows[0].start).toBe("new");
	const none = influenceOf([{ name: "Old", influence_percent: 60 }], { factions_at: at(3), influence_since: null, influence: null }, now);
	expect([none.series, none.since, none.rows[0].influence_percent, none.rows[0].change]).toEqual([[], undefined, 60, undefined]);
});

test("from its first value to the next known report a line is only assumed", () => {
	const now = Date.UTC(2026, 5, 30), at = (days: number) => new Date(now - days * day).toISOString();
	// The store keeps the value before a first change with the time of its report, which can be years ago.
	const sparse = { factions_at: at(1), influence_since: at(700), influence: [
		{ faction: "Rising", changes: [{ at: at(700), influence_percent: 20 }, { at: at(1), influence_percent: 30 }] },
	] };
	const assumed = (history: object, days?: number) => influenceOf([{ name: "Rising", influence_percent: 30 }, { name: "Steady", influence_percent: 70 }], history, now, days)
		.series.map(({ id, assumed }) => [id, ...assumed!.map(time => (now - time) / day)]);
	expect(assumed(sparse)).toEqual([["Steady", 700, 1], ["Rising", 700, 1]]);
	expect(assumed(sparse, 30)).toEqual([["Steady", 700, 1], ["Rising", 700, 1]]);
	// A change of one faction is a report about all of them.
	expect(assumed({ ...sparse, influence: [...sparse.influence, { faction: "Steady", changes: [{ at: at(60), influence_percent: 75 }, { at: at(50), influence_percent: 70 }] }] })).toEqual([["Steady", 60, 50], ["Rising", 700, 60]]);
});

test("a faction that arrived or came back is compared with its first value, and is not at zero while it is away", () => {
	const now = Date.UTC(2026, 5, 30), at = (days: number) => new Date(now - days * day).toISOString();
	const history = { factions_at: at(1), influence_since: at(90), influence: Object.entries({
		Old: [[90, 60], [40, 50]], Arrived: [[20, 4], [5, 9]], Fresh: [[5, 3]], Back: [[90, 12], [60, 0], [10, 6], [5, 8]], Visitor: [[25, 5], [15, 0]],
	}).map(([faction, changes]) => ({ faction, changes: changes.map(([days, influence_percent]) => ({ at: at(days), influence_percent })) })) };
	const factions = [["Old", 50], ["Arrived", 9], ["Back", 8], ["Fresh", 3]].map(([name, influence_percent]) => ({ name: String(name), influence_percent: Number(influence_percent) }));
	const rows = (days?: number) => influenceOf(factions, history, now, days).rows.map(({ name, start, change }) => [name, start, change]);
	expect(rows(30)).toEqual([["Old", undefined, 0], ["Arrived", "seen", 5], ["Back", "back", 2], ["Fresh", "new", 0], ["Visitor", "seen", -5]]);
	expect(rows()).toEqual([["Old", undefined, -10], ["Arrived", "seen", 5], ["Back", undefined, -4], ["Fresh", "new", 0], ["Visitor", "seen", -5]]);
	const line = influenceOf(factions, history, now).series.find(({ id }) => id === "Back")!.points.map(([time, value]) => [(now - time) / day, value]);
	expect(line).toEqual([[90, 12], [60, "Not here"], [40, "Not here"], [25, "Not here"], [20, "Not here"], [15, "Not here"], [10, 6], [5, 8], [1, 8], [0, 8]]);
	// One that is reported with nothing did not leave.
	const nothing = influenceOf([{ name: "Low", influence_percent: 0 }], { factions_at: at(1), influence_since: at(9), influence: [{ faction: "Low", changes: [{ at: at(9), influence_percent: 1 }, { at: at(3), influence_percent: 0 }] }] }, now);
	expect([nothing.rows[0].change, nothing.series[0].points.at(-1)![1]]).toEqual([-1, 0]);
});

test("time spans are offered only if there is something in them to show", () => {
	const ids = (days?: number) => spans(days === undefined ? undefined : -days * day, 0).map(({ id }) => id);
	expect([ids(), ids(12), ids(64), ids(200), ids(500)]).toEqual([[], ["all"], [30, "all"], [30, 90, "all"], [30, 90, 365, "all"]]);
});

const body = (body_id: number, parent_id: number | null, name: string, kind = "planet", more: Partial<Body> = {}): Body => ({ body_id, parent_id, name: `Ex ${name}`, kind, ...more });
const outline = (nodes: readonly Orbiting[]): unknown[] => nodes.map(({ body, children }) => children.length ? [body.body_id, outline(children)] : body.body_id);

test("bodies are below what they orbit, in the order of their names", () => {
	expect(outline(bodyTree([body(9, 3, "A 2 a"), body(12, 1, "A 10"), body(3, 1, "A 2"), body(1, 0, "A", "star"), body(2, 0, "B", "star"), body(0, null, "", "barycenter")])))
		.toEqual([[0, [[1, [[3, [9]], 12]], 2]]]);
	// A parent that nobody reported.
	expect(outline(bodyTree([body(1, null, "A", "star"), body(7, 6, "A 4 a")]))).toEqual([1, 7]);
});

test("bodies that are said to orbit each other are all listed, once", () => {
	const count = (nodes: readonly Orbiting[]): number => nodes.reduce((sum, { children }) => sum + 1 + count(children), 0);
	for (const bodies of [[body(4, 4, "1")], [body(4, 5, "1"), body(5, 4, "2")], [body(4, 5, "1"), body(5, 6, "2"), body(6, 4, "3"), body(7, 5, "4")]]) expect(count(bodyTree(bodies))).toBe(bodies.length);
});

test("belts are no rings, unknown is not landable, and the genera of a scan are no signals", () => {
	const gas = body(1, 0, "1", "planet", { rings: [{ ordinal: 1, name: "Ex 1 A Ring" }, { ordinal: 2, name: "Ex 1 A Belt" }], signals: [{ name: "biological", count: 2 }, { name: "bacterium" }, { name: "low_temperature_diamond", ring: 1 }] });
	expect([realRings(gas), belts(gas)].map(rings => rings.map(ring => ringName(ring, gas.name)))).toEqual([["A Ring"], ["A Belt"]]);
	// Most have no name, because the ordinal says which one it is.
	const star = body(0, null, "", "star", { rings: [{ ordinal: 101 }, { ordinal: 102, name: null }, { ordinal: 2 }, { ordinal: 1, name: "Asteroid Belt" }] });
	expect([realRings(star), belts(star)].map(rings => rings.map(ring => ringName(ring, star.name)))).toEqual([["B Ring"], ["A Belt", "B Belt", "Asteroid Belt"]]);
	expect(filters.rings.test({ ...star, rings: [{ ordinal: 101 }] })).toBe(false);
	expect(genera(gas)).toEqual(["bacterium"]);
	expect(filters.landable.test({ ...gas, landable: null })).toBe(false);
	expect(filters.life.test(gas)).toBe(true);
	expect([shortName(gas, "Ex"), shortName(body(0, null, ""), "Other"), shortName({ body_id: 1 }, "Ex")]).toEqual(["1", "Ex ", "Unnamed body"]);
});

test("a site is finished only when the game says so, and then always", () => {
	expect([0, .003, .5, .996, 1].map(percentText)).toEqual(["0%", "Under 1%", "50%", "99%", "99%"]);
	const stage = (report: object) => { const { stage, text, remaining } = buildOf(report); return [stage, text, remaining]; };
	expect(stage({ construction_progress: 1, construction_complete: false, total_remaining: 3 })).toEqual(["building", "99%", 3]);
	expect(stage({ construction_progress: .97, construction_complete: true, total_remaining: 40 })).toEqual(["complete", "Complete", 0]);
	expect(stage({ construction_progress: 1, construction_complete: false, total_remaining: 0 })).toEqual(["delivered", "99%", 0]);
	expect(stage({ construction_progress: .4, construction_failed: true })).toEqual(["failed", "Failed", undefined]);
	expect(stage({})).toEqual(["unknown", "Unknown", undefined]);
	expect(depotBuild({ status: "no_observed_depot" })).toBeUndefined();
	// A report without requirements does not say that nothing is left, whatever the API adds up.
	expect(depotBuild({ status: "ok", snapshot: { construction_progress: .4, total_remaining: 0, resources: [] } })).toMatchObject({ stage: "building", text: "40%", remaining: undefined });
	// Nothing is left to arrive at a finished site.
	expect(buildOf({ construction_complete: true }, { market_id: "1", awaiting_report_after_contribution: true }).outdated).toBe(false);
});

test("a site stops being one only when somebody docked later and found no construction", () => {
	const at = (days: number) => new Date(Date.now() - days * day).toISOString();
	const own = buildOf({ construction_progress: .4 }, null, at(5)), done = buildOf({ construction_complete: true }, null, at(5));
	const cases: [boolean, Parameters<typeof isSite>[0], typeof own | undefined][] = [
		[true, { type: "space_construction_depot" }, undefined], [true, { type: "planetary_construction_depot", services: [], docked_at: at(1) }, own], [false, { type: "coriolis", services: ["refuel"] }, undefined],
		// A colonization ship has the type of a surface port.
		[true, { type: "planetary_outpost", services: ["dock", "construction"], docked_at: at(1) }, undefined], [true, { type: "planetary_outpost", services: ["dock", "construction"], docked_at: at(1) }, own],
		[true, { type: "planetary_outpost", services: ["dock"], docked_at: at(30) }, own], [false, { type: "planetary_outpost", services: ["dock"], docked_at: at(1) }, own],
		// Nobody has said when, or what it offers.
		[true, { type: "coriolis", services: ["dock"], docked_at: null }, own], [true, { type: "coriolis", services: null, docked_at: at(1) }, own], [true, { type: null }, own],
		[false, { type: "coriolis", services: ["dock"], docked_at: at(30) }, done], [false, { type: null }, undefined],
	];
	for (const [expected, station, build] of cases) expect([station, isSite(station, build)]).toEqual([station, expected]);
});

test("too much of one commodity does not hide what another lacks", () => {
	const row = (required: number, provided: number) => ({ name: "", display_name: "", required, provided, remaining: Math.max(0, required - provided) });
	expect(totals([row(10, 25), row(10, 0)])).toEqual({ required: 20, provided: 10, remaining: 10, done: 1, kinds: 2 });
});

test("names are words, and services that a station lacks are only the usual ones", () => {
	expect(["Orbital Construction Site: Ex Hub", "Planetary Construction Site: Ex Hub", "Ex Hub", null].map(name => [siteType(name), stationName({ name })])).toEqual([
		["space_construction_depot", "Ex Hub"], ["planetary_construction_depot", "Ex Hub"], ["construction_depot", "Ex Hub"], ["construction_depot", "Unnamed port"],
	]);
	const list = serviceList(["market", "dock", "brand_new_service"]);
	expect(list.filter(({ off }) => !off).map(({ label }) => label)).toEqual(["Market", "Brand new service"]);
	expect(list.filter(({ off }) => off).map(({ label }) => label)).not.toContain("Bartender");
	expect([serviceLook("Commodities").label, serviceLook("Something Else").label]).toEqual(["Market", "Something Else"]);
	expect([arrival(null), arrival(0), arrival(2.04), arrival(1234.5), arrival(6_943_000)]).toEqual([undefined, "0 ls", "2.0 ls", "1,235 ls", "0.22 ly"]);
	expect([people(0), people(950), people(1_840_000), people(2.5e9)]).toEqual(["0", "950", "1.84 million", "2.5 billion"]);
	expect([{ kind: "star", class: "K" }, { kind: "star", class: "DA" }, { kind: "planet", class: "earth_like" }, { kind: "planet" }, {}].map(classWords)).toEqual(["K star", "White dwarf (DA)", "Earth-like world", "Planet", undefined]);
});

test("a module is listed once with its sizes, and separately for each ship that has its own", () => {
	const armor = { name: "Armor", category: "standard", class: 1, rating: "C" };
	expect(moduleGroups([{ ...armor, ship: "Adder" }, { ...armor, ship: "Hauler" }, { name: "Rail Gun", category: "hardpoint", class: 1, rating: "D" }, { name: "Rail Gun", category: "hardpoint", class: 2, rating: "B" }, "Something new"])).toEqual([
		{ category: "Standard", modules: [{ name: "Armor (Adder)", variants: ["1C"] }, { name: "Armor (Hauler)", variants: ["1C"] }] },
		{ category: "Hardpoint", modules: [{ name: "Rail Gun", variants: ["1D", "2B"] }] },
		{ category: "Modules", modules: [{ name: "Something new", variants: [] }] },
	]);
});

test("the page of a system draws influence, and the list of factions turns its lines off", async () => {
	await open(`/system/${system}`, async ({ text, all, waitFor, click, asked }) => {
		await waitFor(() => all('table[aria-label="Minor factions"] tbody tr, [aria-label="Minor factions"] tbody tr').length && all("figure svg, svg[role=img]").length);
		expect(text("h1")).toBe("Velloran Reach");
		expect(asked.find(({ path }) => path.endsWith("/history"))?.body).toEqual({ system, days: 365 });
		const lines = () => new Set(all("path").map(path => path.getAttribute("stroke")).filter(stroke => stroke?.startsWith("var(--series"))).size;
		const before = lines();
		expect(before).toBe(7);
		const swatch = all('button[aria-label="Show the line of Praxis Logistics"]')[0];
		expect(swatch.getAttribute("aria-pressed")).toBe("true");
		await click('button[aria-label="Show the line of Praxis Logistics"]');
		expect(swatch.getAttribute("aria-pressed")).toBe("false");
		expect(lines()).toBe(before - 1);
		expect(text()).toContain("Tarrin Mining Guild");
		expect(text()).toMatch(/Left \d+ days ago/);
	});
});

test("a system leads to its map, to search and to its stations, and going back returns to the tab", async () => {
	await open(`/system/${system}?tab=stations`, async ({ text, all, waitFor, click, router }) => {
		await waitFor(() => text().includes("Calloway Dock") && text().includes("61%"));
		const links = all("main a").map(link => link.getAttribute("href"));
		expect(links).toEqual(expect.arrayContaining([`/explorer?system=${system}`, `/search?system=${system}`, `/search?mode=stations&system=${system}`]));
		// The commander docked at this one, and nobody else reported it.
		expect(text()).toContain("Hollis Station");
		// The tab counts it, too.
		const count = (label: string) => all("nav a").find(link => link.textContent!.startsWith(label))!.textContent!.slice(label.length);
		expect([count("Ports"), count("All")]).toEqual(["12", "12"]);
		const card = (name: string) => all("article").find(card => card.textContent!.includes(name))!.textContent;
		expect(card("Tamsin Relay")).toContain("Built when you last docked61%You docked here 1 day ago. You have delivered more since.");
		expect(card("Tamsin Relay")).toContain("Reported 4 hours ago");
		expect(card("Hollis Station")).toContain("ConstructionCompleteYou docked here 8 days ago.");
		expect(card("Hollis Station")).toContain("Nobody else reported it");
		// Nobody knows how far this one is.
		expect(card("Corvane Flats")).not.toMatch(/%|Complete|Built/);
		await click("article a", "Calloway Dock");
		await waitFor(() => text("h1") === "Calloway Dock");
		expect(router.state.location.pathname).toBe("/station/3700000001");
		await act(async () => router.history.back());
		await waitFor(() => text("h1") === "Velloran Reach");
		expect(all('nav[aria-label="Parts of the system"] [aria-current]').map(tab => tab.textContent)).toEqual(["Ports12"]);
	});
});

test("one failed answer leaves the rest of a system usable", async () => {
	await open(`/system/${system}`, async ({ text, all, waitFor }) => {
		await waitFor(() => text().includes("The influence history could not be loaded."));
		expect(text()).toContain("The server took too long. The table still has today's influence.");
		expect(all("[role=alert] button, [role=status] button").map(button => button.textContent)).toContain("Try again");
		expect(text()).toContain("34.9%");
		// Without history nobody knows how it changed.
		expect(all('[aria-label="Minor factions"] tbody tr')[0].textContent).toContain("Unknown");
	}, (asked, usual) => asked.path.endsWith("/history") ? refused(503, "galaxy_query_timeout") : usual);
	await open(`/system/${system}?tab=stations`, async ({ text, waitFor }) => {
		await waitFor(() => text().includes("Your construction reports could not be loaded."));
		expect(text()).toContain("Tamsin Relay");
		expect(text()).not.toContain("0%");
	}, (asked, usual) => asked.path.endsWith("/construction") ? refused(503) : usual);
});

test("a failed refresh keeps the system and says so", async () => {
	let fail = false;
	await open(`/system/${system}`, async ({ text, client, waitFor }) => {
		await waitFor(() => text("h1") === "Velloran Reach");
		expect(text()).not.toContain("could not be refreshed");
		fail = true;
		await act(async () => { await client.refetchQueries(); });
		await waitFor(() => text().includes("The system could not be refreshed."));
		expect(text("h1")).toBe("Velloran Reach");
		expect(text()).toContain("This is what was loaded before.");
		expect(text()).toContain("4 hours ago");
	}, (asked, usual) => fail && asked.path.startsWith("/v1/galaxy/system/") ? refused(503) : usual);
});

test("what nobody reported is unknown and never zero", async () => {
	await open("/system/7207301546800", async ({ text, mount, waitFor }) => {
		await waitFor(() => text("h1") === "Tau Serrat");
		expect(text()).toContain("Nobody has reported whether people live here.");
		for (const label of ["Population", "Economy", "Security", "Bodies", "Last report"]) expect(text()).toContain(`${label}Unknown`);
		expect(mount.querySelector("nav[aria-label='Parts of the system']")!.textContent).toBe("OverviewSystem viewBodiesPorts");
	});
	// People live at stations, so only their number is unknown.
	await open("/system/7207301546800", async ({ text, waitFor }) => {
		await waitFor(() => text("h1") === "Tau Serrat");
		expect(text()).toContain("17 ports, and nobody has reported how many people live here.");
		expect(text()).not.toContain("whether people live here");
	}, (asked, usual) => asked.path === "/v1/galaxy/system/7207301546800" ? { status: 200, body: { ...usual!.body as SystemRecord, known_stations: 17 } } : usual);
	const empty: SystemRecord = { address: "5", name: "Quiet Ex", position_ly: [0, 3, 4], updated_at: new Date().toISOString(), population: 0, body_count: 0, factions: [], bodies: [], stations: [] };
	await open("/system/5", async ({ text, waitFor }) => {
		await waitFor(() => text("h1") === "Quiet Ex");
		expect(text()).toContain("PopulationNone");
		expect(text()).toContain("Bodies0");
		expect(text()).toContain("Systems without people have no factions.");
	}, (asked, usual) => asked.path === "/v1/galaxy/system/5" ? { status: 200, body: empty } : usual);
});

test("missing, failed and impossible places each say what they are", async () => {
	for (const [path, words] of [
		["/system/7207301546899", "Nobody has reported this system"], ["/system/7207301546802", "The system could not be loaded. The server is busy."], ["/system/18446744073709551616", "That is not a system"],
		["/station/3700000098", "Nobody has reported this port"], ["/station/3700000099", "The port could not be loaded. The server took too long."], ["/station/18446744073709551616", "That is not a port"],
	]) await open(path, async ({ text, waitFor }) => { await waitFor(() => text().includes(words)); });
});

test("a construction site shows what was delivered, what is needed and when that was seen", async () => {
	await open(`/station/${building}`, async ({ text, all, waitFor }) => {
		await waitFor(() => text().includes("Under construction") && text().includes("Progress over time"));
		expect(text("h1")).toBe("Tamsin Relay");
		expect(text()).toContain("61% built");
		expect(text()).toContain("This is what the site reported when you docked there, 1 day ago. Others may have delivered more since.");
		expect(text()).toContain("You delivered something after this report.");
		expect(text()).toContain("16,255 t of 26,254 t");
		expect(text()).toContain("9,999 t");
		const rows = all("tbody tr").map(row => row.textContent!);
		expect(rows[0]).toContain("Aluminium");
		expect(rows[0]).toContain("1,207 of 4,815 t");
		expect(rows[0]).toContain("3,608 t");
		expect(all("tbody a").map(link => link.getAttribute("href"))[0]).toBe(`/search?commodity=Aluminium&system=${system}`);
		expect(rows.find(row => row.startsWith("Titanium"))).toContain("Not needed");
	});
});

test("a finished site is never shown as unfinished", async () => {
	await open(`/station/${complete}`, async ({ text, waitFor }) => {
		await waitFor(() => text().includes("Finished") && text().includes("Progress over time"));
		// Only the journal knows it, and the name says what it was.
		expect(text()).toContain("Surface construction siteComplete");
		expect(text()).toContain("The station is built. The game said so 8 days ago.");
		for (const words of ["Under construction", "Still needed0", "Find sellers", "% built", "Others may have delivered"]) expect(text()).not.toContain(words);
	});
});

test("a station that took over the number of a site is a station", async () => {
	await open(`/station/${building}`, async ({ text, all, waitFor }) => {
		await waitFor(() => text("h1") === "Tamsin Relay" && text().includes("Coriolis starport"));
		await act(async () => { await Bun.sleep(20); });
		expect(all('nav[aria-label^="Parts of the"] a').map(tab => tab.textContent)).toEqual(["Overview", "Market", "Outfitting", "Shipyard"]);
		expect(text()).not.toContain("61%");
	}, (asked, usual) => asked.path.endsWith("/read-station") ? { status: 200, body: { station: { id: building, name: "Tamsin Relay", type: "coriolis", updated_at: new Date().toISOString(), docked_at: new Date().toISOString(), services: ["refuel"], system: { address: system, name: "Velloran Reach" } } } } : usual);
});

test("a site that the commander never visited has no progress, and a failed read says so", async () => {
	await open("/station/3700000008", async ({ text, waitFor }) => {
		await waitFor(() => text().includes("Progress unknown"));
		expect(text()).not.toContain("0%");
	});
	const unread: Depot = { status: "ok", site: { market_id: "3700000008", newer_invalid_report: { observed_at: new Date().toISOString() } }, snapshot: { construction_progress: .2, evidence: { observed_at: new Date().toISOString() }, resources: [] } };
	await open("/station/3700000008", async ({ text, waitFor }) => {
		await waitFor(() => text().includes("A newer report from this site could not be read"));
		expect(text()).toContain("20% built");
	}, (asked, usual) => asked.path.endsWith("/construction") && asked.query.get("market_id") && asked.query.get("view") !== "history" ? { status: 200, body: unread } : usual);
	await open("/station/3700000008", async ({ text, waitFor }) => {
		await waitFor(() => text().includes("Your construction reports could not be loaded."));
		expect(text()).not.toContain("Progress unknown");
	}, (asked, usual) => asked.path.endsWith("/construction") ? refused(503) : usual);
});

test("the market says how old it is and finds a commodity", async () => {
	await open("/station/3700000001?tab=market", async ({ text, all, waitFor, mount, click, router }) => {
		await waitFor(() => all("tbody tr").length === 13);
		expect(text()).toContain("Reported 9 hours ago.");
		const gold = all("tbody tr").find(row => row.textContent!.startsWith("Gold"))!;
		// Nobody can buy it here, which is no price of 0.
		expect(gold.querySelectorAll("td")[0].textContent).toBe("—Not traded");
		const input = mount.querySelector<HTMLInputElement>('main input[type="search"]')!;
		await act(async () => {
			Object.getOwnPropertyDescriptor((window as unknown as { HTMLInputElement: { prototype: object } }).HTMLInputElement.prototype, "value")!.set!.call(input, "metals");
			input.dispatchEvent(new (window as unknown as { Event: typeof Event }).Event("input", { bubbles: true }));
		});
		expect(all("tbody th strong").map(name => name.textContent)).toEqual(["Aluminium", "Gold", "Silver", "Steel", "Titanium"]);
		// Coming back from a search finds the same rows.
		await click("tbody a", "Compare nearby");
		expect(router.state.location.href).toBe(`/search?commodity=Aluminium&system=${system}`);
		await act(async () => router.history.back());
		await waitFor(() => all("tbody tr").length === 5);
		expect(router.state.location.search as unknown).toEqual({ tab: "market", find: "metals" });
	});
	await open("/station/3700000004?tab=market", async ({ text, waitFor }) => { await waitFor(() => text().includes("No market here")); });
	await open("/station/3700000003?tab=market", async ({ text, waitFor }) => { await waitFor(() => text().includes("No prices reported")); });
});

/** Days before now and the influence from then on, by faction. */
const shares = { Rising: [[50, 10], [20, 30], [5, 44.5]], Falling: [[50, 60], [20, 41], [12, 38], [5, 30.5]], Steady: [[50, 25]], Gone: [[50, 5], [12, 0]] } as const;
/** A system whose history is known exactly. */
const measured = (now: number) => {
	const at = (days: number) => new Date(now - days * day).toISOString();
	return (asked: Asked, usual: Answer): Answer => asked.path === "/v1/galaxy/system/5" ? { status: 200, body: {
		address: "5", name: "Quiet Ex", position_ly: [0, 3, 4], updated_at: at(1), factions_at: at(1), population: 900, controlling_faction: "Falling", bodies: [], stations: [],
		factions: [{ name: "Steady", influence_percent: 25 }, { name: "Falling", influence_percent: 30.5 }, { name: "Rising", influence_percent: 44.5, active_states: ["war"] }],
	} } : asked.path.endsWith("/history") ? { status: 200, body: { history: { factions_at: at(1), influence_since: at(50),
		influence: Object.entries(shares).filter(([faction]) => faction !== "Steady").map(([faction, changes]) => ({ faction, changes: changes.map(([days, influence_percent]) => ({ at: at(days), influence_percent })) })) } } } : usual;
};

test("the influence graph has the reported shares, from the largest, on the days of the reports", async () => {
	const now = Date.now();
	await open("/system/5", async ({ text, all, mount, waitFor }) => {
		await waitFor(() => all("details").length && text().includes("44.5%"));
		const factions = () => all("table[aria-label='Minor factions'] tbody tr, [aria-label='Minor factions'] tbody tr");
		expect(factions().map(row => [row.querySelector("th strong")!.textContent, row.lastElementChild!.textContent])).toEqual([["Rising", "44.5%"], ["Falling", "30.5%"], ["Steady", "25.0%"], ["Gone", "0%"]]);
		expect(factions().map(row => row.querySelectorAll("td")[1].textContent!.trim())).toEqual(["+34.5", "−29.5", "No change", "−5.0"]);
		expect(factions().slice(0, 3).map(row => row.querySelector<HTMLElement>("td:last-child i")!.style.width)).toEqual(["44.5%", "30.5%", "25%"]);
		// A line and its row in the list have one color.
		expect(factions().map(row => row.querySelector<HTMLElement>("button")!.style.getPropertyValue("--series"))).toEqual([1, 2, 3, 4].map(color => `var(--series-${color})`));
		expect(factions()[1].textContent).toContain("In charge");
		expect(factions()[0].textContent).toContain("War");
		expect(text()).toContain("Gone");
		const values = all("details").find(details => details.querySelector("summary")?.textContent === "Show as a table") as HTMLDetailsElement;
		await act(async () => {
			values.open = true;
			values.dispatchEvent(new (window as unknown as { Event: typeof Event }).Event("toggle"));
		});
		expect([...values.querySelectorAll("thead th")].slice(1).map(cell => cell.textContent)).toEqual(["Rising", "Falling", "Steady", "Gone"]);
		const rows = [...values.querySelectorAll("tbody tr")].map(row => [...row.children].map(cell => cell.textContent!));
		// The newest first: now, the last report, and each day with a change. No other day is made up.
		expect(rows.map(([, ...shown]) => shown)).toEqual([
			["44.5%", "30.5%", "25.0%", "Not here"], ["44.5%", "30.5%", "25.0%", "Not here"], ["44.5%", "30.5%", "25.0%", "Not here"],
			["30.0%", "38.0%", "25.0%", "Not here"], ["30.0%", "41.0%", "25.0%", "5.0%"], ["10.0%", "60.0%", "25.0%", "5.0%"],
		]);
		const date = (days: number) => new Date(now - days * day).toLocaleDateString("en", { day: "numeric", timeZone: "UTC" });
		for (const [index, days] of [1, 5, 12, 20, 50].entries()) expect(rows[index + 1][0]).toMatch(new RegExp(`\\b0?${date(days)}\\b`));
		// Values hold until the next report, so the lines are steps and never slopes.
		const lines = [...mount.querySelectorAll("path")].filter(path => /^var\(--series-\d\)$/.test(path.getAttribute("stroke") ?? ""));
		const solid = lines.filter(path => !path.getAttribute("stroke-dasharray")), dotted = lines.filter(path => path.getAttribute("stroke-dasharray") === "1.5 5");
		expect(solid.map(path => path.getAttribute("stroke"))).toEqual([1, 2, 3, 4].map(color => `var(--series-${color})`));
		for (const path of solid) expect(path.getAttribute("d")).not.toMatch(/[LC]/);
		expect(solid[0].getAttribute("d")!.match(/V/g)!.length).toBeGreaterThanOrEqual(2);
		// Higher shares are drawn higher, and dots follow the last report of those that are still there.
		const end = (path: Element) => Number(path.getAttribute("d")!.match(/[V,]\s*(-?[\d.]+)(?!.*[V,])/)![1]);
		expect(end(solid[0])).toBeLessThan(end(solid[1]));
		expect(end(solid[1])).toBeLessThan(end(solid[2]));
		expect(end(solid[2])).toBeLessThan(end(solid[3]));
		// They come before the first report after the oldest one too.
		expect(dotted.filter(path => /H/.test(path.getAttribute("d") ?? "")).map(path => path.getAttribute("stroke"))).toEqual([1, 2, 3, 4, 1, 2, 3].map(color => `var(--series-${color})`));
	}, measured(now));
});

test("a faction whose influence nobody reported is unknown in the list and has no line", async () => {
	const usual = measured(Date.now());
	await open("/system/5", async ({ text, all, waitFor }) => {
		await waitFor(() => text().includes("44.5%"));
		const row = all("[aria-label='Minor factions'] tbody tr").find(row => row.textContent!.startsWith("Newcomer"))!;
		expect([...row.querySelectorAll("td")].map(cell => cell.textContent)).toEqual(["Unknown", "Unknown", "Unknown"]);
		expect(row.querySelector("button")).toBeNull();
	}, (asked, answer) => {
		const found = usual(asked, answer);
		return asked.path === "/v1/galaxy/system/5" ? { status: 200, body: { ...found!.body as SystemRecord, factions: [...(found!.body as SystemRecord).factions!, { name: "Newcomer", influence_percent: null }] } } : found;
	});
});

const depot = (progress: Partial<NonNullable<Depot["snapshot"]>>, resources: [string, number, number][]) => (asked: Asked, usual: Answer): Answer => {
	if (!asked.path.endsWith("/construction")) return usual;
	const at = new Date(Date.now() - 2 * day).toISOString();
	const snapshot = { evidence: { observed_at: at }, resources: resources.map(([display_name, required, provided]) => ({ name: display_name, display_name, required, provided, remaining: Math.max(0, required - provided) })), ...progress };
	return { status: 200, body: asked.query.get("view") === "history" ? { observations: [] } : { status: "ok", site: { market_id: building }, snapshot } };
};
test("a site says what is delivered and what is needed, and neither for the other", async () => {
	const goods: [string, number, number][] = [["Steel", 1000, 250], ["Copper", 40, 40], ["Tea", 10, 30]];
	await open(`/station/${building}`, async ({ text, all, waitFor }) => {
		await waitFor(() => text().includes("Under construction"));
		expect(all("dl div").map(fact => fact.textContent)).toEqual(expect.arrayContaining(["Delivered300 t of 1,050 t", "Still needed750 t", "Commodities done2 of 3"]));
		const rows = all("[aria-label='Commodities for the construction'] tbody tr").map(row => [...row.children].slice(0, 3).map(cell => cell.textContent));
		expect(rows).toEqual([["Steel", "250 of 1,000 t", "750 t"], ["Copper", "40 of 40 t", "Done"], ["Tea", "30 of 10 t", "Done"]]);
		expect(all("[role=progressbar], [role=meter]").map(meter => meter.getAttribute("aria-valuenow"))).toEqual(["29", "25", "100", "100"]);
		expect(text()).toContain("28% built");
		expect(text()).toContain("when you docked there, 2 days ago");
	}, depot({ construction_progress: .289, construction_complete: false, total_remaining: 750 }, goods));
	// The game's word counts, whatever is beside it.
	await open(`/station/${building}`, async ({ text, all, waitFor }) => {
		await waitFor(() => text().includes("Finished"));
		expect(text()).toContain("Orbital construction siteComplete");
		expect(text()).not.toMatch(/Under construction|28%|% built|Find sellers/);
		expect(all("a").filter(link => link.textContent!.startsWith("Find sellers"))).toEqual([]);
	}, depot({ construction_progress: .289, construction_complete: true, total_remaining: 750 }, goods));
	await open(`/station/${building}`, async ({ text, waitFor }) => {
		await waitFor(() => text().includes("Everything is delivered"));
		expect(text()).toContain("The game had not called the station finished yet.");
		expect(text()).not.toMatch(/Finished|100%|Complete/);
	}, depot({ construction_progress: 1, construction_complete: false, total_remaining: 0 }, [["Copper", 40, 40]]));
	await open(`/station/${building}`, async ({ text, waitFor }) => {
		await waitFor(() => text().includes("the report did not say how far it was"));
		expect(text()).not.toMatch(/Finished|\b0%|% built/);
	}, depot({ construction_progress: null, construction_complete: null, total_remaining: null }, []));
});

test("pages ask for the commander's data two reads at a time, and only for what they show", async () => {
	for (const [path, words, most] of [[`/system/${system}`, "Factions last reported", ["context", "construction"]], [`/system/${system}?tab=stations`, "61%", ["context", "construction"]], [`/station/${building}`, "Progress over time", ["construction", "construction"]]] as const) {
		await open(path, async ({ text, asked, waitFor }) => {
			await waitFor(() => text().includes(words));
			const reads = asked.filter(({ path }) => path.startsWith("/v1/dashboard/commander/")).map(({ path }) => path.split("/").at(-1)!);
			expect(reads.toSorted()).toEqual([...most].sort());
		});
	}
	let running = 0, together = 0;
	const read = (answer: string) => inTurn(new AbortController().signal, async () => {
		together = Math.max(together, ++running);
		await Bun.sleep(2);
		running--;
		if (answer === "bad") throw new Error("failed");
		return answer;
	});
	expect((await Promise.allSettled([read("a"), read("bad"), read("c"), read("d")])).map(({ status }) => status)).toEqual(["fulfilled", "rejected", "fulfilled", "fulfilled"]);
	expect(together).toBe(2);
	const gone = new AbortController();
	gone.abort();
	expect(inTurn(gone.signal, async () => { throw new Error("must not run"); })).rejects.toThrow("abort");
});

test("a busy server is asked again before a page says that something failed", async () => {
	const refusals = new Map<string, number>();
	const busy = (asked: Asked, usual: Answer, times: number): Answer => {
		const key = `${asked.path}${asked.query}`, before = refusals.get(key) ?? 0;
		refusals.set(key, before + 1);
		return before < times ? refused(503, "commander_reader_busy") : usual;
	};
	await open(`/station/${building}`, async ({ text, waitFor }) => {
		await waitFor(() => text().includes("Under construction") && text().includes("Progress over time"));
		expect(text()).not.toContain("could not be");
	}, (asked, usual) => busy(asked, usual, 2));
	refusals.clear();
	await open(`/system/${system}?tab=stations`, async ({ text, asked, waitFor }) => {
		await waitFor(() => text().includes("Your construction reports could not be loaded. The server is busy."));
		expect(asked.filter(({ path }) => path.endsWith("/construction"))).toHaveLength(4);
	}, (asked, usual) => asked.path.endsWith("/construction") ? busy(asked, usual, 99) : usual);
});

const later = () => {
	let release = () => {};
	const held = new Promise<void>(resolve => { release = resolve; });
	return { held, release };
};
test("the history of one system is never shown for another", async () => {
	const { held, release } = later();
	const alpha = measured(Date.now());
	const goTo = (router: ReturnType<typeof dashboardRouter>, path: string) => act(async () => { await router.navigate({ to: path }); });
	await open("/system/6", async ({ text, all, waitFor, router, click }) => {
		await waitFor(() => text("h1") === "Beta Ex");
		await goTo(router, "/system/5");
		await waitFor(() => text().includes("Left 12 days ago"));
		await click('button[aria-label="Show the line of Rising"]');
		// Beta is known already, so its page is there at once. Its history is not.
		await goTo(router, "/system/6");
		await waitFor(() => text("h1") === "Beta Ex" && text().includes("Locals"));
		expect(text()).not.toMatch(/Gone|Left|Falling/);
		expect(all("[aria-label='Loading the influence history']")).toHaveLength(1);
		expect(all("button[aria-label^='Show the line of']")).toEqual([]);
		release();
		await waitFor(() => all("details").length);
		// What was hidden there is shown here.
		expect(all("button[aria-label='Show the line of Rising']")[0].getAttribute("aria-pressed")).toBe("true");
	}, async (asked, usual) => {
		if (asked.path === "/v1/galaxy/system/6") return { status: 200, body: { address: "6", name: "Beta Ex", position_ly: [1, 2, 3], population: 5, factions: [{ name: "Locals", influence_percent: 80 }, { name: "Rising", influence_percent: 20 }], stations: [], bodies: [] } };
		if (!asked.path.endsWith("/history") || asked.body.system !== "6") return alpha(asked, usual);
		await held;
		return { status: 200, body: { history: { factions_at: new Date().toISOString(), influence_since: new Date(Date.now() - 9 * day).toISOString(), influence: [{ faction: "Locals", changes: [{ at: new Date(Date.now() - 9 * day).toISOString(), influence_percent: 70 }, { at: new Date(Date.now() - 2 * day).toISOString(), influence_percent: 80 }] }] } } };
	});
});

test("a longer time span that cannot be loaded leaves the others within reach", async () => {
	const usual = measured(Date.now()), { held, release } = later();
	const spans = (all: Page["all"]) => all("[aria-label='Time to show'] :is(label, button, a)").map(choice => choice.textContent!.trim());
	await open("/system/5", async ({ text, all, waitFor, click }) => {
		await waitFor(() => all("details").length);
		expect(spans(all)).toEqual(["30 days", "90 days", "1 year", "All"]);
		await click("[aria-label='Time to show'] :is(label, button, a)", "All");
		// The same system, so its lines stay for the moment.
		expect(all("details")).toHaveLength(1);
		release();
		await waitFor(() => text().includes("The influence history could not be loaded."));
		expect(spans(all)).toEqual(["30 days", "90 days", "1 year", "All"]);
		await click("[aria-label='Time to show'] :is(label, button, a)", "90 days");
		await waitFor(() => all("details").length && !text().includes("could not be loaded"));
	}, async (asked, answer) => {
		if (!asked.path.endsWith("/history")) return usual(asked, answer);
		if (asked.body.days === 3650) { await held; return refused(503, "galaxy_query_timeout"); }
		const found = usual(asked, answer) as { status: number; body: { history: object } };
		return { ...found, body: { history: { ...found.body.history, influence_since: new Date(Date.now() - 900 * day).toISOString() } } };
	});
});

test("a stretch of 700 days without reports is dotted, and the page claims no reports in it", async () => {
	const at = (days: number) => new Date(Date.now() - days * day).toISOString();
	const usual = measured(Date.now());
	await open("/system/5?days=all", async ({ text, all, mount, waitFor }) => {
		await waitFor(() => all("details").length);
		expect(text()).toContain("A line holds the last reported value, also through times without reports. It has dots where no report is known.");
		expect(text()).not.toContain("stored for");
		const width = (path: Element) => { const x = [...path.getAttribute("d")!.matchAll(/[MH]\s*(-?[\d.]+)/g)].map(([, x]) => Number(x)); return x.length ? Math.max(...x) - Math.min(...x) : 0; };
		const lines = [...mount.querySelectorAll("path")].filter(path => path.getAttribute("stroke") === "var(--series-1)");
		const [solid, dotted] = [false, true].map(dots => Math.max(...lines.filter(path => (path.getAttribute("stroke-dasharray") === "1.5 5") === dots).map(width)));
		// The ends come from dates, so they can differ by a rounding error.
		expect(solid).toBeCloseTo(0, 6);
		expect(dotted).toBeGreaterThan(100);
	}, (asked, answer) => asked.path.endsWith("/history") ? { status: 200, body: { history: { factions_at: at(1), influence_since: at(700), influence: [{ faction: "Rising", changes: [{ at: at(700), influence_percent: 20 }, { at: at(1), influence_percent: 44.5 }] }] } } } : usual(asked, answer));
});

test("the list says who is new here and since when others are compared", async () => {
	const at = (days: number) => new Date(Date.now() - days * day).toISOString();
	const usual = measured(Date.now());
	const influence = Object.entries({ Falling: [[50, 60], [20, 30.5]], Rising: [[20, 4], [5, 44.5]], Steady: [[5, 25]] }).map(([faction, changes]) => ({ faction, changes: changes.map(([days, influence_percent]) => ({ at: at(days), influence_percent })) }));
	await open("/system/5", async ({ all, waitFor }) => {
		await waitFor(() => all("details").length);
		expect(all("[aria-label='Minor factions'] tbody tr").map(row => row.querySelectorAll("td")[1].textContent!.trim())).toEqual(["+40.5since first seen", "−29.5", "New here"]);
	}, (asked, answer) => asked.path.endsWith("/history") ? { status: 200, body: { history: { factions_at: at(1), influence_since: at(50), influence } } } : usual(asked, answer));
});

// A little older than it says, because the page's clock can be behind.
const located = (address: string, days: number | undefined, rest: object = {}): Answer => ({ status: 200, body: { confirmed_location: { system_name: "Quiet Ex", system_address: address, star_pos_ly: [0, 3, 4], observation: days === undefined ? null : { observed_at: new Date(Date.now() - (days + .01) * day).toISOString() } }, transport_gap: false, ...rest } });
test("the commander's position comes with its age, and says if a move may be missing", async () => {
	const usual = measured(Date.now());
	for (const [answer, words] of [
		[located("5", 12), "Your last confirmed position, seen 12 days ago5 ly from Sol"],
		[located("5", undefined), "Your last confirmed position, age unknown"],
		[located("5", 12, { transport_gap: true }), "seen 12 days ago. Some journal data is missing, so you may have moved since."],
		[{ status: 200, body: { ...located("6", 2)!.body as object, confirmed_location: { system_address: "6", star_pos_ly: [0, 3, 16], observation: { observed_at: new Date(Date.now() - 2.01 * day).toISOString() } } } }, "12 ly from your last confirmed position, seen 2 days ago"],
	] as const) await open("/system/5", async ({ text, waitFor }) => {
		await waitFor(() => text().includes("confirmed position"));
		expect(text()).toContain(words);
		expect(text()).not.toContain("You are here");
	}, (asked, found) => asked.path.endsWith("/commander/context") ? answer : usual(asked, found));
});

/** The public report of the station whose construction the commander saw two days ago. */
const reportedAs = (station: object, own: ReturnType<typeof depot> = depot({ construction_progress: .289, total_remaining: 750 }, [["Steel", 1000, 250]])) => (asked: Asked, usual: Answer): Answer =>
	asked.path.endsWith("/read-station") ? { status: 200, body: { station: { id: building, name: "Ex Ship", system: null, ...station } } } : own(asked, usual);
test("progress outlasts a public report that is older or still offers construction", async () => {
	const at = (days: number) => new Date(Date.now() - days * day).toISOString();
	const tabs = (all: Page["all"]) => all('nav[aria-label^="Parts of the"] a').map(tab => tab.textContent);
	for (const station of [
		{ type: "planetary_outpost", services: ["dock", "construction"], docked_at: at(30), updated_at: at(30) }, { type: "planetary_outpost", services: ["dock", "construction"], docked_at: at(.1), updated_at: at(.1) },
		{ type: "planetary_outpost", services: ["dock"], docked_at: at(30), updated_at: at(.1) },
	]) await open(`/station/${building}`, async ({ text, all, waitFor }) => {
		await waitFor(() => text().includes("Under construction"));
		expect(text()).toContain("Construction site28% built");
		expect(tabs(all)).toEqual(["Construction", "Overview", "Market"]);
	}, reportedAs(station));
	await open(`/station/${building}`, async ({ text, all, waitFor }) => {
		await waitFor(() => text().includes("Surface outpost"));
		await act(async () => { await Bun.sleep(20); });
		expect(tabs(all)).toEqual(["Overview", "Market", "Outfitting", "Shipyard"]);
		expect(text()).not.toContain("28%");
	}, reportedAs({ type: "planetary_outpost", services: ["dock"], docked_at: at(.1), updated_at: at(.1) }));
	// Without the commander's reports nobody can tell.
	await open(`/station/${building}`, async ({ text, waitFor }) => {
		await waitFor(() => text().includes("cannot tell whether you saw this station being built"));
	}, reportedAs({ type: "planetary_outpost", services: ["dock"], docked_at: at(.1), updated_at: at(.1) }, () => refused(503)));
});

test("a report without requirements does not say that everything is delivered", async () => {
	await open(`/station/${building}`, async ({ text, waitFor }) => {
		await waitFor(() => text().includes("40% built"));
		expect(text()).toContain("The report did not list what the site needs, so nobody can tell what is missing.");
		expect(text()).not.toMatch(/Everything|Still needed/);
	}, depot({ construction_progress: .4, construction_complete: false, total_remaining: 0 }, []));
});

test("a failed read of the commander's reports is not a station that nobody knows", async () => {
	let fail = true;
	await open(`/station/${complete}`, async ({ text, waitFor, click }) => {
		await waitFor(() => text().includes("your own construction reports could not be loaded. The server is busy."));
		expect(text()).not.toContain("Nobody has reported this port");
		fail = false;
		await click("main button", "Try again");
		await waitFor(() => text().includes("Finished"));
		expect(text("h1")).toBe("Hollis Station");
	}, (asked, usual) => fail && asked.path.endsWith("/construction") ? refused(503) : usual);
});

test("nobody is said to know a station while the commander's own reports are still on their way", async () => {
	const { held, release } = later();
	await open(`/station/${complete}`, async ({ text, asked, waitFor }) => {
		await waitFor(() => asked.some(({ path }) => path.endsWith("/read-station")));
		await act(async () => { await Bun.sleep(20); });
		expect(text("h1")).toBe("Loading…");
		release();
		await waitFor(() => text("h1") === "Hollis Station");
	}, async (asked, usual) => {
		if (asked.path.endsWith("/construction")) await held;
		return usual;
	});
});

test("progress over time says what is missing from it", async () => {
	const observations = (amount: number) => Array.from({ length: amount }, (_, index) => ({ construction_progress: (amount - index) / 200, evidence: { observed_at: new Date(Date.now() - (2 + index) * day).toISOString() } }));
	const goods = depot({ construction_progress: .5, total_remaining: 750 }, [["Steel", 1000, 250]]);
	const history = (answer: Answer) => (asked: Asked, usual: Answer) => asked.query.get("view") === "history" ? answer : goods(asked, usual);
	for (const [answer, words] of [
		[{ status: 200, body: { observations: observations(3), has_more: false } }, "All 3 times that your reports said something new. Each holds"], [{ status: 200, body: { observations: observations(100), has_more: true } }, "The last 100 times that your reports said something new. Earlier ones are not shown."],
		[refused(500), "Your earlier reports from this site could not be loaded."],
	] as const) await open(`/station/${building}`, async ({ text, waitFor }) => {
		await waitFor(() => text().includes(words));
		expect(text()).toContain("50% built");
	}, history(answer));
});

test("missing journal data is mentioned at a site that is not finished", async () => {
	const gap = (progress: object) => (asked: Asked, usual: Answer): Answer => {
		const found = depot({ total_remaining: 750, ...progress }, [["Steel", 1000, 250]])(asked, usual);
		return asked.path.endsWith("/construction") && asked.query.get("view") !== "history" ? { status: 200, body: { ...found!.body as object, transport_gap: true } } : found;
	};
	const words = "Some of your journal has not arrived yet, so a newer report may still come.";
	await open(`/station/${building}`, async ({ text, waitFor }) => { await waitFor(() => text().includes("25% built")); expect(text()).toContain(words); }, gap({ construction_progress: .25 }));
	await open(`/station/${building}`, async ({ text, waitFor }) => { await waitFor(() => text().includes("Finished")); expect(text()).not.toContain(words); }, gap({ construction_complete: true }));
});

test("a system lists only the commander's sites in it", async () => {
	const site = (id: string, name: string, system_address: string | null) => ({ market_id: id, identity: { station_name: name, system_name: "Ex", system_address }, construction_progress: .5, latest_observation: { observed_at: new Date().toISOString() } });
	const usual = measured(Date.now());
	await open("/system/5?tab=stations", async ({ text, waitFor }) => {
		await waitFor(() => text().includes("Near Works"));
		expect(text()).not.toMatch(/Far Works|Lost Works/);
	}, (asked, answer) => asked.path.endsWith("/construction") ? { status: 200, body: { sites: [site("91", "Near Works", "5"), site("92", "Far Works", "6"), site("93", "Lost Works", null)] } } : usual(asked, answer));
});

test("what one commander saw is never shown for another", async () => {
	const commanders = [{ id: "ex-1", name: "Ada Ex", is_available: true }, { id: "ex-2", name: "Bo Ex", is_available: true }];
	const { held, release } = later();
	const choose = (mount: HTMLElement, id: string) => act(async () => {
		const select = mount.querySelector<HTMLSelectElement>(".commander-select select")!;
		select.value = id;
		select.dispatchEvent(new (window as unknown as { Event: typeof Event }).Event("change", { bubbles: true }));
	});
	const usual = measured(Date.now());
	const answer = async (asked: Asked, found: Answer): Promise<Answer> => {
		if (asked.path === "/v1/dashboard/commanders") return { status: 200, body: { commanders } };
		if (!asked.path.startsWith("/v1/dashboard/commander/")) return usual(asked, found);
		const second = asked.query.get("commander") === "ex-2";
		if (second) await held;
		return asked.path.endsWith("/context") ? located("5", second ? 7 : 3) : depot({ construction_progress: second ? .72 : .34, total_remaining: 750 }, [["Steel", 1000, 250]])(asked, found);
	};
	for (const [path, first, second] of [[`/station/${building}`, "34% built", "72% built"], ["/system/5", "seen 3 days ago", "seen 7 days ago"]] as const) await open(path, async ({ text, mount, asked, waitFor }) => {
		await waitFor(() => text().includes(first));
		await choose(mount, "ex-2");
		// The answer for the second has not come yet.
		expect(text()).not.toContain(first);
		release();
		await waitFor(() => text().includes(second));
		const named = asked.filter(({ path }) => path.startsWith("/v1/dashboard/commander/")).map(({ query }) => query.get("commander"));
		expect(new Set(named)).toEqual(new Set(["ex-1", "ex-2"]));
		await choose(mount, "ex-1");
		expect(text()).not.toContain(second);
	}, answer);
});

test("a private read that never ends makes room for the next one after 15 seconds", async () => {
	const usual = AbortSignal.timeout, limits: number[] = [];
	AbortSignal.timeout = limit => { limits.push(limit); return usual.call(AbortSignal, 5); };
	try {
		const forever = () => inTurn(new AbortController().signal, signal => new Promise<never>((_, reject) => signal.addEventListener("abort", () => reject(signal.reason))));
		// As many as there can be places.
		const stuck = [forever(), forever(), forever(), forever()].map(read => read.catch((error: Error) => error.name));
		expect(await Promise.race([inTurn(new AbortController().signal, async () => "next"), Bun.sleep(1000)])).toBe("next");
		expect(await Promise.all(stuck)).toEqual(Array(4).fill("TimeoutError"));
		expect(limits).toEqual(Array(5).fill(15_000));
	} finally {
		AbortSignal.timeout = usual;
	}
});

test("ports are listed by where they are, with the body that was reported or worked out", async () => {
	await open(`/system/${system}?tab=stations`, async ({ text, all, waitFor, click }) => {
		await waitFor(() => text().includes("Calloway Dock"));
		const card = (name: string) => all("article").find(card => card.textContent!.includes(name))!.textContent;
		expect(card("Calloway Dock")).toContain("Near A 3 (worked out)");
		expect(card("Sable Terminal")).toContain("Surface portOn A 3 a");
		expect(card("Ostrava Gate")).not.toContain("worked out");
		await click('nav[aria-label="Where the ports are"] a', "On the surface");
		await waitFor(() => !text().includes("Calloway Dock"));
		for (const name of ["Sable Terminal", "Harrow Point", "Dunmore Orchard"]) expect(text()).toContain(name);
	});
});

test("the page of a port says what matters for a visit, as far as it is known", async () => {
	for (const [id, has, lacks] of [
		["3700000014", ["Port or settlement", "On the surfaceStands onA 4 bGravity0.17 gAtmosphereThin argonLatitude and longitude-12.4071, 88.1203", "About the port"], ["Worked out"]],
		["3700000001", ["near A 3 (worked out)", "In spaceAt this planet or one of its moons. Worked out from its distance to the star.OrbitsNear A 3Largest padLarge", "About the station"], ["Gravity"]],
		["3700000004", ["In spaceOrbitsReported without a planetLargest padLarge"], ["Worked out"]],
		["3700000009", ["Carriers move.", "About the carrier"], ["Orbits", "without a planet"]],
	] as const) await open(`/station/${id}`, async ({ text, waitFor }) => {
		await waitFor(() => has.every(words => text().includes(words)));
		for (const words of lacks) expect(text("main")).not.toContain(words);
	});
});
