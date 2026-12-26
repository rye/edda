import type { OrreryRecord, Ring, SystemBody } from "../src/next/orrery/system";

/** When everything in the made-up systems below was scanned. */
export const scanned = "2026-12-20T00:00:00Z";

type Orbit = [axis: number, eccentricity: number, inclination: number, node: number, periapsis: number, anomaly: number];
const around = (mass: number, [axis, eccentricity, inclination, node, periapsis, anomaly]: Orbit) => ({
	semi_major_axis_au: axis, orbital_period_days: 365.25 * Math.sqrt(axis ** 3 / mass), eccentricity, inclination_deg: inclination,
	ascending_node_deg: node, periapsis_deg: periapsis, mean_anomaly_deg: anomaly, mean_anomaly_at: scanned,
});
const ring = (ordinal: number, name: string, kind: string, inner: number, outer: number): Ring =>
	({ ordinal, name, class: kind, inner_radius_km: inner, outer_radius_km: outer });
const body = (body_id: number, parent_id: number, name: string, kind: string, radius_km: number, mass: number, orbit: Orbit, rest: Partial<SystemBody> = {}): SystemBody => ({
	body_id, parent_id, name, kind: "planet", class: kind, radius_km, landable: false, axial_tilt_deg: 10, scanned_at: scanned,
	...around(mass, orbit), arrival_ls: orbit[0] * 499, ...rest,
});
const giant = 0.0011;

/** A system with one of nearly everything there is to see, in the names that the API gives. */
export const showcase: OrreryRecord = {
	address: "36028797018964001", name: "Halcyon Drift", body_count: 17,
	bodies: [
		{
			body_id: 0, name: "Halcyon Drift", kind: "star", class: "G", subclass: 3, luminosity: "V", main_star: true, radius_km: 701_000, arrival_ls: 0,
			temperature_k: 5_610, axial_tilt_deg: 4, scanned_at: scanned,
			rings: [ring(101, "Halcyon Drift A Belt", "metal_rich", 2.6e8, 3.4e8)],
		},
		body(1, 0, "Halcyon Drift 1", "metal_rich", 1_900, 1, [0.12, 0.18, 6, 10, 80, 300], { landable: true, temperature_k: 1_140, gravity_g: 0.62 }),
		body(2, 0, "Halcyon Drift 2", "ammonia_world", 7_300, 1, [0.45, 0.02, 2, 60, 20, 160], { atmosphere: "ammonia", temperature_k: 231, gravity_g: 1.1 }),
		body(3, 0, "Halcyon Drift 3", "earth_like", 6_480, 1, [1.05, 0.03, -1.5, -130, 300, 238], {
			atmosphere: "earth_like", temperature_k: 287, gravity_g: 1.04, axial_tilt_deg: 21,
		}),
		body(4, 3, "Halcyon Drift 3 a", "rocky", 1_580, 3e-6, [0.0025, 0.04, 5, 60, 10, 95], {
			arrival_ls: 525,
			landable: true, temperature_k: 254, gravity_g: 0.15, terraforming: "terraformable", volcanism: "silicate_vapor_geysers",
			signals: [{ name: "biological", count: 3, ring: null }, { name: "bacterium", count: null, ring: null }, { name: "geological", count: 2, ring: null }],
		}),
		body(5, 0, "Halcyon Drift 4", "gas_giant_class_1", 69_800, 1, [4.1, 0.05, 1.2, 100, 270, 35], {
			temperature_k: 139, gravity_g: 2.4, axial_tilt_deg: -24,
			rings: [ring(1, "Halcyon Drift 4 A Ring", "icy", 92_000, 128_000), ring(2, "Halcyon Drift 4 B Ring", "rocky", 131_000, 186_000)],
			signals: [{ name: "platinum", count: 2, ring: 2 }, { name: "alexandrite", count: 1, ring: 1 }],
		}),
		body(6, 5, "Halcyon Drift 4 a", "rocky_ice", 1_460, giant, [0.0029, 0, 0.3, 0, 0, 45], { arrival_ls: 2047, landable: true, temperature_k: 128, gravity_g: 0.12 }),
		body(7, 5, "Halcyon Drift 4 b", "water_world", 5_100, giant, [0.0062, 0.03, 2, 40, 85, 210], { arrival_ls: 2048, atmosphere: "nitrogen", temperature_k: 262, gravity_g: 0.74 }),
		body(8, 5, "Halcyon Drift 4 c", "icy", 2_250, giant, [0.0118, 0.09, 154, -40, 85, 320], { arrival_ls: 2050, landable: true, temperature_k: 96, gravity_g: 0.17 }),
		body(9, 8, "Halcyon Drift 4 c a", "icy", 340, 4e-8, [0.00012, 0.01, 6, 15, 200, 5], { arrival_ls: 2050, landable: true, temperature_k: 95, gravity_g: 0.03 }),
		body(10, 0, "Halcyon Drift 5", "gas_giant_class_3", 58_600, 1, [8.7, 0.04, -2, 10, 30, 190], { temperature_k: 402, gravity_g: 1.7, axial_tilt_deg: 8 }),
		body(11, 10, "Halcyon Drift 5 a", "high_metal_content", 3_050, giant, [0.0044, 0.02, 1, 0, 0, 120], { arrival_ls: 4342, landable: true, temperature_k: 371, gravity_g: 0.41 }),
		body(12, 10, "Halcyon Drift 5 b", "rocky", 1_120, giant, [0.0087, 0.05, 7, 80, 0, 250], { arrival_ls: 4343, landable: true, temperature_k: 366, gravity_g: 0.1 }),
		{ body_id: 13, parent_id: 0, kind: "barycenter", scanned_at: scanned, ...around(1, [15.5, 0.06, 4, -60, 140, 110]) },
		body(14, 13, "Halcyon Drift 6", "water_giant", 24_300, 1e-5, [0.0032, 0.08, 9, 110, 30, 15], { arrival_ls: 7736, temperature_k: 164, gravity_g: 1.2 }),
		body(15, 13, "Halcyon Drift 7", "icy", 6_900, 1e-5, [0.0068, 0.08, 9, 110, 210, 15], { arrival_ls: 7735, orbital_period_days: 365.25 * Math.sqrt(0.0032 ** 3 / 1e-5), landable: true, temperature_k: 60, gravity_g: 0.9 }),
		body(16, 0, "Halcyon Drift 8", "icy", 2_700, 1, [27, 0.52, 21, 75, 130, 24], { orbital_period_days: -51_244, landable: true, temperature_k: 41, gravity_g: 0.21 }),
		// Its place was reported without a time.
		body(17, 0, "Halcyon Drift 9", "rocky_ice", 1_900, 1, [38, 0.08, -7, 25, 10, 70], { mean_anomaly_at: undefined, landable: true, temperature_k: 33, gravity_g: 0.14 }),
	],
	stations: [
		{ id: "1", name: "Marlow Terminal", type: "orbis", arrival_ls: 524, body_id: 3 },
		{ id: "2", name: "Tern Outpost", type: "outpost", arrival_ls: 524, body_id: 3 },
		{ id: "3", name: "Quillfeather Dock", type: "coriolis", arrival_ls: 2_046, body_id: 5 },
		{ id: "4", name: "Sable Works", type: "planetary_port", arrival_ls: 524, body_id: 4 },
		{ id: "5", name: "Thistle Camp", type: "settlement", arrival_ls: 2_050, body_id: 9 },
		...["Bramble", "Copper", "Dune", "Ember", "Fallow", "Gravel", "Heather", "Indigo", "Juniper", "Kestrel", "Larch", "Moss"].map((name, place) =>
			({ id: `${20 + place}`, name: `${name} Field`, type: place ? "settlement" : "planetary_outpost", arrival_ls: 4_343, body_id: 12 })),
	],
};

/** Planets from very close to very far, in the proportions of such systems: the farthest is 75 times as far out as the nearest. */
export const wide: OrreryRecord = {
	address: "36028797018964004", name: "Larkspur Reach", body_count: 14,
	bodies: [
		{
			body_id: 0, name: "Larkspur Reach", kind: "star", class: "G", subclass: 1, luminosity: "V", main_star: true, radius_km: 712_000, arrival_ls: 0,
			temperature_k: 5_830, axial_tilt_deg: 6, scanned_at: scanned,
		},
		body(1, 0, "Larkspur Reach 1", "metal_rich", 2_510, 1, [0.4, 0.19, 6.5, 40, 25, 200], { landable: true, temperature_k: 452, gravity_g: 0.41 }),
		body(2, 0, "Larkspur Reach 2", "high_metal_content", 5_900, 1, [0.74, 0.01, 3.1, 70, 50, 320], { atmosphere: "carbon_dioxide", temperature_k: 701, gravity_g: 0.88 }),
		body(3, 0, "Larkspur Reach 3", "earth_like", 6_290, 1, [1.04, 0.02, 0, 0, 100, 95], { atmosphere: "earth_like", temperature_k: 284, gravity_g: 0.97, axial_tilt_deg: 22 }),
		body(4, 3, "Larkspur Reach 3 a", "rocky", 1_690, 3e-6, [0.0026, 0.05, 5, 120, 310, 130], { arrival_ls: 519, landable: true, temperature_k: 252, gravity_g: 0.16 }),
		body(5, 0, "Larkspur Reach 4", "rocky", 3_320, 1, [1.57, 0.09, 1.9, 50, 285, 20], { landable: true, temperature_k: 214, gravity_g: 0.37 }),
		body(6, 0, "Larkspur Reach 5", "gas_giant_class_1", 70_600, 1, [5.4, 0.05, 1.3, 100, 270, 35], { temperature_k: 128, gravity_g: 2.5, axial_tilt_deg: 3 }),
		body(7, 6, "Larkspur Reach 5 a", "rocky", 1_810, giant, [0.0028, 0.004, 0.1, 0, 0, 40], { arrival_ls: 2_694, landable: true, temperature_k: 131, gravity_g: 0.18, volcanism: "silicate_vapor_geysers" }),
		body(8, 6, "Larkspur Reach 5 b", "icy", 1_570, giant, [0.0046, 0.01, 0.5, 10, 0, 170], { arrival_ls: 2_695, landable: true, temperature_k: 108, gravity_g: 0.13 }),
		body(9, 6, "Larkspur Reach 5 c", "icy", 2_640, giant, [0.0073, 0.002, 0.2, 60, 0, 290], { arrival_ls: 2_695, landable: true, temperature_k: 112, gravity_g: 0.15 }),
		body(10, 6, "Larkspur Reach 5 d", "rocky_ice", 2_390, giant, [0.0129, 0.007, 0.3, 90, 0, 235], { arrival_ls: 2_696, landable: true, temperature_k: 119, gravity_g: 0.12 }),
		body(11, 0, "Larkspur Reach 6", "gas_giant_class_3", 57_900, 1, [9.9, 0.05, 2.4, 113, 340, 250], {
			temperature_k: 97, gravity_g: 1.1, axial_tilt_deg: 26, rings: [ring(1, "Larkspur Reach 6 A Ring", "icy", 76_000, 117_000), ring(2, "Larkspur Reach 6 B Ring", "icy", 122_000, 138_000)],
		}),
		body(12, 0, "Larkspur Reach 7", "water_giant", 25_900, 1, [19.8, 0.04, 0.8, 74, 97, 140], { temperature_k: 61, gravity_g: 0.9, axial_tilt_deg: 82 }),
		body(13, 0, "Larkspur Reach 8", "ice_giant", 24_400, 1, [30.4, 0.01, 1.8, 131, 276, 300], { temperature_k: 58, gravity_g: 1.1, axial_tilt_deg: 29 }),
	],
	stations: [
		{ id: "41", name: "Wren Terminal", type: "orbis", arrival_ls: 519, body_id: 3 },
		{ id: "42", name: "Saltmarsh Hub", type: "planetary_port", arrival_ls: 519, body_id: 4 },
		{ id: "43", name: "Pipit Landing", type: "outpost", arrival_ls: 2_694, body_id: 6 },
	],
};

/** Seven planets, all much closer to a small star than the nearest of a usual one. */
export const compact: OrreryRecord = {
	address: "36028797018964005", name: "Ember Hollow", body_count: 8,
	bodies: [
		{
			body_id: 0, name: "Ember Hollow", kind: "star", class: "M", subclass: 8, luminosity: "V", main_star: true, radius_km: 84_000, arrival_ls: 0,
			temperature_k: 2_570, axial_tilt_deg: 2, scanned_at: scanned,
		},
		...([[7_100, 0.0117, 210], [7_000, 0.0161, 35], [5_050, 0.0226, 120], [5_830, 0.0297, 300], [6_640, 0.0391, 170], [7_200, 0.0476, 75], [4_860, 0.0628, 250]] as const).map(([radius, axis, anomaly], place) =>
			body(place + 1, 0, `Ember Hollow ${place + 1}`, ["metal_rich", "rocky", "high_metal_content", "water_world", "rocky", "rocky_ice", "icy"][place]!, radius, 0.09, [axis, 0.007, 0.2 * place, 30 * place, 50 * place, anomaly],
				{ landable: ![3].includes(place), temperature_k: 395 - 37 * place, gravity_g: 0.8 })),
	],
};

/** Two stars so far apart that the planets of each are lost beside their orbits. */
export const apart: OrreryRecord = {
	address: "36028797018964006", name: "Farther Shore", body_count: 8,
	bodies: [
		{ body_id: 0, kind: "barycenter" },
		{
			body_id: 1, parent_id: 0, name: "Farther Shore A", kind: "star", class: "F", subclass: 7, luminosity: "V", main_star: true, radius_km: 850_000, arrival_ls: 0,
			temperature_k: 6_300, scanned_at: scanned, ...around(1.9, [410, 0.3, 20, 40, 110, 160]),
		},
		{
			body_id: 2, parent_id: 0, name: "Farther Shore B", kind: "star", class: "K", subclass: 5, luminosity: "V", radius_km: 498_000, arrival_ls: 780_000,
			temperature_k: 4_390, scanned_at: scanned, ...around(1.9, [640, 0.3, 20, 40, 290, 160]), orbital_period_days: 365.25 * Math.sqrt(410 ** 3 / 1.9),
		},
		body(3, 1, "Farther Shore A 1", "rocky", 3_900, 1.2, [0.6, 0.03, 2, 10, 60, 30], { landable: true }),
		body(4, 1, "Farther Shore A 2", "water_world", 6_800, 1.2, [1.4, 0.05, -1, 80, 20, 150], { atmosphere: "nitrogen" }),
		body(5, 1, "Farther Shore A 3", "gas_giant_class_2", 73_000, 1.2, [3.3, 0.08, 3, 200, 90, 260], { axial_tilt_deg: 18, rings: [ring(1, "Farther Shore A 3 A Ring", "rocky", 95_000, 150_000)] }),
		body(6, 1, "Farther Shore A 4", "icy", 5_200, 1.2, [6.1, 0.06, 1, 300, 10, 340], { landable: true }),
		body(7, 2, "Farther Shore B 1", "high_metal_content", 4_700, 0.7, [0.3, 0.02, 1, 30, 40, 80], { landable: true }),
		body(8, 2, "Farther Shore B 2", "gas_giant_class_1", 66_000, 0.7, [2.2, 0.04, 2, 130, 70, 200]),
	],
};

/** Two stars that circle each other closely, a white dwarf farther out, and planets around one, two or three of them. */
export const binary: OrreryRecord = {
	address: "36028797018964002", name: "Twin Lantern", body_count: 10,
	bodies: [
		{ body_id: 0, kind: "barycenter" },
		{ body_id: 1, parent_id: 0, kind: "barycenter", scanned_at: scanned, ...around(2.4, [21, 0.18, 12, 30, 80, 100]) },
		{
			body_id: 2, parent_id: 1, name: "Twin Lantern A", kind: "star", class: "K", subclass: 1, luminosity: "V", main_star: true, radius_km: 566_000, arrival_ls: 0,
			temperature_k: 5_010, axial_tilt_deg: 5, scanned_at: scanned, ...around(1.4, [0.31, 0.12, -9, -70, 40, 250]),
		},
		{
			body_id: 3, parent_id: 1, name: "Twin Lantern B", kind: "star", class: "M", subclass: 3, luminosity: "V", radius_km: 331_000, arrival_ls: 382,
			temperature_k: 3_140, axial_tilt_deg: -3, scanned_at: scanned, ...around(1.4, [0.46, 0.12, -9, -70, 220, 250]), orbital_period_days: 365.25 * Math.sqrt(0.31 ** 3 / 1.4),
		},
		{
			body_id: 4, parent_id: 0, name: "Twin Lantern C", kind: "star", class: "DA", luminosity: "VII", radius_km: 8_400, arrival_ls: 37_900,
			temperature_k: 14_200, scanned_at: scanned, ...around(2.4, [55, 0.18, 12, 30, 260, 100]), orbital_period_days: 365.25 * Math.sqrt(21 ** 3 / 2.4),
		},
		body(5, 2, "Twin Lantern A 1", "metal_rich", 2_300, 0.8, [0.03, 0, 2, 0, 0, 40], { landable: true, arrival_ls: 15 }),
		body(6, 1, "Twin Lantern AB 1", "gas_giant_class_4", 64_000, 1.4, [1.9, 0.04, -1, 15, 120, 60], { arrival_ls: 960 }),
		body(7, 6, "Twin Lantern AB 1 a", "rocky", 1_300, giant, [0.004, 0.01, 1, 0, 20, 130], { landable: true, arrival_ls: 961 }),
		body(8, 1, "Twin Lantern AB 2", "gas_giant_with_ammonia_life", 60_100, 1.4, [3.8, 0.07, 3, -140, 10, 200], {
			arrival_ls: 1_920, axial_tilt_deg: 17, rings: [ring(1, "Twin Lantern AB 2 A Ring", "metal_rich", 88_000, 164_000)],
		}),
		body(9, 8, "Twin Lantern AB 2 a", "high_metal_content", 2_600, giant, [0.0053, 0.02, 4, 50, 0, 300], { landable: true, arrival_ls: 1_921 }),
		body(10, 1, "Twin Lantern AB 3", "icy", 3_900, 1.4, [6.9, 0.16, 8, 70, 90, 320], { landable: true, arrival_ls: 3_450 }),
		body(11, 4, "Twin Lantern C 1", "rocky", 2_100, 0.6, [0.9, 0.05, 5, 0, 60, 210], { landable: true, arrival_ls: 38_100 }),
	],
	stations: [{ id: "11", name: "Candlewick Station", type: "outpost", arrival_ls: 1_920, body_id: 8 }],
};

/** One of each class of star and planet in a row, to look at them side by side. */
export const specimens = (classes: readonly string[]): OrreryRecord => ({
	address: "36028797018964003", name: "Specimen", bodies: [
		{ body_id: 0, name: "Specimen", kind: "star", class: "F", radius_km: 800_000, main_star: true },
		...classes.map((kind, index) => body(index + 1, 0, `Specimen ${index + 1}`, kind, 60_000, 1, [index + 1, 0, 0, 0, 0, 0])),
	],
});
