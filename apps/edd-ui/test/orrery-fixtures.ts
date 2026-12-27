import type { OrbitBody } from "../src/next/orrery/orbits";

/** A made-up system in the shape of `/v1/galaxy/system/{address}`, with the fields that an orrery shows. */
export type OrreryRecord = {
	address: string;
	name: string;
	position_ly: [number, number, number];
	updated_at: string;
	body_count?: number;
	known_bodies: number;
	bodies: OrreryBody[];
};
export type OrreryBody = OrbitBody & {
	name?: string;
	class?: string;
	/** The digit of a star's class. */
	subclass?: number;
	luminosity?: string;
	main_star?: boolean;
	radius_km?: number;
	arrival_ls?: number;
	landable?: boolean;
	scanned_at?: string;
	/** Belts of a star have ordinals from 101. */
	rings?: { ordinal: number; name: string | null; class: string | null; mass_mt: number | null; inner_radius_km: number | null; outer_radius_km: number | null }[];
	/** A genus has no count. Those of a ring have its ordinal. */
	signals?: { name: string; count: number | null; ring: number | null }[];
};

export const epoch = "2026-01-02T00:00:00+00:00";

type Orbit = [axis: number, period: number, eccentricity: number, inclination: number, node: number, periapsis: number, anomaly: number];
const orbit = ([axis, period, eccentricity, inclination, node, periapsis, anomaly]: Orbit) => ({
	semi_major_axis_au: axis, orbital_period_days: period, eccentricity, inclination_deg: inclination,
	ascending_node_deg: node, periapsis_deg: periapsis, mean_anomaly_deg: anomaly, mean_anomaly_at: epoch,
});
const star = (body_id: number, name: string, rest: Partial<OrreryBody> = {}): OrreryBody => ({
	body_id, name, kind: "star", class: "K", subclass: 4, luminosity: "V", radius_km: 540_000, axial_tilt_deg: 0, scanned_at: epoch, ...rest,
});
const planet = (body_id: number, parent_id: number, name: string, elements: Orbit, rest: Partial<OrreryBody> = {}): OrreryBody => ({
	body_id, parent_id, name, kind: "planet", class: "Rocky body", radius_km: 2_400, landable: !/giant|water|earth/i.test(rest.class ?? ""), axial_tilt_deg: 8,
	scanned_at: epoch, ...orbit(elements), ...rest,
});
const barycenter = (body_id: number, parent_id?: number, elements?: Orbit): OrreryBody => ({
	body_id, kind: "barycenter", ...parent_id === undefined ? {} : { parent_id }, ...elements ? { scanned_at: epoch, ...orbit(elements) } : {},
});
const system = (address: string, name: string, bodies: OrreryBody[]): OrreryRecord => ({
	address, name, position_ly: [10, -20, 30], updated_at: epoch,
	body_count: bodies.filter(body => body.kind !== "barycenter").length, known_bodies: bodies.length, bodies,
});

/** One star with planets, a ringed giant, moons, a moon of a moon and a planet that moves backwards. */
export const singleStar = system("36028797018963969", "Orrery Single", [
	star(0, "Orrery Single", {
		main_star: true, arrival_ls: 0, axial_tilt_deg: 12,
		rings: [{ ordinal: 101, name: null, class: "Metal rich", mass_mt: 4e13, inner_radius_km: 1.2e8, outer_radius_km: 1.9e8 }],
	}),
	planet(1, 0, "Orrery Single 1", [0.3, 65, 0.05, 1.5, 20, 40, 10], { class: "High metal content world", arrival_ls: 145 }),
	planet(2, 0, "Orrery Single 2", [1.1, 480, 0.02, -0.5, -130, 300, 200], {
		class: "Earth-like world", radius_km: 6_100, landable: false, axial_tilt_deg: 23, arrival_ls: 552,
	}),
	planet(3, 2, "Orrery Single 2 a", [0.0024, 25, 0.03, 4, 60, 10, 90], {
		radius_km: 1_600, arrival_ls: 552, signals: [{ name: "Biological", count: 3, ring: null }, { name: "Bacterium", count: null, ring: null }],
	}),
	planet(4, 0, "Orrery Single 3", [5.2, 4_900, 0.06, 1.2, 100, 270, 330], {
		class: "Class I gas giant", radius_km: 71_000, landable: false, axial_tilt_deg: -27, arrival_ls: 2_480,
		rings: [
			{ ordinal: 1, name: null, class: "Icy", mass_mt: 3e10, inner_radius_km: 95_000, outer_radius_km: 130_000 },
			{ ordinal: 2, name: null, class: "Rocky", mass_mt: 5e10, inner_radius_km: 132_000, outer_radius_km: 190_000 },
		],
		signals: [{ name: "Platinum", count: 2, ring: 2 }],
	}),
	planet(5, 4, "Orrery Single 3 a", [0.003, 2.1, 0, 0.2, 0, 0, 45], { class: "Rocky Ice world", arrival_ls: 2_481 }),
	planet(6, 4, "Orrery Single 3 b", [0.012, 17, 0.12, 158, -40, 85, 180], { class: "Icy body", arrival_ls: 2_478 }),
	planet(7, 6, "Orrery Single 3 b a", [0.0002, 1.4, 0.01, 6, 15, 200, 5], { class: "Icy body", radius_km: 350, arrival_ls: 2_478 }),
	planet(8, 0, "Orrery Single 4", [18, -31_000, 0.7, 24, 75, 130, 20], { class: "Icy body", arrival_ls: 3_100 }),
]);

/** Two close stars, planets around each and around both, a pair of planets among these, and a far third star. */
export const closeBinary = system("36028797018963970", "Orrery Pair", [
	barycenter(0),
	barycenter(1, 0, [60, 140_000, 0.2, 10, 30, 80, 100]),
	star(2, "Orrery Pair A", { main_star: true, arrival_ls: 0, parent_id: 1, axial_tilt_deg: 5, ...orbit([0.2, 35, 0.15, 48, -70, 40, 250]) }),
	star(3, "Orrery Pair B", { class: "M", parent_id: 1, radius_km: 310_000, arrival_ls: 255, axial_tilt_deg: -3, ...orbit([0.35, 35, 0.15, 48, -70, 220, 250]) }),
	star(4, "Orrery Pair C", { class: "White Dwarf (DA)", subclass: undefined, luminosity: "VII", parent_id: 0, radius_km: 8_000, arrival_ls: 105_000, ...orbit([150, 140_000, 0.2, 10, 30, 260, 100]) }),
	planet(5, 2, "Orrery Pair A 1", [0.02, 1.2, 0, 2, 0, 0, 0], { class: "Metal-rich body", arrival_ls: 10 }),
	planet(6, 1, "Orrery Pair AB 1", [2.4, 1_200, 0.04, -1, 15, 120, 60], { arrival_ls: 1_210 }),
	barycenter(7, 1, [4.1, 2_700, 0.08, 0.6, -160, 10, 300]),
	planet(8, 7, "Orrery Pair AB 2", [0.004, 28, 0.09, 7, 110, 30, 15], { class: "Water world", radius_km: 7_000, landable: false, arrival_ls: 2_050 }),
	planet(9, 7, "Orrery Pair AB 3", [0.006, 28, 0.09, 7, 110, 210, 15], { arrival_ls: 2_051 }),
	planet(10, 8, "Orrery Pair AB 2 a", [0.0007, 3, 0, 1, 0, 0, 120], { class: "Icy body", radius_km: 900, arrival_ls: 2_050 }),
]);

/**
 * A system as large as they get: four stars in two pairs, and 168 planets and
 * moons, some of them in pairs. It is the same every time.
 */
export const largeSystem = (() => {
	// A fixed list of numbers from 0 to 1 that look random.
	let seed = 7;
	const next = () => (seed = seed * 16_807 % 2_147_483_647) / 2_147_483_647;
	const some = (axis: number, mass: number): Orbit =>
		[axis, 365.25 * Math.sqrt(axis ** 3 / mass), next() * 0.2, next() * 10 - 5, next() * 360 - 180, next() * 360, next() * 360];
	const opposite = ([axis, period, e, inclination, node, periapsis, anomaly]: Orbit): Orbit =>
		[axis * 2, period, e, inclination, node, (periapsis + 180) % 360, anomaly];
	const bodies: OrreryBody[] = [barycenter(0)];
	const inner = some(120, 5);
	bodies.push(barycenter(1, 0, inner), barycenter(2, 0, opposite(inner)));
	for (const [parent, first, letters] of [[1, 3, "AB"], [2, 5, "CD"]] as const) {
		const pair = some(12, 3);
		bodies.push(star(first, `Orrery Large ${letters[0]}`, { main_star: first === 3, parent_id: parent, ...orbit(pair) }));
		bodies.push(star(first + 1, `Orrery Large ${letters[1]}`, { class: "G", parent_id: parent, ...orbit(opposite(pair)) }));
	}
	let id = 7;
	const class_ = () => ["Rocky body", "Icy body", "High metal content world", "Class I gas giant"][Math.floor(next() * 4)];
	const addMoons = (parent: number, name: string, count: number, axis: number) => {
		for (let moon = 0; moon < count; moon++) {
			bodies.push(planet(id++, parent, `${name} ${String.fromCharCode(97 + moon)}`, some(axis * 1.5 ** moon, 0.0005), { class: class_(), radius_km: 500 + 2_000 * next() }));
		}
	};
	for (const [host, letter] of [[3, "A"], [4, "B"], [5, "C"], [6, "D"]] as const) {
		for (let place = 1; place <= 8; place++) {
			const name = `Orrery Large ${letter} ${place}`;
			const at = some(0.1 * 1.6 ** place, 1);
			if (place % 3) {
				const own = id++;
				bodies.push(planet(own, host, name, at, { class: class_(), radius_km: 2_000 + 60_000 * next() }));
				addMoons(own, name, 4, 0.002);
				continue;
			}
			const center = id++;
			const pair = some(0.001, 0.00001);
			bodies.push(barycenter(center, host, at));
			for (const elements of [pair, opposite(pair)]) {
				const own = id++;
				bodies.push(planet(own, center, elements === pair ? name : `${name} twin`, elements, { class: class_() }));
				addMoons(own, elements === pair ? name : `${name} twin`, 2, 0.0001);
			}
		}
	}
	return system("36028797018963971", "Orrery Large", bodies);
})();

/** What a system is like that people passed through: some orbits, few times, and gaps. */
export const missingElements = system("36028797018963972", "Orrery Gaps", [
	star(0, "Orrery Gaps", { main_star: true, arrival_ls: 0 }),
	// All of it, but the time is only the latest possible one.
	planet(1, 0, "Orrery Gaps 1", [0.5, 130, 0.01, 1, 10, 20, 30], { mean_anomaly_at: undefined, mean_anomaly_by: epoch }),
	// An orbit without a time.
	planet(2, 0, "Orrery Gaps 2", [0.9, 312, 0.03, 2, 40, 50, 60], { mean_anomaly_at: undefined, scanned_at: undefined }),
	// An orbit without its directions.
	planet(3, 0, "Orrery Gaps 3", [1.6, 739, 0.09, 1, 0, 0, 0], { ascending_node_deg: undefined, periapsis_deg: undefined, mean_anomaly_deg: undefined, mean_anomaly_at: undefined }),
	// Known only from its signals, and from its moon.
	{ body_id: 4, parent_id: 0, name: "Orrery Gaps 4", kind: "planet" },
	planet(5, 4, "Orrery Gaps 4 a", [0.002, 5, 0, 3, 0, 0, 0]),
	{ body_id: 6, name: "Orrery Gaps 5", signals: [{ name: "Geological", count: 2, ring: null }] },
	// A pair of which one was scanned, around a barycenter that nobody reported an orbit for.
	barycenter(7, 0),
	planet(8, 7, "Orrery Gaps 6", [0.001, 9, 0.02, 1, 5, 15, 25]),
].map(body => JSON.parse(JSON.stringify(body)) as OrreryBody));
