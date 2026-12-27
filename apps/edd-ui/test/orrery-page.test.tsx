import { expect, spyOn, test } from "bun:test";
import type { Window } from "happy-dom";
import { act } from "react";
import { lens } from "../src/next/orrery/camera";
import { Engine, type Approach } from "../src/next/orrery/engine";
import { waitShare } from "../src/next/orrery/handoff";
import { keyZoom, rememberedOptions, rememberOptions, type Scale } from "../src/next/orrery/settings";
import { patience } from "../src/next/private-reads";
import { buildPyramid } from "./explorer-fixtures";
import { explorer, today, type Explorer, type Fetched } from "./explorer-page";
import { readSystem } from "../src/next/orrery/system";
import { missingElements } from "./orrery-fixtures";
import { showcase, triple } from "./orrery-showcase";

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
const drawn = ({ get, waitFor }: Fixture) => waitFor(() => /3 points/.test(get(".explorer-about")?.textContent ?? ""));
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
/** Lets windows draw, and gives the orrery a graphics card that takes `readyMs` to get ready and only notes what it is asked for. One that isn't `right` turns out not to work then. */
async function withGraphics(readyMs: number, scenario: (seen: { current: () => Engine | undefined; approaches: Approach[]; marked: (Approach["star"])[]; drawable: (window: Window) => void }) => Promise<void>, right = true) {
	const approaches: Approach[] = [], marked: Approach["star"][] = [];
	let current: Engine | undefined;
	const { prototype } = Engine;
	const replaced = {
		working: { get: () => right || !current },
		prepare: { value(this: Engine) { current = this; return Bun.sleep(readyMs); } },
		setApproach: { value(this: Engine, approach: Approach, ...rest: unknown[]) {
			approaches.push(approach);
			Reflect.apply(original.setApproach!.value, this, [approach, ...rest]);
		} },
	};
	const original = Object.fromEntries(Object.keys(replaced).map(key => [key, Object.getOwnPropertyDescriptor(prototype, key)]));
	for (const [key, descriptor] of Object.entries(replaced)) Object.defineProperty(prototype, key, { ...descriptor, configurable: true });
	try {
		await scenario({ current: () => current, approaches, marked, drawable: window => {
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

test("graphics that turn out not to work while they get ready leave the flat map", async () => {
	await withGraphics(50, () => explorer(`${inside}&view=orrery`, { explorer: tiles, boxes, directory: answers }, async ({ text, waitFor }) => {
		await waitFor(() => text().includes("This browser can't draw the orrery. This map shows what is known."));
	}), false);
}, 15_000);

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
		// The keyboard goes along both ways. Without graphics the flat map shows.
		await waitFor(() => document.activeElement?.matches(".orr-map [data-index]"));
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

test("a drag over the view on the page of a system selects no text around it", async () => {
	await explorer(page, { explorer: tiles, boxes, directory: answers }, async ({ get, dispatch, window, waitFor }) => {
		await waitFor(() => get(".orr-map"));
		const selects = async () => {
			const event = new window.Event("selectstart", { bubbles: true, cancelable: true });
			await dispatch(get("nav[aria-label='Parts of the system']")!, event);
			return !event.defaultPrevented;
		};
		const pointer = (type: string) => dispatch(get(".orr-map")!, new window.PointerEvent(type, { bubbles: true, pointerId: 9, pointerType: "mouse", button: 0 }));
		await pointer("pointerdown");
		expect(await selects()).toBe(false);
		await pointer("pointerup");
		expect(await selects()).toBe(true);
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

/** The first system from close by. Its place is known from the map. */
const beside = "/explorer?m=2d&t=100,10,200&d=2&yaw=0&pitch=45";
const button = (label: string) => [...document.querySelectorAll("button")].find(({ textContent }) => textContent === label)!;
/** Does something in the middle of the way that something else starts, which React's `act` would only show in parts. */
async function onTheWay(fixture: Fixture, start: () => unknown, then: () => unknown) {
	const react = globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean };
	react.IS_REACT_ACT_ENVIRONMENT = false;
	try {
		start();
		const until = performance.now() + 3_000;
		while (where(fixture).orrery !== "between" && performance.now() < until) await Bun.sleep(5);
		await Bun.sleep(150);
		expect(where(fixture).orrery).toBe("between");
		then();
		await Bun.sleep(50);
		while (where(fixture).orrery === "between" && performance.now() < until) await Bun.sleep(20);
	} finally {
		react.IS_REACT_ACT_ENVIRONMENT = true;
	}
}
const where = ({ get, search, router }: Fixture) => ({ orrery: get(".explorer")!.getAttribute("data-orrery") ?? "galaxy", view: search().view, system: search().system, entries: router.history.length });

for (const mode of ["2D", "3D"]) test(`Back and Forward on the way in ${mode} turn it around, and add nothing to the history`, async () => {
	const step = ({ router }: Fixture, by: 1 | -1) => act(async () => { router.history.go(by); });
	/** Whether it stays there, too. */
	const ends = async (fixture: Fixture, orrery: string, view: string | undefined, system: string | undefined, entries: number) => {
		await fixture.waitFor(() => where(fixture).orrery === orrery);
		await wait(fixture, 400);
		expect(where(fixture)).toEqual({ orrery, view, system, entries });
	};
	await withGraphics(0, async () => {
		await explorer(beside.replace("2d", mode.toLowerCase()), { explorer: tiles, boxes, directory: answers }, async fixture => {
			const { waitFor, search, click, text, router } = fixture;
			await drawn(fixture);
			await press(fixture, middle);
			await waitFor(() => search().system === "1001" && button("Look at the system"));
			await wait(fixture, 400);
			const entries = where(fixture).entries;
			// Back on the way in takes the selection away.
			await onTheWay(fixture, () => button("Look at the system").click(), () => router.history.back());
			await ends(fixture, "galaxy", undefined, undefined, entries);
			expect(text()).not.toContain("Loading the system");
			// And in again, all the way.
			await step(fixture, 1);
			await waitFor(() => search().system === "1001" && button("Look at the system"));
			await wait(fixture, 400);
			await click(button("Look at the system"));
			await waitFor(() => where(fixture).orrery === "open" && search().view === "orrery");
			const all = where(fixture).entries;
			// Forward into it, and Back on the way.
			await step(fixture, -1);
			await ends(fixture, "galaxy", undefined, "1001", all);
			await onTheWay(fixture, () => router.history.forward(), () => router.history.back());
			await ends(fixture, "galaxy", undefined, "1001", all);
			// Out with Back, and Forward on the way.
			await step(fixture, 1);
			await ends(fixture, "open", "orrery", "1001", all);
			await onTheWay(fixture, () => router.history.back(), () => router.history.forward());
			await ends(fixture, "open", "orrery", "1001", all);
			await step(fixture, -1);
			await ends(fixture, "galaxy", undefined, "1001", all);
		});
	});
}, 60_000);

test("another system on the way in ends that way, and the map goes to the other one", async () => {
	const other = (url: URL) => url.pathname.endsWith("/system/1003") ? Response.json({ ...record("1003"), position_ly: [100, 10, 900] }) : answers(url);
	await withGraphics(0, () => explorer(beside, { explorer: tiles, boxes, directory: other }, async fixture => {
		const { waitFor, search, click, router, text } = fixture;
		await drawn(fixture);
		await press(fixture, middle);
		await waitFor(() => search().system === "1001" && button("Look at the system"));
		await onTheWay(fixture, () => button("Look at the system").click(), () => router.navigate({ to: "/explorer", search: { ...search(), system: "1003" } as never }));
		await waitFor(() => where(fixture).orrery === "galaxy" && String(search().t).endsWith(",900"));
		await wait(fixture, 600);
		expect(where(fixture)).toMatchObject({ orrery: "galaxy", view: undefined, system: "1003" });
		expect(text()).toContain("System 1003");
	}));
}, 30_000);

test("a system of which nobody has reported anything says so, on the way in and from a link", async () => {
	const says = "Nobody has reported a star or planet here yet.";
	for (const bodies of [[], null, undefined]) for (const [path, ready] of [[beside, true], [`${inside}&view=orrery`, true], [`${inside}&view=orrery`, false], [`${inside}&view=map`, true]] as const) {
		const look = () => explorer(path, { explorer: tiles, boxes, directory: url => /system\/\d/.test(url.pathname) ? Response.json({ ...record("1001"), body_count: null, stations: null, bodies }) : answers(url) }, async fixture => {
			const { waitFor, text, search, get, all } = fixture;
			if (path === beside) {
				await drawn(fixture);
				await press(fixture, middle);
				await doubleClick(fixture, middle);
			}
			await waitFor(() => text().includes(says) && search().view);
			await wait(fixture, 150);
			expect(get(".orr h2")!.textContent).toBe("System 1001");
			expect(text()).not.toContain("This map shows what is known");
			// There is nothing that these could change.
			expect(all(".orr-tools, .orr-bar, .orr-strip, .orr-map")).toEqual([]);
		});
		await (ready ? withGraphics(0, look) : look());
	}
}, 60_000);

test("newer facts about a system leave the view, the time and the selected body alone", async () => {
	const { select } = Engine.prototype;
	const visits: boolean[] = [];
	Engine.prototype.select = function (index, visit) {
		visits.push(!!visit);
		Reflect.apply(select, this, [index, visit]);
	};
	let updated = 0;
	try {
		await withGraphics(0, () => explorer(`${inside}&view=orrery&body=5`, { explorer: tiles, boxes, directory: url => /system\/\d/.test(url.pathname) ? Response.json({ ...record("1001"), updated_at: `2026-12-0${++updated}T00:00:00Z` }) : answers(url) }, async fixture => {
			const { waitFor, text, client } = fixture;
			await waitFor(() => text().includes("Class I gas giant") && visits.length);
			await wait(fixture, 100);
			const before = visits.length;
			await act(async () => { await client.refetchQueries(); });
			await waitFor(() => updated > 1);
			await wait(fixture, 100);
			expect([visits.some(Boolean), visits.slice(before).some(Boolean), text().includes("Class I gas giant")]).toEqual([true, false, true]);
		}));
	} finally {
		Engine.prototype.select = select;
	}
}, 30_000);

test("the keyboard is on what shows, and stays near a body when its facts close", async () => {
	const planet = "[data-index][aria-label*='Class I gas giant']";
	await explorer(`${beside}&system=1001`, { explorer: tiles, boxes, directory: answers }, async fixture => {
		const { get, waitFor, search, click, key } = fixture;
		await waitFor(() => button("Look at the system"));
		await click(button("Look at the system"));
		// Without graphics that is the flat map.
		await waitFor(() => search().view && document.activeElement?.matches(".orr-map [data-index]"));
		expect([get(".orr-ink")!.getAttribute("aria-hidden"), (get(".orr-ink") as HTMLElement).tabIndex]).toEqual(["true", -1]);
		await click(get(planet)!);
		await waitFor(() => get(".orr-close"));
		get<HTMLElement>(".orr-close")!.focus();
		await click(get(".orr-close")!);
		await waitFor(() => !get(".orr-close"));
		expect(document.activeElement).toBe(get(planet));
		await click(get(planet)!);
		await waitFor(() => get(".orr-close"));
		get<HTMLElement>(".orr-close")!.focus();
		await key("Escape", get(".orr-close")!);
		await waitFor(() => !get(".orr-close"));
		expect(document.activeElement).toBe(get(planet));
	});
	await withGraphics(0, () => explorer(`${inside}&view=orrery&body=5`, { explorer: tiles, boxes, directory: answers }, async fixture => {
		const { get, waitFor, click, key } = fixture;
		await waitFor(() => get(".orr-close") && get(".orr-bar"));
		get<HTMLElement>(".orr-close")!.focus();
		await click(get(".orr-close")!);
		await waitFor(() => !get(".orr-close"));
		expect(document.activeElement!.closest(".orr-strip")).not.toBeNull();
		// M takes the keyboard along to the other view.
		get<HTMLElement>(".orr-ink")!.focus();
		await key("m", get(".orr-ink")!);
		await waitFor(() => document.activeElement?.matches(".orr-map [data-index]"));
		await key("m", document.activeElement!);
		await waitFor(() => document.activeElement === get(".orr-ink"));
	}));
}, 30_000);

test("a finger on the flat map opens the nearest body, even where buttons overlap, and the map waits for it", async () => {
	await explorer(`${inside}&view=map`, { explorer: tiles, boxes, directory: answers }, async fixture => {
		const { get, all, search, waitFor, dispatch, key, window } = fixture;
		await waitFor(() => all(".orr-spot[data-index]").length > 10);
		const over = get<HTMLElement>(".orr-map-over")!;
		const map = get(".orr-map")!;
		const spots = all(".orr-spot[data-index]") as HTMLElement[];
		const position = (spot: HTMLElement) => {
			const [x, y, zoom] = /translate\((.+)px, (.+)px\) scale\((.+)\)/.exec(over.style.transform)!.slice(1).map(Number) as [number, number, number];
			return [parseFloat(spot.style.left) * zoom + x, parseFloat(spot.style.top) * zoom + y] as const;
		};
		const id = (spot: HTMLElement) => readSystem(record("1001")).entries[Number(spot.dataset.index)]!.body.body_id;
		/** What a browser does with a tap: `hit` is the button on top, which gets the focus before the click. */
		const tap = async ([x, y]: readonly [number, number], hit: HTMLElement) => {
			for (const type of ["pointerdown", "pointerup"]) await dispatch(hit, Object.assign(new window.MouseEvent(type, { bubbles: true, cancelable: true, clientX: x, clientY: y, button: 0 }), { pointerId: 7, pointerType: "touch" }));
			const before = over.style.transform;
			await act(async () => hit.focus());
			expect(over.style.transform).toBe(before);
			await dispatch(hit, new window.MouseEvent("click", { bubbles: true, cancelable: true, clientX: x, clientY: y, detail: 1 }));
		};
		for (const [index, spot] of spots.entries()) {
			// Close to the edge, where a focus from the keyboard moves the map.
			const [x, y] = position(spot);
			await dispatch(map, Object.assign(new window.MouseEvent("wheel", { bubbles: true, cancelable: true, clientX: x, clientY: y }), { deltaX: 0, deltaY: -300, deltaMode: 0 }));
			await tap(position(spot), spots[(index + 1) % spots.length]!);
			await waitFor(() => search().body === id(spot));
		}
		const before = over.style.transform;
		await key("Tab", map);
		await act(async () => spots[0]!.focus());
		expect(over.style.transform).not.toBe(before);
	});
}, 30_000);

function contact({ window, dispatch }: Fixture, target: Element, type: string, pointerId: number, x: number, y = 320) {
	return dispatch(target, new window.PointerEvent(type, {
		bubbles: true, pointerId, pointerType: "touch", clientX: x, clientY: y, button: 0,
	}));
}

test("the click that brings the window back selects a body on the flat map, which stands still until then", async () => {
	await explorer(`${inside}&view=map`, { explorer: tiles, boxes, directory: answers }, async fixture => {
		const { get, all, search, waitFor, dispatch, window } = fixture;
		await waitFor(() => all(".orr-spot[data-index]").length > 10);
		const over = get<HTMLElement>(".orr-map-over")!, map = get(".orr-map")!;
		const [first, second, third] = all(".orr-spot[data-index]") as HTMLElement[];
		const send = (target: Element, type: string, more: object = {}) => dispatch(target, Object.assign(new window.MouseEvent(type, { bubbles: true, cancelable: true, clientX: 300, clientY: 300, button: 0, detail: 1 }), more));
		const down = (target: Element) => send(target, "pointerdown", { pointerId: 1, pointerType: "mouse" }), up = (target: Element) => send(target, "pointerup", { pointerId: 1, pointerType: "mouse" });
		const id = (spot: HTMLElement) => readSystem(record("1001")).entries[Number(spot.dataset.index)]!.body.body_id;
		await act(async () => first!.focus());
		// Far away from the body that has the focus.
		for (let turns = 0; turns < 4; turns++) await send(map, "wheel", { clientX: 900, clientY: 500, deltaX: 0, deltaY: -400, deltaMode: 0 });
		const before = over.style.transform;
		// The window loses the focus and gets it back. The body has it all along.
		for (const type of ["focusout", "focusin"]) await dispatch(first!, new window.FocusEvent(type, { bubbles: true }));
		expect(document.activeElement).toBe(first!);
		expect(over.style.transform).toBe(before);
		await down(second!), await up(second!), await send(second!, "click");
		await waitFor(() => search().body === id(second!));
		// The window never hears of the end of a press that opened a menu of the browser, and then the mouse moves.
		await down(map);
		await send(map, "pointermove", { pointerId: 1, pointerType: "mouse", clientX: 340 });
		await down(third!), await up(third!), await send(third!, "click");
		await waitFor(() => search().body === id(third!));
	});
}, 30_000);

test("a body that is selected already comes back into view when somebody chooses it again", async () => {
	await withGraphics(0, () => explorer(`${inside}&view=orrery&body=5`, { explorer: tiles, boxes, directory: answers }, async ({ get, waitFor, click }) => {
		const chosen = ".orr-strip [aria-current]";
		await waitFor(() => get(chosen) && get(".orr-bar"));
		const visit = spyOn(Engine.prototype, "visit");
		try {
			const index = Number((get(chosen) as HTMLElement).dataset.index);
			await click(get(chosen)!);
			expect(visit.mock.calls).toEqual([[index]]);
			// Another one is on its way there by being selected, once.
			visit.mockClear();
			await click(get(".orr-strip [data-index]:not([aria-current])")!);
			await waitFor(() => visit.mock.calls.length);
			expect(visit).toHaveBeenCalledTimes(1);
		} finally { visit.mockRestore(); }
	}));
}, 30_000);

test("a two-pixel slip on release does not reverse a 2.2x pinch into a system", async () => {
	await explorer(inside, { explorer: tiles, boxes, directory: answers }, async fixture => {
		await drawn(fixture);
		const map = fixture.get(".explorer-map")!;
		await contact(fixture, map, "pointerdown", 1, 430);
		await contact(fixture, map, "pointerdown", 2, 530);
		await contact(fixture, map, "pointermove", 1, 370);
		await contact(fixture, map, "pointermove", 2, 590);
		await fixture.waitFor(() => fixture.get(".explorer")?.getAttribute("data-orrery") === "between");
		await contact(fixture, map, "pointerup", 1, 370);
		await contact(fixture, map, "pointermove", 2, 592);
		await wait(fixture, 30);
		await contact(fixture, map, "pointerup", 2, 592);
		await fixture.waitFor(() => fixture.search().view === "orrery");
	});
});

test("a toolbar growing by 50 pixels cannot move a stationary finger", async () => {
	let top = 0;
	await explorer(above, { explorer: tiles, directory: answers, boxes: element =>
		element.matches(".explorer-map") ? [0, top, 960, 640] : boxes(element) }, async fixture => {
		await drawn(fixture);
		const map = fixture.get(".explorer-map")!;
		await contact(fixture, map, "pointerdown", 1, 480);
		top = 50;
		await contact(fixture, map, "pointermove", 1, 480);
		await contact(fixture, map, "pointerup", 1, 480);
		await fixture.waitFor(() => fixture.search().system === "1001");
	});
});

test("a flat map pinch starting on a body and a station transfers both contacts to the galaxy", async () => {
	await explorer(`${inside}&view=map`, { explorer: tiles, boxes, directory: answers }, async fixture => {
		const { get, waitFor, dispatch, window } = fixture;
		await waitFor(() => get(".orr-spot[data-index]"));
		const button = get(".orr-spot[data-index]")!, station = get(".orr-spot[data-station]")!, flat = get(".orr-map")!, galaxy = get(".explorer-map")!;
		const owners = new Map<number, Element>();
		for (const target of [button, station, galaxy]) {
			target.setPointerCapture = id => { owners.set(id, target); };
			target.hasPointerCapture = id => owners.get(id) === target;
		}
		await dispatch(flat, Object.assign(new window.MouseEvent("wheel", { bubbles: true, clientX: 480, clientY: 320 }), { deltaX: 0, deltaY: 10_000, deltaMode: 0 }));
		await contact(fixture, button, "pointerdown", 1, 380);
		await contact(fixture, station, "pointerdown", 2, 580);
		expect(owners.get(1)).toBe(button);
		expect(owners.get(2)).toBe(station);
		await contact(fixture, button, "pointermove", 1, 440);
		await contact(fixture, station, "pointermove", 2, 520);
		await waitFor(() => where(fixture).orrery === "between");
		expect(owners.get(1) === button && owners.get(2) === station).toBe(true);
		await contact(fixture, button, "pointermove", 1, 370);
		await contact(fixture, station, "pointermove", 2, 590);
		await waitFor(() => where(fixture).orrery === "open");
		await contact(fixture, button, "pointermove", 1, 440);
		await contact(fixture, station, "pointermove", 2, 520);
		await waitFor(() => owners.get(1) === galaxy && owners.get(2) === galaxy);
		await waitFor(() => !get(".explorer")?.hasAttribute("data-orrery"));
		await contact(fixture, galaxy, "pointermove", 1, 460);
		await contact(fixture, galaxy, "pointermove", 2, 500);
		await contact(fixture, galaxy, "pointerup", 1, 460);
		await contact(fixture, galaxy, "pointerup", 2, 500);
		await waitFor(() => Number(fixture.search().d) > 2);
	});
});

test("a drag does not disable the flat map edge arrows", async () => {
	await explorer(`${inside}&view=map`, { explorer: tiles, boxes, directory: answers }, async fixture => {
		const { get, waitFor, window, dispatch } = fixture;
		await waitFor(() => get(".orr-map-more"));
		const flat = get(".orr-map")!, over = get<HTMLElement>(".orr-map-over")!;
		await contact(fixture, flat, "pointerdown", 1, 480);
		await contact(fixture, flat, "pointermove", 1, 390);
		await contact(fixture, flat, "pointercancel", 1, 390);
		const arrow = get(".orr-map-more")!, before = over.style.transform;
		await contact(fixture, arrow, "pointerdown", 2, 20);
		await contact(fixture, arrow, "pointerup", 2, 20);
		await dispatch(arrow, new window.MouseEvent("click", { bubbles: true, detail: 1 }));
		await waitFor(() => over.style.transform !== before);
	});
});

test("an orrery pinch can reverse twice without lifting", async () => {
	await withGraphics(0, () => explorer(`${inside}&view=orrery`, { explorer: tiles, boxes, directory: answers }, async fixture => {
		const { get, waitFor } = fixture;
		await waitFor(() => get(".orr-strip"));
		const ink = get(".orr-ink")!, galaxy = get(".explorer-map")!;
		let owner = ink;
		ink.hasPointerCapture = () => owner === ink;
		galaxy.setPointerCapture = () => { owner = galaxy; };
		const pair = async (radius: number, type = "pointermove") => {
			await contact(fixture, owner, type, 1, 480 - radius);
			await contact(fixture, owner, type, 2, 480 + radius);
			await wait(fixture, 30);
		};
		await pair(160, "pointerdown");
		await pair(90);
		await waitFor(() => where(fixture).orrery === "between");
		await pair(165);
		await waitFor(() => where(fixture).orrery === "open");
		await pair(20);
		await waitFor(() => where(fixture).orrery === "galaxy");
		expect(owner === galaxy).toBe(true);
	}));
});

test("a contact lost outside the map after switching views cannot break Escape", async () => {
	await withGraphics(0, () => explorer(`${inside}&view=map`, { explorer: tiles, boxes, directory: answers }, async fixture => {
		const { get, waitFor, key, window } = fixture;
		await waitFor(() => get(".orr-spot[data-index]"));
		const button = get(".orr-spot[data-index]")!;
		await contact(fixture, button, "pointerdown", 1, 300);
		await key("m", button);
		await waitFor(() => !button.isConnected);
		const ink = get(".orr-ink")!;
		ink.hasPointerCapture = () => true;
		await contact(fixture, ink, "pointerdown", 2, 500);
		get(".explorer-map")!.setPointerCapture = () => { throw new window.DOMException("Pointer ended", "NotFoundError"); };
		await key("Escape", ink);
		await waitFor(() => where(fixture).orrery === "galaxy");
	}));
});

test("a new flat map destination stops the previous flick", async () => {
	await explorer(`${inside}&view=map`, { explorer: tiles, boxes, directory: answers }, async fixture => {
		const { get, waitFor, window, dispatch } = fixture;
		await waitFor(() => get(".orr-map-over"));
		const flat = get(".orr-map")!, over = get<HTMLElement>(".orr-map-over")!;
		const initial = over.style.transform;
		await dispatch(flat, Object.assign(new window.MouseEvent("wheel", { bubbles: true, clientX: 480, clientY: 320 }), { deltaX: 0, deltaY: -700, deltaMode: 0 }));
		await contact(fixture, flat, "pointerdown", 1, 480);
		await wait(fixture, 20);
		await contact(fixture, flat, "pointermove", 1, 440);
		await contact(fixture, flat, "pointerup", 1, 440);
		const released = over.style.transform;
		await waitFor(() => over.style.transform !== released);
		await dispatch(flat, new window.MouseEvent("dblclick", { bubbles: true }));
		await waitFor(() => over.style.transform === initial);
	});
});

test("the orrery tells a tap with a finger from a click", async () => {
	const { tap } = Engine.prototype, seen: (boolean | undefined)[] = [];
	Engine.prototype.tap = (_, finger) => { seen.push(finger); };
	try {
		await withGraphics(0, () => explorer(`${inside}&view=orrery`, { explorer: tiles, boxes, directory: answers }, async fixture => {
			await fixture.waitFor(() => fixture.get(".orr-strip"));
			const ink = fixture.get(".orr-ink")!;
			ink.setPointerCapture = () => {};
			for (const type of ["pointerdown", "pointerup"]) await contact(fixture, ink, type, 1, 480);
			expect(seen).toEqual([true]);
			for (const type of ["pointerdown", "pointerup"]) await fixture.dispatch(ink, new fixture.window.PointerEvent(type, { bubbles: true, pointerId: 2, pointerType: "mouse", clientX: 480, clientY: 320, button: 0 }));
			expect(seen.map(Boolean)).toEqual([true, false]);
		}));
	} finally {
		Engine.prototype.tap = tap;
	}
});

test("somebody chooses between three scales, and the browser remembers it", async () => {
	const { setOptions } = Engine.prototype, scales: Scale[] = [];
	Engine.prototype.setOptions = function (options) {
		scales.push(options.scale);
		setOptions.call(this, options);
	};
	try {
		await withGraphics(0, () => explorer(`${inside}&view=orrery`, { explorer: tiles, boxes, directory: answers }, async fixture => {
			const { get, window, waitFor, click } = fixture;
			await waitFor(() => get(".orr-scale"));
			const buttons = () => [...document.querySelectorAll<HTMLButtonElement>(".orr-options [aria-label=Scale] button")];
			const pressed = () => buttons().filter(button => button.getAttribute("aria-pressed") === "true").map(button => button.textContent);
			const note = () => get(".orr-scale p")!.textContent!.split(" Bright grid")[0];
			expect(buttons().map(button => button.textContent)).toEqual(["To scale", "Larger bodies", "Compressed"]);
			expect(pressed()).toEqual(["To scale"]);
			expect(note()).toBe("To scale. Dots mark bodies too small to see.");
			for (const [index, name, scale, words] of [
				[1, "Larger bodies", "larger", "Distances are to scale. Bodies are drawn larger."],
				[2, "Compressed", "compressed", "Distances and sizes are compressed."],
				[0, "To scale", null, "To scale. Dots mark bodies too small to see."],
			] as const) {
				await click(buttons()[index]!);
				expect([pressed(), note()]).toEqual([[name], words]);
				expect(window.localStorage.getItem("edda.orrery.scale")).toBe(scale);
				expect(scales.at(-1)).toBe(scale ?? "true");
			}
			// A choice from when there were only two scales still counts, until there is a new one.
			window.localStorage.setItem("edda.orrery.compressed", "1");
			expect(rememberedOptions().scale).toBe("compressed");
			rememberOptions({ ...rememberedOptions(), scale: "larger" });
			expect(rememberedOptions().scale).toBe("larger");
			rememberOptions({ ...rememberedOptions(), scale: "true" });
			expect(rememberedOptions().scale).toBe("true");
			window.localStorage.setItem("edda.orrery.scale", "something else");
			expect(rememberedOptions().scale).toBe("true");
		}));
	} finally {
		Engine.prototype.setOptions = setOptions;
	}
}, 30_000);

test("resizing refits an untouched system but preserves a pan at the same zoom", async () => {
	await explorer(inside, { explorer: tiles, boxes, directory: answers }, async ({ get }) => {
		const canvas = get<HTMLCanvasElement>(".explorer-map")!;
		const ignore = () => {};
		const engine = new Engine(canvas, canvas, { select: ignore, hover: ignore, report: ignore, leave: ignore, drawn: ignore, lost: ignore, restored: ignore });
		try {
			engine.resize({ width: 844, height: 390 }, 1);
			engine.setSystem(readSystem(record("1001")));
			const before = engine["camera"].distance;
			engine.setInsets({ left: 0, right: 0, top: 0, bottom: 100 });
			expect(engine["camera"].distance).toBe(engine.end!);
			expect(engine["camera"].distance).not.toBe(before);
			const panned = { ...engine["camera"], offset: [2, 0, -1] as const };
			engine["camera"] = panned;
			engine.resize({ width: 844, height: 334 }, 1);
			expect(engine["camera"]).toEqual(panned);
		} finally {
			engine.dispose();
		}
	});
});

test("scrolling an embedded orrery cancels its initial pan and leaves it fitted", async () => {
	await withGraphics(0, ({ current }) => explorer(page, { explorer: tiles, boxes, directory: answers }, async fixture => {
		await fixture.waitFor(() => current()?.end && fixture.get(".orr-strip"));
		const ink = fixture.get(".orr-ink")!, engine = current()!;
		engine["view"] = lens(engine["camera"], { width: 960, height: 640 });
		const offset = engine["camera"].offset;
		await contact(fixture, ink, "pointerdown", 1, 400);
		await contact(fixture, ink, "pointermove", 1, 401, 331);
		await fixture.waitFor(() => engine["camera"].offset !== offset);
		await contact(fixture, ink, "pointerdown", 2, 450);
		await contact(fixture, ink, "pointercancel", 2, 450);
		await contact(fixture, ink, "pointercancel", 1, 401, 331);
		expect(engine["camera"].offset).toEqual(offset);
		expect(engine["fitted"]).toBe(true);
	}));
});

test("Map buttons follow the galaxy preference inside a system and zoom out to the galaxy", async () => {
	await withGraphics(0, ({ current }) => explorer(inside, { explorer: tiles, boxes, directory: answers }, async fixture => {
		const { all, click, get, key, waitFor } = fixture;
		await drawn(fixture);
		const controls = () => all('.orr [aria-label="Move the map"] button');
		for (const label of ["Options", "Map buttons"]) await click(all(".explorer-toolbar button").find(b => b.textContent === label)!);
		await click(button("Look at the system"));
		await waitFor(() => controls().length === 6);
		expect(controls().map(b => b.getAttribute("aria-label"))).toEqual(["Zoom in", "Zoom out", "Turn left", "Turn right", "Toward overhead", "Toward horizon"]);
		const engine = current()!;
		engine["view"] = lens(engine["camera"], { width: 960, height: 640 });
		const before = engine.direction;
		await click(controls()[2]!);
		expect(engine.direction.yaw).not.toBe(before.yaw);
		await click(controls()[5]!);
		expect(engine.direction.pitch).toBeLessThan(before.pitch);
		const report = (pitch: number, outside: number) => act(async () => {
			const data = engine["reportOf"](engine["scene"]!, { ...engine["camera"], pitch }, engine["view"]!);
			engine["events"].report({ ...data, outside });
		});
		await report(89.9, 0);
		expect(controls()[4]!.getAttribute("aria-disabled")).toBe("true");
		const outside = get(".orr-outside");
		expect(outside?.hasAttribute("hidden")).toBe(true);
		await report(45, 3);
		expect(get(".orr-outside") === outside).toBe(true);
		expect(outside?.hasAttribute("hidden")).toBe(false);
		expect(controls()[4]!.getAttribute("aria-disabled")).toBe("false");
		await act(async () => (controls()[0] as HTMLElement).focus());
		await key("m", controls()[0]!);
		await waitFor(() => controls().length === 2);
		const layer = get<HTMLElement>(".orr-map-over")!;
		const initial = layer.style.transform;
		const scale = (transform: string) => Number(transform.split("scale(")[1]!.split(")")[0]);
		await click(controls()[0]!);
		await click(controls()[0]!);
		await click(controls()[0]!);
		expect(document.activeElement?.matches(".orr-spot")).toBe(true);
		await waitFor(() => layer.style.transform !== initial);
		await wait(fixture, 500);
		expect(scale(layer.style.transform) / scale(initial)).toBeCloseTo(Math.exp(3 * keyZoom), 4);
		const flat = get(".orr-map")!;
		await fixture.dispatch(flat, Object.assign(new fixture.window.MouseEvent("wheel", { bubbles: true }), { deltaX: 0, deltaY: 10_000, deltaMode: 0 }));
		const minus = controls()[1]!;
		await contact(fixture, minus, "pointerdown", 3, 400);
		await contact(fixture, minus, "pointerup", 3, 400);
		await click(minus);
		await waitFor(() => where(fixture).orrery === "galaxy");
		const pad = all(".explorer-stage [data-map-controls] button");
		const pitch = fixture.search().pitch;
		await contact(fixture, pad[5]!, "pointerdown", 4, 400);
		await contact(fixture, pad[5]!, "pointerup", 4, 400);
		await fixture.dispatch(pad[5]!, new fixture.window.MouseEvent("click", { bubbles: true, detail: 1 }));
		await wait(fixture, 250);
		expect(fixture.search().pitch).toBe(pitch);
		expect(pad[0]!.getAttribute("aria-disabled")).toBe("false");
		await click(pad[0]!);
		await waitFor(() => where(fixture).orrery === "open");
	}));
}, 15_000);

test("system links offer sound without autoplay and reserve the in-system mixer for maintainers", async () => {
	for (const maintain of [true, false]) {
		await explorer(`${inside}&view=map&tune=sound`, { explorer: tiles, boxes, directory: answers, maintain }, async ({ get, waitFor, fetched, setRange, window }) => {
			await waitFor(() => get(".orr-spot"));
			expect(get('.orr-head [aria-label="Play map sound"]')).not.toBeNull();
			const pulse = get<HTMLInputElement>('.orr-foot [aria-label="Power tone"]');
			if (maintain) {
				expect(pulse?.value).toBe("29");
				await setRange(pulse!, "38");
				expect(JSON.parse(window.localStorage.getItem("eddington.mapSound.v1")!).tidal.pulse).toBe(38);
			} else expect(pulse).toBeNull();
			expect(fetched.some(f => f.path.startsWith("/next/audio/"))).toBe(false);
		});
	}
});

test("playback follows navigation but failures stay on the page, and mute and sign-out stop sound", async () => {
	await explorer(`${inside}&view=map`, { explorer: tiles, boxes, directory: answers, maintain: true }, async ({ get, click, waitFor, router, window, client, setSelect }) => {
		const sound = await import("../src/next/explorer/audio/soundscape");
		const fades: boolean[] = [], chimes: (string | undefined)[] = [];
		let updates = 0, closed = 0;
		const graph = spyOn(sound, "createSoundscape").mockReturnValue({
			mix() { updates++; }, fade(on) { fades.push(on); }, volume() {}, depart() {}, chime(chosen) { chimes.push(chosen?.address); }, silence() {},
		});
		Object.defineProperty(window, "AudioContext", { value: class {
			state = "running";
			currentTime = 1;
			async decodeAudioData() { return {}; }
			async resume() {}
			async close() { closed++; }
		} });
		let signedOut = false;
		let pad: PromiseWithResolvers<Response> | undefined;
		const request = globalThis.fetch;
		globalThis.fetch = Object.assign(async (...args: Parameters<typeof fetch>) =>
			signedOut && String(args[0]) === "/v1/account" ? new Response(null, { status: 401 }) :
			pad && String(args[0]) === "/next/audio/pad.mp3" ? pad.promise :
			String(args[0]).startsWith("/next/audio/") ? new Response("sample") : request(...args), request);
		try {
			const button = (action: string) => get<HTMLButtonElement>(`[aria-label="${action} map sound"]`);
			const search = () => act(async () => { await router.navigate({ to: "/search" }); });
			const map = () => act(async () => { await router.navigate({ to: "/explorer", search: { system: "1001", view: "map" } as never }); });
			const commander = () => act(async () => { await router.navigate({ to: "/commander" }); });
			const fail = async (action: "Play" | "Retry", page: "map" | "search") => {
				pad = Promise.withResolvers<Response>();
				await waitFor(() => get(".orr-head") && button(action));
				await click(button(action)!);
				await waitFor(() => button("Cancel"));
				if (page === "search") {
					await search();
					await waitFor(() => !get(".explorer") && button("Cancel"));
				}
				const before = closed;
				pad.resolve(new Response(null, { status: 404 }));
				await waitFor(() => button("Retry") && closed === before + 1);
				pad = undefined;
			};
			const notice = () => get('main [role="alert"]')?.textContent;
			await fail("Play", "map");
			await search();
			await waitFor(() => !get(".explorer"));
			expect(notice()).toBeUndefined();
			expect(button("Retry")).toBeNull();

			await map();
			await fail("Retry", "search");
			expect(notice()).toContain("Map sound unavailable");
			await commander();
			expect(notice()).toBeUndefined();
			expect(button("Retry")).toBeNull();

			await map();
			await fail("Retry", "search");
			expect(notice()).toContain("Map sound unavailable");
			await click(button("Retry")!);
			await waitFor(() => button("Mute"));
			expect(notice()).toBeUndefined();
			await act(async () => {
				client.setQueriesData({ queryKey: ["commanders"] }, ["A", "B"].map(id => ({ id, name: id, is_available: true })));
			});
			await waitFor(() => get(".commander-select select"));
			await setSelect(get<HTMLSelectElement>(".commander-select select")!, "B");
			expect(window.localStorage.getItem("eddington.commander")).toBe("B");
			const before = updates;
			await waitFor(() => updates > before);
			await map();
			await waitFor(() => get(".orr-head") && button("Mute"));
			// The flight to the system ends with its own chime.
			await waitFor(() => chimes.length);
			expect(chimes).toEqual(["1001"]);
			expect(graph).toHaveBeenCalledTimes(1);
			expect(fades).toEqual([true]);
			await search();
			await waitFor(() => !get(".explorer") && button("Mute"));
			const header = button("Mute")!;
			header.focus();
			await click(header);
			await waitFor(() => closed === 4);
			expect(fades).toEqual([true, false]);
			expect(button("Play")).toBe(header);
			expect(document.activeElement).toBe(header);
			await click(header);
			await waitFor(() => button("Mute") === header);
			expect(document.activeElement).toBe(header);
			await click(header);
			await waitFor(() => closed === 5);
			await commander();
			await waitFor(() => !button("Play"));

			await map();
			await waitFor(() => button("Play"));
			await click(button("Play")!);
			await waitFor(() => button("Mute"));
			signedOut = true;
			await act(async () => { await client.refetchQueries({ queryKey: ["account"] }); });
			await waitFor(() => closed === 6);
			expect(fades).toEqual([true, false, true, false, true, false]);
			expect(button("Mute")).toBeNull();
		} finally {
			graph.mockRestore();
			globalThis.fetch = request;
		}
	});
}, 15_000);

/** The triple as the system that the links here lead to: its pairs are the bodies 0 and 1. */
const pairs = (url: URL) => /system\/\d/.test(url.pathname) ? Response.json({ ...triple, address: "1001", position_ly: [at.x, at.y, at.z] }) : answers(url);
test("somebody can watch a pair move and get back to now, from its panel and from that of any other body", async () => {
	await withGraphics(0, ({ current }) => explorer(`${inside}&view=orrery&body=1`, { explorer: tiles, boxes, directory: pairs }, async fixture => {
		const { get, all, click, waitFor, search, text } = fixture;
		await waitFor(() => get(".orr-facts") && current() && get(".orr-bar"));
		// A card that takes every picture, so that the engine reports as usual.
		const engine = current()!;
		engine["renderer"] = { draw: () => true, dispose() {}, finish: async () => {}, timed: async () => undefined } as never;
		engine.draw();
		const buttons = () => all(".orr-passing button").map(button => button.textContent);
		const press = (words: string) => click(all(".orr-passing button").find(button => button.textContent === words)!);
		const live = () => get(".orr-date")!.hasAttribute("data-live");
		await waitFor(() => buttons().length);
		expect([buttons(), live()]).toEqual([["Watch them move"], true]);
		const button = get(".orr-passing button")!;
		await press("Watch them move");
		expect(engine["clock"]).toMatchObject({ rate: 2_592_000, playing: true });
		await waitFor(() => !live());
		// The same button leads back, for whoever is on it with the keyboard.
		expect([buttons(), get(".orr-passing button") === button]).toEqual([["Back to now"], true]);
		await wait(fixture, 300);
		expect(Math.abs(engine["clock"].time - Date.now())).toBeGreaterThan(86_400_000);
		// A link in the panel leads to a star, and the way back is there, too.
		await click(all(".orr-facts .orr-link").find(link => link.textContent === "A")!);
		await waitFor(() => search().body === 2 && /Amber Verge A(?! \+)/.test(get(".orr-facts h3")!.textContent!));
		await waitFor(() => buttons().length);
		expect([buttons(), live()]).toEqual([["Back to now"], false]);
		await press("Back to now");
		expect(engine["clock"]).toMatchObject({ rate: 1, playing: true });
		expect(Math.abs(engine["clock"].time - Date.now())).toBeLessThan(3_000);
		await waitFor(live);
		expect([buttons(), document.activeElement === get(".orr-facts")]).toEqual([[], true]);
		// Paused, a pair has both.
		await click(all(".orr-facts .orr-link").find(link => link.textContent === "A + B")!);
		await waitFor(() => buttons().length);
		await click(get(".orr-play")!);
		await waitFor(() => buttons().length === 2);
		expect([buttons(), text().includes("Their barycenter is the point that both stars circle.")]).toEqual([["Watch them move", "Back to now"], true]);
	}));
}, 30_000);

test("the bracket keys go through pairs, stars and planets in order, and around", async () => {
	await withGraphics(0, () => explorer(`${inside}&view=orrery`, { explorer: tiles, boxes, directory: pairs }, async ({ get, key, waitFor, search }) => {
		await waitFor(() => get(".orr-strip button"));
		const { tour, entries } = readSystem(triple), ids = tour.map(index => entries[index]!.body.body_id);
		expect(ids.slice(0, 3)).toEqual([0, 1, 2]);
		for (const id of [...ids, ids[0]!]) {
			await key("]", get(".orr-ink")!);
			await waitFor(() => search().body === id);
		}
		for (const id of [ids.at(-1)!, ids.at(-2)!]) {
			await key("[", get(".orr-ink")!);
			await waitFor(() => search().body === id);
		}
	}));
}, 30_000);

test("a finger beside the name of a pair on the flat map means the pair, and one on a star the star", async () => {
	await explorer(`${inside}&view=map`, { explorer: tiles, boxes, directory: pairs }, async fixture => {
		const { get, all, search, waitFor, dispatch, window } = fixture;
		await waitFor(() => all(".orr-spot-pair").length === 2);
		const map = get(".orr-map")!, over = get<HTMLElement>(".orr-map-over")!, { entries } = readSystem(triple);
		const pixel = (element: HTMLElement) => {
			const [x, y, zoom] = /translate\((.+)px, (.+)px\) scale\((.+)\)/.exec(over.style.transform)!.slice(1).map(Number) as [number, number, number];
			return { x: parseFloat(element.style.left) * zoom + x, y: parseFloat(element.style.top) * zoom + y };
		};
		const spots = all(".orr-spot[data-index], .orr-spot-pair") as HTMLElement[];
		for (const spot of spots.filter(spot => /^(Pair|Group|star)/.test(spot.matches(".orr-spot-pair") ? "Pair" : spot.dataset.kind!))) {
			const { x, y } = pixel(spot), pair = spot.matches(".orr-spot-pair");
			// The name of a pair is 18 pixels high: 12 pixels above or below it, there is nothing. The browser says that the map was hit.
			for (const off of pair ? [-21, 0, 21] : [0]) {
				const others = spots.filter(other => other !== spot).map(other => Math.hypot(pixel(other).x - x, pixel(other).y - y - off));
				if (off && Math.min(...others) < 45) continue;
				for (const type of ["pointerdown", "pointerup"]) await contact(fixture, map, type, 3, x, y + off);
				await dispatch(map, new window.MouseEvent("click", { bubbles: true, cancelable: true, clientX: x, clientY: y + off, detail: 1 }));
				await waitFor(() => search().body === entries[Number(spot.dataset.index)]!.body.body_id);
				await wait(fixture, 350);
			}
		}
	});
}, 30_000);

test("the name of the system and of the selected body can be copied", async () => {
	await explorer(`${inside}&view=map&body=5`, { explorer: tiles, boxes, directory: answers }, async ({ get, waitFor }) => {
		await waitFor(() => get(".orr-facts h3"));
		const system = get(".orr-title h2")!, body = get(".orr-facts h3")!;
		for (const name of [system, body]) expect(name.querySelector("button")!.getAttribute("aria-label")).toBe(`Copy ${name.textContent}`);
	});
});
