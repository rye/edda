/** What the numbers on the Commander pages say. Each is different here, so that one in the place of another shows. */
import { afterEach, expect, setSystemTime, test } from "bun:test";
import { act } from "react";
import type { CommanderReads } from "../src/next/commander-api";
import { openCommander, type CommanderPage } from "./commander-page";

const now = Date.parse("2026-01-02T09:00:00Z");
let page: CommanderPage | undefined;
afterEach(async () => { await page?.close(); page = undefined; setSystemTime(); });
const open = async (search: string, change: (reads: CommanderReads) => void) => {
	setSystemTime(now);
	return page = await openCommander(`/commander${search}`, change);
};

test("overview: credits, ship and survey", async () => {
	const page = await open("", reads => {
		reads.wealth.page.rows = [1, 2, 3].map(index => ({
			...structuredClone(reads.wealth.page.rows[0]), credits: index * 1_100_000, loan: 77_000, current_wealth: index * 50_300_000,
			credits_source: { event: "LoadGame", sequence: String(9 - index), observed_at: `2026-01-02T0${8 - index}:00:00Z` }, wealth_source: { event: "Statistics", sequence: String(9 - index), observed_at: `2026-01-02T0${8 - index}:01:00Z` },
		}));
		Object.assign(reads.ships.page.rows[0].loadout!, { max_jump_range_ly: 41.7, cargo_capacity: 96, hull_health: .63, hull_value: 2_000_000, modules_value: 5_000_000 });
		Object.assign(reads.survey.current_system!.survey!, { body_count: 19, bodies_found: 12, bodies_not_found: 7, planets: 11, planets_mapped: 3, stars: 2 });
	});
	expect(page.fact("Credits")).toBe("1.1MCr");
	expect([page.fact("Jump range"), page.fact("Cargo space"), page.fact("Hull"), page.fact("Value")]).toEqual(["41.7 ly", "96 t", "63%", "7M Cr"]);
	expect([page.fact("Left to find"), page.fact("Planets mapped"), page.fact("Stars")]).toEqual(["7", "3 of 11", "2"]);
	expect(page.mount.querySelector('[aria-label="Bodies found"]')!.getAttribute("aria-valuetext")).toBe("12 of 19");
	// The chart holds its values in a table.
	const chart = page.find("details", "Show as a table") as HTMLDetailsElement;
	await act(async () => { chart.open = true; await Bun.sleep(20); });
	const table = page.mount.querySelector('table[aria-label="Your balance"]')!;
	expect([...table.querySelectorAll("thead th")].map(({ textContent }) => textContent).slice(-2)).toEqual(["Everything you own", "Credits"]);
	const cells = [...table.querySelectorAll("tbody td")].map(({ textContent }) => textContent);
	for (const value of ["50.3M Cr", "100.6M Cr", "150.9M Cr", "1.1M Cr", "2.2M Cr", "3.3M Cr"]) expect(cells).toContain(value);
});

test("fleet: the value of all ships, and those that have none", async () => {
	const page = await open("?tab=ships", reads => {
		const [flown, stored, other] = reads.ships.page.rows;
		Object.assign(flown.loadout!, { hull_value: 2_000_000, modules_value: 5_000_000 });
		stored.last_listing!.value = 30_000_000;
		other.last_listing!.value = null;
	});
	expect(page.fact("Fleet value")).toBe("37MCr");
	expect(page.text()).toContain("without 1 ship of unknown value");
});

test("missions: what is still to earn, and what was delivered", async () => {
	const page = await open("?tab=missions", reads => {
		const rows = reads.openMissions.page.rows;
		const row = (index: number, reward: number | null, expires_at: string) => ({ ...structuredClone(rows[0]), mission_id: String(index), title: `Mission ${index}`, reward, expires_at, expired: false, cargo_progress: null });
		reads.openMissions.page.rows = [row(1, 200_000, "2026-01-03T08:00:00Z"), row(2, 30_000, "2026-01-03T09:00:00Z"), row(3, 4_000_000, "2026-01-02T08:00:00Z")];
		reads.openMissions.page.rows[0].cargo_progress = { ...rows[0].cargo_progress!, items_collected: 31, items_delivered: 18, items_total: 60, items_remaining: 42 };
	});
	expect([page.fact("Active"), page.fact("To earn")]).toEqual(["2", "230KCr"]);
	expect(page.text()).toContain("18 of 60 t delivered");
	expect(page.mount.querySelector('[role="meter"]')!.getAttribute("aria-valuenow")).toBe("30");
});

test("travel: the time played in hours", async () => {
	const page = await open("?tab=travel", reads => { reads.profile.totals!.time.played_seconds = 123 * 3600; });
	expect(page.fact("Time played")).toBe("123hours");
});

test("ranks: the way to the next one, and a reputation below zero", async () => {
	const ranks = await open("?tab=ranks", reads => { reads.ranks.ranks.find(({ kind }) => kind === "Combat")!.progress_percent = 82; });
	const combat = ranks.all("main strong").find(({ textContent }) => textContent === "Competent")!.parentElement!;
	expect(combat.querySelector('[role="meter"]')!.getAttribute("aria-valuenow")).toBe("82");
	expect(combat.textContent).toContain("Next rank82%");
	await ranks.close();
	const reputation = await open("?tab=ranks&view=reputation", () => {});
	expect(reputation.find("tr", "Synthetic Raiders").textContent).toContain("-41");
	expect(reputation.find("tr", "Example Cooperative").textContent).toContain("+74");
	expect(reputation.mount.querySelector('[aria-label="Federation"]')!.getAttribute("aria-valuetext")).toBe("Neutral · -12");
	expect(reputation.mount.querySelector('[aria-label="Federation"]')!.getAttribute("aria-valuenow")).toBe("-12.25");
});

test("one ship: each number in its own place", async () => {
	const page = await open("?tab=ships&ship=7", reads => {
		Object.assign(reads.fittedModules.ship!.loadout!, { max_jump_range_ly: 41.7, cargo_capacity: 96, fuel_capacity_main: 16, hull_health: .63, hull_value: 2_000_000, modules_value: 5_000_000, rebuy: 340_000 });
	});
	expect(["Jump range", "Cargo space", "Fuel", "Hull", "Value", "Insurance"].map(page.fact)).toEqual(["41.7ly", "96t", "16t", "63%", "7MCr", "340KCr"]);
});
