import { describe, expect, spyOn, test } from "bun:test";
import { Engine } from "../src/next/orrery/engine";
import { drawnPixels } from "../src/next/orrery/renderer";
import { usualOptions } from "../src/next/orrery/settings";
import { sharpnesses, Sharpness } from "../src/next/orrery/sharpness";
import { readSystem } from "../src/next/orrery/system";
import { singleStar } from "./orrery-fixtures";

const [full, some, least] = sharpnesses;
/** Moves for so many milliseconds. A picture takes this long in full, all of which follows from the number of pixels, except for `rest`. */
function moves(sharpness: Sharpness, time: number, ms: number, rest = 0, every = 1_000 / 60) {
	const seen: number[] = [];
	for (let passed = 0; passed < time;) {
		const { share } = sharpness, took = ms * share ** 2 + rest, gap = Math.ceil(took / every - 1e-6) * every;
		if (seen.at(-1) !== share) seen.push(share);
		sharpness.note(took, gap, share);
		passed += gap;
	}
	return seen;
}
/** How long it takes until it is drawn like that. */
function until(sharpness: Sharpness, share: number, ms: number) {
	for (let time = 0; time < 100_000;) {
		if (sharpness.share === share) return time;
		const took = ms * sharpness.share ** 2, gap = Math.max(20, took);
		sharpness.note(took, gap, sharpness.share);
		time += gap;
	}
	return Infinity;
}

describe("while something moves, the orrery", () => {
	test("stays sharp if the graphics card keeps up", () => {
		expect(moves(new Sharpness(), 30_000, 16)).toEqual([full]);
	});
	test("gets coarser only as far as it has to", () => {
		expect(moves(new Sharpness(), 20_000, 28)).toEqual([full, some]);
		expect(moves(new Sharpness(), 20_000, 38)).toEqual([full, some, least]);
		// Far too much for it, so it doesn't try the step between.
		expect(moves(new Sharpness(), 20_000, 60)).toEqual([full, least]);
	});
	test("does so within a second, however slow the card is", () => {
		for (const ms of [26, 38, 61, 90]) {
			const sharpness = new Sharpness();
			let time = 0;
			for (; sharpness.share === full; time += ms) sharpness.note(ms, ms, full);
			expect(time).toBeGreaterThan(400);
			expect(time).toBeLessThan(1_000);
		}
	});
	test("doesn't mind the first pictures, nor single ones that take long", () => {
		const sharpness = new Sharpness();
		for (let index = 0; index < 4; index++) sharpness.note(400, 100, full);
		for (let index = 0; index < 100; index++) {
			for (let quick = 0; quick < 9; quick++) sharpness.note(10, 17, full);
			sharpness.note(900, 900, full);
		}
		expect(sharpness.share).toBe(full);
		// Two in a row that take long, for once.
		for (let index = 0; index < 9; index++) sharpness.note(10, 30, full);
		for (let index = 0; index < 2; index++) sharpness.note(200, 200, full);
		expect(sharpness.share).toBe(full);
	});
	test("only counts pictures that take long and come late", () => {
		const queued = new Sharpness(), slowly = new Sharpness();
		for (let index = 0; index < 200; index++) {
			queued.note(45, 17, full);
			slowly.note(12, 50, full);
		}
		expect([queued.share, slowly.share]).toEqual([full, full]);
	});
	test("doesn't count the break between two movements", () => {
		const often = new Sharpness(), once = new Sharpness();
		for (let index = 0; index < 200; index++) often.note(25, index % 15 ? 17 : 400, full);
		expect(often.share).toBe(full);
		moves(once, 2_000, 28);
		moves(once, 200, 8);
		once.note(5, 5_000, some);
		expect(once.share).toBe(some);
	});
	test("doesn't count pictures from before a change", () => {
		const sharpness = new Sharpness();
		moves(sharpness, 5_000, 28);
		expect(sharpness.share).toBe(some);
		for (let index = 0; index < 100; index++) sharpness.note(90, 90, full);
		expect(sharpness.share).toBe(some);
	});
	test("gets sharp again once there is less to draw, and doesn't go back and forth", () => {
		const sharpness = new Sharpness();
		moves(sharpness, 2_000, 28);
		// This would be just quick enough in full, and too much a moment later.
		expect(moves(sharpness, 30_000, 19)).toEqual([some]);
		// This fits.
		expect(moves(sharpness, 3_000, 13)).toEqual([some, full]);
		expect(moves(sharpness, 30_000, 13)).toEqual([full]);
	});
	test("stays coarse if only the picture with fewer pixels is quick enough", () => {
		const sharpness = new Sharpness();
		moves(sharpness, 2_000, 60);
		// In the step between it would take 17 ms.
		expect(moves(sharpness, 30_000, 27)).toEqual([least]);
	});
	test("gets sharper by one step at a time", () => {
		const sharpness = new Sharpness();
		moves(sharpness, 2_000, 60);
		// The step between is quick enough, and in full it would be too slow.
		expect(moves(sharpness, 10_000, 20)).toEqual([least, some]);
		moves(sharpness, 2_000, 80);
		expect(moves(sharpness, 10_000, 8)).toEqual([least, some, full]);
	});
	test("needs more pixels to look cheap enough without a break", () => {
		const sharpness = new Sharpness();
		moves(sharpness, 2_000, 28);
		for (let round = 0; round < 10; round++) {
			moves(sharpness, 700, 8);
			moves(sharpness, 700, 19);
		}
		expect(sharpness.share).toBe(some);
	});
	test("waits longer and longer if more pixels were too much before, and no longer once they weren't", () => {
		const sharpness = new Sharpness(), waits: number[] = [];
		const fail = () => {
			waits.push(until(sharpness, full, 8));
			moves(sharpness, 1_000, 28);
			expect(sharpness.share).toBe(some);
		};
		moves(sharpness, 2_000, 28);
		for (let round = 0; round < 7; round++) fail();
		for (let round = 1; round < 5; round++) expect(waits[round]! / waits[round - 1]!).toBeGreaterThan(1.5);
		expect(waits[6]).toBeLessThan(18_000);
		until(sharpness, full, 8);
		moves(sharpness, 4_000, 8);
		moves(sharpness, 1_000, 28);
		expect(until(sharpness, full, 8)).toBeLessThan(1_500);
	});
	test("starts over with another system", () => {
		const sharpness = new Sharpness();
		moves(sharpness, 2_000, 28);
		for (let round = 0; round < 4; round++) {
			until(sharpness, full, 8);
			moves(sharpness, 1_000, 28);
		}
		sharpness.startOver();
		expect(sharpness.share).toBe(some);
		const wait = until(sharpness, full, 8);
		expect(wait).toBeLessThan(2_000);
		// The first pictures don't count again.
		sharpness.startOver();
		for (let index = 0; index < 4; index++) sharpness.note(300, 100, full);
		moves(sharpness, 1_000, 10);
		expect(sharpness.share).toBe(full);
	});
	test("never goes back to full on a slow card, whatever happens to the cost in between", () => {
		/** A card that draws one picture after the other, with so many on the way at most, on a screen with 60 a second. */
		const slowly = (cost: (time: number) => number, queue: number) => {
			const sharpness = new Sharpness(), seen: number[] = [], way: { ms: number; gap: number; share: number; end: number }[] = [];
			for (let time = 0, free = 0, before = 0; time < 12_000; time += 1_000 / 60) {
				while (way[0] && way[0].end <= time) {
					const { ms, gap, share } = way.shift()!;
					sharpness.note(ms, gap, share);
				}
				if (way.length >= queue) continue;
				const { share } = sharpness, start = Math.max(time, free);
				if (seen.at(-1) !== share) seen.push(share);
				free = start + cost(time) * share ** 2;
				way.push({ ms: free - start, gap: time - before, share, end: free });
				before = time;
			}
			return seen;
		};
		for (const card of [28, 45, 110]) for (const queue of [1, 2, 3]) for (const lasts of [300, 600, 1_500, 5_000]) for (const from of [600, 2_500, 2_900]) {
			const part = (time: number) => Math.min(1, Math.max(0, (time - from) / lasts));
			// A zoom in and out again, and something else to draw for a while.
			for (const times of [2, 4]) expect(slowly(time => card * (1 + (times - 1) * Math.sin(Math.PI * part(time)) ** 2), queue).filter(share => share === full)).toHaveLength(1);
			for (const more of [15, 70]) expect(slowly(time => card + (part(time) > 0 && part(time) < 1 ? more : 0), queue).filter(share => share === full)).toHaveLength(1);
		}
	});
	test("gets sharp again even if fewer pixels were no help, once it is quick enough", () => {
		const sharpness = new Sharpness();
		expect(moves(sharpness, 20_000, 1, 45)).toEqual([full, least]);
		expect(moves(sharpness, 5_000, 8)).toEqual([least, some, full]);
	});
	test("forgets that more pixels looked cheap enough as soon as they don't, even in the coarsest", () => {
		const sharpness = new Sharpness();
		moves(sharpness, 2_000, 60);
		for (let round = 0; round < 10; round++) {
			for (let index = 0; index < 24; index++) sharpness.note(5, 33, least);
			for (let index = 0; index < 24; index++) sharpness.note(25, 33, least);
		}
		expect(sharpness.share).toBe(least);
	});
	test("goes by what the screen can show", () => {
		const slowScreen = () => {
			const sharpness = new Sharpness();
			// One picture that comes late, and the next one all the earlier.
			sharpness.screen([33.3, 33.3, 50, 16.7, 33.3, 33.3, 33.3]);
			return sharpness;
		};
		// The screen wouldn't show more pictures than that.
		expect(moves(slowScreen(), 20_000, 25, 0, 33.3)).toEqual([full]);
		expect(moves(slowScreen(), 20_000, 45, 0, 33.3)).toEqual([full, some]);
		// A quick one doesn't ask for more than 60 a second, and a page that is busy says nothing about the screen.
		for (const ms of [8.3, 61]) {
			const sharpness = new Sharpness();
			sharpness.screen([ms, ms, ms]);
			expect(moves(sharpness, 20_000, 16, 0, 8.3)).toEqual([full]);
			expect(moves(sharpness, 20_000, 26)).toEqual([full, some]);
		}
	});
});

test("fewer pixels are fewer than those that a large window gets", () => {
	expect(drawnPixels({ width: 1_000, height: 500 }, 2, some)).toMatchObject({ width: 1_600, height: 800 });
	const whole = drawnPixels({ width: 4_000, height: 2_000 }, 2), part = drawnPixels({ width: 4_000, height: 2_000 }, 2, least);
	expect(part.width / whole.width).toBeCloseTo(least, 2);
});

/** An engine with a clock of its own, whose graphics card takes this long for a picture in full. */
async function drawing(ms: number | undefined, scenario: (seen: { engine: Engine; sharp: (number | undefined)[]; wait: (ms: number) => Promise<void>; stall: (ms: number) => void; turn: (pictures: number, between?: number) => Promise<void>; overlay: { width: number } }) => Promise<void>, every = 16) {
	let now = 1_000, last = 0, timer: { at: number; go: () => void } | undefined;
	const frames = new Map<number, (now: number) => void>(), sharp: (number | undefined)[] = [], before = Object.getOwnPropertyDescriptor(globalThis, "window"), clock = spyOn(performance, "now").mockImplementation(() => now);
	const browser = {
		requestAnimationFrame: (go: (now: number) => void) => { frames.set(++last, go); return last; }, cancelAnimationFrame: (id: number) => { frames.delete(id); },
		setTimeout: (go: () => void, after: number) => { timer = { at: now + after, go }; return 1; }, clearTimeout() { timer = undefined; }, matchMedia: () => ({ matches: false }),
	};
	Object.defineProperty(globalThis, "window", { value: browser, configurable: true, writable: true });
	try {
		const ink = new Proxy({}, { get: (_, key) => key === "measureText" ? () => ({ width: 10 }) : () => {}, set: () => true });
		const canvas = { getContext: () => null, addEventListener() {}, removeEventListener() {} }, overlay = { ...canvas, width: 0, height: 0, getContext: () => ink };
		const engine = new Engine(canvas as never, overlay as never, { select() {}, hover() {}, report() {}, leave() {}, drawn() {}, lost() {}, restored() {} });
		engine["renderer"] = { draw: (picture: { sharp?: number }) => { sharp.push(picture.sharp); return true; }, timed: async () => ms && ms * sharp.at(-1)! ** 2, dispose() {} } as never;
		engine.setOptions(usualOptions);
		engine.resize({ width: 800, height: 600 }, 2);
		engine.setSystem(readSystem(singleStar));
		engine.setClock({ playing: false });
		engine.setApproach({ share: 1 }, { yaw: 20, pitch: 30 });
		const wait = async (time: number) => {
			for (const end = now + time; now < end;) {
				now += every;
				if (timer && timer.at <= now) { const { go } = timer; timer = undefined; go(); }
				const due = [...frames.values()];
				frames.clear();
				for (const go of due) go(now);
				await Promise.resolve();
				await Promise.resolve();
			}
		};
		// Until all that comes with a new system is there.
		await wait(3_000);
		sharp.length = 0;
		await scenario({ engine, sharp, wait, stall: ms => { now += ms; }, overlay, turn: async (pictures, between = 16) => {
			for (let index = 0; index < pictures; index++) {
				engine["camera"] = { ...engine["camera"], yaw: engine["camera"].yaw + 1 };
				engine.draw();
				await wait(between);
			}
		} });
	} finally {
		clock.mockRestore();
		if (before) Object.defineProperty(globalThis, "window", before); else Reflect.deleteProperty(globalThis, "window");
	}
}

test("a view that turns gets coarser, its names don't, and it is drawn in full as soon as it rests", async () => {
	await drawing(45, async ({ sharp, turn, wait, overlay }) => {
		await turn(60, 48);
		expect([sharp[0], sharp.at(-1)]).toEqual([full, least]);
		expect(overlay.width).toBe(1_600);
		await wait(600);
		expect(sharp.at(-1)).toBe(full);
		const rested = sharp.length;
		await wait(2_000);
		expect(sharp.length).toBe(rested);
		// It knows from last time. The first picture could be the only one.
		await turn(3);
		expect(sharp.slice(rested)).toEqual([full, least, least]);
	});
});
test("a view that keeps up, one that jumps now and then, and one that nobody looks at stay sharp", async () => {
	await drawing(12, async ({ sharp, turn }) => {
		await turn(200);
		expect(new Set(sharp)).toEqual(new Set([full]));
	});
	await drawing(90, async ({ sharp, turn }) => {
		await turn(60, 400);
		expect(new Set(sharp)).toEqual(new Set([full]));
	});
	// The card has several pictures in the works, but none of them is late.
	await drawing(45, async ({ sharp, turn }) => {
		await turn(200);
		expect(new Set(sharp)).toEqual(new Set([full]));
	});
	// A slow drag, or a device that saves power.
	await drawing(12, async ({ sharp, turn }) => {
		await turn(100, 48);
		expect(new Set(sharp)).toEqual(new Set([full]));
	});
	// A single picture that takes long in between changes nothing.
	await drawing(45, async ({ sharp, turn, wait, stall }) => {
		await turn(60, 48);
		const from = sharp.length;
		stall(700);
		await turn(20, 48);
		expect(new Set(sharp.slice(from))).toEqual(new Set([least]));
		await wait(1_000);
		expect(sharp.at(-1)).toBe(full);
	});
	await drawing(undefined, async ({ sharp, turn }) => {
		await turn(100, 48);
		expect(new Set(sharp)).toEqual(new Set([full]));
	});
});
test("whatever moves the view counts, but not a clock in real time nor a picture that is only drawn again", async () => {
	/** Draws every 48 ms, after a change or without one. */
	const again = async (engine: Engine, wait: (ms: number) => Promise<void>, change = (_: number) => {}) => {
		for (let index = 0; index < 40; index++) {
			change(index);
			engine.draw();
			await wait(48);
		}
	};
	const slow = 45, coarse = (sharp: (number | undefined)[]) => sharp.some(share => share !== full);
	await drawing(slow, async ({ engine, sharp, wait }) => {
		await again(engine, wait);
		expect(coarse(sharp)).toBe(false);
		engine.setClock({ playing: true, rate: 1 });
		await again(engine, wait);
		expect(coarse(sharp)).toBe(false);
		// The planets move, even if the view doesn't.
		engine.setClock({ playing: true, rate: 86_400 });
		await wait(3_000);
		expect(sharp.at(-1)).toBe(least);
		engine.setClock({ playing: false });
		await wait(600);
		expect(sharp.at(-1)).toBe(full);
	}, 48);
	const pointer = { x: 400, y: 300 }, ways: Record<string, (engine: Engine, index: number) => void> = {
		"to the system": (engine, index) => engine.setApproach({ share: 0.3 + index / 100 }),
		zoom: engine => engine.zoomBy(0.02),
		pan: (engine, index) => {
			if (!index) engine.pointerDown(1, pointer, true);
			engine.pointerMove(1, { x: pointer.x + 10 + index * 3, y: pointer.y }, true);
		},
		turn: (engine, index) => {
			if (!index) engine.pointerDown(1, pointer, false);
			engine.pointerMove(1, { x: pointer.x + 10 + index * 3, y: pointer.y }, true);
		},
		tilt: (engine, index) => {
			if (!index) engine.pointerDown(1, pointer, false);
			engine.pointerMove(1, { x: pointer.x, y: pointer.y + 10 + index }, true);
		},
		// The room stays the same, only its place doesn't.
		"panel at the side": (engine, index) => engine.setInsets({ left: index * 5, right: 200 - index * 5, top: 0, bottom: 0 }),
		"panel above": (engine, index) => engine.setInsets({ left: 0, right: 0, top: index * 5, bottom: 200 - index * 5 }),
		scale: (engine, index) => { if (index % 10 === 0) engine.setOptions({ ...usualOptions, scale: index % 20 ? "true" : "larger" }); },
		"to the flat map": (engine, index) => {
			if (!index) engine.setMap({ bodies: new Map([[0, { index: 0, x: 100, y: 100, r: 20, star: -1 }]]), down: false } as never, { x: 0, y: 0, zoom: 1 });
			if (index % 18 === 0) engine.setOpen(index % 36 > 0);
		},
		"arrival of the planets": (engine, index) => { if (!index) engine.setSystem(readSystem({ ...singleStar, address: "77" }), true, true); },
	};
	for (const [name, change] of Object.entries(ways)) await drawing(slow, async ({ engine, sharp, wait }) => {
		await again(engine, wait, index => change(engine, index));
		expect([name, coarse(sharp)]).toEqual([name, true]);
		await wait(2_000);
		expect([name, sharp.at(-1)]).toEqual([name, full]);
	}, 48);
});
test("a picture's time belongs to how sharp that picture was, even if it is only known later", async () => {
	await drawing(45, async ({ engine, sharp, turn, wait }) => {
		const later: (() => void)[] = [], shares: (number | undefined)[] = [], seen = spyOn(engine["sharpness"], "note");
		engine["renderer"]!.timed = () => new Promise(tell => {
			shares.push(sharp.at(-1));
			later.push(() => tell(45 * sharp.at(-1)! ** 2));
			if (later.length > 4) later.shift()!();
		});
		await turn(40, 48);
		await wait(48);
		expect(new Set(shares)).toEqual(new Set([full, least]));
		expect(seen.mock.calls.map(([, , share]) => share)).toEqual(shares.slice(0, seen.mock.calls.length) as number[]);
	});
});
test("a clock in real time goes on after the view was turned, and that is drawn in full soon", async () => {
	await drawing(45, async ({ engine, sharp, turn, wait }) => {
		engine.setClock({ playing: true, rate: 1 });
		await turn(60, 48);
		expect(sharp.at(-1)).toBe(least);
		const turned = sharp.length;
		await wait(350);
		expect(sharp.slice(turned)).toEqual([full]);
		await wait(2_000);
		expect(sharp.length).toBeGreaterThan(turned + 3);
		expect(new Set(sharp.slice(turned))).toEqual(new Set([full]));
	});
});
test("a view on a screen that shows 30 pictures a second stays sharp if the card can draw as many", async () => {
	await drawing(25, async ({ sharp, turn }) => {
		await turn(100, 33);
		expect(new Set(sharp)).toEqual(new Set([full]));
	}, 33);
	// It takes as long on a quicker screen, but there it is too long. Pictures of a moving view say nothing about the screen.
	await drawing(25, async ({ engine, sharp, turn, wait }) => {
		const seen = spyOn(engine["sharpness"], "screen");
		await turn(100, 32);
		expect(sharp.at(-1)).toBe(some);
		expect(seen).not.toHaveBeenCalled();
		await wait(1_000);
		expect(seen.mock.calls).toEqual([[Array(7).fill(16)]]);
		// It moves again before the screen has shown enough.
		await turn(5);
		await wait(340);
		await turn(10, 48);
		expect(seen).toHaveBeenCalledTimes(1);
		// Once is enough for a rest, even if a clock in real time draws now and then.
		engine.setClock({ playing: true, rate: 1 });
		await wait(3_000);
		expect(seen).toHaveBeenCalledTimes(2);
		// Nothing goes on once the orrery is gone.
		await turn(5);
		await wait(340);
		engine.dispose();
		await wait(1_000);
		expect(seen).toHaveBeenCalledTimes(2);
	});
});
test("another system starts over, and more about the same one doesn't", async () => {
	await drawing(12, async ({ engine }) => {
		const over = spyOn(engine["sharpness"], "startOver");
		engine.setSystem(readSystem(singleStar));
		expect(over).not.toHaveBeenCalled();
		engine.setSystem(readSystem({ ...singleStar, address: "77" }));
		expect(over).toHaveBeenCalledTimes(1);
	});
});
