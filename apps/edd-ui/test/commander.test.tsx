import { afterEach, expect, setSystemTime, spyOn, test } from "bun:test";
import { act } from "react";
import type { CommanderReads, FittedModule } from "../src/next/commander-api";
import { nextTasks } from "../src/next/commander/overview";
import { closest } from "../src/next/commander/ranks";
import { doubt, missionsNow, newest, span } from "../src/next/commander/words";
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
const sections = ["Overview", "Ships", "Materials", "Ranks & reputation", "Missions", "Exploration", "Travel", "Colonies"];
const everywhere = ["", "?tab=ships", "?tab=ships&ship=7", "?tab=ships&view=modules", "?tab=inventory", "?tab=inventory&look=list", "?tab=inventory&view=cargo", "?tab=inventory&view=locker", "?tab=ranks", "?tab=ranks&view=reputation",
	"?tab=ranks&view=engineers", "?tab=ranks&view=milestones", "?tab=missions", "?tab=missions&view=goals", "?tab=missions&view=history", "?tab=exploration", "?tab=travel", "?tab=travel&view=routes", "?tab=travel&view=live"];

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
	expect(page.text().match(/Some entries of your journal are missing, so a few facts may be out of date\./g)).toHaveLength(1);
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

test("materials that the game never listed are unknown, not absent", async () => {
	for (const [confidence, text, other] of [["unknown", "The game has not said yet if you have any of these.", "You have none of these."], ["complete_applied_prefix", "You have none of these.", "The game has not said"]] as const) {
		const page = await open("?tab=inventory", reads => { reads.inventory.materials = { Raw: { iron: 1 }, Encoded: {} }; for (const status of Object.values(reads.inventory.category_status)) status.confidence = confidence; });
		await page.click(page.find("a", "Encoded"));
		expect(page.text()).toContain(text);
		expect(page.text()).not.toContain(other);
		await page.close();
	}
	page = undefined;
});

test("the overview names the ship and its station only where the commander is", async () => {
	const lede = async (change: (reads: CommanderReads) => void) => {
		const page = await open("", change), text = page.mount.querySelector("h1")!.nextElementSibling!.textContent!;
		await page.close();
		return text;
	};
	const at = (system: string | null) => (reads: CommanderReads) => Object.assign(reads.ships.page.rows[0].place, { star_system: system, station_name: "Sample Port" });
	expect(await lede(at("Synthetic Verge"))).toMatch(/^Flying Fixture Runner, a .+, in Synthetic Verge.* at Sample Port$/);
	// A taxi went on without the ship.
	for (const system of ["Example Prime", null]) {
		const text = await lede(at(system));
		expect(text).toStartWith("In Synthetic Verge");
		expect(text).not.toMatch(/Flying|Fixture Runner|Sample Port/);
	}
	expect(await lede(reads => { reads.context.confirmed_location = null; reads.survey.current_system = null; })).toMatch(/^Your ship is Fixture Runner, a [^,]+$/);
	page = undefined;
});

test("systems and stations open their own pages, if the game said which ones they are", async () => {
	setSystemTime(now);
	const large = "18446744073709551615", system = `/system/${large}`, station = "/station/5001";
	const change = (reads: CommanderReads) => {
		reads.context.confirmed_location!.system_address = reads.survey.current_system!.system_address = large;
		const gain = reads.powerplay.gains[0], [ship] = reads.ships.page.rows;
		reads.powerplay.gains = [{ ...gain, system: { ...gain.system!, name: "Synthetic Verge", system_address: large } }];
		const place = { star_system: "Synthetic Verge", station_name: "Sample Port", market_id: "5001" };
		Object.assign(ship.place, place);
		Object.assign(reads.fittedModules.ship!.place, place);
		reads.ships.page.rows.push({ ...ship, ship_id: "77", active: false, place: { ...ship.place, kind: "in_transit" } });
		Object.assign(reads.storedModules.page.rows[0], place, { in_transit: false });
	};
	const links = async (path: string, change: (reads: CommanderReads) => void) => {
		const page = await open(path, change), found = page.all<HTMLAnchorElement>('main a[href^="/system/"], main a[href^="/station/"]').map(link => `${link.textContent} ${link.getAttribute("href")}`);
		await page.close();
		return found;
	};
	const [here, port] = [`Synthetic Verge ${system}`, `Sample Port ${station}`];
	expect(await links("", change)).toEqual([here, port]);
	expect((await links("?tab=travel", change)).toSorted()).toEqual([port, here, here, here]);
	expect(await links("?tab=exploration", change)).toEqual([here]);
	expect(await links("?tab=ranks", change)).toEqual([here]);
	expect(await links("?tab=ships", change)).toEqual([port]);
	expect(await links(`?tab=ships&ship=${richCommander.ships.page.rows[0].ship_id}`, change)).toEqual([port]);
	expect(await links("?tab=ships&view=modules", change)).toContain(port);
	// Without an address that leads somewhere, a name is only a name.
	for (const address of [null, "0", "-5"]) for (const path of ["", "?tab=travel"]) expect(await links(path, reads => {
		change(reads);
		reads.context.confirmed_location!.system_address = reads.survey.current_system!.system_address = reads.powerplay.gains[0].system!.system_address = address as string;
		for (const { place } of reads.ships.page.rows) place.market_id = null;
	})).toEqual([]);
	page = undefined;
});

test("recent things are there without the part that failed, which is said", async () => {
	setSystemTime(now);
	const some = page = await openCommander("/commander?tab=travel", undefined, new Map([["endedMissions", 503]]) as never);
	expect(some.text()).toContain("Arrived in Synthetic Verge");
	expect(some.text()).toContain("This is not all of it, because a part could not be loaded.");
	await some.close();
	const none = page = await openCommander("/commander?tab=travel", undefined, new Map([["all", 503]]) as never);
	expect(none.text()).toContain("Not available right now.");
	expect(none.text()).not.toContain("Nothing yet");
});

test("each part has the age of its own facts", async () => {
	const long = new Date(now - 13 * 24 * hour).toISOString();
	const page = await open("?tab=ranks", reads => { for (const rank of reads.ranks.ranks) for (const source of [rank.rank_source, rank.progress_source]) if (source) source.observed_at = long; });
	const part = (title: string) => page.find("main section", title).querySelector("header p")!.textContent;
	expect([part("Pilots Federation"), part("Navies")]).toEqual(Array(2).fill("From your journal, 13 days ago."));
	expect(part("Powerplay")).toMatch(/^From your journal, \d+ minutes ago\.$/);
	// No line for the whole page gives the newest of them.
	expect(page.text().match(/From your journal, \d+ minutes ago/g)).toHaveLength(1);
	await page.close();
	const milestones = await open("?tab=ranks&view=milestones", reads => { reads.profile.totals_source!.observed_at = long; });
	expect(milestones.text()).toContain("From your journal, 13 days ago.");
});

test("an ordinary module change marks only the numbers that it can change", async () => {
	const change = (reads: CommanderReads) => {
		for (const read of [reads.ships, reads.fittedModules, reads.storedModules]) read.coverage.stored_modules_may_be_outdated = true;
		reads.ships.page.rows[0].loadout!.may_be_outdated = true;
		reads.fittedModules.ship!.loadout!.may_be_outdated = true;
	};
	const page = await open("", change);
	expect(page.fact("Jump range")).toBe("24.8 ly before a change");
	expect(page.fact("Value")).toBe("125M Cr before a change");
	expect(page.text()).not.toContain("missing");
	await page.close();
	const ship = await open("?tab=ships&ship=7", change);
	expect(ship.text()).toContain("before you changed a module");
	expect(ship.text()).not.toContain("missing");
	await ship.close();
	const storage = await open("?tab=ships&view=modules", change);
	expect(storage.text()).toContain("Something changed since the game last said all of this");
	expect(storage.text()).not.toContain("entries of your journal are missing");
});

test("the fleet counts only systems that are known, and a ship says if it may be lost", async () => {
	const lede = async (systems: (string | null)[]) => {
		const page = await open("?tab=ships", reads => { reads.ships.page.rows.forEach((ship, index) => { ship.place.star_system = systems[index]; }); });
		const text = page.text().match(/3 ships[^.]*\./)![0];
		await page.close();
		return text;
	};
	expect([await lede([null, null, null]), await lede(["A", null, "B"]), await lede(["A", "A", "B"])]).toEqual(["3 ships.", "3 ships in at least 2 systems.", "3 ships in 2 systems."]);
	const page = await open("?tab=ships&ship=7", reads => { reads.fittedModules.ship!.possibly_lost = reads.fittedModules.ship!.place.source; });
	expect(page.text()).toContain("May be lost");
});

test("rows of the hold and the ship locker that could not be read are not left out silently", async () => {
	const hold = await open("?tab=inventory&view=cargo", reads => { reads.cargo.items = []; reads.cargo.unreadable_rows = 2; });
	expect(hold.text()).toContain("What is in the hold could not be read");
	expect(hold.text()).toContain("2 rows of the list could not be read.");
	expect(hold.text()).not.toContain("empty");
	await hold.close();
	const locker = await open("?tab=inventory&view=locker", reads => { reads.shipLocker.unreadable_rows = 1; });
	expect(locker.text()).toContain("1 row of the list could not be read, so you have more than this.");
});

test("the last rank has no next one, and a rank that is ready comes first", async () => {
	const ranks = structuredClone(richCommander.ranks.ranks);
	Object.assign(ranks.find(({ kind }) => kind === "Trade")!, { rank: 13, name: "Elite V", progress_percent: 0 });
	Object.assign(ranks.find(({ kind }) => kind === "Empire")!, { rank: 14, name: "King", progress_percent: 100 });
	Object.assign(ranks.find(({ kind }) => kind === "Combat")!, { progress_percent: 100 });
	expect(closest(ranks).map(({ career, progress }) => [career, progress])).toEqual([["combat", 100], ["exobiologist", 65], ["explorer", 7]]);
	const page = await open("?tab=ranks", reads => { reads.ranks.ranks = ranks; });
	expect(page.text().match(/The highest there is/g)).toHaveLength(2);
	expect(page.text()).toContain("Next rankReady");
	await page.close();
	const overview = await open("", reads => { reads.ranks.ranks = ranks; });
	expect(overview.text()).toMatch(/Combat · Competent\s*Ready/);
});

test("a milestone that nobody knows is unknown, also for a screen reader", async () => {
	const page = await open("?tab=ranks&view=milestones", reads => { reads.profile.totals!.exploration.systems_visited = null; reads.profile.totals!.exploration.first_footfalls = 0; });
	const says = (name: string) => page.all("main strong").find(({ textContent }) => textContent === name)!.parentElement!.querySelector("svg")!.getAttribute("aria-label");
	expect([says("Wayfarer"), says("First boots")]).toEqual(["Unknown", "Not earned"]);
});

test("the journal counts everything it got, and leaves what programs need to administrators", async () => {
	const page = await open("?tab=travel&view=live");
	await act(async () => { for (let index = 0; index < 304; index++) page.send({ kind: "FuelScoop", payload: { event: "FuelScoop", timestamp: "2026-01-02T08:59:00Z", Scooped: index }, id: "event-id-7", sequence: 7, observed_at: "2026-01-02T08:59:00Z" }); await Bun.sleep(50); });
	expect(page.text()).toContain("304 events since you opened Eddington, 300 of them in the list");
	await page.click(page.all("[aria-label='Event list'] button")[0]);
	const detail = () => page.mount.querySelector("[data-event-detail]")!;
	expect(detail().querySelector("h3")!.textContent).toBe("Scooped fuel");
	expect(detail().querySelector("details summary")!.textContent).toBe("Details");
	const plain = detail().cloneNode(true) as Element;
	plain.querySelector("details")!.remove();
	expect(plain.textContent).toContain("1 minute ago");
	expect(plain.textContent).not.toMatch(/Sequence|Event ID|event-id-7|2026-/);
	await page.close();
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
		const links = page.all('header a[href*="system"]').map(link => link.getAttribute("href"));
		expect(links, String(address)).toEqual(address === null || address.length < 3 || address.endsWith("616") ? []
			: [`/system/${address}`, `/explorer?system=${address}`, `/search?mode=stations&system=${address}`]);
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
	expect(page.all("li").filter(item => item.textContent.includes("Cargo Rack"))).toHaveLength(120);
	expect(page.find("li", "Cargo Rack").textContent).toContain("Class 5E");
	expect(page.text()).toContain("Empty slots are left out under Optional, because");
	expect(page.text()).not.toContain("known yet");
});

test("the page of a ship has its empty slots, and says so if it doesn't know them", async () => {
	const change = (reads: CommanderReads, type: string) => {
		const { page, ship } = reads.fittedModules, [, rack] = page.rows;
		ship!.ship_type = type;
		page.rows = [{ ...rack, slot: "Slot01_Size6" }, { ...rack, slot: "Slot05_Size5", slot_size: 5, module: { ...rack.module!, class: 4 } }];
	};
	const page = await open("?tab=ships&ship=7", reads => change(reads, "Python"));
	expect(page.text()).toContain("Faulcon DeLacy · medium landing pad · 2 seats");
	const panel = (title: string) => [...page.all("section")].find(section => section.querySelector("h2")?.textContent === title)!;
	expect(panel("Optional").textContent).toContain("2 of 10 used");
	expect(panel("Optional").textContent).toContain("Slotsize 5");
	expect(panel("Optional").textContent).toContain("Empty, planetary approach suite only");
	expect(panel("Hardpoints").textContent).toContain("0 of 5 used");
	expect(panel("Hardpoints").querySelectorAll('[aria-label="Large hardpoint"]')).toHaveLength(3);
	expect(page.text()).not.toContain("left out");
	await page.close();
	const unknown = await open("?tab=ships&ship=7", reads => change(reads, "a_ship_of_tomorrow"));
	expect(unknown.text()).toContain("the slots of this type of ship are not known yet");
	expect(unknown.all("li").filter(item => item.textContent.includes("Empty"))).toHaveLength(0);
	expect(unknown.text()).not.toContain("used");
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
	const rows = () => page.all("[aria-label='Event list'] button strong").map(({ textContent }) => textContent);
	expect(rows()).toEqual(["Docked at Sample Port", "Jumped to Fixture Reach"]);

	const input = page.mount.querySelector('main input[type="search"]')!;
	await page.type(input, "jumped");
	expect(rows()).toEqual(["Jumped to Fixture Reach"]);
	expect(page.text()).toContain("1 of the 2 events in the list");
	await page.type(input, "");

	const row = page.find("[aria-label='Event list'] button", "Docked");
	await page.click(row);
	expect(document.activeElement?.tagName).toBe("H3");
	// What comes in while someone reads does not take the focus or the details away.
	await page.write("FuelScoop");
	expect(document.activeElement?.tagName).toBe("H3");
	expect(page.mount.querySelector("[data-event-detail]")!.textContent).toContain("Sample Port");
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
	const of = (more: object, view = "ships") => doubt({ page: { view }, coverage: { ...coverage, ...more } } as never);
	expect([{}, { transport_gap: true }, { truncated: true }, { starts_may_be_missing: true }, { ships_may_be_outdated: true }].map(more => of(more))).toEqual([undefined, "missing", "missing", "missing", "changed"]);
	// What a module change means for the storage says nothing about the fleet, and the other way around.
	expect([of({ stored_modules_may_be_outdated: true }), of({ stored_modules_may_be_outdated: true }, "stored_modules"), of({ ships_may_be_outdated: true }, "stored_modules")]).toEqual([undefined, "changed", undefined]);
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
