import { test, expect } from "bun:test";
import { project, projection, unproject, type Camera } from "../src/next/explorer/camera";
import { MapTouch } from "../src/next/explorer/touch";

const camera: Camera = { mode: "3d", target: { x: 0, y: 0, z: 0 }, yaw: 30, pitch: 45, distance: 1000 };
const view = { width: 1194, height: 834 };
const center = { x: 597, y: 417 };
const point = (x: number, y: number) => ({ x: center.x + x, y: center.y + y });

function pair(angle = 0, pitch = 45) {
	const input = new MapTouch();
	let pose = { ...camera, pitch };
	const line = (x: number, y: number, angle: number, span: number) => [-span, span].map(r => point(x + r * Math.cos(angle), y + r * Math.sin(angle)));
	line(0, 0, angle, 70).forEach((p, id) => input.down(id, p, 0));
	return (time: number, x: number, y: number, turn: number, span = 70, lag = 0) => {
		line(x, y, angle + turn, span).forEach((p, id) => input.move(id, { ...p, x: p.x - id * lag }, time));
		pose = input.frame(pose, view) ?? pose;
		return pose;
	};
}

test("sideways pan preserves heading, then counterclockwise twist increases yaw", () => {
	for (const lag of [0, 10]) {
		const move = pair(Math.PI / 2);
		for (let i = 1; i <= 25; i++) expect(move(i * 16, i * 10, 0, 0, 70, lag).yaw).toBeCloseTo(30);
		expect(move(416, 250, 0, -5 * Math.PI / 180, 70, lag).yaw).toBeGreaterThan(30);
	}
});

test("a slow twist never replays the dead zone", () => {
	for (const pitch of [5, 20, 45]) {
		const move = pair(0, pitch);
		let yaw = 30;
		for (let i = 1; i <= 12; i++) {
			const next = move(i * 16, 0, 0, i * 0.01);
			expect(Math.abs(next.yaw - yaw)).toBeLessThan(pitch === 5 ? 4 : 2);
			yaw = next.yaw;
		}
		expect(yaw).toBeLessThan(30);
	}
});

test("sustained spread after a tilt zooms, then parallel motion tilts again", () => {
	const move = pair();
	move(16, 0, -10, 0);
	for (let i = 1; i <= 9; i++) move(16 + 16 * i, 0, -10, 0, 70 + i * 8);
	const zoom = move(176, 0, -10, 0, 142);
	expect(zoom.distance).toBeLessThan(camera.distance);
	for (let i = 1; i <= 9; i++) move(176 + 16 * i, 0, -10 + 8 * i, 0, 142);
	expect(move(336, 0, 70, 0, 142).pitch).toBeGreaterThan(zoom.pitch);
});

test("tap wobble stays still and drag does not replay the wobble", () => {
	const input = new MapTouch();
	input.down(0, center, 0);
	input.move(0, point(4, 0), 10);
	expect(input.frame(camera, view)).toBeUndefined();
	input.move(0, point(5, 0), 20);
	const pose = input.frame(camera, view)!;
	expect(project(projection(pose, view), camera.target)!.x).toBeCloseTo(center.x + 1);
});

test("a trailing finger cannot start a glide on release", () => {
	for (const delay of [8, 16, 33]) {
		const input = new MapTouch();
		input.down(0, center, 0);
		input.down(1, point(100, 0), 8);
		input.end(1, point(100, 0), 120, false, false);
		input.move(0, point(delay, 0), 120 + delay);
		expect(input.end(0, point(delay, 0), 121 + delay, false, false).coast).toBeUndefined();
	}
});

for (const hold of [0, 150, 1000]) test(`upward flick decelerates after a ${hold} ms hold`, () => {
	for (const speed of [1, 3]) {
		const input = new MapTouch();
		input.down(0, center, 0);
		for (let t = 10; t <= 60; t += 10) input.move(0, point(0, -speed * t), hold + t);
		const end = point(0, -speed * 60);
		const coast = input.end(0, end, hold + 60, false, false).coast!;
		const held = unproject(projection(camera, view), end)!;
		const first = coast(camera, view, hold + 61).camera;
		expect(end.y - project(projection(first, view), held)!.y).toBeCloseTo(speed, 1);
		let last = 0, step = Infinity;
		for (let t = 16; t <= 800; t += 16) {
			const z = coast(camera, view, hold + 60 + t).camera.target.z;
			expect(Math.abs(z - last)).toBeLessThan(step);
			step = Math.abs(z - last);
			last = z;
		}
	}
});

// Independent subpixel jitter and a delayed second finger, sampled at 60 Hz.
for (const delay of [0, 16, 32, 50]) test(`recognize noisy gestures with ${delay} ms of lag`, () => {
	let seed = 738;
	const noise = () => ((seed = Math.imul(seed, 1664525) + 1013904223 >>> 0) / 2 ** 32 - 0.5) * 1.6;
	const scores: number[] = [];
	for (const kind of ["tilt", "twist", "pinch", "pan"]) {
		let score = 0;
		for (let trial = 0; trial < 100; trial++) {
			const input = new MapTouch();
			let pose = camera;
			const radius = 70 + noise() * 20, speed = 0.35 + noise() * 0.15;
			for (let id = 0; id < 2; id++) input.down(id, kind === "pan" ? point(0, id ? radius : -radius) : point(id ? radius : -radius, 0), 0);
			for (let frame = 1; frame <= 36; frame++) {
				const time = frame * 1000 / 60;
				for (let id = 0; id < 2; id++) {
					const d = Math.max(0, time - delay * id) * speed;
					const a = kind === "twist" ? d / 200 : kind === "pan" ? Math.PI / 2 : 0;
					const r = (id ? 1 : -1) * (radius + (kind === "pinch" ? d / 3 : 0));
					input.move(id, point(r * Math.cos(a) + (kind === "pan" ? d : 0) + noise(),
						r * Math.sin(a) - (kind === "tilt" ? d : 0) + noise()), time);
				}
				pose = input.frame(pose, view) ?? pose;
			}
			const turn = Math.abs((pose.yaw - camera.yaw + 540) % 360 - 180);
			const zoom = Math.abs(pose.distance - camera.distance);
			const tilt = camera.pitch - pose.pitch;
			if (kind === "tilt" ? tilt > 20 && turn < 2 && zoom < 20
				: kind === "twist" ? turn > 20 && tilt === 0 && zoom < 100
				: kind === "pinch" ? zoom > 200 && turn < 2 && tilt === 0
				: Math.abs(pose.target.x) > 60 && turn < 2 && zoom < 20 && tilt === 0) score++;
		}
		scores.push(score);
	}
	expect(Math.min(...scores)).toBeGreaterThanOrEqual(95);
});

test("a three or four pixel lead does not turn a tilt into a pan", () => {
	for (const lead of [3, 4]) {
		const input = new MapTouch();
		input.down(0, point(-70, 0), 0);
		input.down(1, point(70, 0), 1);
		input.move(0, point(-70, -lead), 16);
		let pose = input.frame(camera, view) ?? camera;
		for (let i = 1; i <= 20; i++) {
			input.move(0, point(-70, -lead - i * 10), 16 + i * 16);
			input.move(1, point(70, -i * 10), 16 + i * 16);
			pose = input.frame(pose, view) ?? pose;
		}
		expect(pose.pitch).toBe(5);
		expect(pose.target).toEqual(camera.target);
	}
});

test("a turn around a still thumb never replays the wait for a second finger", () => {
	for (const hz of [60, 120]) for (const speed of [0.25, 0.5, 1, 2]) {
		const input = new MapTouch();
		input.down(0, point(-65, 0), 0);
		input.down(1, point(65, 0), 0);
		let pose = camera;
		for (let n = 1; n * speed * 1000 / hz <= 145; n++) {
			const time = n * 1000 / hz;
			const angle = time * speed / 130;
			input.move(1, point(-65 + 130 * Math.cos(angle), 130 * Math.sin(angle)), time);
			const next = input.frame(pose, view) ?? pose;
			const yaw = (next.yaw - pose.yaw + 540) % 360 - 180;
			expect(Math.abs(yaw)).toBeLessThan(1.6 * speed * 1000 / hz / 130 * 180 / Math.PI);
			pose = next;
		}
		expect(pose.pitch).toBe(camera.pitch);
		expect((pose.yaw - camera.yaw + 540) % 360 - 180).toBeLessThan(-25);
	}
});

test("rest before a staggered tilt does not cause a pan", () => {
	for (const hold of [0, 150, 300]) for (const lag of [16, 32, 50]) {
		const input = new MapTouch();
		input.down(0, point(-65, 0), 0);
		input.down(1, point(65, 0), 0);
		let pose = camera;
		for (let t = 8; t <= 200; t += 8) {
			input.move(0, point(-65, -t / 2), hold + t);
			input.move(1, point(65, -Math.max(0, t - lag) / 2), hold + t);
			pose = input.frame(pose, view) ?? pose;
			expect(pose.target).toEqual(camera.target);
		}
		expect(pose.pitch).toBeCloseTo(45 - (100 - lag / 4) / 4);
	}
});

test("a steep pinch wins over tilt, even at low speed", () => {
	for (const hz of [60, 120]) {
		const move = pair();
		let pose = move(0, 0, 0, 0);
		for (let n = 1; n <= hz; n++) pose = move(n * 1000 / hz, 0, -100 * n / hz, 0, 70 + 50 * n / hz);
		expect(pose.pitch).toBe(45);
		expect(pose.distance).toBeLessThan(650);
	}
});

test("slow transitions use travel distance at both frame rates", () => {
	for (const hz of [60, 120]) {
		const move = pair();
		move(20, 0, -12, 0);
		for (let n = 1; n <= hz; n++) move(20 + n * 1000 / hz, 0, -12, 0, 70 + 50 * n / hz);
		const zoomed = move(1020, 0, -12, 0, 120);
		expect(zoomed.distance).toBeLessThan(800);
		for (let n = 1; n <= hz; n++) move(1020 + n * 1000 / hz, 0, -12 + 50 * n / hz, 0, 120);
		expect(move(2030, 0, 38, 0, 120).pitch).toBeGreaterThan(zoomed.pitch + 5);
	}
});

test("a slow twist turns during or after a pan without lifting", () => {
	for (const hz of [60, 120]) for (const speed of [45, 60, 90, 180, 360]) {
		for (const distance of [0, 100, 250]) for (const direction of [0, Math.PI / 4, Math.PI, -Math.PI / 2]) {
			for (const together of [false, true]) {
				const move = pair();
				const lead = together ? 0 : hz / 2;
				const frames = Math.ceil(45 * hz / speed);
				let pose = camera;
				for (let i = 1; i <= lead + frames; i++) {
					const turn = Math.max(0, i - lead) / frames;
					const pan = distance * (lead ? Math.min(1, i / lead) : turn);
					pose = move(i * 1000 / hz, pan * Math.cos(direction), pan * Math.sin(direction), turn * Math.PI / 4);
				}
				expect((pose.yaw - camera.yaw + 540) % 360 - 180).toBeLessThan(-10);
			}
		}
	}
});

test("a rising pinch with a late finger zooms without turning", () => {
	const move = pair();
	let pose = camera;
	for (let i = 1; i <= 14; i++) {
		const left = Math.min(140, i * 14), right = Math.max(0, Math.min(140, (i - 3) * 14));
		const spread = (left + right) / 2, rise = (left - right) * 0.375;
		pose = move(i * 16, (right - left) / 2, -spread * 0.75, Math.atan2(rise, 70 + spread), Math.hypot(70 + spread, rise));
	}
	expect(pose.yaw).toBeCloseTo(camera.yaw);
	expect(pose.distance).toBeLessThan(500);
});
