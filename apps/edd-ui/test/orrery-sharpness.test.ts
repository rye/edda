import { describe, expect, spyOn, test } from "bun:test";
import { Engine } from "../src/next/orrery/engine";
import { drawnPixels } from "../src/next/orrery/renderer";
import { usualOptions } from "../src/next/orrery/settings";
import { sharpnesses, Sharpness } from "../src/next/orrery/sharpness";
import { readSystem } from "../src/next/orrery/system";
import { singleStar } from "./orrery-fixtures";

const [full, some, least] = sharpnesses;
/** Draws so many pictures that would each take so long in full. All of it follows from the number of pixels, except for `rest`. */
function pictures(sharpness: Sharpness, count: number, ms: number, rest = 0) {
	const seen: number[] = [];
	for (let index = 0; index < count; index++) {
		const { share } = sharpness;
		if (seen.at(-1) !== share) seen.push(share);
		sharpness.note(ms * share ** 2 + rest, share);
	}
	return seen;
}

describe("while something moves, the orrery", () => {
	test("stays sharp if the graphics card keeps up", () => {
		expect(pictures(new Sharpness(), 2_000, 16)).toEqual([full]);
	});
	test("gets coarser only as far as it has to", () => {
		expect(pictures(new Sharpness(), 200, 28)).toEqual([full, some]);
		expect(pictures(new Sharpness(), 200, 38)).toEqual([full, some, least]);
		// Far too much for it, so it doesn't try the step between.
		expect(pictures(new Sharpness(), 200, 60)).toEqual([full, least]);
	});
	test("doesn't mind the first pictures, nor single ones that take long", () => {
		const sharpness = new Sharpness();
		pictures(sharpness, 10, 400);
		for (let index = 0; index < 100; index++) {
			pictures(sharpness, 9, 10);
			pictures(sharpness, 1, 900);
		}
		expect(sharpness.share).toBe(full);
	});
	test("gets sharp again once there is less to draw, and doesn't go back and forth", () => {
		const sharpness = new Sharpness();
		pictures(sharpness, 100, 28);
		// This would be just quick enough in full, and too much a moment later.
		expect(pictures(sharpness, 2_000, 19)).toEqual([some]);
		expect(pictures(sharpness, 100, 8)).toEqual([some, full]);
	});
	test("waits longer and longer if more pixels were too much before", () => {
		const sharpness = new Sharpness(), waits: number[] = [];
		pictures(sharpness, 100, 28);
		for (let round = 0; round < 3; round++) {
			let wait = 0;
			for (; sharpness.share < full; wait++) pictures(sharpness, 1, 8);
			waits.push(wait);
			pictures(sharpness, 40, 28);
		}
		expect(waits[1]).toBeGreaterThan(waits[0]!);
		expect(waits[2]).toBeGreaterThan(waits[1]!);
	});
	test("stays sharp if fewer pixels are no help", () => {
		const sharpness = new Sharpness();
		expect(pictures(sharpness, 60, 1, 45)).toEqual([full, least, full]);
		expect(pictures(sharpness, 500, 1, 45)).toEqual([full]);
	});
});

test("fewer pixels are fewer than those that a large window gets", () => {
	expect(drawnPixels({ width: 1_000, height: 500 }, 2, some)).toMatchObject({ width: 1_600, height: 800 });
	const whole = drawnPixels({ width: 4_000, height: 2_000 }, 2), part = drawnPixels({ width: 4_000, height: 2_000 }, 2, least);
	expect(part.width / whole.width).toBeCloseTo(least, 2);
});

/** An engine with a clock of its own, whose graphics card takes this long for a picture in full. */
async function drawing(ms: number | undefined, scenario: (seen: { engine: Engine; sharp: (number | undefined)[]; wait: (ms: number) => Promise<void>; stall: (ms: number) => void; turn: (pictures: number, between?: number) => Promise<void>; overlay: { width: number } }) => Promise<void>) {
	let now = 1_000, frame: ((now: number) => void) | undefined, timer: { at: number; go: () => void } | undefined;
	const sharp: (number | undefined)[] = [], before = Object.getOwnPropertyDescriptor(globalThis, "window"), clock = spyOn(performance, "now").mockImplementation(() => now);
	const browser = {
		requestAnimationFrame: (go: typeof frame) => { frame = go; return 1; }, cancelAnimationFrame() { frame = undefined; },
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
				now += 16;
				if (timer && timer.at <= now) { const { go } = timer; timer = undefined; go(); }
				const go = frame;
				frame = undefined;
				go?.(now);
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
