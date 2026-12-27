import { expect, test } from "bun:test";
import type { Window } from "happy-dom";
import { act } from "react";
import { Engine, type Approach } from "../src/next/orrery/engine";
import { waitShare } from "../src/next/orrery/handoff";
import { patience } from "../src/next/private-reads";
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

/** The page fills the window, with the head and the foot of the orrery on top. */
const boxes = (element: Element) => element.matches(".orr-head") ? [0, 0, 960, 70] as const : element.matches(".orr-foot") ? [0, 520, 960, 120] as const : element.matches(".orr-side") ? [0, 0, 0, 0] as const : [0, 0, 960, 640] as const;
/** Lets windows draw, and gives the orrery a graphics card that takes `readyMs` to get ready and only notes what it is asked for. */
async function withGraphics(readyMs: number, scenario: (seen: { approaches: Approach[]; marked: (Approach["star"])[]; drawable: (window: Window) => void }) => Promise<void>) {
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
		await scenario({ approaches, marked, drawable: window => {
			// The galaxy map draws the ring around the selected star right after the orrery is told where that is.
			const context = new Proxy({}, { get: (_, key) => key === "measureText" ? () => ({ width: 10 }) : (x: number, y: number, radius: number) => {
				if (key === "arc" && radius === 9) marked[approaches.length - 1] = { x, y };
			}, set: () => true });
			window.HTMLCanvasElement.prototype.getContext = (function (this: { className: string }, kind: string) {
				return kind === "2d" && this.className === "explorer-overlay" ? context : null;
			}) as never;
		} });
	} finally {
		for (const [key, descriptor] of Object.entries(original)) Object.defineProperty(prototype, key, descriptor!);
	}
}

test("the bodies of a system are asked for with the press, before the map moves, and once for all the way in and out", async () => {
	await explorer(above, { explorer: tiles, boxes, directory: answers }, async fixture => {
		const { get, fetched, search, waitFor, click, text } = fixture;
		await drawn(fixture);
		const before = place(fixture);
		await press(fixture, middle);
		expect(asked(fetched)).toEqual(["1001"]);
		expect(place(fixture)).toBe(before);
		await doubleClick(fixture, middle);
		await waitFor(() => search().view === "orrery");
		await waitFor(() => text().includes("1 star, 9 planets, 7 moons"));
		// The keyboard goes along both ways.
		await waitFor(() => document.activeElement === get(".orr-ink"));
		await click(get(".orr-back")!);
		await waitFor(() => !("view" in search()));
		await waitFor(() => document.activeElement === get("canvas.explorer-map"));
		await click([...document.querySelectorAll("button")].find(button => button.textContent === "Look at the system")!);
		await waitFor(() => search().view === "orrery");
		expect(asked(fetched)).toEqual(["1001"]);
	});
}, 30_000);

test("another selection cancels the request of the one before", async () => {
	await explorer(above, { explorer: tiles, boxes, directory: url => /system\/\d/.test(url.pathname) ? new Promise(() => {}) : answers(url) }, async fixture => {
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
}, 30_000);

test("panning, hovering and zooming past ask for nothing, and zooming on toward one star asks for that one", async () => {
	await explorer("/explorer?m=2d&t=100,10,200&d=400&yaw=0&pitch=45", { explorer: tiles, boxes, directory: answers }, async fixture => {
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
	await explorer(above, { explorer: tiles, boxes, directory: answers }, async fixture => {
		const { fetched, search, waitFor } = fixture;
		await drawn(fixture);
		await turn(fixture, middle, -120);
		await wait(fixture, 60);
		expect(asked(fetched)).toEqual([]);
		for (let step = 0; step < 3; step++) await turn(fixture, middle, -120);
		await waitFor(() => asked(fetched).length);
		expect(asked(fetched)).toEqual(["1001"]);
		// On a phone, what tells about it leaves room for the next pinch.
		expect(fixture.get(".explorer")!.hasAttribute("data-aimed")).toBe(true);
		// It has not arrived yet, so the answer has the rest of the way.
		expect(place(fixture)).toMatch(/^2D · (?!2 ly)/);
		for (let step = 0; step < 20 && search().view !== "orrery"; step++) await turn(fixture, middle, -120);
		await waitFor(() => search().view === "orrery");
		expect(asked(fetched)).toEqual(["1001"]);
	});
}, 30_000);

test("an answer within a second never stops the way in, and a later orrery goes on where it stood", async () => {
	for (const [answerMs, readyMs, waits] of [[900, 0, false], [0, 1_500, true]] as const) await withGraphics(readyMs, async ({ approaches, marked, drawable }) => {
		await explorer(above, { explorer: tiles, boxes, directory: async url => {
			if (/system\/\d/.test(url.pathname)) await Bun.sleep(answerMs);
			return answers(url);
		} }, async fixture => {
			const { window, waitFor, search } = fixture;
			await drawn(fixture);
			drawable(window);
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
}, 30_000);

test("a server that is busy is asked again until it answers", async () => {
	let busy = 2;
	const { wait: usual } = patience;
	patience.wait = 100;
	await explorer(`${inside}&view=map`, { explorer: tiles, boxes, directory: url => /system\/\d/.test(url.pathname) && busy-- > 0 ? new Response(null, { status: 503 }) : answers(url) }, async fixture => {
		const { text, fetched, waitFor } = fixture;
		await waitFor(() => asked(fetched).length === 1);
		expect(text()).toContain("Loading the system…");
		await waitFor(() => text().includes("1 star, 9 planets, 7 moons"));
		expect(asked(fetched)).toEqual(["1001", "1001", "1001"]);
	}).finally(() => { patience.wait = usual; });
}, 30_000);

test("a failed refresh keeps the system and says so", async () => {
	let fail = false;
	await explorer(`${inside}&view=map`, { explorer: tiles, boxes, directory: url => fail && /system\/\d/.test(url.pathname) ? new Response(null, { status: 404 }) : answers(url) }, async ({ all, text, waitFor, client }) => {
		await waitFor(() => text().includes("1 star, 9 planets, 7 moons"));
		expect(text()).not.toContain("couldn't be refreshed");
		fail = true;
		await act(async () => { await client.refetchQueries(); });
		await waitFor(() => text().includes("This couldn't be refreshed. It shows what was loaded before."));
		expect(all(".orr-spot").length).toBeGreaterThan(10);
	});
}, 30_000);

test("a link opens the system, its map or a body, and a view without a system stays on the galaxy", async () => {
	for (const [more, view, says] of [
		["&view=map", "map", "1 star, 9 planets, 7 moons"], ["&view=map&body=5", "map", "Class I gas giant"], ["&view=map&body=9999", "map", "1 star, 9 planets, 7 moons"],
		["&view=nonsense", undefined, "Look at the system"],
	] as const) await explorer(inside + more, { explorer: tiles, boxes, directory: answers }, async ({ get, text, waitFor }) => {
		await waitFor(() => text().includes(says));
		expect(get(".explorer")!.getAttribute("data-orrery") ?? undefined).toBe(view && "open");
		if (view) expect(get(".orr")!.getAttribute("data-view")).toBe(view);
	});
	await explorer("/explorer?m=2d&t=100,10,200&d=12&view=orrery", { explorer: tiles, boxes, directory: answers }, async fixture => {
		await drawn(fixture);
		expect(fixture.get(".orr")).toBeNull();
		expect(asked(fixture.fetched)).toEqual([]);
	});
}, 30_000);

test("without graphics, or without a single orbit, the map shows instead and says why", async () => {
	const unplaced = { ...missingElements, bodies: missingElements.bodies!.map(({ body_id, parent_id, name, kind, class: type }) => ({ body_id, parent_id, name, kind, class: type })) };
	for (const [bodies, ready, says] of [
		[showcase, false, "This browser can't draw the orrery. This map shows what is known."], [unplaced, true, "Nobody has reported an orbit here yet. This map shows what is known."],
		[{ ...unplaced, body_count: 1, bodies: unplaced.bodies.slice(0, 1) }, true, "Nothing orbits this star, so there is no orrery. This map shows what is known."],
	] as const) {
		const look = () => explorer(`${inside}&view=orrery`, { explorer: tiles, boxes, directory: () => Response.json({ ...bodies, address: "1001" }) }, async ({ get, all, text, waitFor }) => {
			await waitFor(() => text().includes(says));
			expect(get(".orr")!.getAttribute("data-view")).toBe("map");
			await waitFor(() => all(".orr-spot[data-index]").length === bodies.bodies!.filter(({ kind }) => kind !== "barycenter").length);
		});
		await (ready ? withGraphics(0, look) : look());
	}
	await explorer(`${inside}&view=orrery`, { explorer: tiles, boxes, directory: url => /system\/\d/.test(url.pathname) ? Response.json({ error: "system_not_found" }, { status: 404 }) : answers(url) }, async ({ text, waitFor }) => {
		await waitFor(() => text().includes("Nobody has reported this system yet."));
	});
}, 30_000);

test("Escape closes the selected body, then the system", async () => {
	await explorer(`${inside}&view=map&body=5`, { explorer: tiles, boxes, directory: answers }, async ({ get, key, search, waitFor, text }) => {
		await waitFor(() => text().includes("Class I gas giant"));
		await key("Escape", get(".orr-back")!);
		await waitFor(() => search().body === undefined);
		expect(search().view).toBe("map");
		await key("Escape", get(".orr-back")!);
		await waitFor(() => search().view === undefined);
	});
}, 30_000);

test("the map gets the focus back, and shows it only to somebody who came back with a key", async () => {
	const ways: Record<string, [marked: boolean, out: (fixture: Fixture) => Promise<unknown>]> = {
		wheel: [false, async fixture => {
			// A key from before does not count.
			await fixture.key("+", fixture.get(".orr-map")!);
			for (let step = 0; step < 60 && fixture.search().view; step++) {
				const event = Object.assign(new fixture.window.MouseEvent("wheel", { bubbles: true, cancelable: true, clientX: middle[0], clientY: middle[1] }), { deltaY: 240, deltaX: 0, deltaMode: 0 });
				await fixture.dispatch(fixture.get(".orr-map") ?? fixture.get(".orr-ink")!, event);
				await wait(fixture, 20);
			}
		}],
		button: [false, async ({ get, pointer, click }) => {
			await pointer(get(".orr-back")!, "pointerdown", 40, 40);
			await click(get(".orr-back")!);
		}],
		"button by keyboard": [true, async ({ get, key, click }) => {
			await key("Enter", get(".orr-back")!);
			await click(get(".orr-back")!);
		}],
		Escape: [true, async ({ get, key }) => key("Escape", get(".orr-back")!)],
	};
	for (const [name, [marked, out]] of Object.entries(ways)) await explorer(`${inside}&view=map`, { explorer: tiles, boxes, directory: answers }, async fixture => {
		const { get, key, search, waitFor } = fixture;
		await waitFor(() => get(".orr-spot"));
		await out(fixture);
		await waitFor(() => search().view === undefined && document.activeElement === get("canvas.explorer-map"));
		const quiet = () => get(".explorer-stage")!.hasAttribute("data-quiet");
		expect([name, quiet()]).toEqual([name, !marked]);
		await key("Shift");
		expect(quiet()).toBe(!marked);
		await key("ArrowLeft");
		expect(quiet()).toBe(false);
	});
}, 30_000);

const page = "/system/1001?tab=map";
test("the page of a system shows the view from the answer that it has, and the galaxy map does not ask again", async () => {
	await explorer(page, { explorer: tiles, boxes, directory: answers }, async ({ get, all, text, search, waitFor, click, fetched, router }) => {
		await waitFor(() => all(".orr-spot").length > 10);
		expect([...document.querySelectorAll("nav a")].filter(link => ["Overview", "System view"].includes(link.textContent ?? "")).map(link => link.textContent)).toEqual(["Overview", "System view"]);
		// The page says which system it is, and there is no galaxy map to go back to.
		expect([get(".orr h2"), get(".orr-back")]).toEqual([null, null]);
		expect(text()).toContain("1 star, 9 planets, 7 moons");
		// The view stands where the page usually begins, whose title nobody can reach or hear then. The list of bodies is below the tabs.
		const titles = all("h1");
		expect(titles.map(title => [!!title.closest(".orr"), !!title.closest("[inert][aria-hidden=true]")])).toEqual([[false, true], [true, false]]);
		const tabs = get("nav[aria-label='Parts of the system']")!;
		const after = (other: Element) => !!(tabs.compareDocumentPosition(other) & 4);
		expect([after(get(".orr-map")!), after(get(".orr-strip")!), all(".orr-strip").length]).toEqual([false, true, 1]);
		const steps = window.history.length;
		await click(all(".orr-spot").find(spot => /^\S+ \S+ 4, /.test(spot.getAttribute("aria-label")!))!);
		await waitFor(() => search().body !== undefined);
		expect([search().tab, text().includes("Class I gas giant"), window.history.length]).toEqual(["map", true, steps]);
		await act(async () => { await router.navigate({ to: "/explorer", search: { system: "1001", view: "map" } as never }); });
		await waitFor(() => get(".orr-back"));
		expect(asked(fetched)).toEqual(["1001"]);
	});
}, 30_000);

test("the page of a system keeps its place when a shorter part of it opens", async () => {
	await explorer("/system/1001", { explorer: tiles, boxes, directory: answers }, async ({ all, get, click, search, waitFor, window }) => {
		await waitFor(() => all("nav[aria-label='Parts of the system'] a").length);
		window.scrollTo(0, 260);
		await click(all("nav[aria-label='Parts of the system'] a")[1]!);
		await waitFor(() => search().tab === "map" && get(".orr"));
		const rooms = (all("main div") as HTMLElement[]).filter(({ style, textContent }) => !textContent && style.height === `${260 + window.innerHeight}px`);
		expect(rooms.length).toBe(1);
	});
}, 30_000);

test("Escape on the page of a system only closes the selected body", async () => {
	await explorer(`${page}&view=map&body=5`, { explorer: tiles, boxes, directory: answers }, async ({ get, key, search, waitFor }) => {
		await waitFor(() => get(".orr-close"));
		await key("Escape", get(".orr-close")!);
		await waitFor(() => search().body === undefined);
		await key("Escape", get(".orr-spot")!);
		expect([search().view, search().tab]).toEqual(["map", "map"]);
	});
}, 30_000);

test("the page of a system without bodies says so instead of drawing nothing", async () => {
	for (const bodies of [[], null, [{ body_id: 0, kind: "barycenter" }]]) {
		await explorer(page, { explorer: tiles, boxes, directory: () => Response.json({ address: "1001", name: "Bare", position_ly: [1, 2, 3], updated_at: null, bodies }) }, async ({ get, text, waitFor }) => {
			await waitFor(() => text().includes("Nothing to draw yet"));
			expect(get(".orr")).toBeNull();
		});
	}
}, 30_000);

test("the wheel scrolls the page of a system until somebody presses the view", async () => {
	await explorer(page, { explorer: tiles, boxes, directory: answers }, async ({ get, dispatch, waitFor, window }) => {
		await waitFor(() => get(".orr-spot"));
		const turned = async (more = {}) => {
			const event = Object.assign(new window.MouseEvent("wheel", { bubbles: true, cancelable: true }), { deltaY: -100, deltaX: 0, deltaMode: 0, ...more });
			await dispatch(get(".orr-map")!, event);
			return event.defaultPrevented;
		};
		expect(await turned()).toBe(false);
		expect(get(".orr-hint")!.hasAttribute("data-on")).toBe(true);
		get<HTMLElement>(".orr-page")!.focus();
		expect(await turned()).toBe(true);
	});
}, 30_000);

test("names lead to the pages of the system and its stations", async () => {
	await explorer(`${inside}&view=map&body=${showcase.stations![0]!.body_id}`, { explorer: tiles, boxes, directory: answers }, async ({ get, all, waitFor }) => {
		await waitFor(() => get(".orr-stations a"));
		expect(get(".orr h2 a")!.getAttribute("href")).toBe("/system/1001");
		expect(all(".orr-stations a").map(link => link.getAttribute("href"))).toContain(`/station/${showcase.stations![0]!.id}`);
	});
}, 30_000);
