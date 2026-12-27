/** Travel's routes: what the catalog lacked before a plot, and what nobody can say. */
import { afterEach, expect, setSystemTime, test } from "bun:test";
import { act } from "react";
import type { CommanderReads, RouteCheck } from "../src/next/commander-api";
import { openCommander, type CommanderPage } from "./commander-page";

let page: CommanderPage | undefined;
afterEach(async () => { await page?.close(); page = undefined; setSystemTime(); });
const open = async (search = "", change?: (reads: CommanderReads) => void) => {
	setSystemTime(Date.parse("2026-01-02T09:00:00Z"));
	return page = await openCommander(`/commander?tab=travel&view=routes${search}`, change);
};
const table = (page: CommanderPage, label: string) => [...page.all("table").find(table => table.getAttribute("aria-label") === label)!.querySelectorAll("tbody tr")].map(row => [...row.children].map(cell => cell.textContent));
const choose = async (page: CommanderPage, label: string, value: string) => {
	const id = page.find("label", label).getAttribute("for"), select = page.all<HTMLSelectElement>("select").find(select => select.id === id)!;
	await act(async () => { select.value = value; select.dispatchEvent(new page.window.Event("change", { bubbles: true }) as unknown as Event); });
	await page.settle();
};
const asked = (page: CommanderPage) => page.requests.filter(path => path.includes("/routes/reconnaissance")).map(path => new URL(path, "http://fixture.test").searchParams);

test("a route says what the catalog lacked, in jumps and in systems, with the doubts apart", async () => {
	const page = await open();
	expect(table(page, "What the catalog had").map(([kind, ...counts]) => [kind!.split(/(?<=[a-z])(?=[A-Z])/)[0], ...counts])).toEqual([
		["Not in the catalog", "1", "1"], ["Known only from routes", "2", "1"], ["Survey incomplete", "1", "1"], ["Body count matches", "0", "1"],
	]);
	expect(page.fact("Whole route")).toBe("5 jumps, 5 systems");
	expect(page.text()).toContain("Uncertain: 1 jump, 1 system");
	expect(page.text()).toContain("perhaps only because of this route");
	expect(page.text()).toContain("1 jump, 1 system: missing when an earlier route was checked");
	expect(page.text()).toContain("none of this promises credit for a first discovery");
	const rows = table(page, "Waypoints");
	expect(rows.map(([system]) => system)).toEqual(["Synthetic VergeStart, class K", "Sample DriftJump 1, class M", "Example HollowJump 2, class F", "Sample DriftJump 3, class M", "Fixture LanternJump 4, class N", "Specimen GateJump 5, class G"]);
	expect(rows[2][1]).toContain("Uncertain");
	expect(rows[4].slice(1)).toEqual(["Not in the catalog", "None known", "None known"]);
	expect(rows[5][2]).toBe("3 of 12");
});

test("route coverage distinguishes a completed check from a verified import", async () => {
	const page = await open("", ({ routeCheck: { baseline } }) => { baseline!.catalog!.dump_loaded_at = null; });
	expect(page.text()).toContain("The full import could not be verified");
	expect(page.text()).not.toContain("The full catalog import was verified");
});

test("without a check nothing counts as missing", async () => {
	for (const [status, words] of [["pending", "still to be checked"], ["not_configured", "has no galaxy catalog"], ["unreadable", "could not be read"], ["not_retained", "no longer kept"], ["partial", "only some systems"]]) {
		const page = await open("", ({ routeCheck: { baseline } }) => { baseline!.status = status; });
		expect(page.text(), status).toContain(words);
		await page.close();
	}
	page = undefined;
});

test("two routes compare by address, and the choice is in the address", async () => {
	let ids: string[] = [];
	const page = await open("", ({ routes, routeCheck }) => {
		ids = routes.routes.map(({ route_id }) => route_id!);
		const { route, baseline, summary } = structuredClone(routeCheck) as Required<RouteCheck>;
		summary!.classes.not_in_catalog = { jumps: 7, systems: 6 };
		routeCheck.compared_with = { route: route!, baseline: baseline!, summary: summary!, shared_systems: 2 };
		routeCheck.page!.rows.forEach((row, index) => { row.on_other_route = index === 2; });
	});
	await choose(page, "Compare with", ids[1]);
	expect(page.router.state.location.search as object).toMatchObject({ compare: ids[1] });
	expect([asked(page).at(-1)!.get("route_id"), asked(page).at(-1)!.get("compare_to")]).toEqual(ids);
	expect(table(page, "What the catalog had")[0].slice(1)).toEqual(["1", "1", "7", "6"]);
	expect(page.fact("On both routes")).toBe("2 systems");
	expect(table(page, "Waypoints").map(row => row.at(-1))).toEqual(["Not there", "Not there", "Also there", "Not there", "Not there", "Not there"]);
	// The other one becomes the route, and is not compared with itself.
	await choose(page, "Route", ids[1]);
	expect(asked(page).at(-1)!.get("route_id")).toBe(ids[1]);
	expect(asked(page).at(-1)!.has("compare_to")).toBe(false);
});

test("the pages of a long route belong to one plot, also after a new one", async () => {
	const page = await open("", ({ routeCheck }) => {
		const { page } = routeCheck, [row] = page!.rows;
		page!.rows = Array.from({ length: 70 }, (_, index) => ({ ...row, index, is_start: index === 0, star_system: `Example ${index}`, system_address: String(18446744073709551000n + BigInt(index)) }));
		page!.total = 70;
	});
	expect(table(page, "Waypoints")).toHaveLength(64);
	expect(page.text()).toContain("Waypoints 1 to 64 of 70.");
	await page.click(page.find("button", "Later"));
	expect(table(page, "Waypoints").map(([system]) => system)[0]).toStartWith("Example 64");
	expect(page.find("a", "Example 69").getAttribute("href")).toContain("18446744073709551069");
	expect(new Set(asked(page).map(query => query.get("route_id")))).toEqual(new Set([page.reads.routes.routes[0].route_id]));
	await page.click(page.find("button", "Earlier"));
	expect(page.text()).toContain("Waypoints 1 to 64 of 70.");
});

test("a plot without waypoints is said, and an unknown route in the address opens the latest", async () => {
	const page = await open("&route=gone", ({ routes }) => { routes.routes.unshift({ ...routes.routes[0], route_id: null, status: "unobserved", waypoint_count: null, first_system: null, last_system: null }); });
	expect(page.text()).toContain("You plotted another route after these, but its waypoints did not arrive.");
	expect(asked(page)[0].get("route_id")).toBe(page.reads.routes.routes[1].route_id);
});
