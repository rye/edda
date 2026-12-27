import { expect, test } from "bun:test";
import { act } from "react";
import { systemPlace } from "../src/next/bookmarks/api";
import { project, projection, type Camera } from "../src/next/explorer/camera";
import { trailColor } from "../src/next/explorer/expedition/trail-draw";
import { unscannedColor } from "../src/next/explorer/splat";
import { unknownDay } from "../src/next/explorer/tile-format";
import { changedExpedition, changedTrail } from "./expedition-progress-fixtures";
import { buildPyramid, routeRow, type SyntheticSystem } from "./explorer-fixtures";
import { explorer, today, type Explorer } from "./explorer-page";
import { estimatesAnswer, neighborhood } from "./potential-fixtures";

/** Three systems with a scan and twelve without one in a row, 10 ly apart, of which every other one is known from plotted routes alone. */
const systems: SyntheticSystem[] = [
	...[1, 2, 3].map(i => ({ address: BigInt(2000 + i), x: 100, y: 0, z: 100 + 3 * i, seenDay: today - 40, flags: 0 })),
	...Array.from({ length: 12 }, (_, i) => ({ address: BigInt(3001 + i), x: 110 + 10 * i, y: 0, z: 100, seenDay: i % 2 ? unknownDay : today - 40, flags: 4 })),
];
const tiles = (format: 2 | 3 = 3): Explorer => ({ status: "available", pyramid: buildPyramid(systems, { format }), format });
const readSystems = (asked: string[][] = [], scanned: readonly string[] = []) => (body: Record<string, unknown>) => {
	const addresses = body.systems as string[];
	asked.push(addresses);
	return Response.json({ systems: addresses.map(address => ({
		...routeRow(address), star_class: address === "3002" ? "TTS" : "K",
		// An undated one that a carrier names too.
		known_stations: address === "3004" ? 1 : 0,
		body_count: scanned.includes(address) ? 4 : null, updated_at: Number(address) % 2 ? "2026-11-02T12:00:00Z" : null,
	})) });
};
const camera: Camera = { mode: "2d", target: { x: 100, y: 0, z: 100 }, distance: 300, yaw: 0, pitch: 60 };
const view = "/explorer?m=2d&t=100,0,100&d=300&yaw=0&pitch=60&layer=potential";
type Page = Parameters<Parameters<typeof explorer>[2]>[0];
const list = ({ all }: Page) => all(".explorer-unscanned > li");
const names = (page: Page) => list(page).map(item => item.querySelector("strong")!.textContent);
const status = ({ get }: Page) => get(".explorer-nearest > [role=status]")!.textContent;
const button = ({ all }: Page, label: string) => all(".explorer-panels button").find(({ textContent }) => textContent === label)!;

test("the panel lists the nearest stars without a scan, says what they are and leaves out one that has a scan by now", async () => {
	const asked: string[][] = [];
	await explorer(view, { explorer: tiles(), readSystems: readSystems(asked, ["3003"]) }, async page => {
		await page.waitFor(() => list(page).length === 10);
		expect(asked).toHaveLength(1);
		expect(names(page)).toEqual([1, 2, 4, 5, 6, 7, 8, 9, 10, 11].map((n, i) => `${i + 1}. Synthuea ${3000 + n}`));
		expect(status(page)).toBe("The 10 nearest to the middle of the view");
		const [first, second] = list(page).map(({ textContent }) => textContent!);
		expect(first).toContain("10 ly");
		expect(first).toContain("K star · visited");
		expect(second).toContain("known only from a plotted route");
		expect(list(page)[2].textContent).toContain("no dated visit");
		expect(second).toContain("T Tauri");
		expect(page.get(".explorer-nearest")!.textContent).toContain("a first discovery is a chance and not a promise");
		expect(page.get(".explorer-nearest")!.textContent).not.toContain("The map wasn’t updated");
		expect(page.get(".explorer-legend")!.textContent).toContain("Stars without a scan");
		expect(page.all(".explorer-unscanned [aria-label^='Copy']")[0].getAttribute("aria-label")).toBe("Copy Synthuea 3001");
		// The estimates are an advanced part that nobody asked for.
		expect(page.get(".explorer-potential")).toBeNull();
		expect(page.fetched.some(({ path }) => path.includes("boxel"))).toBe(false);
	});
});

test("a press on empty space looks there, and a press on a star selects it", async () => {
	await explorer(view, { explorer: tiles(), readSystems: readSystems() }, async page => {
		const { get, pointer, waitFor, search } = page, canvas = get(".explorer-map")!;
		await waitFor(() => list(page).length === 10);
		const press = async (x: number, z: number) => {
			const at = project(projection(camera, { width: 960, height: 640 }), { x, y: 0, z })!;
			await pointer(canvas, "pointerdown", at.x, at.y);
			await pointer(canvas, "pointerup", at.x, at.y);
		};
		await press(205, 160);
		await waitFor(() => status(page) === "The 10 nearest to the spot that you pressed" && names(page)[0] === "1. Synthuea 3010");
		expect(get<HTMLSelectElement>(".explorer-nearest select")!.value).toBe("spot");
		expect(search().system).toBeUndefined();
		// The way back.
		await page.setSelect(get<HTMLSelectElement>(".explorer-nearest select")!, "view");
		await waitFor(() => names(page)[0] === "1. Synthuea 3001");
		await press(120, 100);
		await waitFor(() => search().system === "3002");
	});
});

test("the list begins at the commander, flies to a star and takes the list to the planner", async () => {
	const commander = () => ({ confirmed_location: { system_name: "Synthuea Start", system_address: "1", star_pos_ly: [225, 0, 100], observation: { observed_at: "2026-12-01T00:00:00Z" } } });
	await explorer(view, { explorer: tiles(), readSystems: readSystems(), commander }, async page => {
		const { click, waitFor, search } = page;
		await waitFor(() => status(page)?.includes("your last confirmed position") && list(page).length === 10);
		expect(names(page)[0]).toBe("1. Synthuea 3012");
		await click(list(page)[2].querySelector("[aria-label^='Fly to']")!);
		await waitFor(() => search().system === "3010");
		await click(button(page, "Plan expedition to these"));
		const planner = page.all("h2").find(({ textContent }) => textContent === "Plan expedition")!.closest("section")!;
		expect(planner.textContent).toContain("Synthuea Start");
		// The panel stays as it was behind the planner.
		expect(page.get(".explorer-nearest")!.closest("[hidden]")).not.toBeNull();
	});
});

test("a link to a star lists what is around it, also if the commander is elsewhere", async () => {
	const commander = () => ({ confirmed_location: { system_name: "Synthuea Start", system_address: "1", star_pos_ly: [225, 0, 100], observation: { observed_at: "2026-12-01T00:00:00Z" } } });
	await explorer(`${view}&system=3001`, { explorer: tiles(), readSystems: readSystems(), commander }, async page => {
		await page.waitFor(() => list(page).length === 10 && page.all(".explorer-nearest option").length === 2);
		expect([status(page), names(page)[0]]).toEqual(["The 10 nearest to the middle of the view", "1. Synthuea 3001"]);
	});
});

const wait = (ms: number) => act(async () => { await Bun.sleep(ms); });
const live = ({ get }: Page) => get(".explorer-nearest > [role=status]")!;

test("a list of which nearly all have a scan by now goes on, and says none only if the map has no more", async () => {
	const all = systems.filter(({ flags }) => flags & 4).map(({ address }) => String(address));
	await explorer(view, { explorer: tiles(), readSystems: readSystems([], all.slice(0, 9)) }, async page => {
		await page.waitFor(() => list(page).length === 3);
		expect(status(page)).toBe("The 3 nearest to the middle of the view");
	});
	await explorer(view, { explorer: tiles(), readSystems: readSystems([], all) }, async page => {
		await page.waitFor(() => status(page) === "There is none on the map.");
	});
	// The map has a part that could not be read, so nobody knows.
	const root = () => new Response(null, { status: 404 });
	await explorer(view, { explorer: tiles(), readSystems: readSystems(), tile: root }, async page => {
		await page.waitFor(() => status(page) === "None found, but a part of the map could not be read.");
	});
});

test("the catalog is read once the view is still, not while the panel is folded, and only results are announced", async () => {
	const asked: string[][] = [];
	await explorer(view, { explorer: tiles(), readSystems: readSystems(asked) }, async page => {
		const { waitFor, key, click, all } = page;
		const said: string[] = [];
		await waitFor(() => list(page).length === 10);
		new page.window.MutationObserver(() => said.push(live(page).textContent!)).observe(live(page) as never, { childList: true, characterData: true, subtree: true });
		for (let i = 0; i < 5; i++) {
			await key("ArrowRight");
			await wait(250);
		}
		expect(asked).toHaveLength(1);
		await waitFor(() => asked.length === 2 && list(page).length === 10);
		await waitFor(() => live(page).textContent !== "");
		expect(said.filter(Boolean)).toEqual(["The 10 nearest to the middle of the view"]);
		expect(page.get(".explorer-nearest")!.textContent).not.toContain("Looking for");
		// The marks of the last list stay on the map.
		await click(all(".explorer-nearest h2 button")[0]);
		for (let i = 0; i < 2; i++) await key("ArrowLeft");
		await wait(1100);
		expect(asked).toHaveLength(2);
		expect(live(page).textContent).toBe("");
		await click(all(".explorer-nearest h2 button")[0]);
		await waitFor(() => asked.length === 3);
	});
});

test("Look farther stays when the same position of the commander arrives again", async () => {
	// Groups far apart with one star without a scan in each, so that the nearest ones are behind many tiles.
	const groups: SyntheticSystem[] = Array.from({ length: 2000 }, (_, i) => ({
		address: BigInt(10_000 + i), x: 170 * (Math.floor(i / 5) % 20 - 10) + 3 * (i % 5), y: 0, z: 170 * (Math.floor(i / 100) - 10), seenDay: today - 40, flags: i % 5 ? 0 : 4,
	}));
	const commander = () => ({ confirmed_location: { system_name: "Synthuea Start", system_address: "1", star_pos_ly: [0, 0, 0], observation: { observed_at: "2026-12-01T00:00:00Z" } } });
	await explorer(view, { explorer: { status: "available", pyramid: buildPyramid(groups, { format: 3, leafCap: 4 }), format: 3 }, readSystems: readSystems(), commander }, async page => {
		await page.waitFor(() => button(page, "Look farther"));
		const reached = () => Number(status(page)?.match(/([\d,]+) ly/)?.[1].replace(",", "") ?? NaN);
		const before = reached();
		await page.click(button(page, "Look farther"));
		await page.waitFor(() => reached() > before);
		const farther = reached();
		await act(async () => { await page.client.refetchQueries({ queryKey: ["explorer-commander"] }); await Bun.sleep(50); });
		expect(reached()).toBe(farther);
	});
});

test("a page keeps its tiles, or falls back to older ones, while an older server answers", async () => {
	// A fresh page takes the format that the server knows.
	await explorer(view, { explorer: tiles(2), readSystems: readSystems(), knownFormats: ["1", "2"] }, async page => {
		await page.waitFor(() => list(page).length > 0);
		expect(page.get(".explorer-nearest")!.textContent).toContain("The map wasn’t updated for this yet");
	});
	// An open map does not go back.
	const options: Parameters<typeof explorer>[1] = { explorer: { ...tiles(), generation: "9" } as Explorer, readSystems: readSystems() };
	await explorer(view, options, async page => {
		await page.waitFor(() => list(page).length === 10);
		options.knownFormats = ["1", "2"];
		options.explorer = { ...tiles(2), generation: "8" } as Explorer;
		await act(async () => { await page.client.refetchQueries({ queryKey: ["explorer-manifest"] }); });
		expect(page.fetched.filter(({ path }) => path.includes("formats=")).map(({ path }) => path.split("=")[1])).toEqual(["1,2,3", "1,2,3"]);
		expect(page.get(".explorer-nearest")!.textContent).not.toContain("The map wasn’t updated");
		expect(page.fetched.some(({ path }) => path.includes("/tiles/8/"))).toBe(false);
	});
});

test("the estimates of unlisted systems open when asked for, and the browser remembers it", async () => {
	await explorer(view, { explorer: tiles(), readSystems: readSystems(), potential: (_, body) => Response.json(estimatesAnswer(body, neighborhood)) }, async page => {
		await page.waitFor(() => list(page).length === 10);
		const box = page.get<HTMLInputElement>(".explorer-unscanned-more input")!;
		expect(box.checked).toBe(false);
		await page.click(box);
		await page.waitFor(() => page.get(".explorer-potential > [role=status]")?.textContent?.startsWith("About"));
		expect(page.get(".explorer-potential h2")!.textContent).toBe("Estimated unlisted systems");
		expect(page.window.localStorage.getItem("eddington.explorer.estimates")).toBe("true");
		await page.click(box);
		expect(page.get(".explorer-potential")).toBeNull();
	});
});

test("a map from before the count says that it knows only stars from plotted routes", async () => {
	await explorer(view, { explorer: tiles(2), readSystems: readSystems() }, async page => {
		await page.waitFor(() => list(page).length > 0);
		expect(names(page)).toEqual([2, 4, 6, 8, 10, 12].map((n, i) => `${i + 1}. Synthuea ${3000 + n}`));
		expect(page.get(".explorer-nearest")!.textContent).toContain("The map wasn’t updated for this yet. It shows only the stars without a dated visit, most of them known from plotted routes");
	});
});

test("without tiles or names the panel says so, and the map stays", async () => {
	await explorer(view, { explorer: { status: "not_built" } }, async page => {
		await page.waitFor(() => status(page) === "The list needs the detailed map, which is not ready yet.");
		expect(list(page)).toHaveLength(0);
	});
	await explorer(view, { explorer: tiles(), readSystems: () => new Response(null, { status: 503 }) }, async page => {
		await page.waitFor(() => list(page).length === 10);
		expect(page.get(".explorer-nearest")!.textContent).toContain("Their names could not be read now");
		expect(page.all(".explorer-unscanned [aria-label^='Copy']")).toHaveLength(0);
	});
});

/** Counts what the overlay draws in its last frame. */
function recordOverlay({ all }: Page) {
	const seen = { ribbons: 0, corners: 0, trail: 0, numbers: [] as string[] };
	const context = new Proxy({
		clearRect: () => Object.assign(seen, { ribbons: 0, corners: 0, trail: 0, numbers: [] }),
		drawImage: () => seen.ribbons++,
		stroke() { if (this.strokeStyle === unscannedColor) seen.corners++; if (this.strokeStyle === trailColor) seen.trail++; },
		fillText: (text: string) => { if (/^\d+$/.test(text)) seen.numbers.push(text); },
		measureText: (text: string) => ({ width: 7 * text.length }),
	} as Record<string, unknown>, { get: (kept, name: string) => name in kept ? kept[name] : () => {} });
	Object.defineProperty(all(".explorer-overlay").at(-1)!, "getContext", { value: () => context });
	return seen;
}

test("bookmarks, the trail and the numbered stars have marks of their own, and hiding one leaves the others", async () => {
	const bookmark = { ...systemPlace({ address: "2001", name: "Kept", position: [100, 0, 103] }), title: "Kept", note: "", color: "blue" as const, tags: [], added_at_unix: 1 };
	await explorer(view, {
		explorer: tiles(), readSystems: readSystems(), bookmarks: [bookmark], maintain: true,
		expeditions: () => Response.json(changedExpedition), trail: () => Response.json(changedTrail),
	}, async page => {
		const { waitFor, click, key, all, get } = page, seen = recordOverlay(page);
		await waitFor(() => list(page).length === 10);
		await key("e");
		const marks = () => ({ ribbons: seen.ribbons, corners: seen.corners, trail: seen.trail > 0 });
		const everything = { ribbons: 1, corners: 10, trail: true };
		await waitFor(() => Bun.deepEquals(marks(), everything));
		expect(seen.numbers.toSorted((a, b) => Number(a) - Number(b))).toEqual(Array.from({ length: 10 }, (_, i) => String(i + 1)));
		const press = async (name: string) => click(all(".explorer-toolbar button").find(button => (button.getAttribute("aria-label") ?? button.textContent!).startsWith(name))!);
		// Folding a panel hides nothing.
		await click(get(".explorer-nearest h2 button")!);
		expect(marks()).toEqual(everything);
		await click(get('[aria-label$="the expedition"][aria-expanded]')!);
		expect(marks()).toEqual(everything);
		await press("Expedition");
		await waitFor(() => !seen.trail);
		expect(marks()).toEqual({ ...everything, trail: false });
		await press("Options");
		await press("Bookmarks");
		expect(marks()).toEqual({ ribbons: 0, corners: 10, trail: false });
		await press("Expedition");
		await waitFor(() => seen.trail);
		expect(marks()).toEqual({ ...everything, ribbons: 0 });
	});
});

test("found targets and the numbered stars each count from 1, and closing the targets leaves the stars", async () => {
	const body = (address: string, x: number) => ({ system: { address, name: `Found ${address}`, position_ly: [x, 0, 60] }, body_id: 1, name: `Found ${address} 1`, distance_ly: x, class: "rocky", landable: true });
	await explorer(view, { explorer: tiles(), readSystems: readSystems(), exploration: () => Response.json({ rows: [body("4001", 80), body("4002", 120)], search_complete: true }) }, async page => {
		const { waitFor, click, key, all, get } = page, seen = recordOverlay(page);
		await waitFor(() => list(page).length === 10);
		await key("t");
		await waitFor(() => get(".explorer-targets"));
		await click(button(page, "Find targets"));
		const numbers = () => seen.numbers.map(Number).toSorted((a, b) => a - b).join(" ");
		await waitFor(() => numbers() === "1 1 2 2 3 4 5 6 7 8 9 10");
		expect(seen.corners).toBe(10);
		expect(all(".explorer-target-list > li")).toHaveLength(2);
		await key("t");
		await waitFor(() => numbers() === "1 2 3 4 5 6 7 8 9 10");
		expect(seen.corners).toBe(10);
	});
});

test("a system of the trail can be pressed on the map, with bookmarks around it", async () => {
	const { address, position_ly } = changedTrail.steps[4];
	const bookmark = { ...systemPlace({ address: "2001", name: "Kept", position: [100, 0, 103] }), title: "Kept", note: "", color: "blue" as const, tags: [], added_at_unix: 1 };
	await explorer(view, { explorer: tiles(), bookmarks: [bookmark], maintain: true, expeditions: () => Response.json(changedExpedition), trail: () => Response.json(changedTrail) }, async page => {
		const { get, key, pointer, waitFor, search } = page, seen = recordOverlay(page);
		await waitFor(() => get('[aria-label$="the expedition"][aria-expanded]'));
		await key("e");
		await waitFor(() => seen.trail && seen.ribbons);
		const [x, y, z] = position_ly!, at = project(projection(camera, { width: 960, height: 640 }), { x, y, z })!;
		await pointer(get(".explorer-map")!, "pointerdown", at.x + 4, at.y);
		await pointer(get(".explorer-map")!, "pointerup", at.x + 4, at.y);
		await waitFor(() => search().system === address);
	});
});

test("a star of the list can be kept as a bookmark, and shows on the map at once", async () => {
	await explorer(view, { explorer: tiles(), readSystems: readSystems(), bookmarks: [] }, async page => {
		const { waitFor, click, all, key, window } = page, seen = recordOverlay(page);
		await waitFor(() => list(page).length === 10);
		await key("e");
		const buttons = () => all(".explorer-unscanned [aria-label^=Bookmark]");
		expect(buttons().map(button => button.getAttribute("aria-label"))).toEqual(names(page).map(name => name.replace(/^\d+\. /, "Bookmark ")));
		expect(seen.ribbons).toBe(0);
		await click(buttons()[1]);
		await waitFor(() => buttons()[1].getAttribute("aria-pressed") === "true" && seen.ribbons === 1);
		expect(JSON.parse(window.localStorage.getItem("eddington.bookmarks")!)).toMatchObject([{ place: "system-3002", name: "Synthuea 3002", system_address: "3002", position: [120, 0, 100] }]);
		expect(seen.corners).toBe(10);
	});
	// Nobody who can't keep any sees a button.
	await explorer(view, { explorer: tiles(), readSystems: readSystems() }, async page => {
		await page.waitFor(() => list(page).length === 10);
		expect(page.all(".explorer-unscanned [aria-label^=Bookmark]")).toHaveLength(0);
	});
});
