import { expect, test } from "bun:test";
import type { Window } from "happy-dom";
import { Engine, type Approach } from "../src/next/orrery/engine";
import { waitShare } from "../src/next/orrery/handoff";
import { buildPyramid } from "./explorer-fixtures";
import { explorer, today, type Explorer, type Fetched } from "./explorer-page";
import { missingElements } from "./orrery-fixtures";
import { showcase } from "./orrery-showcase";

const at = { x: 100, y: 10, z: 200 };
const systems = [
	{ address: 1001n, ...at, seenDay: today, flags: 1 },
	{ address: 1002n, x: 108, y: 10, z: 200, seenDay: today, flags: 1 },
	{ address: 1003n, x: 100, y: 10, z: 900, seenDay: today, flags: 0 },
];
const tiles: Explorer = { status: "available", pyramid: buildPyramid(systems) };
/** From above, 1001 is in the middle of the window, and 1002 beside it. */
const above = "/explorer?m=2d&t=100,10,200&d=12&yaw=0&pitch=45";
const inside = "/explorer?m=3d&t=100,10,200&d=2&yaw=20&pitch=30&system=1001";
const middle = [480, 320] as const;
const record = (address: string) => ({ ...showcase, address, name: `System ${address}`, position_ly: [at.x, at.y, at.z] });
const answers = (url: URL) => {
	const address = /system\/(\d+)$/.exec(url.pathname)?.[1];
	return address ? Response.json(record(address)) : Response.json({ systems: [], search_complete: true });
};
const asked = (fetched: Fetched[]) => fetched.filter(({ path }) => path.startsWith("/v1/galaxy/system/")).map(({ path }) => path.split("/").at(-1));
type Fixture = Parameters<Parameters<typeof explorer>[2]>[0];
const drawn = ({ get, waitFor }: Fixture) => waitFor(() => /3 points/.test(get(".explorer-status")?.textContent ?? ""));
const press = async ({ get, pointer }: Fixture, [x, y]: readonly [number, number]) => {
	await pointer(get("canvas.explorer-map")!, "pointerdown", x, y);
	await pointer(get("canvas.explorer-map")!, "pointerup", x, y);
};
const mouse = ({ get, window, dispatch }: Fixture, type: string, [x, y]: readonly [number, number], more = {}) =>
	dispatch(get("canvas.explorer-map")!, Object.assign(new window.MouseEvent(type, { bubbles: true, cancelable: true, clientX: x, clientY: y }), more));
const doubleClick = (fixture: Fixture, where: readonly [number, number]) => mouse(fixture, "dblclick", where);
/** Turns the wheel over the galaxy map, and waits for the next picture. */
const turn = async (fixture: Fixture, where: readonly [number, number], deltaY: number) => {
	await mouse(fixture, "wheel", where, { deltaY, deltaMode: 0 });
	await wait(fixture, 20);
};
/** Where the galaxy map is: `3D · 12 ly from X 100 · Z 200`. */
const place = ({ get }: Fixture) => get(".explorer-hover")!.textContent;
const wait = ({ waitFor }: Fixture, ms: number) => {
	const until = performance.now() + ms;
	return waitFor(() => performance.now() >= until);
};

/** Gives windows a layout, and the orrery a graphics card that takes `readyMs` to get ready and only notes what it is asked for. */
async function withGraphics(readyMs: number, scenario: (seen: { approaches: Approach[]; marked: (Approach["star"])[]; layout: (window: Window) => void }) => Promise<void>) {
	const approaches: Approach[] = [], marked: Approach["star"][] = [];
	const { prototype } = Engine;
	const replaced = {
		working: { get: () => true },
		prepare: { value: () => Bun.sleep(readyMs) },
		setApproach: { value(this: Engine, approach: Approach, ...rest: unknown[]) {
			approaches.push(approach);
			Reflect.apply(original.setApproach!.value, this, [approach, ...rest]);
		} },
	};
	const original = Object.fromEntries(Object.keys(replaced).map(key => [key, Object.getOwnPropertyDescriptor(prototype, key)]));
	for (const [key, descriptor] of Object.entries(replaced)) Object.defineProperty(prototype, key, { ...descriptor, configurable: true });
	try {
		await scenario({ approaches, marked, layout: window => {
			// The galaxy map draws the ring around the selected star right after the orrery is told where that is.
			const context = new Proxy({}, { get: (_, key) => key === "measureText" ? () => ({ width: 10 }) : (x: number, y: number, radius: number) => {
				if (key === "arc" && radius === 9) marked[approaches.length - 1] = { x, y };
			}, set: () => true });
			window.HTMLCanvasElement.prototype.getContext = (function (this: { className: string }, kind: string) {
				return kind === "2d" && this.className === "explorer-overlay" ? context : null;
			}) as never;
			const box = (x: number, y: number, width: number, height: number) => new window.DOMRect(x, y, width, height);
			window.HTMLElement.prototype.getBoundingClientRect = function () {
				if (this.matches(".orr-head")) return box(0, 0, 960, 70);
				if (this.matches(".orr-foot")) return box(0, 520, 960, 120);
				if (this.matches(".orr-side")) return box(0, 0, 0, 0);
				return box(0, 0, 960, 640);
			};
		} });
	} finally {
		for (const [key, descriptor] of Object.entries(original)) Object.defineProperty(prototype, key, descriptor!);
	}
}

test("the bodies of a system are asked for with the press, before the map moves, and once for all the way in and out", async () => {
	await explorer(above, { explorer: tiles, directory: answers }, async fixture => {
		const { get, fetched, search, waitFor, click, text } = fixture;
		await drawn(fixture);
		const before = place(fixture);
		await press(fixture, middle);
		expect(asked(fetched)).toEqual(["1001"]);
		expect(place(fixture)).toBe(before);
		await doubleClick(fixture, middle);
		await waitFor(() => search().view === "orrery");
		await waitFor(() => text().includes("1 star, 9 planets, 7 moons"));
		await click(get(".orr-back")!);
		await waitFor(() => !("view" in search()));
		await click([...document.querySelectorAll("button")].find(button => button.textContent === "Look at the system")!);
		await waitFor(() => search().view === "orrery");
		expect(asked(fetched)).toEqual(["1001"]);
	});
});

test("another selection cancels the request of the one before", async () => {
	await explorer(above, { explorer: tiles, directory: url => /system\/\d/.test(url.pathname) ? new Promise(() => {}) : answers(url) }, async fixture => {
		const { fetched, waitFor, search } = fixture;
		await drawn(fixture);
		await press(fixture, middle);
		await waitFor(() => search().system === "1001" && asked(fetched).length);
		const [first] = fetched.filter(({ path }) => path.endsWith("/system/1001"));
		expect(first!.signal.aborted).toBe(false);
		// The other one is 8 light-years to the right.
		await press(fixture, [middle[0] + 457, middle[1]]);
		await waitFor(() => search().system === "1002");
		await waitFor(() => first!.signal.aborted && asked(fetched).length > 1);
		expect(asked(fetched)).toEqual(["1001", "1002"]);
		expect(fetched.find(({ path }) => path.endsWith("/system/1002"))!.signal.aborted).toBe(false);
	});
});

test("panning, hovering and zooming past ask for nothing, and zooming on toward one star asks for that one", async () => {
	await explorer("/explorer?m=2d&t=100,10,200&d=400&yaw=0&pitch=45", { explorer: tiles, directory: answers }, async fixture => {
		const { get, fetched, pointer, search, key } = fixture;
		await drawn(fixture);
		const map = get("canvas.explorer-map")!;
		for (const x of [400, 440, 480, 520]) await pointer(map, "pointermove", x, 320);
		await pointer(map, "pointerdown", 480, 320);
		for (const x of [470, 450, 480]) await pointer(map, "pointermove", x, 320);
		await pointer(map, "pointerup", 480, 320);
		await key("ArrowLeft");
		await key("ArrowRight");
		// From 400 light-years to about 27, over the star but not close to it, and beside it from there on.
		for (let step = 0; step < 6; step++) await turn(fixture, middle, -300);
		for (let step = 0; step < 3; step++) await turn(fixture, [120, 80], -120);
		await wait(fixture, 100);
		expect(asked(fetched)).toEqual([]);
	});
	await explorer(above, { explorer: tiles, directory: answers }, async fixture => {
		const { fetched, search, waitFor } = fixture;
		await drawn(fixture);
		await turn(fixture, middle, -120);
		await wait(fixture, 60);
		expect(asked(fetched)).toEqual([]);
		for (let step = 0; step < 3; step++) await turn(fixture, middle, -120);
		await waitFor(() => asked(fetched).length);
		expect(asked(fetched)).toEqual(["1001"]);
		// It has not arrived yet, so the answer has the rest of the way.
		expect(place(fixture)).toMatch(/^2D · (?!2 ly)/);
		for (let step = 0; step < 20 && search().view !== "orrery"; step++) await turn(fixture, middle, -120);
		await waitFor(() => search().view === "orrery");
		expect(asked(fetched)).toEqual(["1001"]);
	});
});

test("an answer within a second never stops the way in, and a later orrery goes on where it stood", async () => {
	for (const [answerMs, readyMs, waits] of [[900, 0, false], [0, 1_500, true]] as const) await withGraphics(readyMs, async ({ approaches, marked, layout }) => {
		await explorer(above, { explorer: tiles, directory: async url => {
			if (/system\/\d/.test(url.pathname)) await Bun.sleep(answerMs);
			return answers(url);
		} }, async fixture => {
			const { window, waitFor, search } = fixture;
			await drawn(fixture);
			layout(window);
			await press(fixture, middle);
			await doubleClick(fixture, middle);
			await wait(fixture, 1_800);
			await waitFor(() => search().view === "orrery");
			const way = approaches.filter(({ share }) => share > 0 && share < 1);
			// Without a wait it passes that part of the way like any other.
			const stood = way.filter(({ share }) => share === waitShare);
			if (waits) {
				expect(way[0]!.share).toBe(waitShare);
				expect(stood.length).toBeGreaterThan(0);
			} else {
				expect(way[0]!.share).toBeLessThan(0.1);
				expect(stood).toEqual([]);
			}
			way.slice(1).forEach(({ share, star }, index) => {
				const before = way[index]!;
				expect(share).toBeGreaterThanOrEqual(before.share);
				// At most three pictures' worth at once, and one after a wait.
				expect(share - before.share).toBeLessThan(before.share === waitShare ? 0.0146 : 0.0436);
				expect(Math.hypot(star!.x - before.star!.x, star!.y - before.star!.y)).toBeLessThan(6);
			});
			// Both draw the star in the same place in every picture.
			let compared = 0;
			approaches.forEach(({ share, star }, index) => {
				if (!(share > 0 && share < 1) || !marked[index]) return;
				compared++;
				expect(star!.x).toBeCloseTo(marked[index].x, 9);
				expect(star!.y).toBeCloseTo(marked[index].y, 9);
			});
			expect(compared).toBeGreaterThan(20);
			// The head and foot of the page leave the middle of the system higher than that of the window.
			expect(way[0]!.star!.x).toBeCloseTo(480, 0);
			expect(way[0]!.star!.y).toBeCloseTo(320, -1);
			expect(way.at(-1)!.star!.y).toBeCloseTo(295, -1);
		});
	});
});

test("a server that is busy is asked again until it answers", async () => {
	let busy = 2;
	await explorer(`${inside}&view=map`, { explorer: tiles, directory: url => /system\/\d/.test(url.pathname) && busy-- > 0 ? new Response(null, { status: 503 }) : answers(url) }, async fixture => {
		const { text, fetched, waitFor } = fixture;
		await waitFor(() => asked(fetched).length === 1);
		expect(text()).toContain("Loading the system…");
		await waitFor(() => text().includes("1 star, 9 planets, 7 moons"));
		expect(asked(fetched)).toEqual(["1001", "1001", "1001"]);
	});
});

test("a link opens the system, its map or a body, and a view without a system stays on the galaxy", async () => {
	for (const [more, view, says] of [
		["&view=map", "map", "1 star, 9 planets, 7 moons"], ["&view=map&body=5", "map", "Class I gas giant"], ["&view=map&body=9999", "map", "1 star, 9 planets, 7 moons"],
		["&view=nonsense", undefined, "Look at the system"],
	] as const) await explorer(inside + more, { explorer: tiles, directory: answers }, async ({ get, text, waitFor }) => {
		await waitFor(() => text().includes(says));
		expect(get(".explorer")!.getAttribute("data-orrery") ?? undefined).toBe(view && "open");
		if (view) expect(get(".orr")!.getAttribute("data-view")).toBe(view);
	});
	await explorer("/explorer?m=2d&t=100,10,200&d=12&view=orrery", { explorer: tiles, directory: answers }, async fixture => {
		await drawn(fixture);
		expect(fixture.get(".orr")).toBeNull();
		expect(asked(fixture.fetched)).toEqual([]);
	});
});

test("without graphics, or without a single orbit, the map shows instead and says why", async () => {
	const unplaced = { ...missingElements, bodies: missingElements.bodies!.map(({ body_id, parent_id, name, kind, class: type }) => ({ body_id, parent_id, name, kind, class: type })) };
	for (const [bodies, ready, says] of [
		[showcase, false, "This browser can't draw the orrery. This map shows what is known."], [unplaced, true, "Nobody has reported an orbit here yet. This map shows what is known."],
	] as const) {
		const look = () => explorer(`${inside}&view=orrery`, { explorer: tiles, directory: () => Response.json({ ...bodies, address: "1001" }) }, async ({ get, all, text, waitFor }) => {
			await waitFor(() => text().includes(says));
			expect(get(".orr")!.getAttribute("data-view")).toBe("map");
			expect(all(".orr-spot").length).toBeGreaterThan(3);
		});
		await (ready ? withGraphics(0, look) : look());
	}
	await explorer(`${inside}&view=orrery`, { explorer: tiles, directory: url => /system\/\d/.test(url.pathname) ? Response.json({ error: "system_not_found" }, { status: 404 }) : answers(url) }, async ({ text, waitFor }) => {
		await waitFor(() => text().includes("Nobody has reported this system yet."));
	});
});

test("Escape closes the selected body, then the system", async () => {
	await explorer(`${inside}&view=map&body=5`, { explorer: tiles, directory: answers }, async ({ get, key, search, waitFor, text }) => {
		await waitFor(() => text().includes("Class I gas giant"));
		await key("Escape", get(".orr-back")!);
		await waitFor(() => search().body === undefined);
		expect(search().view).toBe("map");
		await key("Escape", get(".orr-back")!);
		await waitFor(() => search().view === undefined);
	});
});
