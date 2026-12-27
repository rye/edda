import { focusManager } from "@tanstack/react-query";
import { mock, expect, test } from "bun:test";
import { act } from "react";
import { commanderContextPath } from "../src/next/explorer-view";
import { project, projection, type Camera } from "../src/next/explorer/camera";
import { commanderLocation, commanderPollMs, commanderRefetchMs, commanderRetryMs } from "../src/next/explorer/commander";
import { slowTileMs } from "../src/next/explorer/tile-notice";
import { FeedHttpError, ReaderRefused } from "../src/next/feeds";
import { buildPyramid, dayOf, syntheticGalaxy } from "./explorer-fixtures";
import { explorer, fixtureSystems, today, type Explorer, type Fetched } from "./explorer-page";

const notBuilt: Explorer = { status: "not_built" };
/** A directory that knows no system. */
const emptyDirectory = (url: URL) => url.searchParams.size ? Response.json({ systems: [], search_complete: true }) : Response.json({ error: "missing_query" }, { status: 400 });
/** What a choice in the toolbar's menus says below its label. */
const isOff = (button: Element) => button.getAttribute("aria-disabled") === "true";
const noteOf = (button: Element) => document.getElementById(button.getAttribute("aria-describedby")!)!.textContent;
const tileRequests = (fetched: Fetched[]) => fetched.filter(entry => entry.path.includes("/explorer/tiles/")).map(entry => entry.path);

test("the explorer route fills the page below the header and draws the snapshot grid when tiles are not built", async () => {
	await explorer("/explorer", { explorer: notBuilt }, async ({ get, all, text, waitFor, search, fetched }) => {
		await waitFor(() => text().includes("The detailed map is not ready yet. Its tiles are not built. Showing the store snapshot's"));
		expect(get("canvas.explorer-map")!.getAttribute("role")).toBe("application");
		expect(get('nav[aria-label="Dashboard"] a[href="/explorer"]')!.getAttribute("aria-current")).toBe("page");
		// One search box, in the explorer toolbar rather than the header.
		await waitFor(() => all('[role="combobox"]').length === 1);
		expect(get('.explorer-toolbar [role="combobox"]')).not.toBeNull();
		expect(get(".explorer-notice")!.textContent).toContain("the store snapshot's 1,000 ly galaxy grid");
		expect(get(".explorer-about")!.textContent).toContain("Snapshot grid");
		// The view is written to the URL in canonical form.
		await waitFor(() => search().m === "2d");
		expect(search().t).toBe("0,0,25000");
		expect(tileRequests(fetched)).toEqual([]);
	});
});

test("loading a URL restores the view, camera keys rewrite it, and invalid values fall back", async () => {
	await explorer("/explorer?m=3d&t=100,5,200&d=1500&yaw=30&pitch=40&age=12&layer=age", { explorer: notBuilt },
		async ({ get, waitFor, key, search, router }) => {
			await waitFor(() => get(".explorer-age output")?.textContent === "1 year");
			expect(get('[aria-label="Projection"] button[aria-pressed="true"]')!.textContent).toBe("3D");
			// A threshold shows the stale share whatever the layer in the URL.
			expect(get('[aria-label="Color by"] button[aria-pressed="true"]')!.textContent).toBe("Stale share");
			expect(get(".explorer-hover")!.textContent).toBe("3D · 1,500 ly from X 100 · Z 200");
			expect(search()).toMatchObject({ m: "3d", t: "100,5,200", d: 1500, yaw: 30, pitch: 40, age: 12, layer: "age" });
			await key("+");
			await waitFor(() => search().d === 1200);
			await key("e");
			await waitFor(() => search().yaw === 45);
			// Another entry in history applies its view.
			await act(async () => { await router.navigate({ to: "/explorer", search: { ...search(), t: "-50,0,75", d: 400 } }); });
			await waitFor(() => get(".explorer-hover")!.textContent === "3D · 400 ly from X -50 · Z 75");
		});
	await explorer("/explorer?m=4d&t=1,2&d=-5&age=7&layer=heat&system=abc", { explorer: notBuilt }, async ({ waitFor, search, get }) => {
		await waitFor(() => search().m === "2d" && search().layer === undefined && search().system === undefined);
		expect(search().t).toBe("0,0,25000");
		// Seven months is not a snapshot step; the nearest older step is a year.
		await waitFor(() => search().age === 12);
		expect(get(".explorer-age output")!.textContent).toBe("1 year");
	});
});

test("the projection toggle keeps the target and follows the 2 and 3 keys", async () => {
	await explorer("/explorer?m=2d&t=10,0,20&d=800&yaw=0&pitch=45", { explorer: notBuilt }, async ({ get, all, click, key, waitFor, search }) => {
		await waitFor(() => get(".explorer-map"));
		const [flat, deep] = all('[aria-label="Projection"] button');
		expect(flat.getAttribute("aria-pressed")).toBe("true");
		await click(deep);
		expect(deep.getAttribute("aria-pressed")).toBe("true");
		await waitFor(() => search().m === "3d");
		expect(search().t).toBe("10,0,20");
		expect(search().d).toBe(800);
		await key("2");
		await waitFor(() => search().m === "2d");
		expect(flat.getAttribute("aria-pressed")).toBe("true");
		await key("3");
		await waitFor(() => search().m === "3d");
		// F toggles the filled viewport where the Fullscreen API is unavailable; Escape leaves it.
		await key("f");
		expect(get(".explorer")!.getAttribute("data-fullscreen")).toBe("filled");
		await key("Escape");
		expect(get(".explorer")!.getAttribute("data-fullscreen")).toBe("none");
	});
});

test("projection interruptions land before switching, zooming or dragging", async () => {
	await explorer("/explorer?m=3d&t=100,10,200&d=800&yaw=30&pitch=45", { explorer: notBuilt },
		async ({ get, waitFor, key, pointer, window, search }) => {
			await waitFor(() => get(".explorer-map"));
			const canvas = get(".explorer-map")!;
			const frames = new Map<number, FrameRequestCallback>();
			let id = 0;
			Object.defineProperty(window, "requestAnimationFrame", { value: (cb: FrameRequestCallback) => {
				frames.set(++id, cb);
				return id;
			}, configurable: true });
			Object.defineProperty(window, "cancelAnimationFrame", { value: (n: number) => frames.delete(n), configurable: true });
			const tick = (now: number) => act(async () => {
				const queued = [...frames.values()];
				frames.clear();
				for (const callback of queued) callback(now);
			});
			const tickFlight = (ms: number) => tick(performance.now() + ms);
			const begin = async () => { await key("2"); await tickFlight(250); };
			const finish = async () => { await key("3"); await tickFlight(700); };
			await begin();
			await finish();
			await waitFor(() => get('[aria-label="Projection"] [aria-pressed="true"]')?.textContent === "3D");
			await begin();
			await key("+");
			await waitFor(() => search().d === 640);
			expect(search()).toMatchObject({ m: "2d", yaw: 30, pitch: 45 });
			await finish();
			await begin();
			await pointer(canvas, "pointerdown", 480, 320);
			await pointer(canvas, "pointermove", 520, 320);
			await pointer(canvas, "pointerup", 520, 320);
			await tickFlight(20);
			await waitFor(() => search().t !== "100,10,200");
			expect(search()).toMatchObject({ m: "2d", yaw: 30, pitch: 45 });
			await finish();
			await waitFor(() => search().m === "3d");
			expect(search()).toMatchObject({ yaw: 30, pitch: 45 });
		});
});

test("clicking a snapshot cell lists its systems through the directory and a row opens the inspector", async () => {
	const row = { address: "18446744073709551615", name: "Fixture Reach", position_ly: [600, 4, 1400], updated_at: "2025-01-01T00:00:00Z" };
	const directory = (url: URL) => {
		if (url.pathname === "/v1/galaxy/systems") return url.searchParams.size ? Response.json({ systems: [row], search_complete: true }) : Response.json({ error: "missing_query" }, { status: 400 });
		return Response.json(row);
	};
	await explorer("/explorer?m=2d&t=500,0,1500&d=3000&yaw=0&pitch=45", { explorer: notBuilt, directory },
		async ({ get, waitFor, pointer, click, search, fetched, key }) => {
			await waitFor(() => get(".explorer-notice"));
			const canvas = get("canvas.explorer-map")!;
			// The viewport is 960 × 640 without layout; its center is the cell X 0–1,000, Z 1,000–2,000.
			await pointer(canvas, "pointerdown", 480, 320);
			await pointer(canvas, "pointerup", 480, 320);
			await waitFor(() => get('[aria-label="Systems in cell"] .system-results button'));
			expect(fetched.map(entry => entry.path)).toContain("/v1/galaxy/systems?x0=0&z0=1000&x1=1000&z1=2000&limit=50");
			expect(get('[aria-label="Systems in cell"]')!.textContent).toContain("Snapshot50 systems");
			await click(get('[aria-label="Systems in cell"] .system-results button')!);
			await waitFor(() => search().system === row.address);
			expect(get(".explorer")).not.toBeNull();
			await waitFor(() => get('[aria-label="System inspector"] h2')?.textContent === "Fixture Reach");
			expect(fetched.map(entry => entry.path)).toContain(`/v1/galaxy/system/${row.address}`);
			// Choosing a row flies to the system.
			await waitFor(() => search().t === "600,4,1400" && search().d === 60);
			await key("Escape");
			await waitFor(() => search().system === undefined);
		});
});

test("tiles replace the fallback when a generation is built, and clicking a drawn system selects it", async () => {
	const pyramid = buildPyramid(fixtureSystems);
	await explorer("/explorer?m=2d&t=100,10,200&d=100&yaw=0&pitch=45", { explorer: { status: "available", pyramid } },
		async ({ get, waitFor, pointer, search, fetched, text }) => {
			await waitFor(() => tileRequests(fetched).includes("/v1/dashboard/galaxy/explorer/tiles/7/0/0/0"));
			await waitFor(() => get(".explorer-about")!.textContent!.includes("Tiles · generation 7 · 4 systems"));
			await waitFor(() => get(".explorer-about")!.textContent!.includes("1 tile · 4 points"));
			expect(text()).not.toContain("Map tiles are not built");
			const canvas = get("canvas.explorer-map")!;
			await pointer(canvas, "pointerdown", 480, 320);
			await pointer(canvas, "pointerup", 480, 320);
			await waitFor(() => search().system === "1001");
			await waitFor(() => fetched.some(entry => entry.path === "/v1/galaxy/system/1001"));
			// A click on a drawn system keeps the view.
			expect(search().t).toBe("100,10,200");
			// The snapshot only stands in for tiles, so it is not read while a generation is published.
			expect(fetched.some(entry => entry.path === "/v1/dashboard/galaxy/coverage")).toBe(false);
		});
});

test("tiles are drawn by level of detail and stay within the request budget", async () => {
	const spread = Array.from({ length: 40 }, (_, i) => ({
		address: BigInt(5000 + i), x: (i % 8) * 4000 - 16000, y: 0, z: Math.floor(i / 8) * 4000, seenDay: today - 10 * i, flags: 0,
	}));
	const pyramid = buildPyramid(spread, { leafCap: 4 });
	await explorer("/explorer?m=2d&t=0,0,8000&d=60000&yaw=0&pitch=45&layer=density", { explorer: { status: "available", pyramid }, tileDelayMs: 20 },
		async ({ get, waitFor, fetched, tiles }) => {
			await waitFor(() => tileRequests(fetched).length > 1);
			await waitFor(() => /\d+ tiles ·/.test(get(".explorer-about")!.textContent!) && !get(".explorer-loading"));
			const levels = tileRequests(fetched).map(path => Number(path.split("/").at(-3)));
			expect(tileRequests(fetched)[0]).toBe("/v1/dashboard/galaxy/explorer/tiles/7/0/0/0");
			// At 60,000 ly a level-3 cell (256 ly) is under 4 px, so nothing finer is requested.
			expect(levels.includes(1) && levels.includes(2) && levels.includes(3)).toBe(true);
			expect(Math.max(...levels)).toBe(3);
			expect(tiles.max).toBeLessThanOrEqual(4);
			expect(new Set(tileRequests(fetched)).size).toBe(tileRequests(fetched).length);
		});
});

test("the age threshold recolors without a request and lists matching snapshot cells", async () => {
	const directory = (url: URL) => url.searchParams.size ? Response.json([]) : Response.json({ error: "missing_query" }, { status: 400 });
	await explorer("/explorer?m=2d&t=0,0,0&d=9000&yaw=0&pitch=45", { explorer: notBuilt, directory },
		async ({ get, all, waitFor, setRange, key, search, fetched, click, pointer }) => {
			await waitFor(() => get(".explorer-notice"));
			const slider = get<HTMLInputElement>(".explorer-age input")!;
			expect(slider.max).toBe("4");
			const before = fetched.length;
			await setRange(slider, "3");
			await waitFor(() => search().age === 12);
			expect(slider.getAttribute("aria-valuetext")).toBe("1 year");
			expect(get(".explorer-legend")!.textContent).toContain("Share not seen in 1 year");
			const panel = get(".explorer-stale")!;
			expect(panel.querySelector("h2")!.textContent).toBe("Not seen in 1 year");
			// Cells with systems older than a year: 40 in X 0–1,000 Z 1,000–2,000, then 5 at the origin cell.
			const rows = all(".explorer-stale-list button").map(button => button.querySelector("strong")!.textContent);
			expect(rows).toEqual(["40 of 50 systems", "5 of 10 systems"]);
			expect(panel.querySelector('[role="status"]')!.textContent).toContain("45 of 65 systems in 2 cells");
			await key("]");
			await waitFor(() => search().age === 36);
			expect(all(".explorer-stale-list button").map(button => button.querySelector("strong")!.textContent)).toEqual(["20 of 50 systems", "3 of 10 systems"]);
			await key("[");
			await key("[");
			await waitFor(() => search().age === 3);
			// Changing the threshold reads nothing from the network.
			expect(fetched.slice(before).map(entry => entry.path).filter(path => path.includes("/explorer") || path.startsWith("/v1/galaxy/"))).toEqual([]);
			// A drawn box restricts the region to the origin cell, X and Z −2,000 to −1,000.
			await click(get(".explorer-region button")!);
			const canvas = get("canvas.explorer-map")!;
			await waitFor(() => canvas.hasAttribute("data-drawing"));
			const scale = 640 / 2 / Math.tan(25 * Math.PI / 180) / 9000;
			await pointer(canvas, "pointerdown", 480 - 1900 * scale, 320 + 1900 * scale);
			await pointer(canvas, "pointermove", 480 - 100 * scale, 320 + 100 * scale);
			await pointer(canvas, "pointerup", 480 - 100 * scale, 320 + 100 * scale);
			await waitFor(() => get<HTMLInputElement>('.explorer-region input[type="radio"]:checked')?.parentElement?.textContent?.includes("Drawn box"));
			expect(canvas.hasAttribute("data-drawing")).toBe(false);
			await waitFor(() => all(".explorer-stale-list button").length === 1);
			// Three months counts the 90 days–1 year, 1–3 years and 3+ years buckets.
			expect(all(".explorer-stale-list button")[0].querySelector("strong")!.textContent).toBe("6 of 10 systems");
		});
});

test("the tile staleness search lists the nearest stale systems and a row flies to its system", async () => {
	const pyramid = buildPyramid(fixtureSystems);
	await explorer("/explorer?m=2d&t=100,10,200&d=2000&yaw=0&pitch=45&age=12", { explorer: { status: "available", pyramid } },
		async ({ get, all, waitFor, click, key, search, fetched, router }) => {
			await waitFor(() => get(".explorer-about")!.textContent!.includes("Tiles · generation 7"));
			await waitFor(() => get(".explorer-age output")?.textContent === "12 months");
			// A settled camera move first, so later writes are not the initial canonical replace.
			await key("-");
			await waitFor(() => search().d === 2500);
			await act(async () => { await Bun.sleep(700); });
			const entries = router.history.length;
			expect(get<HTMLInputElement>(".explorer-age input")!.max).toBe("11");
			const find = all(".explorer-stale button").find(button => button.textContent === "Find systems")!;
			await click(find);
			await waitFor(() => all(".explorer-stale-list button").length > 0);
			// 1001 is 800 days old and 1004 is 500 days old; 1002 is recent and 1003 has no known age.
			expect(all(".explorer-stale-list strong").map(node => node.textContent)).toEqual(["System 1001", "System 1004"]);
			await click(all(".explorer-stale-list button")[1]);
			await waitFor(() => search().system === "1004");
			await waitFor(() => search().t === "400,20,600" && search().d === 60);
			expect(fetched.some(entry => entry.path === "/v1/galaxy/system/1004")).toBe(true);
			// Selecting and flying make one history entry; Back returns to the earlier view.
			await act(async () => { await Bun.sleep(1400); });
			expect(router.history.length).toBe(entries + 1);
			await act(async () => router.history.back());
			await waitFor(() => search().system === undefined && search().t === "100,10,200" && search().d === 2500);
			await waitFor(() => get(".explorer-hover")!.textContent === "2D · 2,500 ly from X 100 · Z 200");
		});
});

test("a new generation replaces the whole map even when the root has the same key and manifest", async () => {
	const options: { explorer: Explorer } = { explorer: { status: "available", pyramid: buildPyramid(fixtureSystems) } };
	await explorer("/explorer?m=3d&t=100,10,200&d=100&yaw=0&pitch=45", options, async ({ get, waitFor, client, fetched, pointer, search }) => {
		const ready = () => get(".explorer-about")!.textContent!.includes("1 tile · 4 points");
		await waitFor(ready);
		for (const [generation, offset] of [["8", 1000n], ["9", 2000n]] as const) {
			const next = fixtureSystems.map(row => ({ ...row, address: row.address + offset }));
			options.explorer = { status: "available", generation, format: 2, pyramid: buildPyramid(next, { format: 2 }) };
			await act(async () => { await client.invalidateQueries({ queryKey: ["explorer-manifest"] }); });
			await waitFor(() => tileRequests(fetched).includes(`/v1/dashboard/galaxy/explorer/tiles/${generation}/0/0/0`) && ready());
		}
		const canvas = get("canvas.explorer-map")!;
		await pointer(canvas, "pointerdown", 480, 320);
		await pointer(canvas, "pointerup", 480, 320);
		await waitFor(() => search().system === "3001");
	});
});

test("a transient unavailable manifest keeps the drawn generation, and a definite state replaces it", async () => {
	const options: { explorer: Explorer } = { explorer: { status: "available", pyramid: buildPyramid(fixtureSystems) } };
	await explorer("/explorer?m=2d&t=100,10,200&d=100&yaw=0&pitch=45", options, async ({ get, waitFor, client, fetched }) => {
		const manifests = () => fetched.filter(entry => entry.path === "/v1/dashboard/galaxy/explorer?formats=1,2,3").length;
		const refetch = () => act(async () => { await client.invalidateQueries({ queryKey: ["explorer-manifest"] }); });
		await waitFor(() => get(".explorer-about")!.textContent!.includes("1 tile · 4 points"));
		const requests = tileRequests(fetched).length;
		const before = manifests();
		options.explorer = { status: "unavailable" };
		await refetch();
		await waitFor(() => manifests() > before);
		expect(get(".explorer-about")!.textContent).toContain("Tiles · generation 7");
		expect(get(".explorer-notice")).toBeNull();
		options.explorer = { status: "not_built" };
		await refetch();
		await waitFor(() => get(".explorer-notice")?.textContent?.startsWith("The detailed map is not ready yet. Its tiles are not built."));
		expect(tileRequests(fetched).length).toBe(requests);
	});
});

test("an absent or unmigrated tile store keeps the snapshot fallback and says why", async () => {
	await explorer("/explorer", { explorer: { status: "migration_required" } }, async ({ get, waitFor, fetched }) => {
		await waitFor(() => get(".explorer-notice")?.textContent?.startsWith("The detailed map is not ready yet. The tables for its tiles are not installed."));
		expect(tileRequests(fetched)).toEqual([]);
		expect(get(".explorer-legend")!.textContent).toContain("Known systems");
	});
});

test("everyone reads how many systems the map has, and people who maintain the store read about its tiles in the options", async () => {
	for (const [maintain, text] of [
		[true, "Tiles · generation 7 · 4 systems · scan started 2026-12-12 10:00 UTC · built 2026-12-12 · 1 tile · 4 points"], [false, undefined],
	] as const) await explorer("/explorer?m=2d&t=100,0,200&d=2500&yaw=0&pitch=45", { explorer: { status: "available", pyramid: buildPyramid(fixtureSystems) }, maintain },
		async ({ get, waitFor }) => {
			await waitFor(() => get(".explorer-caption")?.textContent === "4 systems · updated 2026-12-12");
			await waitFor(() => get(".explorer-about")?.textContent === text);
			expect(get(".explorer-hover")!.textContent).toBe("2D · 2,500 ly from X 100 · Z 200");
		});
});

test("someone who does not maintain the store reads nothing about how the map is stored", async () => {
	const technical = /tile|snapshot|generation|table|feed|database/i;
	const pyramid = buildPyramid(fixtureSystems), path = "/explorer?m=2d&t=100,0,200&d=2500&yaw=0&pitch=45";
	for (const [feed, tile, notice] of [
		[{ status: "not_built" }, undefined, "The detailed map is not ready yet."],
		[{ status: "migration_required" }, undefined, "The detailed map is not ready yet."],
		[{ status: "unavailable" }, undefined, "The detailed map could not be loaded."],
		[{ status: "available", pyramid }, () => new Response(null, { status: 503 }), "Some of the map could not be loaded. Trying again…"],
		[{ status: "available", pyramid }, () => new Response(new Uint8Array(8)), "Some of the map could not be loaded, so parts of it lack detail."],
	] as [Explorer, (() => Response) | undefined, string][]) await explorer(path, { explorer: feed, tile, maintain: false }, async ({ get, waitFor }) => {
		await waitFor(() => get(".explorer-notice")?.textContent === notice);
		expect(get(".explorer-notices")!.textContent).not.toMatch(technical);
		expect(get(".explorer-status")!.textContent).not.toMatch(technical);
	});
	// The map from tiles, and the coarse one that stands in for it, with the list of stale places and an open cell.
	const tiles: Explorer = { status: "available", pyramid: buildPyramid(syntheticGalaxy(4_000, 7), { leafCap: 200 }) };
	for (const [feed, at, caption, notice] of [
		[tiles, "t=0,0,0&d=60000", /systems · updated 2026-12-12$/, undefined],
		[notBuilt, "t=500,0,1500&d=3000", /^Coarse map · updated 2026-12-13$/, "The detailed map is not ready yet. This is a coarser one, without heights or single systems."],
	] as const) await explorer(`/explorer?m=2d&${at}&yaw=0&pitch=45&age=12`, { explorer: feed, maintain: false, density: true, directory: emptyDirectory },
		async ({ get, waitFor, pointer }) => {
			await waitFor(() => get(".explorer-stale"));
			await waitFor(() => caption.test(get(".explorer-caption")!.textContent!));
			expect(get(".explorer-notice")?.textContent).toBe(notice);
			await pointer(get("canvas.explorer-map")!, "pointerdown", 480, 320);
			await pointer(get("canvas.explorer-map")!, "pointerup", 480, 320);
			await waitFor(() => get('[aria-label="Systems in cell"]'));
			for (const panel of [".explorer-panels", ".explorer-legend", ".explorer-status", ".explorer-toolbar"]) expect(get(panel)!.textContent).not.toMatch(technical);
		});
});

test("without a map there are no ages to color by", async () => {
	await explorer("/explorer", { explorer: notBuilt, maintain: false }, async ({ get, all, click, waitFor, search }) => {
		await waitFor(() => get(".explorer-notice"));
		const modes = all('[aria-label="Color by"] button');
		// The estimates come from the API and not from the map.
		expect(modes.map(isOff)).toEqual([false, false, true, true, false]);
		expect([get<HTMLInputElement>(".explorer-age input")!.disabled, get(".explorer-age output")!.textContent]).toEqual([true, "No ages"]);
		for (const mode of modes.slice(2, 4)) await click(mode);
		expect(modes.map(mode => mode.getAttribute("aria-pressed"))).toEqual(["true", "false", "false", "false", "false"]);
		expect([search().layer, search().age]).toEqual([undefined, undefined]);
	});
});

test("an open menu keeps Escape and the press that closes it from the map", async () => {
	await explorer("/explorer?m=2d&t=500,0,1500&d=3000&yaw=0&pitch=45", { explorer: notBuilt, directory: emptyDirectory }, async ({ get, all, click, key, pointer, waitFor }) => {
		await waitFor(() => get(".explorer-notice"));
		const canvas = get("canvas.explorer-map")!, cell = () => get('[aria-label="Systems in cell"]') !== null;
		const options = all(".explorer-toolbar button").find(button => button.textContent === "Options")!;
		const choice = (name: string) => all(".explorer-toolbar button").find(button => button.textContent === name)!;
		const open = () => options.getAttribute("aria-expanded") === "true";
		const press = async () => {
			await pointer(canvas, "pointerdown", 480, 320);
			await pointer(canvas, "pointerup", 480, 320);
		};
		await click(options);
		await press();
		expect([open(), cell()]).toEqual([false, false]);
		await press();
		expect(cell()).toBe(true);
		// Wherever the focus is, Escape closes the menu before anything else.
		for (const target of [canvas, document.body]) {
			await click(options);
			await key("Escape", target);
			expect([open(), cell()]).toEqual([false, true]);
		}
		await key("Escape");
		expect(cell()).toBe(false);
		// Full screen fills the window where the browser has none of its own.
		await click(choice("Full screen"));
		expect([get(".explorer")!.getAttribute("data-fullscreen"), choice("Full screen").getAttribute("aria-pressed")]).toEqual(["filled", "true"]);
		await click(options);
		await key("Escape");
		expect(get(".explorer")!.getAttribute("data-fullscreen")).toBe("filled");
		await click(choice("Full screen"));
		expect(get(".explorer")!.getAttribute("data-fullscreen")).toBe("none");
	});
});

test("the toolbar keeps its other controls in menus that close by themselves", async () => {
	await explorer("/explorer?m=2d&t=0,0,0&d=9000&yaw=0&pitch=45", { explorer: notBuilt }, async ({ get, all, click, key, waitFor, search, window }) => {
		await waitFor(() => get(".explorer-notice"));
		const triggers = all(".explorer-toolbar [aria-expanded][aria-controls]").filter(node => node.tagName === "BUTTON") as HTMLButtonElement[];
		const panel = (trigger: Element) => document.getElementById(trigger.getAttribute("aria-controls")!)!;
		const state = () => triggers.map(trigger => [trigger.getAttribute("aria-expanded") === "true", !panel(trigger).hidden]);
		const [color, flyTo, options] = triggers;
		const shut = [false, false], open = [true, true];
		expect(triggers.map(trigger => trigger.getAttribute("aria-label") ?? trigger.textContent)).toEqual(["Color by: Realistic", "Fly to", "Options"]);
		expect(state()).toEqual([shut, shut, shut]);
		// Escape closes the menu alone and gives its button the focus.
		await click(flyTo);
		expect(state()).toEqual([shut, open, shut]);
		await key("Escape", panel(flyTo).querySelector("button")!);
		expect(state()).toEqual([shut, shut, shut]);
		expect(document.activeElement === flyTo).toBe(true);
		// So does a choice, which also does what it says.
		await click(flyTo);
		await click([...panel(flyTo).querySelectorAll("button")].find(button => button.textContent === "Colonia")!);
		await waitFor(() => search().t === "-9530.5,-910.3,19808.1");
		expect(state()).toEqual([shut, shut, shut]);
		await click(flyTo);
		await click([...panel(flyTo).querySelectorAll("button")].find(button => button.textContent === "Whole galaxy")!);
		await waitFor(() => search().t === "0,0,25000");
		// A press outside or focus elsewhere closes it too.
		await click(options);
		await act(async () => { get(".explorer-map")!.dispatchEvent(new window.Event("pointerdown", { bubbles: true }) as unknown as Event); });
		expect(state()).toEqual([shut, shut, shut]);
		await click(options);
		await act(async () => { options.focus(); color.focus(); });
		expect(state()).toEqual([shut, shut, shut]);
		// The stale share leaves its menu open for the age below it.
		await click(color);
		await click([...panel(color).querySelectorAll("button")].find(button => button.textContent === "Stale share")!);
		expect(state()).toEqual([open, shut, shut]);
		expect(color.getAttribute("aria-label")).toBe("Color by: Stale share");
		// What cannot be used now says why.
		const orbit = [...panel(options).querySelectorAll("button")].find(button => button.textContent === "Orbit selection")!;
		expect([isOff(orbit), noteOf(orbit)]).toEqual([true, "Zoom in and slowly orbit each selected system. Only in 3D."]);
		await click(options);
		await act(async () => orbit.focus());
		expect(document.activeElement === orbit).toBe(true);
		await click(orbit);
		expect([orbit.getAttribute("aria-pressed"), state()]).toEqual(["false", [shut, shut, open]]);
	});
});

test("the color buttons choose what the hue shows, and the legend says what it means", async () => {
	await explorer("/explorer?m=2d&t=0,0,0&d=9000&yaw=0&pitch=45", { explorer: notBuilt }, async ({ get, all, click, key, waitFor, search }) => {
		await waitFor(() => get(".explorer-notice"));
		// The sentences are in the help.
		await key("?");
		const [realistic, density, lastSeen, stale] = all('[aria-label="Color by"] button');
		const pressed = () => get('[aria-label="Color by"] button[aria-pressed="true"]')!.textContent;
		const legend = () => get(".explorer-legend")!.textContent! + get(".explorer-help-legend")!.textContent!;
		expect([realistic.textContent, density.textContent, lastSeen.textContent, stale.textContent]).toEqual(["Realistic", "Density", "Last seen", "Stale share"]);
		// The realistic view is the default; density is a choice.
		expect(pressed()).toBe("Realistic");
		expect(legend()).toContain("The haze is systems too many to tell apart");
		await click(density);
		await waitFor(() => search().layer === "density");
		expect(pressed()).toBe("Density");
		// Brightness is an absolute density, so the legend can name both ends of the ramp.
		expect(legend()).toContain("Known systems1 per 10,000 ly²2 per ly² or more");
		expect(legend()).toContain("the same scale at every zoom");
		expect(legend()).toContain("A point is one system");
		await click(lastSeen);
		await waitFor(() => search().layer === "age");
		expect([pressed(), search().age]).toEqual(["Last seen", undefined]);
		expect(legend()).toContain("Last seenRecently3 years ago or more");
		expect(legend()).toContain("Never dated");
		// The ramp runs from yellow to purple like its labels. A point is a system seen recently; gray has no date.
		const background = (selector: string) => all(selector).map(element => (element as HTMLElement).style.background);
		const ageLegend = () => {
			expect(background(".explorer-legend .density-ramp")).toEqual([expect.stringMatching(/^linear-gradient\(to right, #fbd46d, .*, #4b3a9e\)$/)]);
			expect(background(".explorer-legend .explorer-swatch")).toEqual(["#6b7785"]);
			expect(background(".explorer-help-legend .explorer-swatch")).toEqual(["#6b7785", "#fbd46d"]);
		};
		ageLegend();
		expect(noteOf(lastSeen)).toContain("from yellow for recently to purple for long ago");
		// The stale share needs a threshold: it starts at a year and the slider changes it.
		await click(stale);
		await waitFor(() => search().age === 12);
		expect(pressed()).toBe("Stale share");
		expect(legend()).toContain("Share not seen in 1 yearNone staleAll stale");
		ageLegend();
		expect(noteOf(stale)).toContain("from yellow for none to purple for all");
		expect(get(".explorer-age output")!.textContent).toBe("1 year");
		// Leaving the stale share turns the threshold off and remembers it for next time.
		await click(density);
		await waitFor(() => search().age === undefined && search().layer === "density");
		expect(get(".explorer-age output")!.textContent).toBe("Off");
		expect(pressed()).toBe("Density");
		await click(realistic);
		await waitFor(() => search().layer === undefined);
		expect(pressed()).toBe("Realistic");
	});
});

test("the commander button flies to the confirmed location", async () => {
	let context: unknown = { confirmed_location: { system_name: "Fixture Reach", system_address: "1001", star_pos_ly: [120.5, -4, 310] } };
	await explorer("/explorer?m=2d&t=0,0,0&d=9000&yaw=0&pitch=45", { explorer: notBuilt, commander: () => context },
		async ({ all, click, key, waitFor, search }) => {
			const button = () => all(".explorer-toolbar button").find(candidate => candidate.textContent === "Commander") as HTMLButtonElement;
			await waitFor(() => button() && !isOff(button()));
			expect(noteOf(button())).toBe("Last confirmed position: Fixture Reach (age unknown)");
			await click(button());
			await waitFor(() => search().t === "120.5,-4,310");
			expect(search().system).toBe("1001");
			// The location is read again for each flight, so a jump since the last poll is followed.
			context = { confirmed_location: { system_name: "Fixture Deep", star_pos_ly: [-900, 12, 2400] } };
			await key("c");
			await waitFor(() => search().t === "-900,12,2400");
			context = { confirmed_location: null };
			await key("c");
			await waitFor(() => all(".explorer-notice").some(notice => notice.textContent === "Commander location unavailable."));
			expect(search().t).toBe("-900,12,2400");
		});
	// Without the feed the button is off and says why.
	await explorer("/explorer", { explorer: notBuilt }, async ({ get, all, waitFor }) => {
		await waitFor(() => get(".explorer-notice"));
		const button = all(".explorer-toolbar button").find(candidate => candidate.textContent === "Commander") as HTMLButtonElement;
		expect([isOff(button), noteOf(button)]).toEqual([true, "Commander location unavailable."]);
	});
});

test("the targets panel lists the nearest exploration targets by system and a row flies to its system", async () => {
	const asked: Record<string, unknown>[] = [];
	const body = (id: number, fields: Record<string, unknown> = {}) => ({
		system: { address: "1001", name: "Fixture Reach", position_ly: [100, 10, 200] }, body_id: id, name: `Fixture Reach ${id}`, distance_ly: 12.5,
		class: "rocky_body", arrival_ls: 412, claims: { footfall: false, observed_at: new Date(Date.now() - 3 * 86_400_000).toISOString() }, ...fields,
	});
	let answer = (): Response => Response.json({
		rows: [
			body(3),
			body(1, { system: { address: "18446744073709551615", name: null, position_ly: [400, 20, 600] }, name: null, distance_ly: 412.25 }),
			body(7),
		],
		search_complete: false, searched_radius_ly: 482.96,
		center_context: { kind: "last_confirmed_commander", transport_gap: false, location: { system_name: "Fixture Home", observation: { observed_at: null } } },
	});
	const commander = () => ({ confirmed_location: { system_name: "Fixture Home", system_address: "1003", star_pos_ly: [90, 0, 150] } });
	await explorer("/explorer?m=2d&t=0,0,0&d=9000&yaw=0&pitch=45", {
		explorer: notBuilt, commander, exploration: request => (asked.push(request), answer()),
	}, async ({ get, all, click, key, waitFor, search, setSelect }) => {
		const toolbar = () => all(".explorer-toolbar button").find(candidate => candidate.textContent === "Targets") as HTMLButtonElement;
		const panel = () => get(".explorer-targets");
		const button = (name: string) => all(".explorer-targets button").find(candidate => candidate.textContent === name) as HTMLButtonElement;
		const selects = () => all(".explorer-targets select") as HTMLSelectElement[];
		await waitFor(() => all(".explorer-toolbar button").some(candidate => candidate.textContent === "Commander" && !isOff(candidate)));
		expect(panel()).toBeNull();
		await click(toolbar());
		expect(toolbar().getAttribute("aria-pressed")).toBe("true");
		// Nothing is asked until the search is started; it starts from the commander and the no-footfall kind.
		expect(selects().map(select => select.value)).toEqual(["first_footfall", "commander", "500"]);
		expect(get(".explorer-targets [role=status]")!.textContent).toBe("Search for the nearest targets.");
		expect(asked).toEqual([]);
		await click(button("Find targets"));
		await waitFor(() => all(".explorer-target-list button").length === 2);
		expect(asked).toEqual([{ filter: { no_footfall: true }, radius_ly: 500, limit: 50 }]);
		expect(get(".explorer-targets [role=status]")!.textContent).toBe("Searched only 482.9 of 500 ly. 3 bodies in 2 systems, nearest first");
		const text = panel()!.textContent!;
		expect(text).toContain("Try a smaller radius or a different center.");
		expect(text).toContain("Measured from your last confirmed position, Fixture Home (age unknown).");
		expect(all(".explorer-target-list strong").map(node => node.textContent)).toEqual(["1. Fixture Reach", "2. System 18446744073709551615"]);
		expect(all(".explorer-target-list > li:first-child small").map(node => node.textContent)).toEqual([
			"12.5 ly away · 2 bodies",
			"3 · Rocky body · 412 ls · No footfall reported · scanned 3 days ago",
			"7 · Rocky body · 412 ls · No footfall reported · scanned 3 days ago",
		]);
		// A row selects the system by its exact address and flies there.
		await click(all(".explorer-target-list li > button")[1]);
		await waitFor(() => search().system === "18446744073709551615");
		await waitFor(() => search().t === "400,20,600" && search().d === 60);
		expect(all(".explorer-target-list button").length).toBe(2);
		// The selected system and the view center are other places to measure from.
		expect([...selects()[1].options].map(option => option.textContent)).toEqual(["My position", "Selected system", "View center"]);
		await setSelect(selects()[0], "value");
		await setSelect(selects()[1], "view");
		await setSelect(selects()[2], "2000");
		expect(get(".explorer-targets [role=status]")!.textContent).toContain("options changed");
		expect(panel()!.textContent).toContain("482.9 of 500 ly");
		for (const covered of [482.96, 0]) {
			answer = () => Response.json({ rows: [], search_complete: false, searched_radius_ly: covered });
			await click(button("Search again"));
			await waitFor(() => get(".explorer-targets [role=status]")!.textContent!.startsWith(covered ? "Searched only 482.9 of 2,000 ly" : "Coverage was not established."));
			expect(panel()!.textContent).not.toContain("wider");
		}
		answer = () => Response.json({ rows: [], search_complete: true, searched_radius_ly: 2000 });
		await click(button("Search again"));
		await waitFor(() => get(".explorer-targets [role=status]")!.textContent === "No matches. Try a wider radius.");
		expect(asked[1]).toEqual({ filter: { min_value_cr: 0, order: "distance" }, radius_ly: 2000, limit: 50, center: [400, 20, 600] });
		expect(panel()!.textContent).toContain("Measured from the view center (X 400, Y 20, Z 600).");
		// A refusal says what to do here, and the same search can be tried again.
		answer = () => Response.json({ error: "center_unavailable_no_confirmed_location" }, { status: 409 });
		await setSelect(selects()[1], "commander");
		await click(button("Search again"));
		await waitFor(() => get(".explorer-targets [role=status]")!.textContent!.startsWith("Your position is unknown."));
		answer = () => Response.json({ error: "galaxy_query_timeout" }, { status: 503 });
		await click(button("Search again"));
		await waitFor(() => get(".explorer-targets [role=status]")!.textContent === "The search timed out. Try a smaller radius or stricter limits.");
		expect(asked.length).toBe(6);
		// T and Escape close the panel; Escape closes the selection first.
		await key("Escape");
		await waitFor(() => search().system === undefined);
		expect(panel()).not.toBeNull();
		await key("Escape");
		expect(panel()).toBeNull();
		await key("t");
		expect(panel()).not.toBeNull();
		await key("T");
		expect(panel()).toBeNull();
	});
	// Without a commander position the search starts from the view center.
	asked.length = 0;
	await explorer("/explorer?m=2d&t=50,0,-70&d=9000&yaw=0&pitch=45", { explorer: notBuilt, exploration: request => (asked.push(request), answer()) },
		async ({ get, all, click, key, waitFor }) => {
			await waitFor(() => get(".explorer-notice"));
			await key("t");
			expect((all(".explorer-targets select") as HTMLSelectElement[])[1].value).toBe("view");
			await click(all(".explorer-targets button").find(candidate => candidate.textContent === "Find targets")!);
			await waitFor(() => asked.length === 1);
			expect(asked[0].center).toEqual([50, 0, -70]);
		});
});

test("the targets panel also finds services and farms, and opens the same search on the Search page", async () => {
	const asked: [string, Record<string, unknown>][] = [];
	const seen = new Date(Date.now() - 3 * 86_400_000).toISOString(), system = { address: "1001", name: "Fixture Reach", position_ly: [100, 10, 200] };
	const farm = { material: "tin", system: "Fixture Deep", body: "Fixture Deep 2 a", coordinates: [-12.6, 88.1], landmark: null, headings: null, method: "Brain tree patch", also_drops: [], reported_yield: null,
		source: { title: "A field guide", url: "https://example.test/guide", published: "2025-03-14", game_version: null } };
	const answers: Record<string, () => unknown> = {
		stations: () => ({ search_complete: true, rows: [{ id: "3700000001", name: "Fixture Port", type: "coriolis", system, distance_ly: 12.5, arrival_ls: 412, pads: { small: 1, medium: 1, large: 1 }, largest_pad: "large", updated_at: seen, docked_at: seen }] }),
		materials: () => ({ search_complete: true, rows: [], documented_farms: [
			{ evidence: "documented_farm", system_address: "1002", position_ly: [140, -5, 230], distance_ly: 80, farm }, { evidence: "documented_farm", system_address: null, position_ly: null, distance_ly: null, farm: { ...farm, body: "Fixture Lost 1", system: "Fixture Lost" } },
		] }),
	};
	await explorer("/explorer?m=2d&t=50,0,-70&d=9000&yaw=0&pitch=45", { explorer: notBuilt, searches: (kind, body) => (asked.push([kind, body]), Response.json(answers[kind]())) },
		async ({ get, all, click, key, waitFor, setSelect, search }) => {
			await waitFor(() => get(".explorer-notice"));
			await key("t");
			const find = () => get<HTMLSelectElement>(".explorer-targets select")!;
			const run = () => click(all(".explorer-targets .controls button")[0]);
			const status = () => get(".explorer-targets [role=status]")!.textContent;
			const lines = () => all(".explorer-target-list ul small").map(line => line.textContent);
			expect([...find().querySelectorAll("optgroup")].map(group => group.label)).toEqual(["Explore", "Sell discoveries", "Materials", "Services", "Mining"]);
			await setSelect(find(), "genomics");
			await setSelect(get<HTMLSelectElement>(".explorer-targets [name=min_pad]")!, "medium");
			await run();
			await waitFor(() => all(".explorer-target-list > li").length === 1);
			expect(asked[0]).toEqual(["stations", { filter: { services: ["Vista Genomics"], min_pad: "medium", include_carriers: false }, radius_ly: 500, limit: 50, center: [50, 0, -70] }]);
			expect(status()).toBe("1 station in 1 system, nearest first");
			expect(lines()).toEqual(["Fixture Port · Coriolis starport · 412 ls · large pad · services reported 3 days ago"]);
			expect(get(".explorer-target-list ul a")!.getAttribute("href")).toBe("/station/3700000001");
			const link = () => get(".explorer-targets .controls a")!.getAttribute("href");
			expect(link()).toBe("/search?mode=stations&services=Vista+Genomics&radius_ly=500&min_pad=medium&limit=50");
			await click(get(".explorer-target-list li > button")!);
			await waitFor(() => search().system === "1001");
			await setSelect(all(".explorer-targets select").at(-2) as HTMLSelectElement, "selected");
			expect(link()).toContain("&system=1001");
			// A farm has its source, and one that is nowhere on the map is still named.
			await setSelect(find(), "farm");
			expect(get(".explorer-targets [name=min_pad]")).toBeNull();
			await setSelect(get<HTMLSelectElement>(".explorer-targets [name=material]")!, "tin");
			await run();
			await waitFor(() => status() === "1 reported farm in 1 system, farms first and then the nearest");
			expect(asked[1]).toEqual(["materials", { filter: { materials: [{ name: "tin" }], farming: true, farming_order: "distance" }, radius_ly: 500, limit: 50, center: [100, 10, 200] }]);
			expect(lines()).toEqual(["2 a · Farm that players reported: Brain tree patch at -12.6, 88.1 (A field guide, 2025-03-14)"]);
			expect(get(".explorer-target-list ul a")!.getAttribute("href")).toBe("https://example.test/guide");
			expect(get(".explorer-targets")!.textContent).toContain("Also reported, but Eddington does not know where it is: Fixture Lost 1.");
			answers.materials = () => ({ search_complete: true, rows: [], documented_farms: [] });
			await run();
			await waitFor(() => status() === "No matches. Try a wider radius.");
			expect(get(".explorer-targets")!.textContent).toContain("No player has reported a farm of tin in this area that Eddington knows of.");
		});
});

test("a commander flight says how old the position is, what is missing and when the refresh failed", async () => {
	const seen = (hours: number) => new Date(Date.now() - hours * 3_600_000 - 60_000).toISOString();
	const at = (name: string, x: number, hours: number, gap = false) => ({
		confirmed_location: { system_name: name, star_pos_ly: [x, 0, 0], observation: { observed_at: seen(hours) } }, transport_gap: gap,
	});
	let context: unknown = at("Fixture Reach", 100, 3);
	await explorer("/explorer?m=2d&t=0,0,0&d=9000&yaw=0&pitch=45", { explorer: notBuilt, commander: () => context },
		async ({ get, all, key, waitFor, search, fetched }) => {
			const button = () => all(".explorer-toolbar button").find(candidate => candidate.textContent === "Commander") as HTMLButtonElement;
			const notice = () => get(".explorer-commander-notice")?.textContent;
			await waitFor(() => button() && !isOff(button()));
			expect(noteOf(button())).toBe("Last confirmed position: Fixture Reach (seen 3 hours ago)");
			await key("c");
			await waitFor(() => search().t === "100,0,0");
			expect(notice()).toBe("Your last confirmed position, Fixture Reach (seen 3 hours ago).");
			expect(get(".explorer-commander-notice")!.closest('[role="status"]')).not.toBeNull();
			context = at("Fixture Deep", 200, 5, true);
			await key("c");
			await waitFor(() => search().t === "200,0,0");
			expect(notice()).toBe("Your last confirmed position, Fixture Deep (seen 5 hours ago). Some journal data is missing, so you may have moved since.");
			// A brief outage falls back to the last answer and says so.
			context = new Response(null, { status: 503 });
			await key("0");
			await waitFor(() => search().t !== "200,0,0");
			await key("c");
			await waitFor(() => search().t === "200,0,0");
			expect(notice()).toStartWith("Could not refresh your position. Showing the last one received, Fixture Deep (seen 5 hours ago).");
			expect(noteOf(button())).toEndWith("The last refresh failed");
			// A refusal shows nothing from before it and is not retried when the window regains focus.
			context = new Response(null, { status: 403 });
			await key("0");
			await waitFor(() => search().t !== "200,0,0");
			const home = search().t;
			await key("c");
			await waitFor(() => notice() === "Commander location refused. Check this dashboard's access.");
			expect([isOff(button()), search().t]).toEqual([true, home]);
			const reads = () => fetched.filter(entry => entry.path === commanderContextPath).length;
			const before = reads();
			await act(async () => { focusManager.setFocused(false); focusManager.setFocused(true); await Bun.sleep(30); });
			focusManager.setFocused(undefined);
			expect(reads()).toBe(before);
			context = new Response(null, { status: 503 });
			await key("c");
			await waitFor(() => notice()?.includes("Retrying shortly"));
			expect([isOff(button()), search().t]).toEqual([true, home]);
			expect(button().title).not.toContain("Fixture Deep");
			context = at("New Lookout", 300, 1);
			await key("c");
			await waitFor(() => search().t === "300,0,0");
			expect(notice()).toContain("New Lookout");
		});
}, 10_000);

test("background location failures appear on the map and refusal clears the last flight", async () => {
	let context: unknown = { confirmed_location: { system_name: "Old Reach", star_pos_ly: [100, 0, 0] } };
	await explorer("/explorer", { explorer: notBuilt, commander: () => context }, async ({ client, get, key, waitFor }) => {
		const notice = () => get(".explorer-commander-notice")?.textContent;
		const poll = () => act(async () => { await client.refetchQueries({ queryKey: ["explorer-commander"] }); });
		await waitFor(() => get(".explorer-map"));
		await key("c");
		await waitFor(() => notice()?.includes("Old Reach"));
		context = new Response(null, { status: 503 });
		await poll();
		await waitFor(() => notice()?.startsWith("Could not refresh"));
		context = new Response(null, { status: 403 });
		await poll();
		await waitFor(() => notice()?.includes("refused"));
		expect(notice()).not.toContain("Old Reach");
		context = { confirmed_location: null };
		await poll();
		await waitFor(() => !notice());
	});
});

test("a missing optional location feed explains a requested flight with or without a cached position", async () => {
	let known = false;
	const commander = () => known ? { confirmed_location: { system_name: "Old Reach", star_pos_ly: [100, 0, 0] } }
		: new Response(null, { status: 404 });
	await explorer("/explorer", { explorer: notBuilt, commander }, async ({ get, key, waitFor }) => {
		const notice = () => get(".explorer-commander-notice")?.textContent;
		await waitFor(() => get(".explorer-map"));
		expect(notice()).toBeUndefined();
		await key("c");
		await waitFor(() => notice() === "Commander location unavailable.");
		known = true;
		await key("c");
		await waitFor(() => notice()?.includes("Old Reach"));
		known = false;
		await key("c");
		await waitFor(() => notice()?.includes("Showing the last one received, Old Reach"));
	});
});

test("commander reads retry after a transient failure but not after a refusal", () => {
	expect(commanderRefetchMs(null)).toBe(commanderPollMs);
	expect(commanderRefetchMs(new FeedHttpError(503))).toBe(commanderRetryMs);
	expect(commanderRefetchMs(new TypeError("Failed to fetch"))).toBe(commanderRetryMs);
	expect(commanderRefetchMs(new ReaderRefused())).toBe(false);
});

test("failed tiles raise a notice that clears once they load", async () => {
	let busy = true;
	await explorer("/explorer?m=2d&t=100,10,200&d=100&yaw=0&pitch=45", {
		explorer: { status: "available", pyramid: buildPyramid(fixtureSystems) }, tile: () => busy ? new Response(null, { status: 503 }) : undefined,
	}, async ({ get, waitFor }) => {
		const notice = () => get(".explorer-tile-notice")?.textContent;
		await waitFor(() => notice()?.startsWith("Some of the map could not be loaded. Trying again…"));
		expect(get(".explorer-notices")!.getAttribute("role")).toBe("status");
		busy = false;
		await act(async () => { await Bun.sleep(1500); });
		await waitFor(() => get(".explorer-about")!.textContent!.includes("1 tile · 4 points"));
		expect(notice()).toBeUndefined();
	});
	// A tile that cannot be decoded is not requested again, so nothing promises a retry.
	await explorer("/explorer?m=2d&t=100,10,200&d=100&yaw=0&pitch=45", {
		explorer: { status: "available", pyramid: buildPyramid(fixtureSystems) }, tile: () => new Response(new Uint8Array(8)),
	}, async ({ get, waitFor }) => {
		await waitFor(() => get(".explorer-tile-notice")?.textContent === "Some of the map could not be loaded, so parts of it lack detail.");
		expect(get(".explorer-loading")).toBeNull();
	});
});

test("tiles that take long to arrive raise a notice until they do", async () => {
	const held = Promise.withResolvers<Response>();
	const pyramid = buildPyramid(fixtureSystems);
	await explorer("/explorer?m=2d&t=100,10,200&d=100&yaw=0&pitch=45", { explorer: { status: "available", pyramid }, tile: () => held.promise },
		async ({ get, key, waitFor, window }) => {
			await waitFor(() => get(".explorer-loading"));
			expect(get(".explorer-tile-notice")).toBeNull();
			// Shorten only the wait under test, then move the view so that it starts again.
			const timeout = window.setTimeout.bind(window);
			window.setTimeout = ((callback: () => void, delay?: number) => timeout(callback, delay === slowTileMs ? 50 : delay)) as typeof window.setTimeout;
			await key("+");
			await waitFor(() => get(".explorer-tile-notice")?.textContent?.startsWith("Still loading."));
			await act(async () => held.resolve(new Response(pyramid.bytes.get("0/0/0")!.slice(0))));
			await waitFor(() => get(".explorer-about")!.textContent!.includes("1 tile · 4 points"));
			expect(get(".explorer-tile-notice")).toBeNull();
		});
});

test("map help lists touch and keyboard controls with the legend, and the map keeps its keys", async () => {
	await explorer("/explorer?m=2d&t=0,0,0&d=9000&yaw=0&pitch=45", { explorer: notBuilt }, async ({ get, all, click, key, waitFor }) => {
		await waitFor(() => get(".explorer-notice"));
		const button = all(".explorer-toolbar button").find(candidate => candidate.textContent === "Help") as HTMLButtonElement;
		expect(get(".explorer-help")).toBeNull();
		await click(button);
		expect(button.getAttribute("aria-pressed")).toBe("true");
		const text = get(".explorer-help")!.textContent!;
		for (const part of ["Touch", "Pinch", "Two fingers side by side", "Tap or hold", "EnterSelect at the ring in the center", "Known systems"]) expect(text).toContain(part);
		await click(get('[aria-label="Close map help"]')!);
		expect(get(".explorer-help")).toBeNull();
		// The menu that it was opened from has closed, so its button gets the focus.
		expect(document.activeElement!.textContent).toBe("Options");
		await key("?");
		expect(get(".explorer-help")).not.toBeNull();
		await key("Escape");
		expect(get(".explorer-help")).toBeNull();
		await key("?");
		await key("Escape", get('[aria-label="Close map help"]')!);
		expect(get(".explorer-help")).toBeNull();
	});
});

test("the center reticle shows only while the map has keyboard focus", async () => {
	const css = await Bun.file(`${import.meta.dir}/../src/next/styles/explorer.css`).text();
	await explorer("/explorer", { explorer: notBuilt }, async ({ get, waitFor }) => {
		await waitFor(() => get(".explorer-reticle"));
		// happy-dom caches computed styles across focus changes, so match the style sheet's own selector.
		const [, hidden] = css.match(/^\.explorer-reticle \{([^}]*)\}/m)!;
		const [, selector, visible] = css.match(/^(\S+:focus-visible ~ \.explorer-reticle) \{([^}]*)\}/m)!;
		expect([hidden.includes("display: none;"), visible.trim()]).toEqual([true, "display: block;"]);
		const reticle = get(".explorer-reticle")!, map = get<HTMLCanvasElement>(".explorer-map")!;
		expect(reticle.getAttribute("aria-hidden")).toBe("true");
		expect(reticle.matches(selector)).toBe(false);
		await act(async () => map.focus());
		expect(reticle.matches(selector)).toBe(true);
		await act(async () => map.blur());
		expect(reticle.matches(selector)).toBe(false);
	});
});

test("commander locations are validated before use", () => {
	expect(commanderLocation({ confirmed_location: { system_name: "A", system_address: "42", star_pos_ly: [1, "2.5", -3] } }))
		.toEqual({ name: "A", address: "42", position: { x: 1, y: 2.5, z: -3 } });
	expect(commanderLocation({ confirmed_location: { system_address: "not-a-number", star_pos_ly: [1, 2, 3] } }))
		.toEqual({ name: undefined, address: undefined, position: { x: 1, y: 2, z: 3 } });
	for (const coordinates of [undefined, [1, 2], [1, 2, null], [1, 2, 1e9], "1,2,3"]) {
		expect(commanderLocation({ confirmed_location: { star_pos_ly: coordinates as unknown[] } })).toBeUndefined();
	}
	expect(commanderLocation({ confirmed_location: { star_pos_ly: [1, 2, 3], observation: { observed_at: "2026-12-13T00:00:00Z" } }, location_confidence: "incomplete_prefix" }))
		.toMatchObject({ observedAt: "2026-12-13T00:00:00Z", gap: true });
	expect(commanderLocation(null)).toBeUndefined();
	expect(commanderLocation({ confirmed_location: null })).toBeUndefined();
});

test("nearby 3D stars use one bounded search and keep the class while orbiting", async () => {
	const asked: Record<string, unknown>[] = [];
	await explorer("/explorer?m=3d&t=100,10,200&d=60&yaw=0&pitch=45", {
		explorer: { status: "available", pyramid: buildPyramid(fixtureSystems) },
		stars: body => {
			asked.push(body);
			return Response.json({ rows: [{ address: "1001", star_class: "M" }] });
		},
	}, async ({ get, waitFor, key, search }) => {
		await waitFor(() => get(".explorer-spectrum"));
		expect(asked[0]).toMatchObject({ center: [100, 10, 200], radius_ly: 250, limit: 100 });
		await key("q");
		await waitFor(() => search().yaw === 345);
		expect(asked).toHaveLength(1);
		await key("2");
		expect(get(".explorer-spectrum")).toBeNull();
	});
});

test("map tuning edits the live scale, restores defaults and never autoplays", async () => {
	await explorer("/explorer?tune=sound&m=3d&t=1,2,3&d=250", { explorer: notBuilt }, async ({ get, all, waitFor, window, setRange, click, fetched }) => {
		const panel = '[aria-label="Map sound tuning"]';
		await waitFor(() => get(panel));
		const slider = () => get<HTMLInputElement>(panel + ' input[aria-label="Cloudiness"]')!;
		expect(slider().value).toBe("52");
		await setRange(slider(), "38");
		expect(slider().value).toBe("38");
		const stored = JSON.parse(window.localStorage.getItem("eddington.mapSound.v1")!);
		expect(stored.curves.cloud).toEqual([94, 71, 38, 16]);
		const button = (label: string) => all(panel + " button").find(b => b.textContent === label)!;
		await click(button("Restore Parallax"));
		expect(slider().value).toBe("52");
		await click(button("Undo replacement"));
		expect(slider().value).toBe("38");
		await click(button("Close"));
		expect(get(panel)).toBeNull();
		expect(fetched.some(f => f.path.startsWith("/next/audio/"))).toBe(false);
	});
});

test("a player can listen but a tuning link cannot open administrator controls", async () => {
	await explorer("/explorer?tune=sound", { explorer: notBuilt, maintain: false }, async ({ get, all, waitFor }) => {
		await waitFor(() => get(".explorer-toolbar"));
		expect(get('[aria-label="Map sound tuning"]')).toBeNull();
		const buttons = all(".explorer-toolbar button").map(b => b.textContent);
		expect(buttons).toContain("Map sound");
		expect(buttons).not.toContain("Tune map sound");
	});
});

test("Profile records, replays and cancels without losing completed results", async () => {
	await explorer("/explorer?m=3d&t=0,0,0&d=500&yaw=0&pitch=45", { explorer: notBuilt },
		async ({ all, get, waitFor, click, key, search, window }) => {
			const button = (name: string) => all(".explorer button").find(el => el.textContent!.startsWith(name))!;
			await waitFor(() => get(".explorer-notice"));
			await click(button("Performance"));
			await click(button("Record camera"));
			await key("q");
			await act(async () => { await Bun.sleep(80); });
			await click(button("Save track"));
			await key("q");
			await click(button("Replay"));
			await waitFor(() => get(".explorer-result"));
			expect(get(".explorer-result")!.textContent).toContain("FPS");
			expect(get(".explorer-result")!.textContent).toContain("CPU");
			await waitFor(() => search().yaw === 345);
			// Hold the first RAF so act can return before the sweep finishes.
			const raf = window.requestAnimationFrame;
			window.requestAnimationFrame = () => raf.call(window, () => {});
			await click(button("Star sweep"));
			// The panel with the measurement stays open until it ends.
			expect(isOff(button("Performance"))).toBe(true);
			await click(button("Performance"));
			expect(get(".explorer-profile")).not.toBeNull();
			await key("Escape");
			expect(isOff(button("Performance"))).toBe(false);
			await click(button("Disk sweep"));
			window.requestAnimationFrame = raf;
			await key("Escape");
			await waitFor(() => get(".explorer-profile")?.textContent?.includes("Replay cancelled"));
			expect(all(".explorer-result")).toHaveLength(1);
		});
});

test("a small nudge selects without rotating, while dragging moves the camera", async () => {
	await explorer("/explorer?m=3d&t=100,10,200&d=100&yaw=30&pitch=45",
		{ explorer: { status: "available", pyramid: buildPyramid(fixtureSystems) } },
		async ({ get, waitFor, pointer, search }) => {
			await waitFor(() => get(".explorer-about")?.textContent?.includes("1 tile · 4 points"));
			const canvas = get("canvas.explorer-map")!;
			await pointer(canvas, "pointerdown", 480, 320);
			await pointer(canvas, "pointermove", 483, 322);
			await pointer(canvas, "pointerup", 483, 322);
			await waitFor(() => search().system === "1001");
			await act(async () => { await Bun.sleep(300); });
			expect(search()).toMatchObject({ t: "100,10,200", d: 100, yaw: 30, pitch: 45 });
			await pointer(canvas, "pointerdown", 480, 320);
			await pointer(canvas, "pointermove", 500, 320);
			await pointer(canvas, "pointerup", 500, 320);
			await waitFor(() => search().yaw !== 30);
			const pose: Camera = { mode: "3d", target: { x: 100, y: 10, z: 200 }, distance: 100, yaw: 30, pitch: 45 };
			const near = { x: 90, y: 10, z: 183 };
			const screenX = (yaw: number) => project(projection({ ...pose, yaw }, { width: 960, height: 640 }), near)!.x;
			expect(screenX(Number(search().yaw))).toBeGreaterThan(screenX(pose.yaw));
		});
});

test("selection orbit approaches the picked star, turns at 3°/s and yields to input", async () => {
	await explorer("/explorer?m=3d&t=99,10,200&d=250&yaw=30&pitch=45",
		{ explorer: { status: "available", pyramid: buildPyramid(fixtureSystems) } },
		async ({ get, all, click, waitFor, pointer, key, search, window }) => {
			await waitFor(() => get(".explorer-about")?.textContent?.includes("1 tile · 4 points"));
			const canvas = get("canvas.explorer-map")!;
			const toggle = all(".explorer-toolbar button").find(el => el.textContent === "Orbit selection")!;
			expect(toggle.getAttribute("aria-pressed")).toBe("false");
			const frames = new Map<number, FrameRequestCallback>();
			let id = 0;
			Object.defineProperty(window, "requestAnimationFrame", { value: (cb: FrameRequestCallback) => {
				frames.set(++id, cb);
				return id;
			}, configurable: true });
			Object.defineProperty(window, "cancelAnimationFrame", { value: (n: number) => frames.delete(n), configurable: true });
			const tick = (now: number) => act(async () => {
				const queued = [...frames.values()];
				frames.clear();
				for (const callback of queued) callback(now);
			});
			await click(toggle);
			await pointer(canvas, "pointerdown", 480, 320);
			await pointer(canvas, "pointermove", 481, 321);
			await pointer(canvas, "pointerup", 481, 321);
			await waitFor(() => search().system === "1001");
			const now = performance.now();
			await tick(now + 1300);
			await waitFor(() => search().d === 60);
			expect(search().t).toBe("100,10,200");
			const yaw = Number(search().yaw);
			await tick(now + 11300);
			await click(toggle);
			await waitFor(() => Math.abs(Number(search().yaw) - yaw - 30) < 0.01);
			expect(frames.size).toBe(0);
			await click(toggle);
			await tick(performance.now() + 2000);
			await key("q");
			expect(frames.size).toBe(0);
			await key("Enter");
			await tick(performance.now() + 2000);
			expect(frames.size).toBeGreaterThan(0);
			await key("Escape");
			await waitFor(() => search().system === undefined);
			expect(frames.size).toBe(0);
		});
});

test("a parked camera retries a busy root and reports completion without input", async () => {
	await explorer("/explorer?m=3d&t=100,10,200&d=500&yaw=30&pitch=45",
		{ explorer: { status: "available", pyramid: buildPyramid(fixtureSystems) }, busyOnce: true },
		async ({ get, all, click, waitFor, fetched }) => {
			await waitFor(() => get(".explorer-tile-notice")?.textContent?.includes("Trying again"));
			await click(all(".explorer button").find(b => b.textContent === "Performance")!);
			expect(get(".explorer-profile")!.textContent).not.toContain("Last settled");
			await act(async () => { await Bun.sleep(1100); });
			await waitFor(() => get(".explorer-profile")?.textContent?.includes("Last settled"));
			expect(get(".explorer-about")!.textContent).toContain("1 tile · 4 points");
			expect(fetched.filter(r => r.path.endsWith("/tiles/7/0/0/0"))).toHaveLength(2);
		});
});

test("a pen flick glides until a touch interrupts it", async () => {
	await explorer("/explorer?m=3d&t=100,10,200&d=800&yaw=30&pitch=45", { explorer: notBuilt },
		async ({ get, waitFor, window, search }) => {
			await waitFor(() => get(".explorer-map"));
			const canvas = get(".explorer-map")!;
			const frames = new Map<number, FrameRequestCallback>();
			let id = 0;
			Object.defineProperty(window, "requestAnimationFrame", { value: (callback: FrameRequestCallback) => {
				frames.set(++id, callback);
				return id;
			}, configurable: true });
			Object.defineProperty(window, "cancelAnimationFrame", { value: (n: number) => frames.delete(n), configurable: true });
			const send = (type: string, x: number, time: number, pointerType = "pen") => act(async () => {
				const event = new window.PointerEvent(type, { bubbles: true, pointerId: 5, pointerType, clientX: x, clientY: 320, button: 0 });
				Object.defineProperty(event, "timeStamp", { value: time });
				canvas.dispatchEvent(event as unknown as Event);
			});
			await send("pointerdown", 480, 1);
			await send("pointermove", 505, 20);
			await send("pointermove", 530, 40);
			await send("pointerup", 530, 42);
			expect(frames.size).toBe(1);
			await act(async () => {
				const pending = [...frames.values()];
				frames.clear();
				for (const frame of pending) frame(90);
			});
			expect(frames.size).toBe(1);
			await send("pointerdown", 535, 95, "touch");
			expect(frames.size).toBe(0);
			await send("pointercancel", 535, 110, "touch");
			await waitFor(() => search().t !== "100,10,200");
			expect(search()).toMatchObject({ yaw: 30, pitch: 45, d: 800 });
		});
});

test("a tap selects again once the glide has all but stopped", async () => {
	for (const [at, selects] of [[200, false], [900, true]] as const) await explorer("/explorer?m=2d&t=500,0,1500&d=3000&yaw=0&pitch=45", { explorer: notBuilt, directory: emptyDirectory },
		async ({ get, waitFor, window }) => {
			await waitFor(() => get(".explorer-notice"));
			const canvas = get(".explorer-map")!;
			const frames = new Map<number, FrameRequestCallback>();
			let id = 0;
			Object.defineProperty(window, "requestAnimationFrame", { value: (callback: FrameRequestCallback) => (frames.set(++id, callback), id), configurable: true });
			Object.defineProperty(window, "cancelAnimationFrame", { value: (n: number) => frames.delete(n), configurable: true });
			const send = (type: string, x: number, time: number) => act(async () => {
				const event = new window.PointerEvent(type, { bubbles: true, pointerId: 1, pointerType: "touch", clientX: x, clientY: 320, button: 0 });
				Object.defineProperty(event, "timeStamp", { value: time });
				canvas.dispatchEvent(event as unknown as Event);
			});
			await send("pointerdown", 466, 1);
			await send("pointermove", 473, 20);
			await send("pointermove", 480, 40);
			await send("pointerup", 480, 42);
			for (let time = 60; time < at; time += 16) await act(async () => {
				const pending = [...frames.values()];
				frames.clear();
				for (const frame of pending) frame(time);
			});
			await send("pointerdown", 480, at);
			await send("pointerup", 480, at + 40);
			expect(!!get('[aria-label="Systems in cell"]')).toBe(selects);
		});
});

for (const stop of [true, false]) test(stop ? "a tap to stop a glide does not select" : "a pen side button does not select", async () => {
	await explorer("/explorer?m=2d&t=500,0,1500&d=3000&yaw=0&pitch=45", { explorer: notBuilt, directory: emptyDirectory },
		async ({ get, waitFor, window }) => {
			await waitFor(() => get(".explorer-notice"));
			const canvas = get(".explorer-map")!;
			const send = (type: string, x: number, time: number, button = 0) => act(async () => {
				const event = new window.PointerEvent(type, { bubbles: true, pointerId: 1, pointerType: stop ? "touch" : "pen", clientX: x, clientY: 320, button });
				Object.defineProperty(event, "timeStamp", { value: time });
				canvas.dispatchEvent(event as unknown as Event);
			});
			if (stop) {
				Object.defineProperty(window, "requestAnimationFrame", { value: () => 123, configurable: true });
				await send("pointerdown", 460, 1);
				await send("pointermove", 480, 30);
				await send("pointerup", 480, 35);
			}
			await send("pointerdown", 480, 95, stop ? 0 : 2);
			await send("pointerup", 480, 145, stop ? 0 : 2);
			expect(!!get('[aria-label="Systems in cell"]')).toBe(false);
			await send("pointerdown", 480, 200);
			await send("pointerup", 480, 235);
			expect(get('[aria-label="Systems in cell"]')).not.toBeNull();
		});
});

test("a finger beside a landmark or on its name selects it, a second tap goes in, and the browser gets no click", async () => {
	await explorer("/explorer?m=3d&t=0,0,0&d=9000&yaw=0&pitch=45", { explorer: notBuilt, directory: emptyDirectory },
		async ({ get, all, waitFor, window, search, key }) => {
			await waitFor(() => get(".explorer-notice"));
			const canvas = get(".explorer-map")!, overlay = all(".explorer-overlay").at(-1)!;
			const context = new Proxy({ measureText: (text: string) => ({ width: 7 * text.length }) } as Record<string, unknown>, {
				get: (target, name: string) => target[name] ?? (() => {}), set: () => true,
			});
			Object.defineProperty(overlay, "getContext", { value: () => context });
			// Draw again, now with a context.
			await key("e");
			const tap = (x: number, y: number, time: number) => act(async () => {
				for (const type of ["pointerdown", "pointerup"]) {
					const event = new window.PointerEvent(type, { bubbles: true, pointerId: 1, pointerType: "touch", clientX: x, clientY: y, button: 0 });
					Object.defineProperty(event, "timeStamp", { value: type === "pointerup" ? time + 40 : time });
					canvas.dispatchEvent(event as unknown as Event);
				}
			});
			await tap(464, 330, 100);
			await waitFor(() => search().system === "10477373803");
			await key("Escape");
			await waitFor(() => search().system === undefined);
			await tap(498, 310, 1000);
			await waitFor(() => search().system === "10477373803");
			const end = new window.Event("touchend", { bubbles: true, cancelable: true });
			canvas.dispatchEvent(end as unknown as Event);
			expect(end.defaultPrevented).toBe(true);
			expect(search().view).toBeUndefined();
			await tap(500, 308, 1200);
			await waitFor(() => search().view === "orrery");
		});
});

for (const control of [false, true]) test(`a second tap opens the system when the ${control ? "camera controls move" : "panel moves"} under it`, async () => {
	for (const late of [false, true]) await explorer("/explorer?m=3d&t=0,0,0&d=9000&yaw=0&pitch=45", { explorer: notBuilt, directory: emptyDirectory },
		async ({ get, all, waitFor, window, search, key, click }) => {
			await waitFor(() => get(".explorer-notice"));
			if (control) {
				for (const label of ["Options", "Map buttons"]) await click(all(".explorer-toolbar button").find(b => b.textContent === label)!);
			}
			const canvas = get(".explorer-map")!;
			const context = new Proxy({ measureText: (text: string) => ({ width: 7 * text.length }) } as Record<string, unknown>, {
				get: (target, name: string) => target[name] ?? (() => {}), set: () => true,
			});
			Object.defineProperty(all(".explorer-overlay").at(-1)!, "getContext", { value: () => context });
			await key("e");
			const send = (target: Element, type: string, time: number) => act(async () => {
				const Kind = type === "click" ? window.MouseEvent : window.PointerEvent;
				const init = { bubbles: true, cancelable: true, pointerId: 1, pointerType: "touch", clientX: 480, clientY: 320, button: 0 };
				const event = new Kind(type, init);
				Object.defineProperty(event, "timeStamp", { value: time });
				target.dispatchEvent(event as unknown as Event);
				return event;
			});
			await send(canvas, "pointerdown", 100);
			await send(canvas, "pointerup", 140);
			await waitFor(() => search().system === "10477373803" && get(".explorer-panels button"));
			const target = get(control ? '.explorer-stage button[aria-label="Turn left"]' : ".explorer-panels button")!;
			let pressed = 0;
			target.addEventListener("click", event => { pressed++; event.stopPropagation(); });
			await send(target, "click", late ? 900 : 300);
			expect(pressed).toBe(late ? 1 : 0);
			if (!late) await waitFor(() => search().view === "orrery");
			else expect(search().view).toBeUndefined();
		});
});

test("drawing a box ignores a second contact", async () => {
	await explorer("/explorer?m=3d&t=0,0,0&d=9000&yaw=30&pitch=45", { explorer: notBuilt, directory: emptyDirectory },
		async ({ get, waitFor, window, search, setRange, click }) => {
			await waitFor(() => get(".explorer-notice"));
			await setRange(get(".explorer-age input")!, "3");
			await click(get(".explorer-region button")!);
			const canvas = get(".explorer-map")!;
			await waitFor(() => canvas.hasAttribute("data-drawing"));
			const send = (type: string, pointerId: number, clientY: number) => act(async () => {
				const event = new window.PointerEvent(type, { bubbles: true, pointerId, pointerType: "touch", clientX: 300 + pointerId * 140, clientY, button: 0 });
				canvas.dispatchEvent(event as unknown as Event);
			});
			await send("pointerdown", 1, 320);
			await send("pointerdown", 2, 320);
			await send("pointermove", 2, 415);
			await send("pointerup", 2, 415);
			await send("pointermove", 1, 340);
			await send("pointerup", 1, 340);
			await act(async () => { await Bun.sleep(350); });
			expect(search()).toMatchObject({ yaw: 30, pitch: 45, d: 9000 });
		});
});

for (const mode of ["2d", "3d"]) test(`Map buttons toggles repeatable on-map controls in ${mode}`, async () => {
	await explorer(`/explorer?m=${mode}&d=9000&yaw=30&pitch=45`, { explorer: notBuilt },
		async ({ all, waitFor, window, click, search }) => {
			await waitFor(() => all(".explorer-notice").length);
			const options = all(".explorer-toolbar button").find(button => button.textContent === "Options")!;
			await click(options);
			const toggle = all(".explorer-toolbar button").find(button => button.textContent === "Map buttons")!;
			expect(toggle.getAttribute("aria-pressed")).toBe("false");
			expect(all('[aria-label="Move the map"]')).toHaveLength(0);
			await click(toggle);
			expect(options.getAttribute("aria-expanded")).toBe("false");
			expect(window.localStorage.getItem("eddington.explorer.mapButtons")).toBe("true");
			const buttons = all('.explorer-stage [aria-label="Move the map"] button');
			for (const b of buttons) expect(b.getAttribute("title")).toBe(b.getAttribute("aria-label"));
			expect(buttons.map(b => b.getAttribute("aria-label"))).toEqual(["Zoom in", "Zoom out", "Turn left", "Turn right", "Toward overhead", "Toward horizon"].slice(0, mode === "3d" ? 6 : 2));
			const press = (type: string) => act(async () => {
				buttons[0].dispatchEvent(new window.PointerEvent(type, { isPrimary: true, bubbles: true, pointerId: 3, button: 0 }) as unknown as Event);
			});
			await press("pointerdown");
			await act(async () => { await Bun.sleep(630); });
			await press("pointerup");
			await waitFor(() => Number(search().d) < 7200);
			expect(options.getAttribute("aria-expanded")).toBe("false");
			const distance = Number(search().d);
			await act(async () => {
				buttons[0].dispatchEvent(new window.MouseEvent("click", { bubbles: true, detail: 1 }) as unknown as Event);
			});
			await waitFor(() => Number(search().d) < distance);
			await click(buttons[1]);
			await click(options);
			await click(toggle);
			expect(window.localStorage.getItem("eddington.explorer.mapButtons")).toBe("false");
			expect(all('[aria-label="Move the map"]')).toHaveLength(0);
		});
});

for (const sign of [-1, 1]) test(`map buttons describe their destination and disable at limits on side ${sign}`, async () => {
	await explorer(`/explorer?m=3d&t=0,0,0&d=2&pitch=${5 * sign}&yaw=30`, { explorer: notBuilt }, async ({ all, waitFor, click, search, window }) => {
		await waitFor(() => all(".explorer-notice").length);
		for (const label of ["Options", "Map buttons"]) await click(all(".explorer-toolbar button").find(b => b.textContent === label)!);
		const [zoom, , left, , overhead, horizon] = all('.explorer-stage [aria-label="Move the map"] button') as HTMLButtonElement[];
		expect(isOff(zoom)).toBe(true);
		expect(isOff(horizon)).toBe(true);
		await click(overhead);
		await waitFor(() => search().pitch === 15 * sign);
		await click(horizon);
		await waitFor(() => search().pitch === 5 * sign);
		overhead.focus();
		for (let i = 0; i < 9; i++) await click(overhead);
		expect(overhead.disabled).toBe(false);
		expect(overhead.ownerDocument.activeElement).toBe(overhead);
		expect(isOff(overhead)).toBe(true);
		// Capture delivers moves and the click even outside the button.
		for (const type of ["pointerdown", "pointermove", "pointerup", "click"]) {
			await act(async () => {
				left.dispatchEvent(new window.PointerEvent(type, { clientX: type === "pointerdown" ? 1 : 300,
					bubbles: true, isPrimary: true, button: 0, buttons: type === "pointermove" ? 1 : 0, pointerId: 7, detail: 1 }) as unknown as Event);
			});
		}
		await act(async () => { await Bun.sleep(300); });
		expect(search().yaw).toBe(30);
		await act(async () => {
			left.dispatchEvent(new window.MouseEvent("click", { bubbles: true, detail: 1 }) as unknown as Event);
		});
		await waitFor(() => search().yaw === 15);
	});
});

test("the map doesn't call off another page whose script is still loading", async () => {
	await explorer("/explorer?m=3d&t=0,0,0&d=400&pitch=40&yaw=30", { explorer: notBuilt }, async ({ all, waitFor, key, router }) => {
		await waitFor(() => all(".explorer-notice").length);
		const component = router.routesByPath["/search"].options.component as { preload?: () => Promise<void> };
		const load = component.preload ?? (async () => {});
		const held = Promise.withResolvers<void>();
		component.preload = () => held.promise.then(load);
		await key("e");
		let arrived: Promise<void>;
		await act(async () => { arrived = router.navigate({ to: "/search" }); });
		// Longer than the map waits before it writes its view.
		await act(async () => { await Bun.sleep(450); });
		expect([router.latestLocation.pathname, router.latestLocation.search]).toEqual(["/search", {}]);
		held.resolve();
		await act(async () => { await arrived; });
		await waitFor(() => all(".search-form").length);
	});
});

test("the height grip glides, stops, resets and shares the URL height with Page Up and Page Down", async () => {
	await explorer("/explorer?m=3d&t=100,10,200&d=800&yaw=30&pitch=-45", { explorer: notBuilt, boxes: () => [0, 0, 960, 640] },
		async ({ get, waitFor, window, search, key, dispatch }) => {
			await waitFor(() => get(".explorer-height"));
			const grip = get(".explorer-height")!;
			const y = () => Number(grip.getAttribute("aria-valuenow"));
			expect(y()).toBe(10);
			await key("PageUp");
			expect(y()).toBeGreaterThan(10);
			await key("PageDown", grip);
			expect(y()).toBe(10);
			await key("End", grip);
			await waitFor(() => search().t === "100,5000,200");
			await key("Home", grip);
			await waitFor(() => search().t === "100,-5000,200");
			await key("Enter", grip);
			const send = (type: string, clientY: number, time: number, target = grip) => {
				const event = new window.PointerEvent(type, { bubbles: true, pointerId: 3, button: 0, pointerType: "touch", clientY });
				Object.defineProperty(event, "timeStamp", { value: time });
				return dispatch(target, event);
			};
			const frames = new Map<number, FrameRequestCallback>();
			let id = 0;
			const request = window.requestAnimationFrame, cancel = window.cancelAnimationFrame;
			Object.defineProperty(window, "requestAnimationFrame", { configurable: true, writable: true, value: (callback: FrameRequestCallback) => { frames.set(++id, callback); return id; } });
			Object.defineProperty(window, "cancelAnimationFrame", { configurable: true, writable: true, value: (n: number) => frames.delete(n) });
			const now = performance.now();
			await send("pointerdown", 200, now);
			await send("pointermove", 180, now + 20);
			await send("pointermove", 165, now + 40);
			await send("pointerup", 165, now + 41);
			const release = y();
			expect(release).toBeLessThan(0);
			await act(async () => {
				const pending = [...frames.values()];
				frames.clear();
				for (const frame of pending) frame(now + 100);
			});
			expect(y()).toBeLessThan(release);
			expect(frames.size).toBeGreaterThan(0);
			const map = get(".explorer-map")!;
			await send("pointerdown", 180, now + 140, map);
			const stopped = y();
			await send("pointerup", 180, now + 160, map);
			expect(frames.size).toBe(0);
			window.requestAnimationFrame = request;
			window.cancelAnimationFrame = cancel;
			expect(y()).toBe(stopped);
			for (const time of [300, 500]) {
				await send("pointerdown", 200, now + time);
				await send("pointerup", 200, now + time + 40);
			}
			await waitFor(() => search().t === "100,0,200");
			expect(search()).toMatchObject({ yaw: 30, pitch: -45, d: 800 });
			await act(async () => (grip as HTMLElement).focus());
			await key("2", grip);
			await waitFor(() => !get(".explorer-height"));
			expect(document.activeElement).toBe(map);
		});
});

test("the height grip shares zoom keys, the wheel and a pinch with the map", async () => {
	await explorer("/explorer?m=3d&t=100,10,200&d=800&yaw=30&pitch=45", { explorer: notBuilt, boxes: () => [0, 0, 960, 640] },
		async ({ get, waitFor, window, search, key, dispatch }) => {
			await waitFor(() => get(".explorer-height"));
			const grip = get(".explorer-height")!, map = get(".explorer-map")!;
			await key("+", grip);
			await waitFor(() => search().d === 640);
			await dispatch(grip, Object.assign(new window.MouseEvent("wheel", { bubbles: true, clientX: 820, clientY: 300 }), { deltaMode: 0, deltaY: -100 }));
			await waitFor(() => Number(search().d) < 640);
			const distance = Number(search().d);
			const send = (target: Element, type: string, pointerId: number, clientX: number) =>
				dispatch(target, new window.PointerEvent(type, { bubbles: true, pointerId, button: 0, pointerType: "touch", clientX, clientY: 300 }));
			await send(grip, "pointerdown", 1, 820);
			await send(map, "pointerdown", 2, 620);
			expect(grip.hasAttribute("data-active")).toBe(false);
			await send(map, "pointermove", 1, 880);
			await send(map, "pointermove", 2, 560);
			await send(map, "pointerup", 1, 880);
			await send(map, "pointerup", 2, 560);
			await waitFor(() => Number(search().d) < distance * .8);
		});
});

test("the layout changes together with the page that shows", async () => {
	// Tests have no class names from style sheets.
	await mock.module("../src/next/shell.module.css", () => ({ default: { fill: "fill", main: "main" } }));
	await explorer("/explorer?m=3d&t=0,0,0&d=400&pitch=40&yaw=30", { explorer: notBuilt }, async ({ get, all, waitFor, router }) => {
		await waitFor(() => all(".explorer-notice").length);
		const component = router.routesByPath["/search"].options.component as { preload?: () => Promise<void> };
		const load = component.preload ?? (async () => {});
		const held = Promise.withResolvers<void>();
		component.preload = () => held.promise.then(load);
		const main = get<HTMLElement>("main")!;
		const shows = (selector: string) => all(selector).some(element => {
			for (let at: HTMLElement | null = element as HTMLElement; at; at = at.parentElement) if (at.style.display === "none") return false;
			return true;
		});
		const seen: string[] = [];
		const look = () => {
			const now = [shows(".explorer-map") && "map", shows("main > [role=status]") && "loading", shows(".search-form") && "form",
				main.className, shows('header [placeholder="Search"]') && "box"].filter(Boolean).join(" ");
			if (seen.at(-1) !== now) seen.push(now);
		};
		const observer = new window.MutationObserver(look);
		observer.observe(get("header")!.parentElement!, { subtree: true, childList: true, attributes: true });
		look();
		let arrived: Promise<void>;
		await act(async () => { arrived = router.navigate({ to: "/search" }); });
		expect([router.state.location.pathname, ...seen]).toEqual(["/search", "map fill"]);
		await waitFor(() => shows("main > [role=status]"));
		held.resolve();
		await act(async () => { await arrived; });
		await waitFor(() => shows(".search-form"));
		await act(async () => { await router.navigate({ to: "/explorer" }); });
		await waitFor(() => shows(".explorer-map"));
		observer.disconnect();
		expect(seen).toEqual(["map fill", "loading main box", "form main box", "map fill"]);
	});
});
