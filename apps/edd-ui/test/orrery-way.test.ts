import { expect, test } from "bun:test";
import { minDistance, project, projection, type Camera } from "../src/next/explorer/camera";
import { cameraOnWay, middleOnWay } from "../src/next/orrery/engine";
import { flight, lens, pointAt, projectTo, zoom, type OrreryCamera } from "../src/next/orrery/camera";
import {
	aimed, aimLy, aimMs, aimZoom, along, approach, atClosest, auPerLy, blendEnd, besideStar, closerTo, commitShare, destination, handoffBackMs, handoffIdleMs, handoffMs, handoffZoom, inGalaxy, inSystem,
	depthOf, distanceAt, mixAt, noAim, patience, settled, starOnScreen, starPlace, target, waitShare, zoomed, type Handoff,
} from "../src/next/orrery/handoff";
import { Scene } from "../src/next/orrery/scene";
import { readSystem } from "../src/next/orrery/system";
import { apart, binary, wide } from "./orrery-showcase";

const viewport = { width: 1_200, height: 800 };
const star = { x: 120, y: -14, z: 300 };
const camera: Camera = { mode: "3d", target: { x: 121, y: -14.5, z: 299 }, distance: minDistance, yaw: 25, pitch: 35 };
const steps = (count: number) => Array.from({ length: count + 1 }, (_, step) => step / count);

test("zooming goes along the whole way and back, and stops at its ends", () => {
	let at = inGalaxy;
	for (let step = 0; step < 4; step++) at = zoomed(at, handoffZoom / 4);
	expect(at).toEqual(inSystem);
	expect(zoomed(at, 1)).toEqual(inSystem);
	at = zoomed(at, -handoffZoom / 2);
	expect(at).toEqual({ share: 0.5, from: "system" });
	expect(zoomed(at, -handoffZoom)).toEqual(inGalaxy);
	expect(zoomed(inGalaxy, -1)).toEqual(inGalaxy);
});

test("a way that nobody pushes ends where it was going, so an end never flickers", () => {
	const there = (share: number, from: Handoff["from"]) => destination({ share, from });
	expect(there(commitShare / 2, "galaxy")).toBe(0);
	expect(there(commitShare, "galaxy")).toBe(1);
	expect(there(1 - commitShare / 2, "system")).toBe(1);
	expect(there(1 - commitShare, "system")).toBe(0);
	// The same place goes on in the direction that led there.
	expect([there(0.5, "galaxy"), there(0.5, "system")]).toEqual([1, 0]);
	// Slow turns of a wheel add up before it goes back.
	expect(patience({ share: commitShare / 2, from: "galaxy" })).toBe(handoffBackMs);
	expect(patience({ share: 0.5, from: "galaxy" })).toBe(handoffIdleMs);
	for (const from of ["galaxy", "system"] as const) for (const share of [0.05, 0.3, 0.7, 0.95]) {
		let at: Handoff = { share, from };
		const end = destination(at);
		const seen = [share];
		for (let spent = 0; spent < handoffMs && at.share !== end; spent += 16) seen.push((at = settled(at, 16)).share);
		expect(at).toEqual(end ? inSystem : inGalaxy);
		expect(seen).toEqual(seen.toSorted((a, b) => end ? a - b : b - a));
	}
});

test("after a wait the way goes on from the picture that was there, by one ordinary step", () => {
	const step = 1000 / 60;
	// How long the wait is, and how late the first picture after it.
	for (const wait of [1, 7, 40, 400]) for (const late of [step, 50]) {
		let at: Handoff = inGalaxy;
		const share = () => at.share;
		while (share() < waitShare) at = along(at, step, 1, false);
		const stood = at;
		for (let picture = 0; picture < wait; picture++) at = along(at, step, 1, false);
		expect(at).toEqual(stood);
		expect(share()).toBe(waitShare);
		at = along(at, late, 1, true);
		expect(share()).toBeCloseTo(waitShare + step / handoffMs, 12);
		const [before, after, usual] = [mixAt(waitShare), mixAt(share()), mixAt(waitShare + step / handoffMs)];
		expect(after).toEqual(usual);
		for (const key of Object.keys(before) as (keyof typeof before)[]) expect(Math.abs(after[key] - before[key])).toBeLessThan(0.03);
		// From then on it goes as if it had never waited.
		at = along(at, 30, 1, true);
		expect(share()).toBeCloseTo(waitShare + (step + 30) / handoffMs, 12);
	}
	// It also stops where somebody zoomed to in the middle of the blend, and never goes back.
	const middle: Handoff = { share: 0.5, from: "galaxy" };
	const held = along(along(middle, 50, 1, false), 50, 1, false);
	expect(held.share).toBe(0.5);
	expect(along(held, 50, 1, true).share).toBeCloseTo(0.5 + step / handoffMs, 12);
	// What is ready in time never waits, and neither does the way back.
	expect(along({ share: waitShare - 0.01, from: "galaxy" }, 30, 1, true)).toEqual({ share: waitShare - 0.01 + 30 / handoffMs, from: "galaxy" });
	expect(along({ share: 0.5, from: "system" }, 30, 0, false).share).toBeCloseTo(0.5 - 30 / handoffMs, 12);
});

test("nothing of the galaxy map's panels is left where the way can wait", () => {
	expect(mixAt(waitShare).away).toBe(1);
	expect(mixAt(waitShare).detail).toBe(0);
});

test("everything that mixes on the way changes in small steps", () => {
	const mixes = steps(200).map(share => mixAt(share));
	for (const key of ["backdrop", "star", "grown", "away", "detail", "turn", "aside"] as const) {
		const values = mixes.map(mix => mix[key]);
		expect(values.at(-1)).toBeCloseTo(1, 9);
		values.slice(1).forEach((value, index) => {
			expect(value).toBeGreaterThanOrEqual(values[index]! - 1e-12);
			expect(value - values[index]!).toBeLessThan(0.07);
		});
	}
	expect(mixes[0]!).toMatchObject({ backdrop: 0, away: 0, detail: 0, turn: 0, aside: 0 });
	// Orbits show before the galaxy is gone.
	expect(steps(100).some(share => mixAt(share).detail > 0.05 && mixAt(share).backdrop < 0.8)).toBe(true);
});

test("the distance falls from light-years to the orbits at an even pace, with one scale for both maps", () => {
	// 2 light-years and 14 astronomical units.
	const [start, end] = [126_482, 14];
	expect(distanceAt(0, start, end)).toBeCloseTo(start, 6);
	expect(distanceAt(1, start, end)).toBeCloseTo(end, 9);
	const distances = steps(200).map(share => distanceAt(share, start, end));
	const paces = distances.slice(1).map((distance, index) => Math.log(distances[index]! / distance));
	expect(Math.min(...paces)).toBeGreaterThan(0);
	// Three quarters of the speed is there for all of the way between its ends.
	const even = Math.log(start / end) / 200;
	for (const pace of paces.slice(30, 130)) expect(pace / even).toBeCloseTo(4 / 3, 6);
	expect(paces[0]! / even).toBeLessThan(0.05);
	expect(paces.at(-1)! / even).toBeLessThan(0.05);
	// The galaxy camera is just as far from the star.
	for (const share of [0.2, 0.4, 0.6]) {
		const away = distanceAt(share, depthOf(camera, star, viewport), 14 / 63_241.077);
		expect(depthOf(approach(camera, star, share, away, viewport), star, viewport)).toBeCloseTo(Math.max(0.012, away), 9);
	}
});

test("the galaxy camera flies to the star without a jump and leaves it where the system will be", () => {
	const rest = { x: 520, y: 430 };
	for (const from of [camera, { ...camera, mode: "2d" as const, distance: 12 }, { ...camera, pitch: -50, yaw: 200 }]) {
		const start = approach(from, star, 0, depthOf(from, star, viewport), viewport, rest);
		for (const key of ["x", "y", "z"] as const) expect(start.target[key]).toBeCloseTo(from.target[key], 6);
		const places = steps(200).map(share => project(projection(approach(from, star, share, distanceAt(share, depthOf(from, star, viewport), 0.0002), viewport, rest), viewport), star)!);
		places.slice(1).forEach((place, index) => expect(Math.hypot(place.x - places[index]!.x, place.y - places[index]!.y)).toBeLessThan(18));
		expect(places.at(-1)!.x).toBeCloseTo(rest.x, 3);
		expect(places.at(-1)!.y).toBeCloseTo(rest.y, 3);
	}
});

test("coming closer to a star keeps it in its place", () => {
	const far = { ...camera, distance: 40 };
	const before = starOnScreen(far, viewport, star)!;
	const next = closerTo(far, star, 3);
	const after = starOnScreen(next, viewport, star)!;
	expect(next.distance).toBeCloseTo(40 / 3, 9);
	expect(after.x).toBeCloseTo(before.x, 3);
	expect(after.y).toBeCloseTo(before.y, 3);
	expect(atClosest(far)).toBe(false);
	expect(atClosest(closerTo(far, star, 1_000))).toBe(true);
	expect(besideStar(far, star)).toEqual({ ...far, target: star, distance: minDistance });
});

test("a star out of view or behind the eye is not what somebody zooms into", () => {
	const middle = starOnScreen(besideStar(camera, star), viewport, star)!;
	expect(middle.x).toBeCloseTo(600, 6);
	expect(middle.y).toBeCloseTo(400, 6);
	const { eye, forward } = projection(camera, viewport);
	expect(starOnScreen(camera, viewport, { x: eye.x - forward.x, y: eye.y - forward.y, z: eye.z - forward.z })).toBeUndefined();
	expect(starOnScreen(camera, viewport, { x: eye.x + forward.x * 500, y: eye.y + forward.y * 500, z: eye.z + forward.z * 500 })).toBeUndefined();
});

test("both cameras see a direction alike, so the picture goes on where the other one ends", () => {
	const galaxy = projection({ ...camera, target: { x: 0, y: 0, z: 0 }, distance: 10 }, viewport);
	const orrery = lens({ distance: 10, yaw: camera.yaw, pitch: camera.pitch }, viewport);
	for (const [x, y, z] of [[1, 0, 0], [0, 1, 0], [0, 0, 1], [-2, 1.5, 0.7]] as const) {
		const one = project(galaxy, { x, y: z, z: y })!;
		const other = [0, 0, 0];
		expect(projectTo(orrery, x, y, z, other)).toBe(true);
		expect(other[0]).toBeCloseTo(one.x, 6);
		expect(other[1]).toBeCloseTo(one.y, 6);
	}
});

test("zooming in keeps what is under the pointer, and zooming out returns to the middle", () => {
	const limits = { nearest: 0.01, farthest: 50 };
	const from: OrreryCamera = { focus: 0, offset: [0, 0, 0], distance: 20, yaw: 10, pitch: 40 };
	const pixel = { x: 900, y: 250 };
	const under = pointAt(lens(from, viewport), pixel);
	const near = zoom(from, 4, limits, under);
	const out = [0, 0, 0];
	projectTo(lens(near, viewport), under[0] - near.offset[0], under[1] - near.offset[1], under[2] - near.offset[2], out);
	expect(out[0]).toBeCloseTo(pixel.x, 6);
	expect(out[1]).toBeCloseTo(pixel.y, 6);
	expect(zoom(near, 1e-9, limits)).toEqual({ ...from, distance: 50 });
	expect(zoom(from, 1e9, limits).distance).toBe(0.01);
});

test("a flight starts and ends at its views, and goes out for a far one", () => {
	const from: OrreryCamera = { focus: 1, offset: [0, 0, 0], distance: 0.01, yaw: 350, pitch: 20 };
	const to: OrreryCamera = { focus: 1, offset: [5, 2, 0], distance: 0.02, yaw: 20, pitch: 40 };
	const { duration, at } = flight(from, to);
	expect(at(0).distance).toBeCloseTo(from.distance, 9);
	expect(at(0).offset).toEqual(from.offset);
	expect(at(duration)).toBe(to);
	expect(Math.max(...steps(40).map(share => at(duration * share).distance))).toBeGreaterThan(1);
	// The short way around.
	expect(at(duration / 2).yaw < 21 || at(duration / 2).yaw > 349).toBe(true);
	expect(flight(from, { ...from, distance: 0.03 }).at(1).distance).toBeGreaterThan(0.01);
});

/** Where the map draws the star and where the orrery does, at a part of the way. */
function starOnBoth(scene: Scene, base: Camera, view: { width: number; height: number }, rest: { x: number; y: number }, share: number) {
	const { focus } = scene.frame(Math.max(0, scene.model.orrery.root), view);
	const away = distanceAt(share, depthOf(base, star, view), 14 / auPerLy);
	const map = approach(base, star, share, away, view, rest);
	const onMap = starPlace(map, view, star)!;
	const camera = cameraOnWay(scene, { focus, offset: [0, 0, 0], distance: 14, yaw: base.yaw, pitch: base.pitch }, share, away * auPerLy);
	scene.view(camera, view, middleOnWay(share, onMap, rest), mixAt(share).grown);
	const at = scene.model.order[0]! * 3;
	return { onMap, inOrrery: { x: scene.shown.screen[at]!, y: scene.shown.screen[at + 1]! } };
}
const apartBy = (one: { x: number; y: number }, other: { x: number; y: number }) => Math.hypot(one.x - other.x, one.y - other.y);

test("the star is in one place on the map and in the orrery in every picture of the blend, with and without a wait", () => {
	const screens = [
		// The middle that is left beside a panel or below one, and that of the whole screen.
		{ view: { width: 1_440, height: 780 }, rests: [{ x: 720, y: 390 }, { x: 720, y: 345 }, { x: 545, y: 345 }] },
		{ view: { width: 390, height: 640 }, rests: [{ x: 195, y: 320 }, { x: 195, y: 290 }, { x: 195, y: 180 }] },
	];
	for (const record of [wide, binary, apart]) {
		const scene = new Scene(readSystem(record));
		scene.move(Date.parse("2026-12-26T00:00:00Z"));
		// Two or three stars around an empty middle, which is not where the map has its star.
		for (const { view, rests } of screens) for (const rest of rests) for (const base of [camera, { ...camera, target: star }, { ...camera, pitch: 80 }]) for (const wait of [0, 40]) {
			let at: Handoff = inGalaxy, pictures = 0, before: { x: number; y: number } | undefined;
			while (at.share < blendEnd) {
				at = along(at, 1000 / 60, 1, at.share < waitShare || pictures >= wait);
				if (at.waits) pictures++;
				const { onMap, inOrrery } = starOnBoth(scene, base, view, rest, at.share);
				// The last picture can be past the blend, where the middle moves on to that of the system.
				if (at.share < blendEnd) expect(apartBy(onMap, inOrrery)).toBeLessThan(0.01);
				if (at.waits && before && pictures > 1) expect(apartBy(onMap, before)).toBe(0);
				if (before) expect(apartBy(onMap, before)).toBeLessThan(25);
				before = onMap;
			}
			expect(pictures).toBe(wait);
		}
	}
});

test("zooming in on a star is meant for it only when it is near, and goes on toward the same one", () => {
	const near = aimLy - 1;
	const turns = (addresses: (string | undefined)[], distance = near, amount = aimZoom / 2, every = 100) =>
		target(addresses.reduce((aim, address, index) => aimed(aim, distance, address, amount, index * every), noAim));
	// The first turn only says which star, so that a single one never asks for anything.
	expect(turns(["1"])).toBeUndefined();
	expect(turns(["1", "1"])).toBeUndefined();
	expect(turns(["1", "1", "1"])).toBe("1");
	expect(turns(["1", "1", "2"])).toBeUndefined();
	expect(turns(["1", "1", "2", "2", "2"])).toBe("2");
	expect(turns(["1", "1", undefined, "1"])).toBeUndefined();
	// Zooming past from afar, back out, or now and then.
	expect(turns(["1", "1", "1"], aimLy + 1)).toBeUndefined();
	expect(turns(["1", "1", "1"], near, -aimZoom)).toBeUndefined();
	expect(turns(["1", "1", "1"], near, aimZoom / 2, aimMs + 1)).toBeUndefined();
});
