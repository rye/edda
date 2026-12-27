import { expect, test } from "bun:test";
import { act } from "react";
import { projection } from "../src/next/explorer/camera";
import { drawRoute } from "../src/next/explorer/expedition/draw";
import { east, far, fuelStop, north, origin, systemRow, systemsAnswer, type Row } from "./expedition-fixtures";
import { buildPyramid } from "./explorer-fixtures";
import { explorer, fixtureSystems, type Explorer } from "./explorer-page";
import { estimatesAnswer, gapsAnswer, neighborhood } from "./potential-fixtures";

type Scenario = Parameters<typeof explorer>[2];
type Fixture = Parameters<Scenario>[0];
interface Server { rows?: readonly Row[]; systems?: (body: Record<string, unknown>) => Response | undefined; catalog?: () => readonly Row[]; commander?: boolean; directory?: (url: URL) => Response }

const tiles = (): Explorer => ({ status: "available", pyramid: buildPyramid(fixtureSystems) });
const view = (mode = "2d", more = "") => `/explorer?m=${mode}&t=15,0,30&d=300&yaw=0&pitch=60&layer=potential${more}`;

/** The page with a made-up region. `asked` has the searches for systems, and `estimates` counts those for the areas. */
async function planner(path: string, { rows, systems, catalog = () => [], commander = true, directory }: Server, scenario: (page: Fixture & {
	asked: Record<string, unknown>[]; estimates: () => number; checked: Record<string, unknown>[];
	panel: () => Element; button: (label: string) => HTMLButtonElement; field: <T extends Element = HTMLInputElement>(label: string) => T;
	status: () => string; stops: () => string[]; open: () => Promise<void>; plan: (fields?: Record<string, string>) => Promise<void>;
}) => Promise<void>) {
	const asked: Record<string, unknown>[] = [], checked: Record<string, unknown>[] = [];
	let estimates = 0;
	await explorer(path, {
		explorer: tiles(), directory,
		commander: commander ? () => ({ confirmed_location: { system_name: origin.name, system_address: origin.address, star_pos_ly: [0, 0, 0], observation: { observed_at: "2026-12-01T00:00:00Z" } } }) : undefined,
		// Star colors on the map ask the same address about every class.
		stars: body => {
			if ((body.filter as { star_classes?: string[] }).star_classes?.includes("neutron_star")) return Response.json({ rows: [] });
			asked.push(body);
			return systems?.(body) ?? Response.json(systemsAnswer(body, rows));
		},
		potential: (kind, body) => {
			if (kind === "boxel-gaps") return Response.json(gapsAnswer(body, neighborhood));
			estimates++;
			return Response.json(estimatesAnswer(body, neighborhood));
		},
		readSystems: body => {
			checked.push(body);
			const known = new Map(catalog().map(({ catalog: _, ...row }) => [row.address, row]));
			return Response.json({ systems: (body.systems as string[]).map(address => known.get(address) ?? null) });
		},
	}, async page => {
		const panel = () => page.all("h2").find(({ textContent }) => textContent === "Plan expedition")?.closest("section")!;
		const button = (label: string) => page.all("button").find(({ textContent }) => textContent === label) as HTMLButtonElement;
		const field = <T extends Element>(label: string) => page.window.document.getElementById(page.all("label").find(({ textContent }) => textContent === label)!.getAttribute("for")!) as unknown as T;
		const status = () => panel().querySelector("[role=status]")!.textContent!;
		const open = async () => {
			await page.waitFor(() => page.get(".explorer-potential > [role=status]")?.textContent?.startsWith("About") && button("Plan expedition"));
			await page.click(button("Plan expedition"));
		};
		const plan = async (fields: Record<string, string> = {}) => {
			for (const [label, value] of Object.entries(fields)) await page.setRange(field<HTMLInputElement>(label), value);
			await act(async () => { panel().querySelector("form")!.dispatchEvent(new page.window.Event("submit", { bubbles: true, cancelable: true }) as unknown as Event); });
			await page.waitFor(() => !/^(Reading|Planning)/.test(status()));
		};
		await scenario({
			...page, asked, checked, estimates: () => estimates, panel, button, field: field as never, status, open, plan,
			stops: () => [...panel().querySelectorAll("ol[aria-label='Stops in order'] > li")].map(stop => stop.querySelector("button")!.textContent!),
		});
	});
}
const usual = { "Jump range, ly": "20", "Jumps per tank": "4", "Most jumps": "5" };

for (const mode of ["2d", "3d"]) test(`a region on the map gives an ordered trip with its reasons, and other rules give another one, in ${mode}`, async () => {
	await planner(view(mode), {}, async ({ open, plan, panel, asked, estimates, status, stops, field, click, setSelect, button, get, waitFor, key, search, text, window }) => {
		await open();
		expect(window.document.activeElement?.textContent).toBe("Plan expedition");
		// The panel of the estimates only steps aside.
		expect(get(".explorer-potential")!.closest("[hidden]")).not.toBeNull();
		const before = estimates();
		await act(async () => { await Bun.sleep(50); });
		expect(asked).toEqual([]);
		expect(panel().textContent).toMatch(/Your last confirmed position: Synthuea Start \(seen .*\)/);
		// No ship has a usual range.
		await plan();
		expect(panel().textContent).toContain("Enter a jump range.");
		expect(field("Jump range, ly").getAttribute("aria-invalid")).toBe("true");
		expect(asked).toEqual([]);

		await plan(usual);
		expect(asked).toHaveLength(4);
		expect(status()).toBe("3 stops of 6 known targets, at least 5 jumps");
		expect(stops()).toEqual(["1. Synthuea East 1", "2. Synthuea East 2", "3. Synthuea East 3"]);
		const said = panel().textContent!;
		for (const part of [
			"At least 2 jumps · 36 ly in a straight line · 2 of 4 jumps on this tank", "1 jump · 18 ly in a straight line · 1 of 4 jumps on this tank", "Way not checked",
			"K star, gives fuel", "Star class unknown, not counted as fuel", "L star, no fuel",
			"9 bodies missing from the records, 2 planets reported as unmapped", "4 landable bodies without a reported footfall",
			"What it could add: 35 missing bodies, 2 planets to map, 4 possible first footfalls.", "All of it is 90 ly in straight lines", "with a full tank", "3 skipped targets: 3 not worth the detour",
			"The trip ends there. The start is 90 ly away, at least 5 jumps, and that is not in the plan.",
			"This is a list of places and not a safe route.", "These are preferences and not probabilities",
		]) expect(said).toContain(part);
		expect(said).not.toMatch(/safe (?:trip|passage|to fly)|guarantee/i);
		expect(panel().querySelectorAll("[aria-label^='Copy Synthuea East']")).toHaveLength(3);
		expect(panel().querySelector("[aria-label='Copy all stops']")).not.toBeNull();

		// Other rules plan again without another read.
		await plan({ "Jump range, ly": "10" });
		expect(stops()).toEqual(["1. Synthuea East 1"]);
		await plan({ "Jump range, ly": "20", "Most jumps": "12" });
		expect(stops()).toEqual(["1. Synthuea North 1", "2. Synthuea North 2", "3. Synthuea East 1", "4. Synthuea East 2", "5. Synthuea East 3"]);
		await setSelect(field<HTMLSelectElement>("Fuel"), "none");
		expect(status()).toEndWith("options changed");
		await plan();
		expect(stops().some(stop => stop.includes("East 3"))).toBe(false);
		await setSelect(field<HTMLSelectElement>("Fuel"), "known");
		await click(panel().querySelector("input[type=checkbox]")!);
		await plan();
		expect(stops().at(-1)).toBe("Back to Synthuea Start");
		expect(asked).toHaveLength(4);

		// A stop moves the map without selecting anything, and the area stays the same.
		await click([...panel().querySelectorAll("ol button")].find(({ textContent }) => textContent!.includes("East"))!);
		await waitFor(() => String(search().t) !== "15,0,30");
		await act(async () => { await Bun.sleep(700); });
		expect(search().system).toBeUndefined();
		expect(estimates()).toBe(before);
		const at = String(search().t);
		await click(button("Show the trip"));
		await waitFor(() => String(search().t) !== at);
		expect(panel().hasAttribute("data-alone")).toBe(false);
		// It folds, for a look at the map of a phone, and keeps what it has.
		const fold = panel().querySelector("[aria-expanded]")!, content = window.document.getElementById(fold.getAttribute("aria-controls")!) as unknown as HTMLElement;
		await click(fold);
		expect([fold.getAttribute("aria-expanded"), content.hidden]).toEqual(["false", true]);
		await click(fold);
		expect(content.hidden).toBe(false);
		// The rules are kept in this browser, and the place is not.
		const stored = window.localStorage.getItem("eddington.expedition")!;
		expect(JSON.parse(stored)).toEqual({ range: "20", tank: "4", refuel: "known", back: true, jumps: "12", stops: "10" });

		await key("Escape");
		expect(panel()).toBeUndefined();
		expect(get(".explorer-potential")!.closest("[hidden]")).toBeNull();
		await waitFor(() => window.document.activeElement?.tagName !== "BODY");
		expect(button("Plan expedition")).toBeDefined();
		expect(text()).toContain("Exploration potential");
	});
});

test("without a position, the trip starts at a system that somebody selects", async () => {
	await planner(view(), { commander: false }, async ({ open, plan, panel, asked, status }) => {
		await open();
		await plan(usual);
		expect(panel().textContent).toContain("Choose a system on the map to start from.");
		expect(status()).toBe("Say where you start and how far your ship jumps.");
		expect(asked).toEqual([]);
	});
	const base = { address: "1001", name: "Synthuea Berth", position_ly: [0, 0, 0], updated_at: "2026-11-01T00:00:00Z" };
	const directory = (url: URL) => url.pathname === "/v1/galaxy/system/1001" ? Response.json(base) : url.searchParams.size ? Response.json([]) : Response.json({ error: "missing_query" }, { status: 400 });
	await planner(view("2d", "&system=1001"), { commander: false, directory }, async ({ open, field, plan, panel, stops, waitFor }) => {
		await open();
		await waitFor(() => field<HTMLSelectElement>("Start").value === "selected");
		await plan(usual);
		expect(stops()).toHaveLength(3);
		expect(panel().textContent).toContain("From Synthuea Berth, with a full tank");
	});
});

test("on a phone, showing the trip leaves the map free until somebody opens the plan again", async () => {
	await planner(view(), {}, async ({ open, plan, panel, click, button, window }) => {
		await open();
		// The region is part of the open panel, so it opens before the window gets narrow.
		window.matchMedia = ((query: string) => ({ matches: query.includes("width < 52rem"), addEventListener() {}, removeEventListener() {} })) as unknown as typeof window.matchMedia;
		await plan(usual);
		await click(button("Show the trip"));
		const fold = panel().querySelector("[aria-expanded]")!;
		expect([fold.getAttribute("aria-expanded"), panel().hasAttribute("data-alone")]).toEqual(["false", true]);
		await click(fold);
		expect([fold.getAttribute("aria-expanded"), panel().hasAttribute("data-alone")]).toEqual(["true", false]);
	});
});

test("a name is no target until the catalog has the system with its position", async () => {
	let reported: Row[] = [];
	await planner(view(), { catalog: () => reported }, async ({ open, plan, panel, click, button, waitFor, stops, status, checked, all }) => {
		await open();
		await plan(usual);
		const areas = () => [...panel().querySelectorAll("section")].at(-1)!;
		expect(areas().textContent).toContain("Unverified areas");
		expect(areas().textContent).toContain("So no area is in the plan or in its points.");
		// An area has a range of distances and no place.
		expect(areas().textContent).toMatch(/\d+ to \d+ ly from (the start|stop \d), Synthuea [^:]+: at least \d+ jumps?/);
		const before = { stops: stops(), status: status() };
		await click(button("Names to try"));
		await waitFor(() => areas().querySelector("[aria-label^='Copy']"));
		expect(areas().textContent).toContain("Nobody has confirmed that these systems exist.");
		expect(areas().textContent).toContain("Not verified");
		await click(button("Ask the catalog"));
		await waitFor(() => button("Ask the catalog again"));
		const [address] = checked[0].systems as string[];
		expect(address).toMatch(/^\d+$/);
		expect(areas().textContent).toMatch(/None of \d+ are in the catalog now/);
		expect(button("Add to the targets")).toBeUndefined();
		expect({ stops: stops(), status: status() }).toEqual(before);
		// Somebody plots a route there, and its waypoint has a position. It lies one jump from the start.
		reported = [systemRow(address, [0, 0, -18], { undated: true, star: "F", name: "Synthuea Found" })];
		await click(button("Ask the catalog again"));
		await waitFor(() => button("Add to the targets"));
		expect({ stops: stops(), status: status() }).toEqual(before);
		await click(button("Add to the targets"));
		await waitFor(() => status().includes("of 7 known targets"));
		await plan({ "Most jumps": "7" });
		expect(stops()).toContain("1. Synthuea Found");
		expect(areas().textContent).toContain("In the targets");
		expect(all("[aria-label='Copy Synthuea Found']")).toHaveLength(1);
	});
});

test("a trip without a way back, a part that was not read and an unreachable target all say so", async () => {
	const trap = systemRow("90000000801", [36, 0, 0], { bodies: 5, star: "L", name: "Synthuea Trap" });
	let failing = true;
	const systems = (body: Record<string, unknown>) => (body.filter as { survey?: string }).survey && failing ? Response.json({ error: "galaxy_query_timeout" }, { status: 503 })
		: (body.filter as { catalog?: string[] }).catalog?.[0] === "undated" ? Response.json({ rows: [], search_complete: false, searched_radius_ly: 12.5 }) : undefined;
	await planner(view(), { rows: [trap, systemRow("90000000802", [90, 0, 0], { bodies: 30, star: null, name: "Synthuea Edge" })], systems }, async ({ open, plan, panel, click, button, status, stops, waitFor }) => {
		await open();
		await click(panel().querySelector("input[type=checkbox]")!);
		await plan({ ...usual, "Jumps per tank": "2", "Most jumps": "20" });
		expect(status()).toBe("1 stop of 2 known targets, at least 2 jumps, without a way back");
		const said = panel().textContent!;
		for (const part of ["There is no known way back.", "The search for planets to map or walk on failed: The search timed out. Plan again to repeat it.",
			"The search for systems without a dated visit came only 12.5 ly into the area.", "No known fuel in time on the way there"]) expect(said).toContain(part);
		// Planning again repeats what failed.
		failing = false;
		await click(button("Assume fuel on the way"));
		await waitFor(() => status().includes("2 stops"));
		expect(stops().at(-1)).toBe("Back to Synthuea Start");
		expect(panel().textContent).toContain("Assumes fuel on the way");
		expect(panel().textContent).not.toContain("to map or walk on failed");
	});
});

test("nothing to find and nothing within reach are different answers", async () => {
	await planner(view(), { rows: [fuelStop] }, async ({ open, plan, status, stops }) => {
		await open();
		await plan(usual);
		expect(status()).toBe("The public records lack nothing in this area. Systems that nobody reported are not in them.");
		expect(stops()).toEqual([]);
	});
	await planner(view(), { rows: [east[2], far] }, async ({ open, plan, status, stops, panel }) => {
		await open();
		await plan({ ...usual, "Most jumps": "3" });
		// The far one is outside of the area.
		expect(status()).toBe("None of 1 known target can be reached within these limits.");
		expect(stops()).toEqual([]);
		expect(panel().textContent).toContain("Too far: at least 5 jumps, and 3 are allowed");
	});
	await planner(view(), { systems: () => new Response(null, { status: 500 }) }, async ({ open, plan, status, button, asked }) => {
		await open();
		await plan(usual);
		expect(status()).toStartWith("Search is unavailable.");
		expect(button("Try again")).toBeDefined();
		expect(asked).toHaveLength(4);
	});
});

test("the map draws a leg of one jump solid, any longer one broken, and leaves the brush as it was", () => {
	const strokes: { dash: number[]; to: number[] }[] = [];
	let dash: number[] = [], to: number[] = [];
	const ctx = { beginPath() {}, moveTo() {}, lineTo: (...at: number[]) => { to = at; }, setLineDash: (next: number[]) => { dash = next; }, stroke: () => { strokes.push({ dash, to }); } } as unknown as CanvasRenderingContext2D;
	const p = projection({ mode: "2d", target: origin.position, distance: 200, yaw: 0, pitch: 60 }, { width: 800, height: 600 });
	const leg = (row: Row, unverified: boolean) => ({ to: { position: { x: row.position_ly[0], y: 0, z: row.position_ly[2] } }, unverified }) as never;
	drawRoute(ctx, p, { start: origin.position, marks: [], legs: [leg(north[0], false), leg(east[0], true)] });
	// Each has a halo below it.
	expect(strokes.map(({ dash }) => dash.length > 0)).toEqual([false, false, false, true]);
	expect(dash).toEqual([]);
	expect(ctx.globalAlpha).toBe(1);
});
