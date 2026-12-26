import { expect, test } from "bun:test";
import {
	ageAt, buildOrrery, eccentricAnomaly, KNOWN_DAYS, offsetAt, orbitPath, placeAt, positionsAt, type OrbitBody, type Orrery,
} from "../src/next/orrery/orbits";
import { closeBinary, epoch, largeSystem, missingElements, singleStar } from "./orrery-fixtures";

const start = Date.parse(epoch);
const day = 86_400_000;
const radians = Math.PI / 180;
const middle: OrbitBody = { body_id: 0, kind: "star", axial_tilt_deg: 0 };

/** A round orbit of four days, 1 AU from the parent, at periapsis at the start. */
const round = (body_id: number, parent_id: number, rest: Partial<OrbitBody> = {}): OrbitBody => ({
	body_id, parent_id, kind: "planet", orbital_period_days: 4, semi_major_axis_au: 1, eccentricity: 0, inclination_deg: 0,
	ascending_node_deg: 0, periapsis_deg: 0, mean_anomaly_deg: 0, mean_anomaly_at: epoch, axial_tilt_deg: 0, ...rest,
});

function at(orrery: Orrery, id: number, days: number): number[] {
	const out = new Float64Array(orrery.nodes.length * 3);
	positionsAt(orrery, start + days * day, out);
	const index = orrery.indexOf.get(id)! * 3;
	return [...out.subarray(index, index + 3)];
}
function near(found: ArrayLike<number>, expected: number[], tolerance = 1e-9) {
	expect(found.length).toBe(expected.length);
	for (const [index, value] of expected.entries()) expect(Math.abs(found[index]! - value)).toBeLessThanOrEqual(tolerance);
}
const node = (orrery: Orrery, id: number) => orrery.nodes[orrery.indexOf.get(id)!]!;

test("Kepler's equation agrees with worked examples from textbooks", () => {
	// Meeus, Astronomical Algorithms, chapter 30, and Vallado, Fundamentals of Astrodynamics, example 2-1.
	for (const [mean, eccentricity, expected] of [[5, 0.1, 5.554589], [2, 0.99, 32.361007], [235.4, 0.4, 220.512074767522 - 360]] as const) {
		expect(eccentricAnomaly(mean * radians, eccentricity) / radians).toBeCloseTo(expected, 5);
	}
});

test("Kepler's equation is solved on the longest ellipses and after many turns", () => {
	for (const eccentricity of [0, 0.01, 0.3, 0.854, 0.99, 0.999999]) {
		for (let degrees = -720; degrees <= 720; degrees += 0.5) {
			const mean = degrees * radians;
			const found = eccentricAnomaly(mean, eccentricity);
			const left = found - eccentricity * Math.sin(found) - mean;
			expect(Math.abs(left - 2 * Math.PI * Math.round(left / (2 * Math.PI)))).toBeLessThan(1e-12);
		}
	}
	expect(eccentricAnomaly(0, 0.999999)).toBeCloseTo(0, 12);
});

test("a body moves counterclockwise, and backwards with a negative period", () => {
	const orrery = buildOrrery([middle, round(1, 0), round(2, 0, { orbital_period_days: -4 })]);
	near(at(orrery, 0, 1), [0, 0, 0]);
	near(at(orrery, 1, 0), [1, 0, 0]);
	near(at(orrery, 1, 1), [0, 1, 0]);
	near(at(orrery, 1, -1), [0, -1, 0]);
	near(at(orrery, 1, 4_000_001), [0, 1, 0], 1e-6);
	near(at(orrery, 2, 0), [1, 0, 0]);
	near(at(orrery, 2, 1), [0, -1, 0]);
	near(at(orrery, 2, 2), [-1, 0, 0]);
});

test("an ellipse has its parent in a focus", () => {
	// With an eccentric anomaly of 90° the body is above the center: at -ae, and at b = a·√(1 − e²).
	const quarter = (90 * radians - 0.6) / radians;
	const orrery = buildOrrery([middle, round(1, 0, { semi_major_axis_au: 10, eccentricity: 0.6, mean_anomaly_deg: quarter })]);
	near(at(orrery, 1, 0), [-6, 8, 0]);
	near(at(orrery, 1, -quarter / 90), [4, 0, 0]);
	near(at(orrery, 1, 2 - quarter / 90), [-16, 0, 0]);
});

test("node, inclination and periapsis turn clockwise", () => {
	const one = (rest: Partial<OrbitBody>) => buildOrrery([middle, round(1, 0, rest)]);
	const [half, root] = [0.5, Math.sqrt(3) / 2];
	near(at(one({ ascending_node_deg: 90 }), 1, 0), [0, -1, 0]);
	near(at(one({ ascending_node_deg: 90 }), 1, 1), [1, 0, 0]);
	near(at(one({ periapsis_deg: 30 }), 1, 0), [root, -half, 0]);
	near(at(one({ inclination_deg: 30 }), 1, 0), [1, 0, 0]);
	near(at(one({ inclination_deg: 30 }), 1, 1), [0, root, -half]);
	// Above 90° an orbit is retrograde without a negative period.
	near(at(one({ inclination_deg: 180 }), 1, 1), [0, -1, 0]);
	// The node turns the inclined orbit, and the periapsis turns within it.
	near(at(one({ ascending_node_deg: 90, inclination_deg: 30, periapsis_deg: 90 }), 1, 0), [-root, 0, half]);
});

test("a moon's orbit is in the frame of its planet's orbit and tilt", () => {
	const moon = round(2, 1, { semi_major_axis_au: 0.1 });
	const upright = buildOrrery([middle, round(1, 0, { inclination_deg: 90 }), moon]);
	near(at(upright, 2, 0), [1.1, 0, 0]);
	near(at(upright, 2, 1), [0, 0, -1.1]);
	const tilted = buildOrrery([middle, round(1, 0, { inclination_deg: 90, axial_tilt_deg: 90 }), moon]);
	near(at(tilted, 2, 1), [0, -0.1, -1]);
	// The tilt of the body in the middle would turn everything alike, so it is left out.
	const whole = buildOrrery([{ ...middle, axial_tilt_deg: 50 }, round(1, 0)]);
	near(at(whole, 1, 1), [0, 1, 0]);
});

test("a pair stays opposite, whatever is known about either", () => {
	const center: OrbitBody = { body_id: 0, kind: "barycenter" };
	const one = round(1, 0, { eccentricity: 0.5, inclination_deg: 40, ascending_node_deg: -100, periapsis_deg: 200, mean_anomaly_deg: 77 });
	const other = { ...one, body_id: 2, semi_major_axis_au: 3, periapsis_deg: 20 };
	for (const [first, second, place] of [
		[one, other, "known"],
		// A scan of the other one two days later, with rounding.
		[one, { ...other, mean_anomaly_deg: 257, mean_anomaly_at: "2026-01-04T00:00:00Z", orbital_period_days: 4.00001 }, "known"],
		[one, { ...other, mean_anomaly_deg: undefined }, "known"],
		[{ ...one, mean_anomaly_at: undefined, mean_anomaly_by: epoch }, { ...other, mean_anomaly_at: undefined }, "approximate"],
	] as const) {
		const orrery = buildOrrery([second, first, center]);
		expect(node(orrery, 1).partner).toBe(orrery.indexOf.get(2)!);
		expect(node(orrery, 2).partner).toBe(orrery.indexOf.get(1)!);
		expect([node(orrery, 1).place, node(orrery, 2).place]).toEqual([place, place]);
		for (const days of [0, 0.3, 1.7, 1_234.5, 40_000]) {
			const [x, y, z] = at(orrery, 1, days) as [number, number, number];
			near(at(orrery, 2, days), [-3 * x, -3 * y, -3 * z], 1e-9);
		}
	}
});

test("what orbits a pair does so in the plane of the pair", () => {
	const center: OrbitBody = { body_id: 0, kind: "barycenter" };
	const pair = [round(1, 0, { inclination_deg: 90 }), round(2, 0, { inclination_deg: 90, periapsis_deg: 180 })];
	const around = round(3, 0, { semi_major_axis_au: 5 });
	const orrery = buildOrrery([center, ...pair, around]);
	near(at(orrery, 3, 0), [5, 0, 0]);
	near(at(orrery, 3, 1), [0, 0, -5]);
	expect(node(orrery, 3).place).toBe("known");
	// Two planets in the Lagrange points share the orbit of the stars too, and the first pair counts.
	const trojans = [round(4, 0, { semi_major_axis_au: 2, periapsis_deg: 90 }), round(5, 0, { semi_major_axis_au: 2, periapsis_deg: 270 })];
	const four = buildOrrery([center, ...pair, ...trojans]);
	expect([1, 2, 4, 5].map(id => node(four, id).partner)).toEqual([2, 1, -1, -1]);
	near(at(four, 4, 1), [2, 0, 0]);
	// With one of the pair unknown, the plane is a guess.
	const alone = buildOrrery([center, pair[0]!, around]);
	expect(alone.nodes.map(one => one.place)).toEqual(["known", "approximate", "approximate"]);
});

test("the periapsis of a pair turns what orbits it", () => {
	const center: OrbitBody = { body_id: 0, kind: "barycenter" };
	const pair = [round(1, 0, { periapsis_deg: 90 }), round(2, 0, { periapsis_deg: 270 })];
	const orrery = buildOrrery([center, ...pair, round(3, 0, { semi_major_axis_au: 5 })]);
	near(at(orrery, 1, 0), [0, -1, 0]);
	near(at(orrery, 3, 0), [0, -5, 0]);
	near(at(orrery, 3, 1), [5, 0, 0]);
});

test("only two on one orbit around a barycenter are a pair", () => {
	const center: OrbitBody = { body_id: 0, kind: "barycenter" };
	const one = round(1, 0, { eccentricity: 0.2 });
	const other = round(2, 0, { eccentricity: 0.2, periapsis_deg: 180 });
	const partners = (...bodies: OrbitBody[]) => [1, 2].map(id => node(buildOrrery(bodies), id).partner);
	expect(partners(center, one, other)).toEqual([2, 1]);
	expect(partners(middle, one, other)).toEqual([-1, -1]);
	for (const different of [
		{ orbital_period_days: 4.001 }, { orbital_period_days: -4 }, { eccentricity: 0.21 }, { inclination_deg: 1 }, { ascending_node_deg: 1 },
		{ periapsis_deg: 181 }, { periapsis_deg: 0 }, { orbital_period_days: undefined }, { eccentricity: undefined },
	]) expect(partners(center, one, { ...other, ...different })).toEqual([-1, -1]);
});

test("a pair goes by the later scan of the two", () => {
	const center: OrbitBody = { body_id: 0, kind: "barycenter" };
	const later = "2026-01-05T00:00:00Z";
	const early = round(1, 0);
	const late = round(2, 0, { periapsis_deg: 180, mean_anomaly_deg: 90, mean_anomaly_at: later });
	for (const bodies of [[center, early, late], [center, { ...late, body_id: 1 }, { ...early, body_id: 2 }]]) {
		const orrery = buildOrrery(bodies);
		expect([1, 2].map(id => [node(orrery, id).epoch, node(orrery, id).phase])).toEqual(Array(2).fill([Date.parse(later), 0.25]));
	}
	// But an exact time is better than a later one that is only the latest possible.
	const vague = buildOrrery([center, early, { ...late, mean_anomaly_at: undefined, mean_anomaly_by: later }]);
	expect([node(vague, 2).epoch, node(vague, 2).phase, node(vague, 2).place]).toEqual([start, 0, "known"]);
});

test("a moon's orbit is only as certain as the frame that it is in", () => {
	const moon = round(2, 1);
	const smaller = round(3, 2);
	const orbits = (planet: Partial<OrbitBody>, root = middle) =>
		[1, 2, 3].map(id => node(buildOrrery([root, round(1, 0, planet), moon, smaller]), id)).flatMap(({ orbit, place }) => [orbit, place]);
	expect(orbits({})).toEqual(Array(6).fill("known"));
	// Which way the planet's equator lies is unknown, and so is the plane of its moon.
	expect(orbits({ axial_tilt_deg: undefined })).toEqual(["known", "known", ...Array(4).fill("approximate")]);
	for (const missing of ["eccentricity", "inclination_deg", "ascending_node_deg", "periapsis_deg"]) {
		expect(orbits({ [missing]: undefined })).toEqual(Array(6).fill("approximate"));
	}
	// The tilt of the root is left out for all, so nothing hangs on it.
	expect(orbits({}, { body_id: 0, kind: "star" })).toEqual(Array(6).fill("known"));
	// A barycenter has no tilt that could be missing.
	expect(orbits({ kind: "barycenter", axial_tilt_deg: undefined }).slice(0, 2)).toEqual(["known", "known"]);
});

test("a place far from its scan is not called known", () => {
	const orrery = buildOrrery([
		middle, round(1, 0), round(2, 1, { mean_anomaly_at: "2026-01-12T00:00:00Z" }),
		round(3, 0, { mean_anomaly_at: undefined, mean_anomaly_by: epoch }), round(4, 0, { mean_anomaly_at: undefined }), round(5, 4),
		round(6, 2),
	]);
	const after = (id: number, days: number) => {
		const time = start + days * day;
		return [placeAt(node(orrery, id), time), ageAt(node(orrery, id), time)];
	};
	expect(after(0, 100_000)).toEqual(["known", 0]);
	for (const days of [0, 1, -1, KNOWN_DAYS, -KNOWN_DAYS]) expect(after(1, days)).toEqual(["known", Math.abs(days)]);
	for (const days of [KNOWN_DAYS + 0.01, -KNOWN_DAYS - 0.01, 3_000]) expect(after(1, days)[0]).toBe("approximate");
	// A moon also needs the scan of its planet, ten days before its own.
	expect(after(2, 0)).toEqual(["known", 10]);
	expect(after(2, 10)).toEqual(["known", 10]);
	expect(after(2, 5)).toEqual(["known", 5]);
	expect(after(2, KNOWN_DAYS + 1)).toEqual(["approximate", KNOWN_DAYS + 1]);
	expect(after(2, 11 - KNOWN_DAYS)).toEqual(["known", KNOWN_DAYS - 1]);
	expect(after(2, 9 - KNOWN_DAYS)).toEqual(["approximate", KNOWN_DAYS + 1]);
	// Both of the scans before its own, of which the nearer one is later than its own.
	expect(after(6, 0)).toEqual(["known", 10]);
	expect(after(6, 10)).toEqual(["known", 10]);
	expect(after(3, 0)).toEqual(["approximate", 0]);
	expect(after(4, 0)).toEqual(["unknown", NaN]);
	expect(after(5, 0)).toEqual(["unknown", NaN]);
	// It still has a position, for those who say that it is an estimate.
	near(at(orrery, 1, 4_001), [0, 1, 0]);
});

test("missing elements never become a position", () => {
	const orrery = buildOrrery(missingElements.bodies);
	expect(orrery.nodes.map(one => [one.body.body_id, one.orbit, one.place])).toEqual([
		[0, "unknown", "known"],
		[1, "known", "approximate"],
		[2, "known", "unknown"],
		[3, "approximate", "unknown"],
		[4, "unknown", "unknown"],
		[7, "unknown", "unknown"],
		[5, "approximate", "unknown"],
		[8, "approximate", "unknown"],
		[6, "unknown", "unknown"],
	]);
	const out = new Float64Array(orrery.nodes.length * 3);
	positionsAt(orrery, start, out);
	for (const [index, one] of orrery.nodes.entries()) {
		expect(out.subarray(index * 3, index * 3 + 3).every(Number.isFinite)).toBe(one.place !== "unknown");
		expect(orbitPath(one, 8).every(Number.isFinite)).toBe(one.orbit !== "unknown");
	}
	// A moon still has its place around a planet that nobody can place.
	const moon = new Float64Array(3);
	offsetAt(node(orrery, 5), start, moon);
	near(moon, [0.002, 0, 0]);
	for (const [wrong, orbit] of [
		[{ eccentricity: 1 }, "unknown"], [{ eccentricity: -0.1 }, "unknown"], [{ semi_major_axis_au: 0 }, "unknown"],
		[{ orbital_period_days: 0 }, "known"], [{ mean_anomaly_at: "yesterday" }, "known"],
	] as const) {
		const one = node(buildOrrery([middle, round(1, 0, wrong)]), 1);
		expect([one.orbit, one.place]).toEqual([orbit, "unknown"]);
	}
});

test("lists that make no sense still have an answer", () => {
	expect(buildOrrery([])).toEqual({ nodes: [], indexOf: new Map(), root: -1 });
	// Two that orbit each other, one that orbits itself, and one whose parent is missing.
	const orrery = buildOrrery([middle, round(1, 0), round(2, 3), round(3, 2), round(4, 4), round(5, 99)]);
	expect([...orrery.indexOf.keys()].sort()).toEqual([0, 1, 2, 3, 4, 5]);
	expect(orrery.nodes.filter(one => one.place !== "unknown").map(one => one.body.body_id)).toEqual([0, 1]);
	for (const [index, one] of orrery.nodes.entries()) expect(one.parent).toBeLessThan(index);
});

test("the middle is a star or barycenter, and that of the main star if there is one", () => {
	const root = (...bodies: OrbitBody[]): [number | undefined, number[]] => {
		const orrery = buildOrrery(bodies);
		const known = orrery.nodes.filter(one => one.place !== "unknown").map(one => one.body.body_id);
		return [orrery.nodes[orrery.root]?.body.body_id, known];
	};
	const star = (body_id: number, rest: Partial<OrbitBody> = {}): OrbitBody => ({ body_id, kind: "star", ...rest });
	const planet = (body_id: number): OrbitBody => ({ body_id, kind: "planet" });
	// Without a main star it is where most bodies are, whatever its number.
	expect(root(star(1), star(8), round(9, 8))).toEqual([8, [8, 9]]);
	expect(root(star(1), star(8))).toEqual([1, [1]]);
	// A planet or something unknown is never in the middle, even with more moons than the star has planets.
	expect(root(planet(1), round(2, 1), round(3, 1), star(8))).toEqual([8, [8]]);
	expect(root({ body_id: 1 }, round(2, 1), star(8))).toEqual([8, [8]]);
	expect(root(planet(1), round(2, 1))).toEqual([undefined, []]);
	// The main star, or what it orbits, comes before a larger group.
	expect(root(star(1), round(2, 1), round(3, 1), star(8, { main_star: true }))).toEqual([8, [8]]);
	const pair = [round(6, 5, { kind: "star", main_star: true }), round(7, 5, { kind: "star", periapsis_deg: 180 })];
	expect(root(star(1), round(2, 1), round(3, 1), round(4, 1), { body_id: 5, kind: "barycenter" }, ...pair)).toEqual([5, [5, 6, 7]]);
	expect(buildOrrery([planet(1), round(2, 1)]).root).toBe(-1);
});

test("a path goes through its body and closes in on itself", () => {
	const orrery = buildOrrery(singleStar.bodies);
	const one = node(orrery, 8);
	const path = orbitPath(one, 720);
	const place = new Float64Array(3);
	const step = (index: number, other: ArrayLike<number>) => Math.hypot(...[0, 1, 2].map(axis => path[index * 3 + axis]! - other[axis]!));
	const longest = Math.max(...Array.from({ length: 720 }, (_, index) => step(index, path.subarray((index + 1) % 720 * 3))));
	for (const days of [0, 5_000, 12_345, 30_999]) {
		offsetAt(one, start + days * day, place);
		const closest = Math.min(...Array.from({ length: 720 }, (_, index) => step(index, place)));
		expect(closest).toBeLessThanOrEqual(longest / 2 + 1e-9);
	}
	near(path.subarray(0, 3), [...one.axes.subarray(0, 3)].map(value => value * (1 - one.eccentricity)));
});

test("every body of a complete system has a place at the distance of its orbit", () => {
	expect(largeSystem.bodies.length).toBeGreaterThan(170);
	for (const { bodies } of [singleStar, closeBinary, largeSystem]) {
		const orrery = buildOrrery(bodies);
		expect(orrery.nodes.length).toBe(bodies.length);
		expect(orrery.root).toBe(0);
		const out = new Float64Array(bodies.length * 3);
		positionsAt(orrery, start + 77.7 * day, out);
		for (const [index, one] of orrery.nodes.entries()) {
			expect(one.place).toBe("known");
			if (one.parent < 0) continue;
			const distance = Math.hypot(...[0, 1, 2].map(axis => out[index * 3 + axis]! - out[one.parent * 3 + axis]!));
			expect(distance).toBeGreaterThanOrEqual(one.semiMajorAxis * (1 - one.eccentricity) * (1 - 1e-6) - 1e-12);
			expect(distance).toBeLessThanOrEqual(one.semiMajorAxis * (1 + one.eccentricity) * (1 + 1e-6) + 1e-12);
		}
	}
	const pairs = buildOrrery(closeBinary.bodies);
	expect([1, 2, 8].map(id => pairs.nodes[node(pairs, id).partner]!.body.body_id)).toEqual([4, 3, 9]);
	expect(node(pairs, 6).partner).toBe(-1);
});
