import { expect, test } from "bun:test";
import { TileFade, tileFadeMs, type TileImages } from "../src/next/explorer/tile-fade";

function fixture() {
	let scheduled: FrameRequestCallback | undefined;
	const fade = new TileFade({
		requestAnimationFrame(callback) {
			expect(scheduled).toBeUndefined();
			scheduled = callback;
			return 1;
		},
		cancelAnimationFrame() { scheduled = undefined; },
	});
	let pixel = 0, allocated = 0;
	const create = (): TileImages => {
		allocated++;
		const buffers = [0, 0];
		return {
			save(slot) { buffers[slot] = pixel; },
			mix(share) { pixel = buffers[0] * (1 - share) + buffers[1] * share; },
			dispose() { allocated--; },
		};
	};
	return {
		motion(view: object, value: number) {
			pixel = value;
			fade.fromMotion(view, create);
		},
		fade,
		draw(view: object | undefined, key: string, value: number, pending: boolean, ms: number) {
			fade.before(view, key, ms);
			pixel = value;
			fade.after(key, pending, create, ms);
			return pixel;
		},
		tick(ms: number) {
			const callback = scheduled!;
			scheduled = undefined;
			callback(ms);
			return pixel;
		},
		idle() { return !scheduled && !allocated; },
	};
}

test("a new batch blends from the displayed mixture and even the last arrival fades", () => {
	const f = fixture(), view = {};
	const half = tileFadeMs / 2;
	expect(f.draw(view, "parent", 20, true, 0)).toBe(20);
	expect(f.draw(view, "child", 100, true, 10)).toBe(20);
	const mid = f.tick(10 + half);
	expect(mid).toBeGreaterThan(20);
	expect(mid).toBeLessThan(100);
	expect(f.draw(view, "grandchild", 200, false, 10 + half)).toBe(mid);
	const next = f.tick(10 + 2 * half);
	expect(next).toBeGreaterThan(mid);
	expect(f.draw(view, "grandchild", 200, false, 10 + 2 * half)).toBe(next);
	expect(f.tick(10 + 3 * half)).toBe(200);
	expect(f.idle()).toBe(true);
});

test("camera changes and disabling motion cancel old frames without ghosting", () => {
	for (const next of [{}, undefined]) {
		const f = fixture(), view = {};
		f.draw(view, "parent", 10, true, 0);
		f.draw(view, "child", 30, true, 1);
		expect(f.draw(next, "other", 200, false, 10)).toBe(200);
		expect(f.idle()).toBe(true);
	}
});

test("a warm view or reduced motion needs no extra images", () => {
	const f = fixture();
	expect(f.draw({}, "cached", 10, false, 0)).toBe(10);
	expect(f.idle()).toBe(true);
	expect(f.draw(undefined, "loading", 50, true, 20)).toBe(50);
	expect(f.idle()).toBe(true);
});

test("a cached landing fades even when only the haze resolution changes", () => {
	const f = fixture(), view = {};
	f.motion(view, 10);
	expect(f.draw(view, "cached", 90, false, 200)).toBe(10);
	let completed = 0;
	f.fade.whenFinished(() => completed++);
	expect(f.tick(200 + tileFadeMs / 2)).toBe(70);
	expect(completed).toBe(0);
	expect(f.tick(200 + tileFadeMs)).toBe(90);
	expect(completed).toBe(1);
	expect(f.idle()).toBe(true);
});

test("abandoning a landing cancels completion, including during a tile blend", () => {
	const f = fixture(), view = {};
	f.motion(view, 10);
	f.draw(view, "parent", 50, true, 200);
	const mid = f.tick(240);
	expect(f.draw(view, "child", 90, false, 240)).toBe(mid);
	let completed = 0;
	f.fade.whenFinished(() => completed++);
	f.draw(undefined, "moving", 80, false, 260);
	expect(f.idle()).toBe(true);
	expect(completed).toBe(0);
});
