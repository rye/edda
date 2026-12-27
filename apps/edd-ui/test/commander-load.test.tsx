/** How often the Commander pages ask, and what they do when the server has no free place. */
import { afterEach, beforeEach, expect, test } from "bun:test";
import type { CommanderReads, FactionReputation } from "../src/next/commander-api";
import { changedBy, knownEvents } from "../src/next/commander/changes";
import { refreshLimits, withFirstPage, type ReadName } from "../src/next/commander/reads";
import { patience } from "../src/next/private-reads";
import { openCommander, type CommanderPage } from "./commander-page";

let page: CommanderPage | undefined;
const usual = { ...refreshLimits };
beforeEach(() => { Object.assign(refreshLimits, { freshMs: 300, settleMs: 20 }); });
afterEach(async () => { await page?.close(); page = undefined; Object.assign(refreshLimits, usual); });
const open = async (search = "", change?: (reads: CommanderReads) => void) => page = await openCommander(`/commander${search}`, change);
const reads = (page: CommanderPage) => page.requests.filter(path => path.startsWith("/v1/dashboard/commander/")).map(path => path.replace(/^.*\/commander\//, "").split(/[?&]limit/)[0]);
const factions = (many: number) => (reads: CommanderReads) => {
	const [first] = reads.factions.page.rows;
	reads.factions.page.rows = Array.from({ length: many }, (_, index) => ({ ...first, faction: `Synthetic Faction ${index}` }));
	reads.factions.page.total = many;
};

test("the reads of the overview wait for each other, with the top of the page first", async () => {
	const page = await open("", () => {});
	expect(page.server).toMatchObject({ refused: 0, most: 2 });
	expect(new Set(reads(page)).size).toBe(11);
	expect(reads(page).slice(0, 4)).toEqual(["profile", "ranks", "ships?view=ships", "context"]);
	page.server.delay = 10;
	page.requests.length = 0;
	// Every section, one after the other, faster than the server answers.
	for (const section of ["Ships", "Materials", "Ranks", "Missions", "Exploration", "Travel", "Overview"]) await page.click(page.find('nav[aria-label="Commander"] a', section));
	await page.settle(400);
	expect(page.server).toMatchObject({ refused: 0, most: 2 });
	expect(page.all('main [aria-label^="Loading"]')).toEqual([]);
});

test("a place that something else holds only delays a read, and the old values stay", async () => {
	const page = await open("?tab=missions");
	page.server.places = 0;
	page.reads.openMissions.page.rows[0].title = "Deliver a newer thing";
	const asked = page.asked("openMissions");
	// Long enough that the last repeat is still to come when the page is checked, also on a slow machine.
	patience.wait = 200;
	const refreshed = page.refresh();
	await page.until(() => page.asked("openMissions") >= asked + 2);
	expect(page.text()).toContain("Deliver 40 units of Beer");
	expect(page.all('main [role="alert"]')).toEqual([]);
	expect(page.text()).not.toContain("could not be refreshed");
	page.server.places = 2;
	patience.wait = 1;
	await refreshed;
	expect(page.text()).toContain("Deliver a newer thing");
	// Without an end it is a failure, and says so.
	page.server.places = 0;
	await page.refresh();
	expect(page.text()).toContain("Your missions could not be refreshed.");
	expect(page.asked("openMissions")).toBeLessThanOrEqual(asked + 4 + 4);
});

test("the map from events to reads is what the documentation says", async () => {
	const readers: Record<string, ReadName[]> = {
		location: ["context"], materials: ["inventory"], exploration: ["opportunities"], "body context": ["bodyContext"], "system survey": ["survey"], "unsold data": ["unsold"],
		"owned ships": ["ships", "fittedModules", "storedModules"], missions: ["openMissions", "endedMissions"], profile: ["profile", "wealth"], ranks: ["ranks"], "faction reputation": ["factions"],
		engineers: ["engineers"], "community goals": ["communityGoals"], powerplay: ["powerplay"], routes: ["routes", "routeCheck"],
	};
	// Parts of the server that no page here shows.
	const elsewhere = new Set(["construction", "body scans", "technology brokers", "analyzed organics", "vouchers", "crime debts", "trades", "expeditions"]);
	const document = await Bun.file(new URL("../../../docs/JOURNAL-EVENT-SUPPORT.md", import.meta.url)).text();
	const rows = [...document.matchAll(/^\| `(\w+)` \|[^|]+\|([^|]*)\|/gm)].map(([, event, by]) => [event, by.split(",").map(name => name.trim()).filter(Boolean)] as const);
	expect(rows.length).toBeGreaterThan(150);
	for (const [event, by] of rows) {
		expect(by.filter(name => !readers[name] && !elsewhere.has(name)), event).toEqual([]);
		const expected = new Set(by.flatMap(name => readers[name] ?? []));
		// These start or change a mission that goes on.
		if (["CargoDepot", "MissionAccepted", "MissionRedirected"].includes(event)) expected.delete("endedMissions");
		// Files that the game writes next to the journal.
		if (event === "Cargo") expected.add("cargo");
		if (event === "ShipLocker") expected.add("shipLocker");
		expect([...changedBy(event)].toSorted(), event).toEqual([...expected].toSorted());
	}
	const documented = new Set(rows.map(([event]) => event));
	expect(knownEvents.filter(event => !documented.has(event))).toEqual([]);
});

test("events that change nothing ask for nothing, and a flood of others asks now and then", async () => {
	const page = await open("?tab=ranks&view=reputation", factions(1500));
	expect(page.asked("factions")).toBe(1);
	const before = page.requests.length;
	for (const kind of ["ShipTargeted", "Music", "ReceiveText", "SomethingNew"]) for (let index = 0; index < 5; index++) await page.write(kind);
	await page.settle(100);
	expect(page.requests).toHaveLength(before);
	const started = performance.now();
	while (performance.now() - started < 1000) await page.write("FSDJump", { StarSystem: "Fixture Reach" });
	const during = page.asked("factions"), took = performance.now() - started;
	// One for each 300 ms, not one for each of the many jumps.
	expect(during).toBeGreaterThan(2);
	expect(during).toBeLessThanOrEqual(2 + Math.ceil(took / 300));
	// The last event is not lost, and after its refresh it is quiet.
	await page.settle(500);
	const after = page.asked("factions");
	expect(after).toBeGreaterThan(during - 1);
	await page.settle(500);
	expect(page.asked("factions")).toBe(after);
	expect(page.server.refused).toBe(0);
}, 10_000);

test("an event renews only the reads that it changes, and a section that is not open waits", async () => {
	const page = await open("?tab=missions");
	await page.settle(320);
	const before = { goals: page.asked("communityGoals"), profile: page.asked("profile") };
	await page.write("MissionAccepted");
	await page.settle(100);
	expect(page.asked("openMissions")).toBe(2);
	expect([page.asked("communityGoals"), page.asked("profile"), page.asked("endedMissions")]).toEqual([before.goals, before.profile, 0]);
}, 10_000);

test("a hidden page asks for nothing until someone looks", async () => {
	const page = await open("?tab=missions");
	await page.settle(320);
	const hide = (hidden: boolean) => { Object.defineProperty(page.window.document, "hidden", { value: hidden, configurable: true }); Object.defineProperty(page.window.document, "visibilityState", { value: hidden ? "hidden" : "visible", configurable: true }); };
	hide(true);
	const before = page.requests.length;
	for (let index = 0; index < 5; index++) await page.write("MissionCompleted");
	await page.settle(500);
	// Not even something that asks directly.
	const direct = page.refresh();
	await page.settle(100);
	expect(page.requests).toHaveLength(before);
	hide(false);
	page.window.document.dispatchEvent(new page.window.Event("visibilitychange"));
	await direct;
	expect(page.asked("openMissions")).toBe(2);
}, 10_000);

test("long lists begin with one page, and a search gets the others and says so", async () => {
	const page = await open("?tab=ranks&view=reputation", factions(1500));
	expect(page.text()).toContain("These are the 100 that changed last, of 1,500 factions.");
	page.server.delay = 5;
	await page.type(page.mount.querySelector('main input[type="search"]')!, "Faction 1499");
	expect(page.text()).toContain("Not found so far");
	expect(page.text()).toContain("Getting the others.");
	await page.until(() => !page.text().includes("Getting the others."));
	expect(page.all("tbody tr").map(row => row.querySelector("th")!.textContent)).toEqual(["Synthetic Faction 1499"]);
	expect(page.asked("factions")).toBe(15);
	expect(page.server.refused).toBe(0);
	// A refresh reads the first page again, and the others stay.
	await page.refresh();
	expect(page.asked("factions")).toBe(16);
	expect(page.text()).toContain("1 of 1,500 factions");
}, 10_000);

test("past missions: Travel asks for the latest, and History gets the others on request", async () => {
	const many = (reads: CommanderReads) => {
		const [first] = reads.endedMissions.page.rows;
		reads.endedMissions.page.rows = Array.from({ length: 130 }, (_, index) => ({ ...first, mission_id: String(index), title: `Trip ${index}` }));
		reads.endedMissions.page.total = 130;
	};
	const travel = await open("?tab=travel", many);
	expect(travel.asked("endedMissions")).toBe(1);
	await travel.close();
	const page = await open("?tab=missions&view=history", many);
	expect(page.text()).toContain("These are the 50 that ended last, of 130 missions.");
	page.broken.set("endedMissions", 500);
	await page.click(page.find("button", "Get them all"));
	expect(page.text()).toContain("The others could not be loaded.");
	page.broken.clear();
	await page.click(page.find("button", "Try again"));
	await page.settle(50);
	expect(page.asked("endedMissions")).toBeGreaterThan(3);
	expect(page.text()).not.toContain("that ended last");
	expect(page.text()).toContain("of 130");
}, 10_000);

test("a new first page goes in front, and never leaves a hole", () => {
	const row = (faction: string) => ({ faction }) as FactionReputation;
	const names = (held: { rows: readonly FactionReputation[]; next: number | null }) => [held.rows.map(({ faction }) => faction).join(""), held.next];
	const answer = (rows: string, total: number, next_offset: number | null) => ({ total, next_offset, rows: [...rows].map(row) as never[] });
	const first = withFirstPage<FactionReputation>({ rows: [], next: null }, answer("ab", 6, 2), "faction");
	expect(names(first)).toEqual(["ab", 2]);
	const more = { ...first, rows: [..."abcd"].map(row), next: 4 };
	// One that changed moves to the front, and a new one pushes the others back.
	expect(names(withFirstPage(more, answer("ca", 6, 2), "faction"))).toEqual(["cabd", 4]);
	expect(names(withFirstPage(more, answer("xa", 7, 2), "faction"))).toEqual(["xabcd", 5]);
	// With nothing in common, what is between them is unknown.
	expect(names(withFirstPage(more, answer("xy", 8, 2), "faction"))).toEqual(["xy", 2]);
	expect(names(withFirstPage(more, answer("a", 1, null), "faction"))).toEqual(["a", null]);
	expect(names(withFirstPage(more, answer("ab", 3, 2), "faction"))).toEqual(["ab", 2]);
});
