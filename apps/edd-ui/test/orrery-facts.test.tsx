import { expect, test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";
import { bodyFacts, census, className, exactTime, fromNow, gaps, howLong, ringFacts, scanAge, surfaceSignals } from "../src/next/orrery/facts";
import { BodyStrip } from "../src/next/orrery/strip";
import { readSystem, type OrreryRecord, type SystemBody } from "../src/next/orrery/system";
import { singleStar } from "./orrery-fixtures";

const now = Date.parse("2026-03-10T12:00:00Z");
/** A star with one planet that has the given fields. */
const factsOf = (planet: Partial<SystemBody>, kind = "planet") => {
	const model = readSystem({ address: "1", name: "Facts", bodies: [
		{ body_id: 0, kind: "star", name: "Facts" },
		{ body_id: 1, parent_id: 0, kind, name: "Facts 1", ...planet } as SystemBody,
	] });
	const index = model.entries.findIndex(({ name }) => name === "1");
	const facts = bodyFacts(model, index);
	return { facts, value: (label: string) => facts.find(fact => fact.label === label)?.value, title: (label: string) => facts.find(fact => fact.label === label)?.title };
};
const orbit = (days: number, axis = 1) => ({
	semi_major_axis_au: axis, orbital_period_days: days, eccentricity: 0.25, inclination_deg: 0, ascending_node_deg: 0, periapsis_deg: 0,
	mean_anomaly_deg: 0, mean_anomaly_at: "2026-03-01T00:00:00Z",
});

test("a year is in hours, days or years, and says when the body moves backwards", () => {
	const years: [number, string][] = [[0.5, "12 hours"], [1.9, "45.6 hours"], [2, "2 days"], [65.25, "65.3 days"], [999, "999 days"], [1_461, "4 years"], [36_525, "100 years"]];
	for (const [days, said] of years) {
		for (const turn of [1, -1]) {
			const { value, title } = factsOf(orbit(days * turn));
			expect([days, value("Year"), title("Year")]).toEqual([days, said, turn < 0 ? "It moves backwards." : undefined]);
		}
	}
	expect(factsOf({}).value("Year")).toBeUndefined();
});

test("the size of an orbit is in light seconds, or in km for a close one", () => {
	const { value, title } = factsOf(orbit(365, 2));
	expect([value("Orbit"), title("Orbit"), value("Eccentricity")]).toEqual(["998 ls", "Semi-major axis: 2 au, or 299,195,741 km", "0.25"]);
	expect(factsOf(orbit(1, 0.001)).value("Orbit")).toBe("149,598 km");
});

test("each measurement has its unit, and what nobody reported is left out", () => {
	const { facts } = factsOf({
		class: "High metal content world", arrival_ls: 1_250, radius_km: 6_378.1, gravity_g: 1.234, temperature_k: 300.4, atmosphere: "thin_argon", volcanism: "none", landable: true,
		terraforming: "terraforming",
	});
	expect(facts.map(({ label, value }) => `${label}: ${value}`)).toEqual([
		"From arrival: 1,250 ls", "Radius: 6,378 km", "Gravity: 1.23 g", "Temperature: 300 K", "Atmosphere: Thin argon", "Landing: Possible", "Terraforming: Under way",
	]);
	expect(facts.find(({ label }) => label === "Temperature")!.title).toBe("27 °C");
	expect(factsOf({ landable: false, atmosphere: "none", radius_km: 0, temperature_k: 0 }).facts.map(({ label, value }) => `${label}: ${value}`)).toEqual(["Atmosphere: None", "Landing: Not possible"]);
	expect(factsOf({ landable: null, atmosphere: null, radius_km: null, gravity_g: null, arrival_ls: null }).facts).toEqual([]);
	// A star is measured in suns, but a small one in km.
	expect(factsOf({ radius_km: 1_391_400 }, "star").value("Radius")).toBe("2 × the Sun");
	expect(factsOf({ radius_km: 12 }, "star").value("Radius")).toBe("12 km");
	expect(factsOf({ arrival_ls: 0 }, "star").value("From arrival")).toBe("Where ships arrive");
});

test("ages are in days, months or years, with the exact time to look up", () => {
	expect([1, 5, 59, 61, 365, 729, 731, 1_100].map(howLong)).toEqual(["1 day", "5 days", "59 days", "2 months", "12 months", "24 months", "2 years", "3 years"]);
	expect([fromNow(now, now), fromNow(now - 5 * 86_400_000, now), fromNow(now + 5 * 86_400_000, now)]).toEqual(["today", "5 days ago", "in 5 days"]);
	expect(scanAge({ body_id: 1, scanned_at: "2026-03-05T09:30:15Z" } as SystemBody, now)).toEqual({ label: "Scanned", value: "5 days ago", title: "2026-03-05 09:30 UTC" });
	expect(exactTime(now)).toBe("2026-03-10 12:00 UTC");
	for (const scanned_at of [null, undefined, "", "soon", "1970-01-01T00:00:00Z"]) expect(scanAge({ body_id: 1, scanned_at } as SystemBody, now)).toBeUndefined();
});

test("classes have names that people use", () => {
	const names: [Partial<SystemBody>, string][] = [
		[{ kind: "star", class: "K", subclass: 4, luminosity: "V" }, "K4 V star"], [{ kind: "star", class: "neutron_star" }, "Neutron star"], [{ kind: "star", class: "DA", subclass: 2 }, "White dwarf (DA2)"],
		[{ kind: "star", class: "L", subclass: 7 }, "Brown dwarf (L7)"], [{ kind: "star" }, "Star of unknown class"], [{ kind: "planet" }, "Planet of unknown class"],
		[{ kind: "planet", class: "Class IV gas giant" }, "Class IV gas giant"], [{ kind: "planet", class: "Earth-like world" }, "Earth-like world"], [{ kind: "barycenter" }, "Barycenter"],
	];
	for (const [body, name] of names) expect([body, className({ body_id: 1, ...body } as SystemBody)]).toEqual([body, name]);
});

test("rings have their span and hotspots, and signals of a ring are not of the surface", () => {
	const model = readSystem(singleStar);
	const entry = (name: string) => model.entries.find(body => body.name === name)!;
	expect(ringFacts(entry("3"))).toEqual([
		{ name: "Ring 1", kind: "Icy", span: "95,000 to 130,000 km", hotspots: [] },
		{ name: "Ring 2", kind: "Rocky", span: "132,000 to 190,000 km", hotspots: ["Platinum (2)"] },
	]);
	expect(surfaceSignals(entry("3").body)).toEqual({ signals: [], genera: [] });
	expect(surfaceSignals(entry("2 a").body)).toEqual({ signals: ["Biological (3)"], genera: ["Bacterium"] });
});

test("the count of bodies tells planets from moons, and gaps are counted", () => {
	const model = readSystem(singleStar);
	expect(census(model)).toMatch(/^1 star, 4 planets, 4 moons$/);
	const record: OrreryRecord = { ...singleStar, body_count: 1_012, stations: [], known_stations: 7 };
	expect(gaps(model, record)).toEqual(["1,003 of 1,012 bodies not reported yet", "only 0 of 7 stations listed"]);
	expect(gaps(model, { ...singleStar, body_count: 9 })).toEqual([]);
	expect(gaps(model, { ...singleStar, body_count: null })).toEqual([]);
});

test("bodies are in the order of their orbits, whatever the order of their numbers and names", () => {
	const at = (body_id: number, name: string, axis: number | undefined, rest: Partial<SystemBody> = {}) =>
		({ body_id, parent_id: 0, kind: "planet", name: `Order ${name}`, ...axis === undefined ? {} : orbit(100 * axis, axis), ...rest }) as SystemBody;
	const model = readSystem({ address: "1", name: "Order", bodies: [
		{ body_id: 0, kind: "star", name: "Order" }, at(1, "far", 9), at(2, "near", 0.4), at(3, "middle", 3), at(4, "middle b", 0.02, { parent_id: 3 }), at(5, "middle a", 0.01, { parent_id: 3 }),
		// No orbit, but 998 light seconds are 2 au.
		at(6, "by arrival", undefined, { arrival_ls: 998 }), at(7, "unknown", undefined),
	] });
	const names = (indexes: readonly number[]) => indexes.map(index => model.entries[index]!.name);
	expect(names(model.order)).toEqual(["Order", "near", "by arrival", "middle", "middle a", "middle b", "far", "unknown"]);
	const strip = (selected: number) => [...renderToStaticMarkup(<BodyStrip model={model} selected={selected} select={() => {}} />).matchAll(/orr-strip-name">([^<]*)</g)].map(([, name]) => name);
	const planets = ["Order", "near", "by arrival", "middle", "far", "unknown"];
	expect(strip(-1)).toEqual(planets);
	expect(strip(model.entries.findIndex(({ name }) => name === "middle"))).toEqual(planets.toSpliced(4, 0, "middle a", "middle b"));
	expect(renderToStaticMarkup(<BodyStrip model={model} selected={-1} select={() => {}} />)).toContain("<small>2 moons</small>");
});
