import { expect, test } from "bun:test";
import { lens, projectTo, type OrreryCamera } from "../src/next/orrery/camera";
import { barOf } from "../src/next/orrery/engine";
import { lookOf, speckOf } from "../src/next/orrery/looks";
import { markerRadius, Scene } from "../src/next/orrery/scene";
import { drawnPart, grownAt, wishedPixels } from "../src/next/orrery/sizes";
import { sharesOf, type Scale } from "../src/next/orrery/settings";
import { hasStar, readSystem, type OrreryRecord } from "../src/next/orrery/system";
import { largeSystem } from "./orrery-fixtures";
import { apart, binary, compact, scanned, showcase, wide } from "./orrery-showcase";

const viewport = { width: 1_440, height: 520 };
const phone = { width: 390, height: 440 };
const made = (record: OrreryRecord, scale: Scale = "larger") => {
	const scene = new Scene(readSystem(record));
	scene.rescale(sharesOf(scale));
	scene.move(Date.parse(scanned));
	const at = (id: number) => scene.model.orrery.indexOf.get(id)!;
	return { scene, at };
};
const camera = (focus: number, distance: number, rest: Partial<OrreryCamera> = {}): OrreryCamera => ({ focus, offset: [0, 0, 0], distance, yaw: 20, pitch: 27, ...rest });
/** The camera of the first view. */
const first = (scene: Scene, port = viewport) => {
	const frame = scene.frame(Math.max(0, scene.model.orrery.root), port);
	return camera(frame.focus, scene.tight({ yaw: 20, pitch: 27 }, port, frame));
};

test("bodies are as far apart on the screen as in the data, at every zoom", () => {
	const { scene, at } = made(wide);
	// How far each is from its star on the day of its scan, by Kepler's equation, in astronomical units.
	const far = new Map([[1, 0.472_738_9], [3, 1.042_224_5], [5, 1.438_920_2], [6, 5.183_556_0], [11, 10.090_576_7], [13, 30.250_297_1]]);
	for (const distance of [200, 14, 3, 0.4]) {
		// The camera looks down on the star, so depth hardly matters. What is left of it is in the comparison.
		scene.view(camera(at(0), distance, { pitch: 89.9 }), viewport);
		const { place } = scene.shown;
		for (const [id, expected] of far) {
			const index = at(id) * 3;
			expect(Math.hypot(place[index]!, place[index + 1]!, place[index + 2]!)).toBeCloseTo(expected, 5);
		}
	}
	// The screen has the same ratios: straight down, with everything in one plane.
	const flat = made({ ...wide, bodies: wide.bodies!.map(body => ({ ...body, inclination_deg: body.parent_id === undefined ? undefined : 0 })) });
	for (const distance of [400, 60, 12]) {
		flat.scene.view(camera(flat.at(0), distance, { pitch: 90 }), viewport);
		const { screen } = flat.scene.shown;
		const out = (id: number) => Math.hypot(screen[flat.at(id) * 3]! - 720, screen[flat.at(id) * 3 + 1]! - 260);
		expect(out(13) / out(3)).toBeCloseTo(30.250_297_1 / 1.042_224_5, 4);
		expect(out(6) / out(1)).toBeCloseTo(5.183_556_0 / 0.472_738_9, 4);
	}
});

test("drawing a body larger never moves its center", () => {
	for (const record of [wide, binary, compact, apart, showcase]) {
		const { scene } = made(record);
		for (const distance of [500, 20, 1, 0.01]) for (const focus of [0, 3, 6]) {
			const from = camera(focus, distance);
			scene.view(from, viewport);
			const view = lens(from, viewport), middle = scene.middle(from);
			for (const index of scene.model.order) {
				const real = scene.placeOf(index), out = [0, 0, 0];
				if (!real || !projectTo(view, real[0] - middle[0], real[1] - middle[1], real[2] - middle[2], out)) continue;
				expect(scene.shown.screen[index * 3]!).toBeCloseTo(out[0]!, 6);
				expect(scene.shown.screen[index * 3 + 1]!).toBeCloseTo(out[1]!, 6);
				expect(scene.shown.size[index]!).toBeGreaterThanOrEqual(scene.real.radius[index]! * (1 - 1e-9));
			}
		}
	}
});

test("the first view shows most planets of a wide system, as globes in the order of their sizes", () => {
	const { scene, at } = made(wide);
	const { distance, focus } = first(scene);
	expect(focus).toBe(at(0));
	scene.view(first(scene), viewport);
	const { pixels, visible } = scene.shown;
	for (const id of [0, 1, 2, 3, 5, 6, 11]) expect([id, visible[at(id)]!]).toEqual([id, 1]);
	// Moons are inside of what is drawn of their planets.
	for (const id of [4, 7, 8, 9, 10]) expect([id, visible[at(id)]!]).toEqual([id, 0]);
	expect(pixels[at(6)]!).toBeGreaterThan(8);
	expect(pixels[at(5)]!).toBeGreaterThan(3);
	expect(pixels[at(5)]!).toBeLessThan(pixels[at(6)]! / 2);
	expect(scene.outside({ left: 0, top: 0, right: 1_440, bottom: 520 })).toBe(2);
	// From where one sees all of it, the far ones are there too.
	const whole = scene.tight({ yaw: 20, pitch: 27 }, viewport, { focus: at(0), limit: Infinity });
	expect(whole / distance).toBeGreaterThan(4);
	scene.view(camera(at(0), whole), viewport);
	expect(scene.outside({ left: 0, top: 0, right: 1_440, bottom: 520 })).toBe(0);
	expect(wishedPixels("star", 700_000)).toBeGreaterThan(wishedPixels("planet", 70_000));
	expect(wishedPixels("planet", 70_000)).toBeGreaterThan(2 * wishedPixels("planet", 6_400));
	expect(wishedPixels("planet", 2_500)).toBeGreaterThan(wishedPixels("moon", 2_500));
});

test("bodies grow with the zoom until the whole system is in view, and never faster than the orbits open", () => {
	const step = 1.03;
	for (const [record, port] of [[wide, viewport], [wide, phone], [showcase, viewport], [compact, viewport], [binary, viewport], [largeSystem, viewport]] as const) {
		const { scene } = made(record);
		const end = first(scene, port);
		const { pixels, visible } = scene.shown, entry = (index: number) => scene.model.entries[index]!;
		scene.view(end, port, undefined, 1, Infinity, end.distance);
		const largest = pixels.slice(), shown = visible.slice();
		let before = largest;
		for (let distance = end.distance * step; distance < end.distance * 500; distance *= step) {
			scene.view({ ...end, distance }, port, undefined, 1, Infinity, end.distance);
			pixels.forEach((now, index) => {
				// Other stars and what is around them can be beside the camera, which passes them.
				if (!shown[index] || !before[index] || scene.shown.screen[index * 3 + 2]! < distance / 2) return;
				// Farther away, everything is seen more from the front, which moves the near ones back a little.
				// A star that gives way to another one gets a little smaller on the way in.
				expect(before[index]! / now).toBeGreaterThan(entry(index).kind === "star" ? 0.97 : 0.98);
				expect(before[index]! / now).toBeLessThan(step * 1.02);
			});
			before = pixels.slice();
		}
		// They start as points.
		scene.model.entries.forEach(({ kind }, index) => {
			if (kind === "planet" && shown[index]) expect(before[index]!).toBeLessThan(2.7);
			// Two stars give way to each other close up.
			if (kind === "star" && shown[index] && largest[index]) expect(before[index]!).toBeLessThan(largest[index]! + (scene.model.orrery.nodes[index]!.partner < 0 ? 0.01 : 1));
		});
	}
	expect(grownAt("planet", 10, 10)).toBe(1);
	expect(grownAt("planet", 3, 10)).toBe(1);
	expect(grownAt("planet", 100, 10)).toBeLessThan(0.3);
	expect(grownAt("star", 100, 10)).toBeGreaterThan(grownAt("planet", 100, 10));
});

test("bodies are drawn with less of their size on a large window than on a phone", () => {
	const parts = (width: number) => [drawnPart("star", { width, height: 900 }), drawnPart("planet", { width, height: 900 })];
	for (const [width, star, planet] of [[390, 0.8, 0.78], [700, 0.8, 0.78], [950, 0.76, 0.69], [1_000, 0.752, 0.672], [1_200, 0.72, 0.6], [2_400, 0.72, 0.6]] as const) {
		expect(parts(width)[0]).toBeCloseTo(star, 9);
		expect(parts(width)[1]).toBeCloseTo(planet, 9);
	}
	// A star without close planets has all the room that it wants.
	const { scene, at } = made(compact);
	const port = { width: 1_440, height: 900 };
	scene.view(first(scene, port), port);
	expect(scene.shown.pixels[at(0)]!).toBeCloseTo(Math.max(5, 0.72 * 1.15 * wishedPixels("star", scene.model.entries[at(0)]!.body.radius_km!)), 0);
});

test("the star on the way in has the size that it ends up with", () => {
	for (const port of [{ width: 1_440, height: 900 }, { width: 900, height: 700 }, phone]) {
		const { scene, at } = made(compact);
		const from = first(scene, port), { focal } = scene.view(from, port);
		const ends = scene.starPixels(focal / from.distance, port);
		expect(scene.shown.pixels[at(0)]!).toBeCloseTo((ends ** 4 + 5 ** 4) ** 0.25, 1);
	}
});

test("to scale, a planet shows once its orbit is a few pixels away from the star", () => {
	const { scene, at } = made(wide, "true"), larger = made(wide);
	for (const [across, shows] of [[7, false], [10, true], [14, true]] as const) {
		// The third planet is one astronomical unit away.
		const from = camera(at(0), 260 / Math.tan(Math.PI / 8) * 1.04 / across, { pitch: 90 });
		scene.view(from, viewport);
		expect([across, scene.shown.visible[at(3)]! === 1]).toEqual([across, shows]);
		larger.scene.view(from, viewport);
		expect([across, larger.scene.shown.visible[at(3)]! === 1]).toEqual([across, false]);
	}
});

test("a dark world is still bright enough to be found when it is only a speck", () => {
	const classes = ["earth_like", "rocky", "water_world", "metal_rich", "gas_giant_class_5", "icy", "something new"];
	for (const name of classes) for (let id = 0; id < 20; id++) {
		const { base, second } = lookOf({ body_id: id, kind: "planet", class: name });
		const speck = speckOf({ base, second });
		expect(Math.max(...speck)).toBeGreaterThan(0.749);
		// It keeps its hue.
		const mixed = base.map((part, index) => part * 0.45 + second[index]! * 0.55);
		speck.forEach((part, index) => expect(part / speck[1]).toBeCloseTo(mixed[index]! / mixed[1]!, 6));
	}
});

test("a belt with a name of its own is no ring of the star, and hides none of its planets", () => {
	const belt = { name: "Marlow's Belt", class: "rocky", inner_radius_km: 3e8, outer_radius_km: 5e8 };
	const shown = (ordinal: number) => {
		const { scene, at } = made({ ...wide, bodies: wide.bodies!.map(body => body.body_id ? body : { ...body, rings: [{ ...belt, ordinal }] }) });
		const star = scene.model.entries[at(0)]!;
		expect([star.rings.length, star.belts.length]).toEqual([0, 1]);
		scene.view(first(scene), viewport);
		return [...scene.shown.visible];
	};
	// Only the letter in a name such as `A Belt` gives it an ordinal from 101.
	expect(shown(1)).toEqual(shown(101));
	expect(shown(1).filter(share => share === 1).length).toBeGreaterThan(6);
});

test("the first view fits its kind of system", () => {
	const seen = (record: OrreryRecord, port = viewport) => {
		const { scene, at } = made(record);
		const from = first(scene, port);
		scene.view(from, port);
		return { scene, at, from, visible: (id: number) => scene.shown.visible[at(id)]! };
	};
	// All of seven close planets.
	const close = seen(compact);
	expect([1, 2, 3, 4, 5, 6, 7].map(close.visible)).toEqual([1, 1, 1, 1, 1, 1, 1]);
	// Both of two stars that are 1,050 astronomical units apart. Their planets are too close to them to show.
	const far = seen(apart);
	expect(far.from.focus).toBe(far.at(0));
	expect([1, 2, 3, 4, 5, 6].map(far.visible)).toEqual([1, 1, 0, 0, 0, 0]);
	// Two close stars with what orbits both, and not the third one far away.
	const pair = seen(binary);
	expect(pair.from.focus).toBe(pair.at(1));
	expect([2, 3, 6, 8, 10].map(pair.visible)).toEqual([1, 1, 1, 1, 1]);
	// A phone shows the inner planets rather than nothing but giants.
	const small = seen(wide, phone);
	expect([2, 3, 5, 6].map(small.visible)).toEqual([1, 1, 1, 1]);
});

/** Views from outside a system to beside one of its planets, 3 % closer each time. */
const approach = (scene: Scene, focus: number) => {
	const views: OrreryCamera[] = [];
	for (let distance = scene.extent * 8; distance > scene.nearest(focus); distance *= 0.97) views.push(camera(focus, distance));
	return views;
};

test("enlarged bodies stay off the orbits next to them and off each other", () => {
	const { scene, at } = made(wide);
	const { size, visible } = scene.shown;
	// The gaps between neighbors, from the ellipses: the least distance of the outer one less the largest of the inner one.
	const gaps = [[1, 2, 0.2566], [2, 3, 0.2718], [3, 5, 0.3679], [5, 6, 3.4187], [6, 11, 3.735], [11, 12, 8.613], [12, 13, 9.504]] as const;
	for (const from of approach(scene, at(0))) {
		scene.view(from, viewport);
		for (const [inner, outer, gap] of gaps) {
			// A few pixels are always left, to see that there is something.
			const pixel = from.distance / (260 / Math.tan(Math.PI / 8)) * 3.6;
			for (const id of [inner, outer]) if (visible[at(id)]!) expect(size[at(id)]!).toBeLessThan(Math.max(gap * 0.5, pixel * 2.2));
		}
		if (visible[at(1)]!) expect(size[at(0)]! + size[at(1)]!).toBeLessThan(0.324 * 1.15);
	}
});

test("sizes and what shows change without jumps on the whole way to a planet", () => {
	for (const [record, id] of [[wide, 6], [wide, 1], [showcase, 5], [binary, 8], [apart, 5]] as const) {
		const { scene, at } = made(record);
		let before: Float64Array | undefined;
		for (const from of approach(scene, at(id))) {
			scene.view(from, viewport);
			const now = scene.shown.size.slice();
			// What the camera passes by has no size behind it.
			before?.forEach((size, index) => {
				if (!scene.shown.visible[index]! || !(size > 0) || !(now[index]! > 0)) return;
				expect(Math.abs(Math.log(now[index]! / size))).toBeLessThan(0.12);
			});
			before = now;
		}
		// At the end it has its real size.
		expect(scene.enlargement(at(id))).toBeLessThan(1.001);
	}
});

test("to scale, a body has its real radius wherever that is larger than its point", () => {
	const kmPerAu = 149_597_870.7;
	for (const [record, ids] of [[wide, [0, 6, 7, 11]], [showcase, [0, 5]], [binary, [2, 8]], [compact, [0, 3]]] as const) {
		const { scene, at } = made(record, "true");
		const { pixels, screen, size, disc } = scene.shown, seen = { star: 0, planet: 0, moon: 0 };
		for (const id of ids) for (const from of approach(scene, at(id))) for (const port of [viewport, phone]) {
			const { focal } = scene.view(from, port);
			for (const { index, kind, moon, body } of scene.model.entries) {
				if (kind === "barycenter" || !(pixels[index]! > 0)) continue;
				const sort = kind === "star" ? "star" : moon ? "moon" : "planet";
				const pixelsPerAu = focal / screen[index * 3 + 2]!;
				const real = (body.radius_km ?? scene.real.radius[index]! * kmPerAu) / kmPerAu * pixelsPerAu;
				if (real > markerRadius[sort]) {
					seen[sort]++;
					expect(Math.abs(pixels[index]! / real - 1)).toBeLessThan(1e-9);
				} else expect(pixels[index]!).toBe(markerRadius[sort]);
				expect(Math.abs(size[index]! * pixelsPerAu / pixels[index]! - 1)).toBeLessThan(1e-9);
				// Rings go with the real radius, beside a point too.
				expect(Math.abs(disc[index]! / scene.real.radius[index]! - 1)).toBeLessThan(1e-9);
			}
		}
		expect(seen.star + seen.planet).toBeGreaterThan(20);
	}
	expect(Object.values(markerRadius).every(radius => radius > 1.5 && radius <= 3)).toBe(true);
	expect(markerRadius.moon).toBeLessThan(markerRadius.planet);
});

test("to scale, rings reach as far as in the data and show once they are larger than the point", () => {
	const { scene, at } = made(wide, "true");
	const planet = at(11), { size, pixels } = scene.shown;
	for (const from of approach(scene, planet)) {
		const { focal } = scene.view(from, viewport);
		const pixelsPerKm = focal / from.distance / 149_597_870.7;
		// The outer ring ends at 138,000 km.
		const reach = scene.drawnReach(planet) / size[planet]! * pixels[planet]!;
		expect(reach).toBeCloseTo(Math.max(markerRadius.planet, 138_000 * pixelsPerKm), 6);
	}
});

test("the rings of a star change without a jump on the way to it", () => {
	const { scene, at } = made({ ...wide, bodies: wide.bodies!.map(body => body.body_id ? body
		: { ...body, radius_km: 7_000, rings: [{ ordinal: 1, name: "Larkspur Reach A Ring", class: "rocky", inner_radius_km: 6e5, outer_radius_km: 1e6 }] }) });
	let before = 0;
	for (const from of approach(scene, at(0))) {
		scene.view(from, viewport);
		const now = scene.drawnReach(at(0));
		if (before) expect(Math.abs(Math.log(now / before))).toBeLessThan(0.12);
		before = now;
	}
	expect(before * 149_597_870.7).toBeCloseTo(1e6, -3);
});

test("to scale, the real disc takes over from the point without a jump", () => {
	for (const [record, id] of [[wide, 6], [wide, 0], [wide, 7], [binary, 2]] as const) {
		const { scene, at } = made(record, "true");
		const index = at(id), { pixels } = scene.shown;
		let before = 0, points = 0, discs = 0;
		for (let distance = 100; distance > scene.nearest(index); distance *= 0.99) {
			scene.view(camera(index, distance), viewport);
			const now = pixels[index]!;
			if (before) {
				expect(now).toBeGreaterThanOrEqual(before);
				// Never faster than the zoom.
				expect(now / before).toBeLessThan(1 / 0.99 + 1e-9);
				now === before ? points++ : discs++;
			}
			before = now;
		}
		expect([points > 20, discs > 20]).toEqual([true, true]);
	}
});

test("to scale, a moon inside the point of its planet waits until it is clear of it", () => {
	const { scene, at } = made(wide, "true");
	const { screen, pixels, visible } = scene.shown;
	const seen = new Set<number>();
	for (const from of approach(scene, at(6))) {
		scene.view({ ...from, pitch: 90 }, viewport);
		for (const id of [7, 8, 9, 10]) {
			seen.add(visible[at(id)]!);
			if (visible[at(id)]! < 1) continue;
			const away = Math.hypot(screen[at(id) * 3]! - screen[at(6) * 3]!, screen[at(id) * 3 + 1]! - screen[at(6) * 3 + 1]!);
			expect(away).toBeGreaterThan(pixels[at(6)]!);
		}
	}
	expect([seen.has(0), seen.has(1)]).toEqual([true, true]);
});

test("a star with wide rings leaves room for the planets outside of them, and enlarged ones hide those inside", () => {
	const kmPerAu = 149_597_870.7;
	const ringed = (radius: number, reach: number): OrreryRecord => ({ ...wide, bodies: [...wide.bodies!.map(body => body.body_id ? body
		: { ...body, radius_km: radius, rings: [{ ordinal: 1, name: "Larkspur Reach A Ring", class: "rocky", inner_radius_km: reach * 0.6, outer_radius_km: reach }] }),
	// Nobody knows the orbit of this one.
	{ body_id: 20, parent_id: 0, name: "Larkspur Reach 9", kind: "planet", class: "icy", radius_km: 2_000 }] });
	const planets = [1, 2, 3, 5, 6, 11, 12, 13];
	for (const [radius, reach, inside] of [[712_000, 2.4e6, []], [712_000, 7.12e6, []], [712_000, 7.12e7, [1]], [7_000, 1e6, []], [12, 1e6, []]] as const) for (const scale of ["larger", "true"] as const) {
		const { scene, at } = made(ringed(radius, reach), scale);
		const { visible, size } = scene.shown;
		const outside = planets.filter(id => !(inside as readonly number[]).includes(id));
		for (const distance of [first(scene).distance, first(scene).distance / 4]) {
			scene.view(camera(at(0), distance), viewport);
			for (const id of planets) expect([radius, reach, scale, id, visible[at(id)]!]).toEqual([radius, reach, scale, id, +(scale === "true" || outside.includes(id))]);
			// What is drawn of the rings ends before the nearest orbit outside of them.
			expect(scene.drawnReach(at(0)) + size[at(outside[0]!)]!).toBeLessThan(inside.length ? 0.74 * 0.99 : 0.4 * 0.81);
		}
		// Beside the star, its rings have their real size, and what is inside of them is there.
		scene.view(camera(at(0), scene.fit(at(0), viewport, true)), viewport);
		expect(scene.drawnReach(at(0)) * kmPerAu / reach).toBeCloseTo(1, 1);
	}
});

test("a planet up close has its rings and the orbits of its moons in the proportions of the data", () => {
	const { scene, at } = made(wide);
	const beside = scene.fit(at(6), viewport, true);
	scene.view(camera(at(6), beside, { pitch: 90 }), viewport);
	const { size, place } = scene.shown;
	const kmPerAu = 149_597_870.7;
	expect(size[at(6)]! * kmPerAu / 70_600).toBeCloseTo(1, 2);
	// The fourth moon is 0.012 95 astronomical units from it that day: 27.4 radii.
	const moon = at(10) * 3, planet = at(6) * 3;
	const away = Math.hypot(place[moon]! - place[planet]!, place[moon + 1]! - place[planet + 1]!, place[moon + 2]! - place[planet + 2]!);
	expect(away / scene.real.radius[at(6)]!).toBeCloseTo(27.44, 1);
	// The outer ring ends at 138,000 km, around a planet of 57,900 km.
	expect(scene.ringed(at(11))).toBeCloseTo(2.3834, 4);
	scene.view(camera(at(6), scene.fit(at(6), viewport)), viewport);
	expect([7, 8, 9, 10].map(id => scene.shown.visible[at(id)]!)).toEqual([1, 1, 1, 1]);
});

test("the middle of a large system holds still while one zooms by a factor of a million", () => {
	const { scene } = made(largeSystem);
	const focus = scene.model.order.find(index => scene.model.entries[index]!.moon)!;
	for (let distance = 1e4; distance > 1e-6; distance /= 3) {
		scene.view(camera(focus, distance), viewport);
		expect(scene.shown.screen[focus * 3]!).toBeCloseTo(720, 6);
		expect(scene.shown.screen[focus * 3 + 1]!).toBeCloseTo(260, 6);
	}
});

test("the first view has a star in the middle, however little room there is", () => {
	for (const record of [wide, binary, compact, apart, showcase]) {
		const { scene } = made(record);
		for (const height of [80, 120, 180, 300]) for (const width of [80, 200, 390, 1_440]) {
			const { focus } = scene.frame(Math.max(0, scene.model.orrery.root), { width, height });
			expect(hasStar(scene.model, focus)).toBe(true);
		}
	}
});

test("the bar of the scale has a round length that fits its pixels", () => {
	// Pixels of an astronomical unit, from beside a planet to between the stars.
	expect(barOf(60)).toMatchObject({ value: 500, unit: "ls" });
	expect(barOf(60)!.pixels).toBeCloseTo(500 / 499.004_784 * 60, 6);
	expect(barOf(20_000)).toMatchObject({ value: 2, unit: "ls" });
	expect(barOf(0.01)).toMatchObject({ value: 0.1, unit: "ly" });
	expect(barOf(0.01)!.pixels).toBeCloseTo(0.1 * 63_241.077 * 0.01, 6);
	for (let scale = 1e-4; scale < 1e7; scale *= 1.7) {
		const { value, unit, pixels } = barOf(scale)!;
		expect(pixels).toBeGreaterThan(43);
		expect(pixels).toBeLessThan(110.001);
		expect(pixels / value).toBeCloseTo(unit === "ly" ? 63_241.077 * scale : scale / 499.004_784, 5);
	}
});
