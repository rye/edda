import { expect, test } from "bun:test";
import {
	cameraAt, clampCamera, flyTo, homeCamera, keyStep, maxDistance, minDistance, orbit, orbitPixels, panBy, panPixels, project, projection,
	scaleAt, toggleMode, unproject, zoomAt, type Camera,
} from "../src/next/explorer/camera";
import { parseManifest } from "../src/next/explorer/tile-format";
import { manifestJson } from "./explorer-fixtures";

const viewport = { width: 800, height: 600 };
const sol: Camera = { mode: "3d", target: { x: 25, y: -20, z: 25900 }, distance: 1200, yaw: 35, pitch: 40 };
const cameras: Camera[] = [
	sol, { ...sol, mode: "2d" }, { ...sol, pitch: -60, yaw: 300 }, { ...sol, pitch: 89.9, distance: 3 }, { ...sol, pitch: 5, distance: 90_000 },
];

const close = (a: number, b: number, tolerance = 1e-6) => expect(Math.abs(a - b)).toBeLessThanOrEqual(tolerance * Math.max(1, Math.abs(b)));

test("the target projects to the screen center in both modes and after toggling", () => {
	for (const camera of cameras) {
		for (const next of [camera, toggleMode(camera), toggleMode(toggleMode(camera))]) {
			const point = project(projection(next, viewport), next.target)!;
			close(point.x, 400);
			close(point.y, 300);
		}
		const flat = projection(toggleMode(camera, "2d"), viewport);
		const deep = projection(toggleMode(camera, "3d"), viewport);
		close(flat.scale, scaleAt(deep, camera.target));
	}
});

test("2D is top-down with +X right and +Z up", () => {
	const p = projection({ ...sol, mode: "2d" }, viewport);
	const right = project(p, { x: sol.target.x + 10, y: 500, z: sol.target.z })!;
	const up = project(p, { x: sol.target.x, y: -500, z: sol.target.z + 10 })!;
	close(right.x, 400 + 10 * p.scale);
	close(right.y, 300);
	close(up.x, 400);
	close(up.y, 300 - 10 * p.scale);
});

test("unproject inverts project on the target plane", () => {
	for (const camera of cameras) {
		const p = projection(camera, viewport);
		for (const [dx, dz] of [[0, 0], [100, -40], [-250, 300], [3, 7]]) {
			const world = { x: camera.target.x + dx * camera.distance / 1200, y: camera.target.y, z: camera.target.z + dz * camera.distance / 1200 };
			const pixel = project(p, world);
			if (!pixel) continue;
			const back = unproject(p, pixel)!;
			close(back.x, world.x, 1e-6);
			close(back.z, world.z, 1e-6);
		}
	}
	// Above the horizon of a low camera there is no plane point.
	expect(unproject(projection({ ...sol, pitch: 5 }, viewport), { x: 400, y: 0 })).toBeUndefined();
});

test("zoom keeps the point under the cursor fixed and clamps distance", () => {
	for (const camera of cameras) {
		const cursor = { x: 610, y: 420 };
		const before = unproject(projection(camera, viewport), cursor)!;
		for (const factor of [1.25, 0.5, 3]) {
			const next = zoomAt(camera, viewport, cursor, factor);
			if (next.distance === camera.distance) continue;
			const after = project(projection(next, viewport), before)!;
			close(after.x, cursor.x, 1e-6);
			close(after.y, cursor.y, 1e-6);
		}
	}
	expect(zoomAt(sol, viewport, undefined, 1e9).distance).toBe(minDistance);
	expect(zoomAt(sol, viewport, undefined, 1e-9).distance).toBe(maxDistance);
	expect(clampCamera({ ...sol, pitch: 0, yaw: -30 })).toMatchObject({ pitch: 5, yaw: 330 });
	expect(clampCamera({ ...sol, pitch: -95 }).pitch).toBe(-89.9);
});

test("panning drags the plane point with the pointer", () => {
	for (const camera of cameras) {
		// At the flattest angle, a drag eases off from the middle of the view on.
		const from = { x: 380, y: 345 }, to = { x: 450, y: 305 };
		const grabbed = unproject(projection(camera, viewport), from)!;
		const after = project(projection(panPixels(camera, viewport, from, to), viewport), grabbed)!;
		close(after.x, to.x, 1e-6);
		close(after.y, to.y, 1e-6);
	}
	// Keyboard pans move the view by whole screen steps at the target scale.
	const flat = { ...sol, mode: "2d" as const };
	const moved = panBy(flat, viewport, 64, 0);
	const p = projection(flat, viewport);
	close(moved.target.x, sol.target.x - 64 / p.scale);
	close(moved.target.z, sol.target.z);
});

test("a mouse drag over either horizon neither jumps nor stops, and is exact below it", () => {
	for (const pitch of [5, 8, 12, 20, 30, -5, -20]) for (const step of [1, 25]) {
		let camera: Camera = { ...sol, pitch }, before = 0;
		const side = Math.sign(pitch), { scale } = projection(camera, viewport);
		for (let y = 290; y >= -290; y -= step) {
			const [from, to] = [{ x: 500, y: 300 + side * y }, { x: 500, y: 300 + side * (y - step) }];
			const next = panPixels(camera, viewport, from, to);
			const speed = Math.hypot(next.target.x - camera.target.x, next.target.z - camera.target.z) * scale / step;
			expect(speed).toBeGreaterThan(0.2);
			expect(speed).toBeLessThan(20);
			// It changes little by little.
			if (before && step === 1) expect(Math.max(speed / before, before / speed)).toBeLessThan(1.2);
			if (y - step >= 0) {
				const held = unproject(projection(camera, viewport), from)!, now = project(projection(next, viewport), held)!;
				close(now.x, to.x);
				close(now.y, to.y);
			}
			[camera, before] = [next, speed];
		}
	}
});

test("zooming just below either horizon cannot drag the pivot across the galaxy", () => {
	for (const pitch of [5, -5]) {
		const camera = { ...sol, pitch };
		const p = projection(camera, viewport);
		const horizon = p.cy - p.focal * Math.tan(pitch * Math.PI / 180);
		for (const factor of [0.8, 1.25]) {
			for (const offset of [-1, 0, 0.1, 1, 5, 50, 100]) {
				const pixel = { x: 475, y: horizon + Math.sign(pitch) * offset };
				const next = zoomAt(camera, viewport, pixel, factor);
				const shift = Math.hypot(next.target.x - camera.target.x, next.target.z - camera.target.z);
				expect(shift).toBeLessThanOrEqual(Math.abs(next.distance - camera.distance));
				if (offset <= 1) expect(shift).toBeLessThan(6);
				const back = zoomAt(next, viewport, pixel, 1 / factor);
				close(back.target.x, camera.target.x);
				close(back.target.z, camera.target.z);
			}
		}
	}
});

test("orbit stays on its side of the plane", () => {
	expect(orbit(sol, 0, -80).pitch).toBe(5);
	expect(orbit(sol, 0, 80).pitch).toBe(89.9);
	expect(orbit({ ...sol, pitch: -10 }, 0, 50).pitch).toBe(-5);
	expect(orbit(sol, 340, 0).yaw).toBe(15);
});

test("keys step the camera", () => {
	const home = homeCamera(parseManifest(manifestJson()), viewport);
	expect(keyStep(sol, viewport, "+", home)!.distance).toBeCloseTo(960);
	expect(keyStep(sol, viewport, "q", home)!.yaw).toBe(20);
	expect(keyStep(sol, viewport, "R", home)!.pitch).toBe(50);
	expect(keyStep(sol, viewport, "2", home)!.mode).toBe("2d");
	expect(keyStep(sol, viewport, "0", home)).toEqual({ ...home, mode: "3d" });
	expect(keyStep(sol, viewport, "x", home)).toBeUndefined();
});

test("the home view fits the root square", () => {
	const home = homeCamera(parseManifest(manifestJson()), viewport);
	const p = projection(home, viewport);
	expect(home.target).toEqual({ x: 0, y: 0, z: 32768 });
	close(p.scale * 131072, 600);
});

test("fly-to eases between cameras", () => {
	const to = cameraAt({ ...sol, yaw: 350 }, { x: -9530, y: -910, z: 19808 });
	expect(flyTo(sol, to, 0)).toMatchObject({ target: sol.target, distance: sol.distance, yaw: 35 });
	expect(flyTo(sol, to, 1)).toMatchObject({ target: to.target, distance: 60, yaw: 350 });
	const middle = flyTo(sol, to, 0.5);
	close(middle.distance, Math.sqrt(1200 * 60));
	close(middle.yaw, 12.5);
	close(middle.target.x, (25 - 9530) / 2);
});

test("switching projection eases through an overhead pose and keeps the saved orbit", () => {
	const flat = toggleMode(sol);
	const overhead = flyTo(flat, sol, 0);
	expect(overhead.mode).toBe("3d");
	expect(overhead.pitch).toBe(89.9);
	expect(overhead.yaw).toBe(0);
	for (const t of [0.1, 0.5, 0.9]) {
		const out = flyTo(flat, sol, t), back = flyTo(sol, flat, 1 - t);
		close(out.pitch, back.pitch);
		close(out.yaw, back.yaw);
		close(out.distance, sol.distance);
		expect(out.target).toEqual(sol.target);
	}
	expect(flyTo(sol, flat, 1)).toEqual(flat);
	expect(flyTo(flat, sol, 1)).toEqual(sol);
});

test("mouse orbit moves the near side right, left, up and down with the pointer on either side of the plane", () => {
	for (const pitch of [5.1, 30, 65, 88, 89.8, -5.1, -30, -65, -88, -89.8]) for (const yaw of [0, 53, 190, 359]) {
		const pose = { ...sol, yaw, pitch };
		const p = projection(pose, viewport);
		// Project a point toward the eye's ground position, halfway there
		// at most. Near overhead that footprint is very close to the pivot.
		const near = {
			x: pose.target.x + (p.eye.x - pose.target.x) * 0.25,
			y: pose.target.y,
			z: pose.target.z + (p.eye.z - pose.target.z) * 0.25,
		};
		const before = project(p, near)!;
		for (const sign of [-1, 1]) {
			const horizontal = orbitPixels(pose, 12 * sign, 0);
			const vertical = orbitPixels(pose, 0, 4 * sign);
			expect(horizontal.target).toEqual(pose.target);
			expect(vertical.distance).toBe(pose.distance);
			expect((project(projection(horizontal, viewport), near)!.x - before.x) * sign).toBeGreaterThan(0);
			expect((project(projection(vertical, viewport), near)!.y - before.y) * sign).toBeGreaterThan(0);
		}
	}
});

test("a mouse orbit dragged past the plane holds at the limit and reverses smoothly", () => {
	for (const sign of [-1, 1]) {
		const pose = { ...sol, pitch: 5.1 * sign };
		const stop = orbitPixels(pose, 0, -500 * sign);
		expect(stop.pitch).toBe(5 * sign);
		expect(orbitPixels(stop, 0, -4 * sign)).toEqual(stop);
		expect(orbitPixels(stop, 0, 1 * sign).pitch).toBe(5.25 * sign);
	}
});
