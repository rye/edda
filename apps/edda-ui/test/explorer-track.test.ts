import { expect, test } from "bun:test";
import { cameraOn, maxDuration, readTrack, stats, starSweep, sweep, type Sample } from "../src/next/explorer/track";

test("the disk sweep visits top down, 30° off vertical, 45° and the edge", () => {
	expect(sweep.map(({ ms }) => cameraOn(sweep, ms).pitch)).toEqual([89.9, 60, 45, 12, 89.9]);
	expect(cameraOn(sweep, -1)).toEqual(sweep[0].camera);
	expect(cameraOn(sweep, 20_000)).toEqual(sweep.at(-1)!.camera);
});

test("replay follows time, wraps yaw and interpolates scale geometrically", () => {
	const a = { ...sweep[0].camera, yaw: 350, distance: 100 };
	const b = { ...a, yaw: 10, distance: 400, target: { x: 80, y: 10, z: 0 } };
	const track = [{ ms: 0, camera: a }, { ms: 1000, camera: b }, { ms: 3000, camera: b }];
	expect(readTrack(JSON.stringify(track))).toEqual(track);
	expect(cameraOn(track, 250).target.x).toBe(20);
	expect(cameraOn(track, 500).distance).toBeCloseTo(200);
	expect(cameraOn(track, 500).yaw).toBe(0);
	expect(cameraOn(track, 2700).target).toEqual(b.target);
	for (const ms of [-1, 0, maxDuration + 1]) expect(readTrack(JSON.stringify([track[0], { ms, camera: b }]))).toBeUndefined();
	for (const camera of [{ ...a, distance: 0 }, { ...a, yaw: null }, { ...a, pitch: 100 }, { ...a, mode: "bad" }, {}]) {
		expect(readTrack(JSON.stringify([track[0], { ms: 1000, camera }]))).toBeUndefined();
	}
	expect(readTrack("bad")).toBeUndefined();
});

test("FPS uses elapsed time, preserving slow frames in the tail", () => {
	const samples = Array.from({ length: 20 }, (_, i): Sample => ({
		ms: i * 10, interval: i === 7 ? 200 : i === 9 ? 20 : 10, draw: 1, renderer: "CPU",
		tiles: 2, points: 100, systems: 50, pending: 0, pitch: 45, distance: 30,
	}));
	expect(stats(samples)).toEqual({ fps: 50, p95: 20, worst: 200, frames: 20, renderer: "CPU" });
	expect(stats([]).fps).toBe(0);
});

test("the slow sweep zooms to the local stars and retraces the same path", () => {
	expect(starSweep.at(-1)!.ms).toBe(72_000);
	expect(cameraOn(starSweep, 36_000).distance).toBeCloseTo(12);
	for (let ms = 0; ms < 36_000; ms += 500) {
		const before = cameraOn(starSweep, ms), after = cameraOn(starSweep, 72_000 - ms);
		expect(before.distance).toBeGreaterThan(cameraOn(starSweep, ms + 500).distance);
		expect(before.distance).toBeCloseTo(after.distance, 8);
		expect(before.yaw).toBeCloseTo(after.yaw, 8);
		expect(before.pitch).toBeCloseTo(after.pitch, 8);
	}
});
