import { expect, test } from "bun:test";
import { TouchGesture } from "../src/next/explorer/touch";
import { lens, moveByTouch, none, pointAt, projectTo } from "../src/next/orrery/camera";

const size = { width: 960, height: 640 };
const start = { x: 340, y: 220 };

test("system drag pans and coasts, while the wobble of a finger still selects", () => {
	for (const flat of [true, false]) {
		const touch = new TouchGesture();
		touch.down(1, start, 0);
		const wobble = { x: 348, y: 225 };
		touch.move(1, wobble, 12);
		expect(touch.sample(flat)).toBeUndefined();
		expect(touch.release(1, wobble, 20, false, false).tap).toEqual(start);
		for (const reduced of [false, true]) {
			touch.down(1, start, 100);
			const to = { x: 380, y: 230 };
			touch.move(1, to, 140);
			const motion = touch.sample(flat)!;
			const camera = { focus: 0, offset: none, distance: 50, yaw: 12, pitch: 30 };
			const view = lens(camera, size);
			const next = moveByTouch(camera, view, motion);
			expect(next.yaw).toBe(camera.yaw);
			expect(next.pitch).toBe(camera.pitch);
			expect(next.offset).not.toEqual(none);
			const { tap, coast } = touch.release(1, to, 140, false, reduced);
			expect(tap).toBeUndefined();
			if (reduced) expect(coast).toBeUndefined();
			else {
				expect(coast!(156).vx).toBe(1);
				expect(coast!(156).travel).toBeGreaterThan(15);
				expect(coast!(1500)).toMatchObject({ done: true, left: expect.any(Number) });
			}
		}
	}
});

test("pinch and turn share a moving midpoint, and only the orrery rotates or tilts", () => {
	for (const flat of [false, true]) for (const pitch of [-45, 45]) {
		const camera = { focus: 0, offset: none, distance: 50, yaw: 120, pitch };
		const view = lens(camera, size);
		const touch = new TouchGesture();
		const pair = (time: number, x: number, y: number, radius: number, angle: number) => {
			for (const id of [0, 1]) {
				const r = (2 * id - 1) * radius;
				const point = { x: x + r * Math.cos(angle), y: y + r * Math.sin(angle) };
				if (!time) touch.down(id, point, time);
				else touch.move(id, point, time);
			}
		};
		pair(0, 340, 220, 70, 0);
		pair(16, 360, 235, 105, Math.PI / 6);
		const motion = touch.sample(flat)!;
		expect(motion.factor).toBeCloseTo(1.5);
		const next = moveByTouch(camera, view, motion);
		expect(next.yaw).toBeCloseTo(flat ? 120 : 120 - Math.sign(pitch) * 30);
		const held = pointAt(view, start);
		const screen: number[] = [];
		projectTo(lens(next, size), held[0] - next.offset[0], held[1] - next.offset[1], held[2] - next.offset[2], screen);
		expect(screen[0]).toBeCloseTo(360);
		expect(screen[1]).toBeCloseTo(235);
		touch.clear();
		pair(0, 340, 220, 70, 0);
		pair(16, 340, 180, 70, 0);
		const tilted = moveByTouch(camera, view, touch.sample(flat)!);
		expect(Math.abs(tilted.pitch)).toBe(flat ? 45 : 35);
		expect(tilted.yaw).toBe(120);
		if (!flat) {
			for (const tilt of [-100, 100]) {
				const next = moveByTouch(tilted, view, { from: start, to: start, rotation: 0, factor: 1, tilt });
				expect(next.pitch).toBe(Math.sign(pitch) * (tilt < 0 ? 0.1 : 89.9));
			}
		}
	}
});
