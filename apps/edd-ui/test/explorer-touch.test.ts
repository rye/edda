import { expect, test } from "bun:test";
import { maxPitch, minPitch, panHeight, project, projection, unproject, type Camera, type ScreenPoint } from "../src/next/explorer/camera";
import { MapTouch } from "../src/next/explorer/touch";

const view = { width: 1194, height: 834 };
const camera: Camera = { mode: "3d", pitch: 48, yaw: 12, target: { x: -125, y: 42, z: 700 }, distance: 900 };
const point = (x: number, y: number) => ({ x, y });

/** The first pixels of a drag are the slack of a tap, which do not move the map. With less of it, every frame here can be compared. */
function start(...points: ScreenPoint[]) {
	const input = new MapTouch(4);
	points.forEach((p, id) => input.down(id, p, id * 8));
	return input;
}

test("a drag, pinch and clockwise twist follow their moving ground point on every frame", () => {
	for (const viewport of [view, { width: 390, height: 844 }]) {
		for (const pitch of [18, 48, 89.9, -35]) for (const distance of [10, 800, 95_000]) {
			for (const kind of ["drag", "pinch", "twist", "combined", "flat"]) {
				let pose: Camera = { ...camera, pitch, distance, mode: kind === "flat" ? "2d" : "3d" };
				const x = viewport.width * 0.62, y = viewport.height * 0.55;
				const anchor = unproject(projection(pose, viewport), point(x, y))!;
				const zoom = kind === "pinch" || kind === "combined";
				const turn = kind === "twist" || kind === "combined";
				const input = kind === "drag" ? start(point(x, y)) : start(point(x - 50, y), point(x + 50, y));
				for (let i = 1; i <= 12; i++) {
					const mid = point(x - 7 * i, y + i * 2);
					const angle = turn ? i * 0.12 : 0, span = zoom ? 50 + i * 3 : 50;
					if (kind === "drag") input.move(0, mid, 16 * i);
					else for (const id of [0, 1]) {
						const radius = id ? span : -span;
						input.move(id, point(mid.x + radius * Math.cos(angle), mid.y + radius * Math.sin(angle)), 16 * i);
					}
					pose = input.frame(pose, viewport)!;
					const pixel = project(projection(pose, viewport), anchor)!;
					expect(Math.hypot(pixel.x - mid.x, pixel.y - mid.y)).toBeLessThan(1);
					expect(pose.target.y).toBe(42);
					expect(pose.pitch).toBe(pitch);
				}
				expect(pose.distance).toBeCloseTo(zoom ? distance * 50 / 86 : distance);
				if (!turn) expect(pose.yaw).toBe(camera.yaw);
			}
		}
	}
});

test("parallel motion locks tilt, up toward the horizon and down overhead, on either side", () => {
	for (const pitch of [45, -45]) {
		const input = start(point(100, 400), point(210, 405));
		const pair = (y: number, x: number, time: number, pose: Camera) => {
			input.move(0, point(100, y), time);
			input.move(1, point(x, y + 5), time);
			return input.frame(pose, view)!;
		};
		let pose = pair(392, 211, 16, { ...camera, pitch });
		expect(pose.pitch).toBe(Math.sign(pitch) * 43);
		pose = pair(70, 290, 32, pose);
		expect(pose.pitch).toBe(Math.sign(pitch) * minPitch);
		pose = pair(750, 320, 48, pose);
		expect(pose).toEqual({ ...camera, pitch: Math.sign(pitch) * maxPitch });
	}
});

test("vertical travel pans in 2D, and after an uneven pinch in 3D", () => {
	for (const mode of ["2d", "3d"] as const) {
		const input = start(point(100, 400), point(210, 400));
		let pose = { ...camera, mode };
		if (mode === "3d") {
			input.move(0, point(91, 398), 16);
			input.move(1, point(219, 401), 16);
			pose = input.frame(pose, view)!;
			expect(pose.distance).toBeLessThan(camera.distance);
		}
		input.move(0, point(91, 350), 32);
		input.move(1, point(219, 350), 32);
		pose = input.frame(pose, view)!;
		expect(pose.pitch).toBe(camera.pitch);
		expect(pose.yaw).toBe(camera.yaw);
		expect(pose.target).not.toEqual(camera.target);
	}
});

test("adding, lifting and canceling rebase the remaining contacts without taps or jumps", () => {
	const input = start(point(160, 310));
	for (let i = 1; i <= 3; i++) {
		input.down(i, point(i * 110, 320), i * 10);
		expect(input.frame(camera, view)).toBeUndefined();
	}
	input.move(0, point(290, 380), 45);
	expect(input.frame(camera, view)).toBeUndefined();
	for (let i = 3; i >= 1; i--) {
		expect(input.end(i, point(i * 110, 320), 90 - i * 10, i === 2, false)).toEqual({ tap: undefined, coast: undefined });
		expect(input.frame(camera, view)).toBeUndefined();
	}
	const anchor = unproject(projection(camera, view), point(290, 380))!;
	input.move(0, point(295, 380), 100);
	const pose = input.frame(camera, view)!;
	expect(project(projection(pose, view), anchor)!.x).toBeCloseTo(295);
	expect(input.end(0, point(295, 380), 200, false, false).tap).toBeUndefined();
});

test("only a solitary tap selects, even if a drag returns to its starting point", () => {
	const a = point(30, 55);
	expect(start(a).end(0, a, 60, false, false).tap).toEqual(a);
	expect(start(a).end(0, a, 60, true, false).tap).toBeUndefined();
	const input = start(a);
	input.move(0, point(48, 55), 30);
	input.move(0, a, 50);
	expect(input.end(0, a, 60, false, false).tap).toBeUndefined();
});

test("flick speed decays on the same path at 60 and 120 Hz, stops and respects rest and reduced motion", () => {
	const flick = (time: number, reduced = false, cancel = false) => {
		const input = start(point(200, 300));
		for (let t = 10; t <= 100; t += 10) input.move(0, point(200 + t, 300), t);
		return input.end(0, point(300, 300), time, cancel, reduced).coast;
	};
	expect(flick(200)).toBeUndefined();
	expect(flick(100, true)).toBeUndefined();
	expect(flick(100, false, true)).toBeUndefined();
	const run = (hz: number) => {
		const coast = flick(100)!;
		const anchor = unproject(projection(camera, view), point(300, 300))!;
		const path: number[] = [];
		for (let i = 1; i <= 2 * hz; i++) {
			const { camera: pose, done } = coast(camera, view, 100 + i * 1000 / hz);
			if (i % (hz / 60) === 0) path.push(project(projection(pose, view), anchor)!.x);
			if (done) break;
		}
		return path;
	};
	const path = run(60);
	expect(path).toEqual(run(120).slice(0, path.length));
	expect(path[0]).toBeCloseTo(316, 0);
	expect(path.at(-1)!).toBeCloseTo(500, 0);
	expect(path.length).toBeLessThan(100);
});

test("crossing the horizon from either side stays finite with bounded per-pixel travel", () => {
	for (const pitch of [5, -5, 12]) {
		let pose = { ...camera, pitch };
		const input = start(point(750, 480));
		for (let y = 479; y >= -50; y--) {
			input.move(0, point(750, y), (480 - y) * 10);
			const next = input.frame(pose, view)!;
			if (y >= 476) {
				expect(next).toBeUndefined();
				continue;
			}
			const travel = Math.hypot(next.target.x - pose.target.x, next.target.z - pose.target.z);
			expect(travel).toBeGreaterThan(0);
			expect(travel).toBeLessThan(20 / projection(pose, view).scale);
			pose = next;
		}
	}
});

test("a clockwise twist turns the map clockwise above and below the plane", () => {
	for (const pitch of [15, 45, 80, -15, -45, -80]) for (const yaw of [0, 118, 355]) {
		const pose = { ...camera, pitch, yaw };
		const center = point(695, 417);
		const fingers = [point(625, 417), point(765, 417)];
		const points = fingers.map(p => unproject(projection(pose, view), p)!);
		for (const angle of [0.35, -0.35]) {
			const input = start(...fingers);
			const moved = [-70, 70].map(r => point(center.x + r * Math.cos(angle), center.y + r * Math.sin(angle)));
			moved.forEach((p, id) => input.move(id, p, 24));
			const next = input.frame(pose, view)!;
			const [left, right] = points.map(p => project(projection(next, view), p)!);
			expect(Math.atan2(right.y - left.y, right.x - left.x)).toBeCloseTo(angle, 6);
			// The map point under each finger moves in the direction of that finger.
			[left, right].forEach((p, i) => {
				const a = fingers[i], b = moved[i];
				expect((p.x - a.x) * (b.x - a.x) + (p.y - a.y) * (b.y - a.y)).toBeGreaterThan(0);
			});
		}
	}
});

test("dragging right moves what is under the finger right", () => {
	for (const pitch of [15, 45, 80, -15, -45, -80]) for (const yaw of [0, 118, 355]) {
		const pose = { ...camera, pitch, yaw };
		const a = point(460, 417), b = point(540, 417);
		const input = start(a);
		input.move(0, b, 30);
		const next = input.frame(pose, view)!;
		const held = unproject(projection(pose, view), a)!;
		expect(project(projection(next, view), held)!.x).toBeCloseTo(b.x);
	}
});

test("two pixels of wobble near the end of a closing pinch do not rotate the map", () => {
	const input = start(point(500, 400), point(640, 400));
	let pose = camera;
	for (const span of [100, 65, 38, 20, 10]) {
		input.move(0, point(570 - span / 2, 399), 150 - span);
		input.move(1, point(570 + span / 2, 401), 150 - span);
		pose = input.frame(pose, view)!;
		expect(pose.yaw).toBe(camera.yaw);
		expect(pose.pitch).toBe(camera.pitch);
	}
	expect(pose.distance).toBeGreaterThan(camera.distance * 10);
});

test("only a pinch offers the current frame to the system, and a consumed frame never moves the map", () => {
	const offered: number[] = [];
	const zoom = (amount: number, mid: ScreenPoint) => {
		offered.push(amount);
		expect(mid).toEqual(point(510, 410));
		return true;
	};
	const input = start(point(450, 400), point(550, 400));
	input.move(0, point(449, 400), 10);
	input.move(1, point(551, 400), 10);
	input.frame(camera, view, zoom);
	expect(offered).toHaveLength(0);
	input.move(0, point(450, 365), 20);
	input.move(1, point(570, 455), 20);
	expect(input.frame(camera, view, zoom)).toBeUndefined();
	expect(offered).toEqual([Math.log(150 / 102)]);
	input.move(0, point(462, 374), 30);
	input.move(1, point(558, 446), 30);
	expect(input.frame(camera, view, zoom)).toBeUndefined();
	expect(offered[1]).toBeCloseTo(Math.log(120 / 150));
	for (const [a, b] of [[point(450, 350), point(550, 350)], [point(470, 360), point(530, 440)]]) {
		const pair = start(point(450, 400), point(550, 400));
		pair.move(0, a, 10);
		pair.move(1, b, 10);
		pair.frame(camera, view, zoom);
	}
	expect(offered).toHaveLength(2);
});

test("covering the map drops pending touches, and a returning pinch resumes without a second dead zone", () => {
	const input = start(point(450, 400), point(550, 400));
	input.move(0, point(400, 400), 10);
	input.clear();
	input.move(1, point(580, 400), 20);
	expect(input.frame(camera, view)).toBeUndefined();
	expect(input.has(0)).toBe(false);
	input.resumePinch(new Map([[2, point(480, 400)], [3, point(520, 400)]]), 30);
	expect(input.frame(camera, view)).toBeUndefined();
	input.move(2, point(481, 400), 40);
	input.move(3, point(519, 400), 40);
	expect(input.frame(camera, view)!.distance).toBeCloseTo(camera.distance * 40 / 38);
});

test("height drags project the center in the drag direction above and below the plane", () => {
	for (const pitch of [5, 45, -5, -45, 65, -65]) for (const dy of [-50, 50]) {
		const before = { ...camera, pitch };
		const after = panHeight(before, view, dy);
		const screen = project(projection(after, view), before.target)!;
		expect(screen.x).toBeCloseTo(view.width / 2);
		expect(screen.y).toBeCloseTo(view.height / 2 + dy);
		expect(after.target.x).toBe(camera.target.x);
		expect(after.target.z).toBe(camera.target.z);
		expect(Math.sign(after.target.y - camera.target.y)).toBe(Math.sign(dy));
	}
	for (const pitch of [89.9, -89.9]) {
		let last = -Infinity;
		for (let dy = -1000; dy <= 1000; dy += 10) {
			const next = panHeight({ ...camera, pitch }, view, dy);
			expect(Number.isFinite(next.target.y)).toBe(true);
			expect(next.target.y).toBeGreaterThan(last);
			last = next.target.y;
		}
	}
});
