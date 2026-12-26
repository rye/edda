import { afterEach, expect, setSystemTime, spyOn, test } from "bun:test";
import { act } from "react";
import type { CommanderReads, FittedModule } from "../src/next/commander-api";
import { nextTasks } from "../src/next/commander/overview";
import { missionsNow, mayBeIncomplete, newest, span } from "../src/next/commander/words";
import { parseExact } from "../src/next/feeds";
import { blueprintName, moduleClass, moduleName } from "../src/next/names/modules";
import { emptyCommander, richCommander } from "./commander-fixtures";
import { openCommander, type CommanderPage } from "./commander-page";

/** Shortly after the last thing that the fixtures say. */
const now = Date.parse("2026-01-02T09:00:00Z"), hour = 3600_000;
let page: CommanderPage | undefined;
afterEach(async () => {
	await page?.close();
	page = undefined;
	setSystemTime();
});
const open = async (search = "", change?: (reads: CommanderReads) => void) => {
	setSystemTime(now);
	return page = await openCommander(`/commander${search}`, change);
};
const empty = (reads: CommanderReads) => void Object.assign(reads, structuredClone(emptyCommander));
const notices = (page: CommanderPage) => page.all('[role="alert"], [role="status"]').map(({ textContent }) => textContent).filter(Boolean).join(" ");
const sections = ["Overview", "Ships", "Materials", "Ranks & reputation", "Missions", "Exploration", "Travel"];
const everywhere = ["", "?tab=ships", "?tab=ships&ship=7", "?tab=ships&view=modules", "?tab=inventory", "?tab=inventory&look=list", "?tab=inventory&view=cargo", "?tab=inventory&view=locker", "?tab=ranks", "?tab=ranks&view=reputation",
	"?tab=ranks&view=engineers", "?tab=ranks&view=milestones", "?tab=missions", "?tab=missions&view=goals", "?tab=missions&view=history", "?tab=exploration", "?tab=travel", "?tab=travel&view=live"];

test("identifiers stay exact text", () => {
	expect(parseExact('{"body_id":5,"system_address":9007199254740993,"count":0,"distance":12.25}', new Set(["body_id", "system_address"])))
		.toEqual({ body_id: "5", system_address: "9007199254740993", count: 0, distance: 12.25 });
});

test("each section has an address, and going back returns to the one before", async () => {
	const page = await open();
	const current = () => page.all('nav[aria-label="Commander"] [aria-current]').map(({ textContent }) => textContent);
	expect(page.all('nav[aria-label="Commander"] a').map(({ textContent }) => textContent)).toEqual(sections);
	expect(current()).toEqual(["Overview"]);
	await page.click(page.find('nav[aria-label="Commander"] a', "Ranks"));
	await page.click(page.find('nav[aria-label="Ranks & reputation"] a', "Engineers"));
	expect(page.router.state.location.search as unknown).toEqual({ tab: "ranks", view: "engineers" });
	expect(page.mount.querySelector("h1")!.textContent).toBe("Ranks & reputation");
	// Another section does not start in the view of the last one.
	await page.click(page.find('nav[aria-label="Commander"] a', "Missions"));
	expect(page.router.state.location.search as unknown).toEqual({ tab: "missions" });
	await act(async () => page.router.history.back());
	await page.settle();
	expect(current()).toEqual(["Ranks & reputation"]);
	expect(page.text()).toContain("Sample Engineer");
});

test("no section shows times, symbols or terms that only a program needs", async () => {
	for (const search of everywhere) {
		const page = await open(search);
		const text = page.text();
		expect(text, search).not.toMatch(/\d{4}-\d\d-\d\dT|transport.gap|parser|sequence|watermark|undefined|NaN|\[object|\$[a-z_]+;|_name\b|int_|hpt_/i);
		expect(text, search).not.toContain(richCommander.context.confirmed_location!.system_address!);
		expect(page.all("h1"), search).toHaveLength(1);
		await page.close();
	}
	page = undefined;
}, 30_000);

test("an empty journal is unknown, never zero", async () => {
	for (const search of everywhere) {
		const page = await open(search, empty);
		const main = page.mount.querySelector("main")!.cloneNode(true) as HTMLElement;
		// These count what the page itself has, not the game.
		for (const own of main.querySelectorAll('[role="group"], input, label + *, div:has(> label)')) own.remove();
		if (!search.includes("live")) expect(main.textContent, search).not.toMatch(/(?<![\d.,])0(?![\d.,])/);
		expect(main.textContent, search).toMatch(/yet|Unknown|unknown|No such ship/);
		await page.close();
	}
	page = undefined;
}, 30_000);

test("a failed refresh keeps what was there, says how old it is, and offers another try", async () => {
	const page = await open("?tab=ships");
	expect(page.text()).toContain("Your journal last mentioned your ships 31 minutes ago. Checked just now.");
	page.broken.set("ships", 503);
	await page.wait(now + 3 * hour);
	expect(notices(page)).toContain("Your ships could not be refreshed. You see what was here 3 hours ago.");
	expect(page.text()).toContain("Your journal last mentioned your ships 3 hours ago. Checked 3 hours ago.");
	expect(page.text()).toContain("Fixture Runner");
	page.broken.clear();
	await page.click(page.find("button", "Try again"));
	expect(notices(page)).not.toContain("refreshed");
	expect(page.text()).toContain("Checked just now.");
});

test("a failed read leaves the others usable, and each reason has its own words", async () => {
	setSystemTime(now);
	const page = await open();
	await page.close();
	const failing = await openWith({ ships: 503, wealth: 404, unsold: [503, "journal_index_rebuilding"] });
	expect(notices(failing)).toContain("Your ships could not be loaded. Eddington keeps trying.");
	expect(notices(failing)).toContain("Eddington is still reading your journal. Your unsold data will be here soon, without a reload.");
	expect(failing.text()).toContain("This server is too old to know your balance.");
	expect(failing.text()).toContain("Synthetic Verge");
	expect(failing.text()).not.toContain("Nothing is waiting for you");
	await failing.close();
	const down = await openWith({ all: 503 });
	expect(notices(down)).toContain("Nothing on this page could be loaded. Eddington keeps trying.");
	expect(down.all('nav[aria-label="Commander"] a')).toHaveLength(sections.length);
});
/** Opens the overview with reads that fail from the start. */
async function openWith(broken: Partial<Record<keyof CommanderReads | "all", number | [number, string]>>) {
	setSystemTime(now);
	return page = await openCommander("/commander", undefined, new Map(Object.entries(broken)) as never);
}

test("missing journal entries are said once, in one line", async () => {
	const page = await open("?tab=missions", reads => { reads.openMissions.coverage.transport_gap = true; });
	expect(page.text().match(/Some entries are missing, so a few facts may be out of date\./g)).toHaveLength(1);
});

test("lists that were cleared for another commander are unknown, not empty", async () => {
	const cleared = (reads: CommanderReads) => {
		reads.factions.page.rows = []; reads.factions.coverage.reports_may_be_missing = true;
		reads.engineers.engineers = []; reads.engineers.last_listed = null; reads.engineers.coverage.may_be_outdated = true;
		reads.wealth.page.rows = reads.wealth.page.rows.slice(0, 1).map(row => ({ ...row, credits: null, credits_source: null }));
	};
	for (const [view, known, unknown] of [["reputation", "No factions yet", "Your factions are not known"], ["engineers", "No engineers yet", "Your engineers are not known"]] as const) {
		const page = await open(`?tab=ranks&view=${view}`, cleared);
		expect(page.text()).toContain(unknown);
		expect(page.text()).not.toContain(known);
		await page.close();
	}
	page = undefined;
	// A game start that did not say the credits draws none, and keeps the rest of the page.
	const overview = await open("", cleared);
	expect(overview.text()).toContain("Balance");
	expect(overview.text()).not.toMatch(/(?<![\d.,])0 Cr/);
});

test("the system leads to the map and to the stations around it from every section that names it", async () => {
	const { system_address: address } = richCommander.context.confirmed_location!;
	for (const search of ["", "?tab=exploration", "?tab=travel"]) {
		const page = await open(search);
		expect(page.find("a", "Show on the map").getAttribute("href"), search).toBe(`/explorer?system=${address}`);
		expect(page.find("a", "Stations nearby").getAttribute("href"), search).toBe(`/search?mode=stations&system=${address}`);
		if (search === "?tab=exploration") {
			const buyer = new URL(page.find("a", "Find a buyer").getAttribute("href")!, "http://fixture.test").searchParams;
			expect([buyer.get("services"), buyer.get("system")]).toEqual(["Universal Cartographics", address]);
		}
		await page.close();
	}
	page = undefined;
});

test("large addresses stay exact, and one that cannot be right leads nowhere", async () => {
	for (const address of ["9007199254740993", "18446744073709551615", null, "0", "-5", "18446744073709551616"]) {
		const page = await open("", reads => { reads.context.confirmed_location!.system_address = address; reads.survey.current_system!.name = "The system before"; });
		const links = page.all('header a[href*="system="]').map(link => link.getAttribute("href"));
		expect(links, String(address)).toEqual(address === null || address.length < 3 || address.endsWith("616") ? []
			: [`/explorer?system=${address}`, `/explorer?system=${address}`, `/search?mode=stations&system=${address}`]);
		await page.close();
	}
	page = undefined;
}, 20_000);

test("a section that breaks leaves the others usable", async () => {
	const silent = spyOn(console, "error").mockImplementation(() => {}), quiet = spyOn(console, "warn").mockImplementation(() => {});
	const page = await open("?tab=missions", reads => { reads.openMissions.page.rows = [null] as never; });
	expect(page.text()).toContain("This section cannot be shown");
	await page.click(page.find('nav[aria-label="Commander"] a', "Ships"));
	expect(page.text()).toContain("Fixture Runner");
	silent.mockRestore();
	quiet.mockRestore();
});

test("a ship opens from its card, and going back returns to the card", async () => {
	const page = await open("?tab=ships");
	const [{ ship_id }] = richCommander.ships.page.rows.filter(({ name }) => name === "Fixture Runner");
	await page.click(page.mount.querySelector(`#ship-${ship_id}`)!);
	expect(page.router.state.location.search as unknown).toEqual({ tab: "ships", ship: ship_id });
	expect(document.activeElement?.textContent).toBe("Fixture Runner");
	await act(async () => page.router.history.back());
	await page.settle();
	expect(document.activeElement?.id).toBe(`ship-${ship_id}`);
	page.reads.fittedModules.ship = null;
	await act(async () => page.router.navigate({ to: "/commander", search: { tab: "ships", ship: "999" } as never }));
	await page.settle();
	expect(page.text()).toContain("You don't own this ship");
});

test("modules say their slot and class, and lists longer than a page are whole", async () => {
	const page = await open("?tab=ships&ship=7", reads => {
		const [, rack] = reads.fittedModules.page.rows;
		reads.fittedModules.page.rows = Array.from({ length: 120 }, (_, index): FittedModule => ({ ...rack, slot: `Slot${index}_Size6` }));
	});
	expect(page.asked("fittedModules")).toBe(3);
	expect(page.all('[aria-label="Size 6 slot"]')).toHaveLength(120);
	expect(page.find("li", "Cargo Rack").textContent).toContain("Class 5E");
	expect(page.text()).toContain("The game does not list empty slots, so they are not here.");
});

test("the fleet has a filter and an order when it is large", async () => {
	const page = await open("?tab=ships", reads => {
		const [first] = reads.ships.page.rows;
		reads.ships.page.rows = ["Amber", "Birch", "Cedar", "Dune", "Ember", "Fern"].map((name, index) => ({ ...first, name, ship_id: String(index), active: index === 3, loadout: null, last_listing: { value: index * 1e6, hot: index === 1, source: first.place.source! } }));
	});
	const cards = () => page.all('[id^="ship-"] strong').map(({ textContent }) => textContent);
	expect(cards()).toEqual(["Dune", "Fern", "Ember", "Cedar", "Birch", "Amber"]);
	// What the red word means is on the page, not only in a tooltip.
	expect(page.find('[id^="ship-"]', "Birch").textContent).toContain("Hot: there is a bounty on this ship.");
	await page.type(page.mount.querySelector('input[type="search"]')!, " em ");
	expect(cards()).toEqual(["Ember"]);
	expect(page.text()).toContain("1 of 6 ships");
	await page.type(page.mount.querySelector('input[type="search"]')!, "zzz");
	expect(page.text()).toContain("No ship matches");
});

test("materials: the filter looks through all kinds, counts, and outlives a refresh", async () => {
	const page = await open("?tab=inventory", reads => { reads.inventory.materials = { Raw: { iron: 12, carbon: 300 }, Manufactured: {} }; reads.inventory.category_status.Encoded.confidence = "unknown"; });
	const cell = (name: string) => page.all("section section > div").find(({ textContent }) => textContent!.startsWith(name))?.textContent;
	const input = () => page.mount.querySelector('main input[type="search"]')!;
	expect(cell("Iron")).toBe("Iron12 / 300");
	expect(cell("Carbon")).toBe("Carbon300 / 300Full");
	expect(cell("Zinc")).toBe("Zinc0 / 250");
	const total = Number(page.text().match(/(\d+) materials/)![1]);
	await page.type(input(), " IRON ");
	expect(page.text()).toContain(`1 of ${total} materials match`);
	expect(cell("Carbon")).toBeUndefined();
	page.reads.inventory.materials.Raw!.iron = 15;
	await page.refresh();
	expect(cell("Iron")).toBe("Iron15 / 300");
	expect((input() as HTMLInputElement).value).toBe(" IRON ");
	// The game never listed this kind, so nobody knows what is there.
	await page.type(input(), "adaptive encryptors");
	expect(cell("Adaptive Encryptors Capture")).toBe("Adaptive Encryptors CaptureUnknown");
	await page.type(input(), "no such thing");
	expect(page.text()).toContain("No material is called “no such thing”");
	await page.click(page.find("button", "Show all"));
	expect(page.text()).toContain(`${total} materials`);
	await page.click(page.find("a", "Encoded"));
	expect(page.router.state.location.search as unknown).toEqual({ tab: "inventory", kind: "encoded" });
	expect(cell("Iron")).toBeUndefined();
});

test("a mission is late as soon as its time is over", async () => {
	const later = new Date(now + 2 * hour).toISOString();
	const change = (reads: CommanderReads) => { reads.openMissions.page.rows.forEach((mission, index) => Object.assign(mission, { expires_at: index ? null : later, expired: index ? null : false, reward: index ? null : 1000 })); };
	const rows = structuredClone(richCommander.openMissions.page.rows);
	const page = await open("?tab=missions", change);
	expect(page.text()).toContain(`${rows.length} jobs to do.`);
	expect(page.fact("Next deadline")).toBe("in 2 hours");
	expect(page.text()).toContain("Ends soon");
	page.reads.openMissions.missions.as_of = later;
	await page.wait(now + 3 * hour);
	expect(page.text()).toContain(`${rows.length - 1} jobs to do.`);
	expect(page.text()).toContain("Past their deadline");
});

test("the live journal shows the player's events, with a filter, a pause, details and copies", async () => {
	const page = await open("?tab=travel&view=live");
	expect(page.text()).toContain("What you do in the game shows up here, as it happens.");
	await page.write("FSDJump", { StarSystem: "Fixture Reach" });
	await page.write("Docked", { StationName: "Sample Port" });
	const rows = () => page.all(".event-list button strong").map(({ textContent }) => textContent);
	expect(rows()).toEqual(["Docked at Sample Port", "Jumped to Fixture Reach"]);

	const input = page.mount.querySelector('main input[type="search"]')!;
	await page.type(input, "jumped");
	expect(rows()).toEqual(["Jumped to Fixture Reach"]);
	expect(page.text()).toContain("1 of 2 events");
	await page.type(input, "");

	const row = page.find(".event-list button", "Docked");
	await page.click(row);
	expect(document.activeElement?.tagName).toBe("H2");
	// What comes in while someone reads does not take the focus or the details away.
	await page.write("FuelScoop");
	expect(document.activeElement?.tagName).toBe("H2");
	expect(page.mount.querySelector(".event-detail")!.textContent).toContain("Sample Port");
	await page.click(page.find("button", "Copy JSON"));
	expect(page.copied).toEqual([JSON.stringify({ StationName: "Sample Port" }, null, 2)]);
	await page.click(page.find("button", "Back to selected event"));
	expect(document.activeElement).toBe(row);

	await page.click(page.find("button", "Hold still"));
	await page.write("Undocked", { StationName: "Sample Port" });
	expect(rows()[0]).toBe("Scooped fuel");
	await page.click(page.find("button", "Go on"));
	expect(rows()[0]).toBe("Left Sample Port");
	await page.click(page.find("button", "Clear"));
	expect(rows()).toEqual([]);
	// Only the player's own journal is behind this list.
	expect(page.requests.filter(path => path.includes("eddn"))).toEqual([]);
});

test("the page renews itself after the game writes something, but not for chatter", async () => {
	const page = await open("?tab=missions");
	expect(page.asked("openMissions")).toBe(1);
	await page.write("ReceiveText");
	await page.settle(1100);
	expect(page.asked("openMissions")).toBe(1);
	await page.write("MissionAccepted");
	await page.write("Docked");
	await page.settle(1100);
	expect(page.asked("openMissions")).toBe(2);
	// What the open section does not show can wait until someone opens it.
	expect(page.asked("inventory")).toBe(0);
	Object.defineProperty(page.window.document, "hidden", { value: true, configurable: true });
	await page.write("MissionCompleted");
	await page.settle(1100);
	expect(page.asked("openMissions")).toBe(2);
}, 10_000);

test("a section asks only for what it shows", async () => {
	const page = await open("?tab=inventory&view=cargo");
	expect(new Set(page.requests.filter(path => path.startsWith("/v1/dashboard/commander/")).map(path => path.split("?")[0].split("/").at(-1)))).toEqual(new Set(["profile", "ranks", "inventory", "cargo"]));
});

test("the most urgent of the next tasks comes first, and unknown facts ask for nothing", () => {
	const reads = structuredClone(richCommander);
	expect(nextTasks({}, now)).toEqual([]);
	reads.openMissions.page.rows[0].expires_at = new Date(now + hour).toISOString();
	const tasks = nextTasks({ missions: reads.openMissions, unsold: reads.unsold, targets: reads.opportunities, survey: reads.survey, inventory: reads.inventory, address: "1" }, now);
	expect(tasks.map(({ key }) => key)).toEqual(["mission", "exobiology", "target", "materials", "survey"]);
	expect(nextTasks({ missions: reads.openMissions }, now + 48 * hour)).toEqual([]);
});

test("words for spans, ages and incomplete answers", () => {
	expect([0, 59, 60, 3600, 2 * 86400 + 5, null].map(span)).toEqual(["less than a minute", "less than a minute", "1 minute", "1 hour", "2 days", null]);
	const at = (observed_at: string | null) => ({ source: { observed_at } });
	expect(newest([at("2026-01-02T08:00:00Z"), [at("2026-01-02T08:30:00Z")], at(null), at("2030-01-01T00:00:00Z")], now)).toBe(Date.parse("2026-01-02T08:30:00Z"));
	expect(newest([at(null)], now)).toBeUndefined();
	const { coverage } = richCommander.ships;
	expect([{}, { transport_gap: true }, { truncated: true }, { ships_may_be_outdated: true }].map(more => mayBeIncomplete({ coverage: { ...coverage, transport_gap: false, truncated: false, ...more } } as never))).toEqual([mayBeIncomplete({ coverage } as never), true, true, true]);
	const [mission] = richCommander.openMissions.page.rows;
	expect(missionsNow([{ ...mission, expires_at: null, expired: null, reward: null }], now)).toMatchObject({ reward: null, unstated: 1, late: [] });
	expect(missionsNow([], now).reward).toBe(0);
});

test("modules and modifications have names even if the catalog lacks them", () => {
	const rack = { name: "Cargo Rack", category: null, class: 6, rating: "E", mount: null };
	expect([moduleName(rack, "x"), moduleClass(rack)]).toEqual(["Cargo Rack", "6E"]);
	expect(moduleName(null, "$int_newthing_size3_class2_name;")).not.toMatch(/int_|size|_name|\$/);
	expect([moduleName(null, "x", "Frachtgestell"), moduleClass(null), moduleClass({ ...rack, class: 0, rating: "A" })]).toEqual(["Frachtgestell", "", "A"]);
	expect(["FSD_LongRange", "Weapon_LongRange", "Engine_Dirty", "Weapon_BrandNew"].map(blueprintName)).toEqual(["Increased range", "Long range", "Dirty drive tuning", "Brand New"]);
});
