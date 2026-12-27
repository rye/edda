/** Which body a station in space circles, worked out from its distance to the arrival star. */
import { describe, expect, test } from "bun:test";
import { withHosts } from "../src/next/orrery/hosts";
import { buildOrrery, positionsAt } from "../src/next/orrery/orbits";
import { lightSecondsPerAu, readSystem, type SystemBody, type SystemStation } from "../src/next/orrery/system";
import { epoch } from "./orrery-fixtures";

const day = 86_400_000;
const later = (days: number) => new Date(Date.parse(epoch) + days * day).toISOString();
/** A body on a round orbit. Without `days` nobody reported the orbit. */
const body = (body_id: number, parent_id: number, name: string, axis: number, days: number | undefined, rest: Partial<SystemBody> = {}): SystemBody => ({
	body_id, parent_id, name: `Test ${name}`, kind: "planet", class: "rocky", radius_km: 3_000, arrival_ls: axis * lightSecondsPerAu,
	...days && { semi_major_axis_au: axis, orbital_period_days: days, eccentricity: 0, inclination_deg: 0, ascending_node_deg: 0, periapsis_deg: 0, mean_anomaly_deg: 0, mean_anomaly_at: epoch, axial_tilt_deg: 0 }, ...rest,
});
const star = (rest: Partial<SystemBody> = {}): SystemBody => ({ body_id: 0, name: "Test", kind: "star", class: "K", main_star: true, radius_km: 500_000, arrival_ls: 0, ...rest });
/** Two planets, the first with two moons at 3 and 8 light-seconds from it. */
const system = [star(), body(1, 0, "1", 1, 365), body(2, 1, "1 a", 3 / lightSecondsPerAu, 4, { radius_km: 500 }), body(3, 1, "1 b", 8 / lightSecondsPerAu, 15, { radius_km: 500 }), body(4, 0, "2", 2, 1_000)];
/** How far a body is from the star at a time. */
function away(bodies: SystemBody[], id: number, time: string) {
	const orrery = buildOrrery(bodies), places = new Float64Array(orrery.nodes.length * 3), at = orrery.indexOf.get(id)! * 3, middle = orrery.indexOf.get(0)! * 3;
	positionsAt(orrery, Date.parse(time), places);
	return Math.hypot(...[0, 1, 2].map(axis => places[at + axis]! - places[middle + axis]!)) * lightSecondsPerAu;
}
const port = (arrival_ls: number | null, docked_at: string | null, rest: Partial<SystemStation> = {}): SystemStation => ({ id: "1", name: "Test Halt", type: "dodec", arrival_ls, docked_at, ...rest });
const hosted = (bodies: SystemBody[], station: SystemStation) => { const [{ body_id, guess }] = withHosts([station], buildOrrery(bodies)) as [SystemStation]; return guess && [body_id, guess]; };

describe("the body of a station in space", () => {
	test("is the only one that was as far away when somebody docked", () => {
		for (const days of [1, 40, 200]) for (const id of [2, 3, 4]) {
			const at = later(days), others = [1, 2, 3].filter(other => other !== id).map(other => Math.abs(away(system, other, at) - away(system, id, at)));
			// Moons pass each other, as seen from the star.
			if (id !== 4 && Math.min(...others) < 2.1) continue;
			expect([days, id, hosted(system, port(away(system, id, at) + 0.05, at))]).toEqual([days, id, [id, "at"]]);
		}
	});
	test("is compared at the time of the report, and not of the scan", () => {
		// Its orbit brings it closer to the star and farther away.
		const bodies = [star(), body(1, 0, "1", 1, 100, { eccentricity: 0.2 })], at = later(50);
		expect(Math.abs(away(bodies, 1, at) - away(bodies, 1, epoch))).toBeGreaterThan(100);
		expect(hosted(bodies, port(away(bodies, 1, at), at))).toEqual([1, "at"]);
		expect(hosted(bodies, port(away(bodies, 1, epoch), at))).toBeUndefined();
	});
	test("is the planet or one of its moons if they are too close to tell apart", () => {
		const close = [star(), body(1, 0, "1", 1, 365), body(2, 1, "1 a", 0.4 / lightSecondsPerAu, 4)], at = later(3);
		expect(hosted(close, port(away(close, 2, at), at))).toEqual([1, "near"]);
	});
	test("stays unknown if two planets fit, or if none does", () => {
		const twins = [star(), body(1, 0, "1", 1, 365), body(4, 0, "2", 1.002, 366)], at = later(0);
		expect(hosted(twins, port(away(twins, 1, at), at))).toBeUndefined();
		expect(hosted(system, port(700, at))).toBeUndefined();
	});
	test("is never a star, which many stations are close to", () => {
		const second = [star(), star({ body_id: 7, name: "Test B", main_star: false, arrival_ls: 5_000 })];
		expect(hosted(second, port(5_000, later(1)))).toBeUndefined();
	});
	test("needs a wider gap if only a distance was reported, and not its time", () => {
		const reported = [star(), body(1, 0, "1", 1, undefined), body(4, 0, "2", 2, undefined)], near = [...reported, body(5, 0, "3", 1.02, undefined)];
		expect(hosted(reported, port(500.4, later(1)))).toEqual([1, "at"]);
		expect(hosted(near, port(499.1, later(1)))).toBeUndefined();
	});
	test("is not worked out for what moves, stands on the ground, was reported, or has no distance or time", () => {
		const at = later(1), there = away(system, 4, at);
		expect(hosted(system, port(there, at))).toEqual([4, "at"]);
		for (const type of ["fleet_carrier", "squadron_carrier", "mega_ship", "settlement", "planetary_port", null]) expect([type, hosted(system, port(there, at, { type }))]).toEqual([type, undefined]);
		expect(hosted(system, port(there, at, { type: "planetary_outpost", name: "Test Colonisation Ship" }))).toBeUndefined();
		expect(hosted(system, port(there, at, { body_id: 1 }))).toBeUndefined();
		expect(hosted(system, port(null, at))).toBeUndefined();
		expect(hosted(system, port(there, null))).toBeUndefined();
	});
	test("does not change the report, and the map has it marked", () => {
		const at = later(1), station = port(away(system, 4, at), at), record = { address: "1", name: "Test", bodies: system, stations: [station, port(null, null, { id: "2" })] };
		const model = readSystem(record);
		expect(model.entries.find(({ name }) => name === "2")!.stations).toEqual([{ ...station, body_id: 4, guess: "at" }]);
		expect(model.freeStations.map(({ id }) => id)).toEqual(["2"]);
		expect(station.body_id).toBeUndefined();
	});
});
