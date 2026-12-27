import { afterEach, expect, test } from "bun:test";
import { act } from "react";
import { buildPyramid, routeRow, type SyntheticSystem } from "./explorer-fixtures";
import { openCommander, type CommanderPage } from "./commander-page";

let page: CommanderPage | undefined;
afterEach(async () => {
	await page?.close();
	page = undefined;
});

/** Eight stars without a scan 100 ly from the commander, and three of them farther away on the other side. */
const systems: SyntheticSystem[] = [
	...Array.from({ length: 8 }, (_, i) => ({ address: BigInt(9001 + i), x: 1100 + i, y: 50, z: 2000, seenDay: 65_535, flags: 4 })),
	...Array.from({ length: 3 }, (_, i) => ({ address: BigInt(9101 + i), x: 820 - i, y: 50, z: 2000, seenDay: 4000, flags: 4 })),
	...Array.from({ length: 9 }, (_, i) => ({ address: BigInt(9201 + i), x: 1000, y: 50 + i, z: 2010, seenDay: 4000, flags: 0 })),
];
async function open({ format = 3, status = "available", place = [1000, 50, 2000], made = systems }: { format?: 2 | 3; status?: string; place?: number[] | null; made?: SyntheticSystem[] } = {}, answer: (path: string) => Response | Promise<Response> | undefined = () => undefined) {
	const pyramid = buildPyramid(made, { format });
	page = await openCommander("/commander?tab=exploration", reads => {
		if (place) Object.assign(reads.context.confirmed_location!, { star_pos_ly: place });
		else reads.context.confirmed_location = null;
	}, undefined, (path, init) => {
		const other = answer(path);
		if (other) return other;
		if (path === "/v1/dashboard/galaxy/explorer") return status !== "available" ? { status } : { status, generation: "7", format, started_at: "2026-01-01T10:00:00.000000Z", completed_at: "2026-01-01T11:00:00.000000Z", manifest: pyramid.manifestJson };
		const tile = path.match(/^\/v1\/dashboard\/galaxy\/explorer\/tiles\/7\/(.+)$/)?.[1];
		if (tile) return pyramid.bytes.has(tile) ? new Response(pyramid.bytes.get(tile)!.slice(0)) : new Response(null, { status: 404 });
		if (path === "/v1/dashboard/search/galaxy/read-systems") return { systems: (JSON.parse(String(init!.body)) as { systems: string[] }).systems.map(address => (routeRow(address))) };
	});
	return page;
}
const card = (page: CommanderPage) => page.all("section").find(section => section.querySelector("h2")?.textContent === "Unscanned nearby");

test("the best pockets around the commander lead to the map", async () => {
	const page = await open();
	await page.until(() => !!card(page));
	const spots = [...card(page)!.querySelectorAll("li")];
	expect(spots.map(spot => spot.querySelector("strong")!.textContent)).toEqual(["8 stars without a scan", "3 stars without a scan"]);
	expect(spots[0].textContent).toMatch(/10\d ly from you · within 20 ly of Synthuea 900\d/);
	expect(card(page)!.textContent).toContain("a first discovery is a chance and not a promise");
	const link = new URL(spots[0].querySelector("a")!.getAttribute("href")!, "http://fixture.test").searchParams;
	expect([link.get("layer"), link.get("m")]).toEqual(["potential", "3d"]);
	expect(link.get("t")).toMatch(/^110\d,50,2000$/);
	expect(link.get("system")).toContain("900");
	const names = spots.map(spot => spot.querySelector("a")!.getAttribute("aria-label")!);
	expect(names[0]).toMatch(/^Show on the map: Synthuea 900\d$/);
	expect(new Set(names).size).toBe(2);
	expect(card(page)!.textContent).not.toContain("looked at");
	// The stars around the commander were read once, however often the position arrives.
	const reads = page.requests.filter(path => path.includes("/explorer") || path.endsWith("read-systems")).length;
	await page.refresh();
	expect(page.requests.filter(path => path.includes("/explorer") || path.endsWith("read-systems"))).toHaveLength(reads);
});

test("without a known position or a detailed map, there is no card and no request for tiles", async () => {
	expect(card(await open({ place: null }))).toBeUndefined();
	expect(page!.requests.some(path => path.includes("/explorer"))).toBe(false);
	await page!.close();
	expect(card(await open({ status: "not_built" }))).toBeUndefined();
	expect(page!.text()).toContain("Unsold data");
});

test("nothing nearby is said with the distance that was looked at, and an older map says what it lacks", async () => {
	const far = await open({ place: [9000, 0, 9000] });
	await far.until(() => !!card(far));
	expect(card(far)!.textContent).toContain("None within 250 ly of you.");
	await far.close();
	const old = await open({ format: 2 });
	await old.until(() => !!card(old));
	expect(card(old)!.textContent).toContain("8 stars without a scan");
	expect(card(old)!.querySelectorAll("li")).toHaveLength(1);
	expect(card(old)!.textContent).toContain("only stars without a dated visit are here");
});

test("a crowd says how far it was searched, also if there are pockets", async () => {
	const at = (i: number, step: number) => ((i * step) % 1 - 0.5) * 500;
	const made = Array.from({ length: 120_000 }, (_, i): SyntheticSystem => ({ address: BigInt(20_000 + i), x: at(i, 0.8191725134), y: at(i, 0.6710436067) / 2, z: at(i, 0.5497004779), seenDay: 4000, flags: i % 20 ? 0 : 4 }));
	const page = await open({ place: [0, 0, 0], made });
	await page.until(() => !!card(page));
	expect(card(page)!.querySelectorAll("li")).toHaveLength(5);
	const within = Number(card(page)!.textContent!.match(/only those within (\d+) ly were looked at/)![1]);
	expect(within).toBeGreaterThan(75);
	expect(within).toBeLessThan(250);
});

test("after a jump the card stays until the new places are there", async () => {
	const place = [1000, 50, 2000];
	let held: ((answer: Response) => void) | undefined, hold = false;
	const page = await open({ place }, path => hold && path.endsWith("read-systems") ? new Promise(done => { held = done; }) : undefined);
	await page.until(() => !!card(page));
	expect(card(page)!.textContent).toContain("from you");
	hold = true;
	// The answers of the server have the same array.
	place.splice(0, 3, 900, 50, 2000);
	await act(async () => { await page.client.refetchQueries({ predicate: ({ queryKey }) => queryKey.includes("position") }); });
	await page.until(() => card(page)?.textContent?.includes("Looking around your new position") ?? false);
	expect(card(page)!.querySelectorAll("li")).toHaveLength(2);
	expect(card(page)!.textContent).toContain("from your last position");
	expect(card(page)!.textContent).not.toContain("from you ");
	await page.until(() => !!held);
	held!(Response.json({ systems: [routeRow("9101"), routeRow("9102"), routeRow("9103"), routeRow("9001"), routeRow("9002"), routeRow("9003")] }));
	await page.until(() => !card(page)!.textContent!.includes("Looking around"));
	expect(card(page)!.querySelector("li")!.textContent).toMatch(/^8 stars without a scan200 ly from you/);
});

test("a refused sign-in is passed on, whichever read it was", async () => {
	for (const refused of ["/explorer", "/tiles/7/0/0/0", "read-systems"]) {
		const page = await open({}, path => path.endsWith(refused) ? Response.json({ error: "unauthorized" }, { status: 401 }) : undefined);
		const said = () => page.text().includes("refused a request");
		await page.until(said);
		expect([refused, said()]).toEqual([refused, true]);
		await page.close();
	}
});
