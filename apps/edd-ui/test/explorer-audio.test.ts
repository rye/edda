import { expect, test } from "bun:test";
import { cameraAt, flyTo, orbit, panBy, systemDistance, type Camera } from "../src/next/explorer/camera";
import { navigation } from "../src/next/explorer/audio/controls";
import { cameraMotion, soundPosition, systemFocus } from "../src/next/explorer/audio/motion";
import { mixAt, respond, parameters } from "../src/next/explorer/audio/mix";

const center = { x: 30, y: -10, z: 100 };
const local: Camera = { mode: "3d", target: center, distance: 250, pitch: 45, yaw: 359 };

test("mixes follow eye distance, including the default system approach and the far disc", () => {
	const system = cameraAt(local, center);
	expect(system.distance).toBe(systemDistance);
	expect([400_000, 10_000, 1600, 250, system.distance, 2].map(d => soundPosition(d))).toEqual([0, 0, 1, 2, 3, 3]);
	expect(soundPosition(flyTo(local, system, .5).distance)).toBeCloseTo(2.5);
	const samples = [0, 1, 2, 3].map(i => mixAt(i));
	expect(samples.map(p => p.cloud)).toEqual([.94, .71, .52, .16]);
	expect(samples[1].haze).toBeGreaterThan(samples[2].haze);
	expect(samples[2].glass).toBeGreaterThan(samples[3].glass);
	expect(samples[3].focus).toBeGreaterThan(samples[2].focus);
	expect(systemFocus(system, center)).toBe(1);
	expect(systemFocus(system, { ...center, x: 100 })).toBe(.4);
	expect(systemFocus(system)).toBe(.4);
	for (const boundary of [1, 2]) {
		const left = mixAt(boundary - .0001), right = mixAt(boundary + .0001);
		for (const key of parameters) expect(left[key]).toBeCloseTo(right[key], 6);
	}
});

test("turns take the short way across north and stay separate from pan and zoom", () => {
	const turn = cameraMotion(local, orbit(local, 2, 0), .1);
	expect(turn.spin).toBeCloseTo(2 / 15.5);
	expect(turn.yaw).toBeGreaterThan(0);
	expect(turn.pan + turn.zoom).toBe(0);
	const tilt = cameraMotion(local, orbit(local, 0, 3), .1);
	expect(tilt.spin).toBeGreaterThan(0);
	expect(tilt.yaw).toBe(0);
	const zoom = cameraMotion(local, cameraAt(local, center), .1);
	expect(zoom.depth).toBeGreaterThan(0);
	expect(zoom.spin + zoom.pan).toBe(0);
	const jump = cameraMotion(local, { ...local, mode: "2d", distance: 1500 }, .1);
	expect(jump.zoom + jump.spin + jump.pan).toBe(0);
	expect(cameraMotion(local, cameraAt(local, center), 1).zoom).toBe(0);
});

test("equal drags at different scales drive equal wind and different layers from rotation", () => {
	const pan = (distance: number) => {
		const camera = { ...local, distance };
		return cameraMotion(camera, panBy(camera, { width: 1200, height: 800 }, 60, 0), .1);
	};
	expect(pan(60).pan).toBeGreaterThan(0);
	expect(pan(60).pan).toBeCloseTo(pan(50_000).pan);
	expect(pan(60).spin + pan(60).zoom).toBe(0);
	const translated = mixAt(2), turned = mixAt(2);
	respond(translated, .7, 0, 0);
	respond(turned, 0, .7, 0);
	expect(translated.haze).toBeGreaterThan(turned.haze);
	expect(turned.bow).toBeGreaterThan(translated.bow);
});

test("only a completed approach chimes once, including an orbit with many frames", () => {
	const events: string[] = [];
	const chimed: (string | undefined)[] = [];
	const cues = navigation({
		depart: () => events.push("departure"), silence: () => events.push("fade"), chime: chosen => { events.push("arrival"); chimed.push(chosen?.address); },
	});
	cues.cancel();
	cues.arrive();
	expect(events).toEqual([]);
	cues.depart();
	expect(cues.flying).toBe(true);
	cues.cancel();
	cues.arrive();
	expect(events.at(-1)).toBe("fade");
	expect(events).not.toContain("arrival");
	cues.depart();
	cues.arrive({ address: "1001" });
	cues.arrive({ address: "1001" });
	expect(cues.flying).toBe(false);
	cues.select({ address: "1002" });
	expect(chimed).toEqual(["1001", "1002"]);
	expect(events.filter(e => e !== "fade")).toEqual(["departure", "departure", "arrival", "arrival"]);
});

test("mix import keeps ordered anchors and valid parameters, independent of the defaults", async () => {
	const { readTuning } = await import("../src/next/explorer/audio/tuning");
	const { parallax } = await import("../src/next/explorer/audio/mix");
	const next = readTuning(JSON.stringify(parallax));
	next.distances[2] = 500;
	next.chords[2] = 0;
	next.curves.cloud[2] = 84;
	expect(soundPosition(500, next.distances)).toBe(2);
	expect(mixAt(2, next).cloud).toBe(.84);
	expect(mixAt(2, next).shape).toEqual([1, 0, 0]);
	expect(mixAt(2).shape).toEqual([0, 0, 1]);
	next.distances[2] = 60;
	expect(() => readTuning(JSON.stringify(next))).toThrow();
	next.distances[2] = 500;
	next.curves.cloud[0] = 101;
	expect(() => readTuning(JSON.stringify(next))).toThrow();
});

test("the system transition drives zoom through a pause and reversal without pan wind", () => {
	const near = cameraAt(local, center, 2);
	// The galaxy pivot moves to keep the star aligned, even while waiting for its record.
	const aligned = cameraAt(near, { ...center, z: center.z + 2 }, 2);
	const inward = cameraMotion(near, aligned, .05, .24, .28);
	const held = cameraMotion(aligned, near, .05, .28, .28);
	const outward = cameraMotion(aligned, near, .05, .28, .24);
	expect(inward.depth).toBeGreaterThan(0);
	expect(inward.depth).toBeCloseTo(-outward.depth);
	expect(held.zoom + inward.pan + held.pan + outward.pan).toBe(0);
	expect(cameraMotion(local, aligned, .03, 0, 1).zoom).toBe(0);
	expect(cameraMotion(aligned, local, .03, 1, 0).zoom).toBe(0);
});

test("the visible system clears the tuned drone even on a link with a distant galaxy camera", () => {
	const outside = mixAt(3);
	const waiting = mixAt(3, undefined, .28);
	const inside = mixAt(3, undefined, 1);
	expect(waiting.haze).toBe(outside.haze);
	expect(inside.haze).toBeLessThan(outside.haze);
	expect(inside.glass).toBeLessThan(outside.glass);
	expect(inside.focus).toBeGreaterThan(outside.focus);
	expect(mixAt(0, undefined, 1)).toEqual(inside);
	expect(mixAt(3, undefined, 0)).toEqual(outside);
});

test("Tidal defaults survive legacy imports and the pulse and fade times are bounded", async () => {
	const { readTuning } = await import("../src/next/explorer/audio/tuning");
	const { parallax } = await import("../src/next/explorer/audio/mix");
	const { tidal, ...legacy } = parallax;
	const next = readTuning(JSON.stringify(legacy));
	expect(next.tidal).toEqual(tidal);
	next.tidal.period = 8;
	expect(readTuning(JSON.stringify(next)).tidal.period).toBe(8);
	expect(tidal.period).toBe(4);
	const partial = { ...legacy, tidal: { period: 8, pulse: 0 } };
	expect(readTuning(JSON.stringify(partial)).tidal).toEqual({ ...tidal, period: 8, pulse: 0 });
	for (const invalid of [null, [], 3, { period: null }]) {
		expect(() => readTuning(JSON.stringify({ ...legacy, tidal: invalid }))).toThrow("Invalid Tidal mix");
	}
	next.tidal.fade = 0;
	expect(() => readTuning(JSON.stringify(next))).toThrow();
	next.tidal.fade = 7;
	next.tidal.period = 0;
	expect(() => readTuning(JSON.stringify(next))).toThrow();
});

test("warm stars have different voices, with glass only for compact jet classes", async () => {
	const { voice } = await import("../src/next/explorer/audio/voices");
	const { readSystem } = await import("../src/next/orrery/system");
	const star = (type: string) => voice(readSystem({ address: "1", name: "Test", bodies: [
		{ body_id: 0, kind: "star", class: type },
	] }).entries[0]);
	expect(new Set([..."KGBFOAM"].map(key => JSON.stringify(star(key).levels))).size).toBe(7);
	for (const key of ["D", "DBZ", "DA", "neutron_star"]) expect(star(key).compact).toBe(true);
	for (const key of [..."KGBFOAM", "M_giant", "black_hole"]) expect(star(key).compact).toBe(false);
	expect(star("neutron_star").levels.rimN).toBe(1);
	expect(star("DBZ").levels.rimDA).toBe(1);
});

test("body chords reflect rings, composition and reported biology", async () => {
	const { voice } = await import("../src/next/explorer/audio/voices");
	const { readSystem } = await import("../src/next/orrery/system");
	const { showcase } = await import("./orrery-showcase");
	const model = readSystem(showcase);
	const levels = (id: number) => voice(model.entries[model.orrery.indexOf.get(id)!]).levels;
	expect(levels(4).root).toBeGreaterThan(0);
	expect(levels(5).frost).toBeGreaterThan(0);
	expect(levels(5).root).toBeUndefined();
	expect(levels(7).green).toBeGreaterThan(0);
	expect(levels(7).root).toBeUndefined();
	expect(levels(8).frost).toBe(1);
});
