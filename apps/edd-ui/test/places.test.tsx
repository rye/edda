// The pages of a system and a station, and what they make of the answers.
import { notifyManager, QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createMemoryHistory, RouterProvider } from "@tanstack/react-router";
import { expect, test } from "bun:test";
import { Window } from "happy-dom";
import { act } from "react";
import { answerPlace } from "../preview/places";
import type { Body, Depot, SystemRecord } from "../src/next/places/api";
import { bodyTree, filters, genera, realRings, shortName, type Orbiting } from "../src/next/places/body-tree";
import { buildOf, depotBuild, percentText, totals } from "../src/next/places/construction-data";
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
async function open(path: string, scenario: (page: Page) => Promise<void>, change: (asked: Asked, usual: Answer) => Answer = (_, usual) => usual) {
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
			const found = change(one, answerPlace(one.path, one.query, one.body));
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
	// It ends at zero and is not drawn after that.
	expect(line("Gone")).toEqual([[30, 15], [20, 0], [10, null], [1, null], [0, null]]);
	// Without any influence there is nothing to draw, which is not zero.
	expect(series.map(({ id }) => id)).not.toContain("Silent");
	// One that left before the window is no part of it.
	expect(influenceOf(factions, history, now, 7).rows.map(({ name }) => name)).toEqual(["Rising", "Steady", "Silent"]);
});

test("a faction that arrived has no line before that, and without stored changes there are none", () => {
	const now = Date.UTC(2026, 5, 30), at = (days: number) => new Date(now - days * day).toISOString();
	const history = { factions_at: at(0), influence_since: at(20), influence: [{ faction: "New", changes: [{ at: at(5), influence_percent: 4 }] }] };
	const { series, rows } = influenceOf([{ name: "New", influence_percent: 4 }], history, now);
	expect(series[0].points[0]).toEqual([now - 20 * day, null]);
	expect(series[0].points.find(([, value]) => value !== null)).toEqual([now - 5 * day, 4]);
	expect(rows[0].change).toBe(0);
	const none = influenceOf([{ name: "Old", influence_percent: 60 }], { factions_at: at(3), influence_since: null, influence: null }, now);
	expect([none.series, none.since, none.rows[0].influence_percent, none.rows[0].change]).toEqual([[], undefined, 60, undefined]);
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
	expect(realRings(gas)).toHaveLength(1);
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
	// Nothing is left to arrive at a finished site.
	expect(buildOf({ construction_complete: true }, { market_id: "1", awaiting_report_after_contribution: true }).outdated).toBe(false);
});

test("too much of one commodity does not hide what another lacks", () => {
	const row = (required: number, provided: number) => ({ name: "", display_name: "", required, provided, remaining: Math.max(0, required - provided) });
	expect(totals([row(10, 25), row(10, 0)])).toEqual({ required: 20, provided: 10, remaining: 10, done: 1, kinds: 2 });
});

test("names are words, and services that a station lacks are only the usual ones", () => {
	expect(["Orbital Construction Site: Ex Hub", "Planetary Construction Site: Ex Hub", "Ex Hub", null].map(name => [siteType(name), stationName({ name })])).toEqual([
		["space_construction_depot", "Ex Hub"], ["planetary_construction_depot", "Ex Hub"], ["construction_depot", "Ex Hub"], ["construction_depot", "Unnamed station"],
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
		const card = (name: string) => all("article").find(card => card.textContent!.includes(name))!.textContent;
		expect(card("Tamsin Relay")).toContain("Built when you last docked61%");
		expect(card("Hollis Station")).toContain("ConstructionComplete");
		// Nobody knows how far this one is.
		expect(card("Corvane Flats")).not.toMatch(/%|Complete|Built/);
		await click("article a", "Calloway Dock");
		await waitFor(() => text("h1") === "Calloway Dock");
		expect(router.state.location.pathname).toBe("/station/3700000001");
		await act(async () => router.history.back());
		await waitFor(() => text("h1") === "Velloran Reach");
		expect(all('nav[aria-label="Parts of the system"] [aria-current]').map(tab => tab.textContent)).toEqual(["Stations10"]);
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
		expect(mount.querySelector("nav[aria-label='Parts of the system']")!.textContent).toBe("OverviewBodiesStations");
	});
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
		["/station/3700000098", "Nobody has reported this station"], ["/station/3700000099", "The station could not be loaded. The server took too long."], ["/station/18446744073709551616", "That is not a station"],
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
		expect(all('nav[aria-label="Parts of the station"] a').map(tab => tab.textContent)).toEqual(["Overview", "Market", "Outfitting", "Shipyard"]);
		expect(text()).not.toContain("61%");
	}, (asked, usual) => asked.path.endsWith("/read-station") ? { status: 200, body: { station: { id: building, name: "Tamsin Relay", type: "coriolis", updated_at: new Date().toISOString(), services: ["refuel"], system: { address: system, name: "Velloran Reach" } } } } : usual);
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
			["44.5%", "30.5%", "25.0%", "Unknown"], ["44.5%", "30.5%", "25.0%", "Unknown"], ["44.5%", "30.5%", "25.0%", "Unknown"],
			["30.0%", "38.0%", "25.0%", "0.0%"], ["30.0%", "41.0%", "25.0%", "5.0%"], ["10.0%", "60.0%", "25.0%", "5.0%"],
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
		expect(dotted.filter(path => /H/.test(path.getAttribute("d") ?? "")).map(path => path.getAttribute("stroke"))).toEqual([1, 2, 3].map(color => `var(--series-${color})`));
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

test("pages ask for the commander's data one read at a time, and only for what they show", async () => {
	for (const [path, words, most] of [[`/system/${system}`, "Factions last reported", ["context"]], [`/system/${system}?tab=stations`, "61%", ["context", "construction"]], [`/station/${building}`, "Progress over time", ["construction", "construction"]]] as const) {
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
	expect((await Promise.allSettled([read("a"), read("bad"), read("c")])).map(({ status }) => status)).toEqual(["fulfilled", "rejected", "fulfilled"]);
	expect(together).toBe(1);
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
