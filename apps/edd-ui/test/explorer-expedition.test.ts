import { expect, test } from "bun:test";
import { contains, distance, fuelAt, mergeLeads, parseLead, parsePlace, pointsOf, reach, type Lead, type Place } from "../src/next/explorer/expedition/leads";
import { jumpPrice, leastJumps, planExpedition, type Expedition, type Rules } from "../src/next/explorer/expedition/planner";
import { readForm, usualForm } from "../src/next/explorer/expedition/form";
import { checkRequest, confirmedLeads, readRegion, regionRequests } from "../src/next/explorer/expedition/read";
import { skipText } from "../src/next/explorer/expedition/words";
import { SearchFailure, type SearchRequest } from "../src/next/search-api";
import { random } from "./explorer-fixtures";
import { east, far, fuelStop, north, origin, systemRow, systemsAnswer, type Row } from "./expedition-fixtures";

const rules: Rules = { rangeLy: 20, tankJumps: 4, refuel: "known", back: false, mostJumps: 5, mostStops: 10 };
const leadsOf = (...rows: Row[]) => rows.map(row => parseLead(row)!);
const all = leadsOf(...north, ...east), station = parsePlace(fuelStop)!;
const plan = (change: Partial<Rules> = {}, leads: readonly Lead[] = all, stations: readonly Place[] = [], budget?: number) => planExpedition(origin, leads, stations, { ...rules, ...change }, budget);
const names = ({ itinerary }: Expedition) => itinerary?.legs.map(({ to }) => to.name!.replace("Synthuea ", ""));
const reasons = ({ skipped }: Expedition) => Object.fromEntries(skipped.map(({ lead, reason }) => [lead.name!.replace("Synthuea ", ""), reason]));

test("of two trips with the same number of jumps, the one with more to find per jump comes first", () => {
	const result = plan();
	expect(names(result)).toEqual(["East 1", "East 2", "East 3"]);
	const { itinerary, stopped, missingReturn } = result;
	// 9 + 12 + 14 bodies, 2 planets and 4 footfalls at a quarter each.
	expect(itinerary).toMatchObject({ points: 36.5, jumps: 5, distanceLy: 90, home: { distanceLy: 90, jumps: 5 } });
	expect(itinerary!.legs.map(({ jumps, distanceLy, unverified, sinceFuel }) => [jumps, distanceLy, unverified, sinceFuel])).toEqual([[2, 36, true, 2], [1, 18, false, 1], [2, 36, true, 3]]);
	expect([stopped, missingReturn]).toEqual([false, false]);
	// One by one, the targets in the north take more jumps from there than they have points.
	expect(reasons(result)).toEqual({ "North 1": "poor", "North 2": "poor", "North 3": "poor" });
	// With more to find there, they are only left out because the jumps are used up.
	expect(reasons(plan({}, [...leadsOf(...north.map(row => systemRow(row.address, row.position_ly, { bodies: 9, name: row.name }))), ...all.slice(3).map(lead => ({ ...lead, finds: { ...lead.finds, bodies: 20 } }))])))
		.toEqual({ "North 1": "jumps", "North 2": "jumps", "North 3": "jumps" });
	// With little to find in the east, the north is better: 7 points for 3 jumps.
	const poorEast = leadsOf(...east.map(row => systemRow(row.address, row.position_ly, { bodies: 1, name: row.name })));
	expect(names(plan({}, [...leadsOf(...north), ...poorEast]))).toEqual(["North 1", "North 2", "North 3"]);
});

test("a longer jump range makes room for both trips, and a shorter one for less", () => {
	const both = plan({ rangeLy: 40, mostJumps: 12 });
	expect(both.itinerary!.leads).toHaveLength(6);
	// Two jumps at 20 ly are four at 10, which is a whole tank. The star there fills it again.
	expect(names(plan({ rangeLy: 10 }))).toEqual(["East 1"]);
	expect(names(plan({ rangeLy: 5 }))).toEqual(["North 1"]);
	expect(plan({ rangeLy: 5 }).itinerary!.jumps).toBe(4);
	expect(plan({ rangeLy: 3, mostJumps: 60 }).itinerary).toBeUndefined();
});

test("fuel limits what can be reached, and only a known star or a stated assumption gives any", () => {
	// Without a scoop the tank ends after four jumps.
	const none = plan({ refuel: "none", mostJumps: 20 });
	expect(none.itinerary!.jumps).toBeLessThanOrEqual(4);
	expect(names(none)).toEqual(["East 1", "East 2"]);
	expect(reasons(none)["East 3"]).toBe("fuel");
	expect(skipText(none.skipped.find(({ reason }) => reason === "fuel")!, { ...rules, refuel: "none" })).toBe("One tank does not last that far");
	// With the K star of East 1 known, the same trip goes on. With its class unknown, it does not.
	const unknown = all.map(lead => ({ ...lead, star: undefined }));
	expect(names(plan())).toContain("East 3");
	expect(names(plan({}, unknown))).not.toContain("East 3");
	expect(reasons(plan({}, unknown))["East 3"]).toBe("fuel");
	// Assuming fuel on the way allows it, and the leg says so.
	const assumed = plan({ refuel: "assumed" }, unknown).itinerary!;
	expect(assumed.legs.map(({ assumesFuel }) => assumesFuel)).toEqual([false, false, true]);
	expect(assumed.legs[2].to.name).toBe("Synthuea East 3");
	// One jump has no way on which there could be fuel, so with a tank for one the near target cannot come first.
	const pair = leadsOf(systemRow("7", [15, 0, 0], { bodies: 5, star: null }), systemRow("8", [30, 0, 0], { bodies: 5 }));
	expect(plan({ refuel: "assumed", tankJumps: 1 }, pair).itinerary!.leads.map(({ address }) => address)).toEqual(["8", "7"]);
	expect(plan({ refuel: "assumed", tankJumps: 1 }, pair.map(lead => ({ ...lead, star: undefined }))).itinerary!.leads).toHaveLength(1);
});

test("a known fuel star beside the way is added only where it is needed, and gives no points", () => {
	const lonely = leadsOf(systemRow("90000000501", [108, 0, 0], { bodies: 30, star: null, name: "Synthuea Lonely" }));
	expect(plan({ mostJumps: 20 }, lonely).itinerary).toBeUndefined();
	const { itinerary } = plan({ mostJumps: 20 }, lonely, [station]);
	expect(itinerary!.legs.map(({ kind, jumps, sinceFuel }) => [kind, jumps, sinceFuel])).toEqual([["fuel", 4, 4], ["lead", 2, 2]]);
	expect(itinerary!.points).toBe(30);
	expect(plan({ mostJumps: 20, refuel: "none" }, lonely, [station]).itinerary).toBeUndefined();
	// A star that gives none is no help, and neither is one of an unknown class.
	for (const star of ["L", "TTS", "DA", "neutron_star", undefined]) expect(plan({ mostJumps: 20 }, lonely, [{ ...station, star }]).itinerary).toBeUndefined();
	// Two fuel stops in a row, for a target that takes more than two tanks.
	const chain = [station, { address: "90000000402", position: { x: 144, y: 0, z: 0 }, star: "K" }];
	const farther = leadsOf(systemRow("90000000502", [216, 0, 0], { bodies: 30, star: null, name: "Synthuea Farther" }));
	expect(plan({ mostJumps: 20 }, farther, chain).itinerary!.legs.map(({ kind }) => kind)).toEqual(["fuel", "fuel", "lead"]);
});

test("a trip that has to come back keeps the jumps and the fuel for that, or says that it cannot", () => {
	const back = plan({ back: true, mostJumps: 12 });
	const last = back.itinerary!.legs.at(-1)!;
	expect(last).toMatchObject({ kind: "return", to: origin });
	expect(back.itinerary!.home).toBeUndefined();
	expect(back.itinerary!.jumps).toBeLessThanOrEqual(12);
	// There is no way back from East 3 on one tank, although a trip that ends there is fine.
	expect(names(back)).not.toContain("East 3");
	expect(names(plan({ mostJumps: 12 }))).toContain("East 3");
	// With a fuel star beside it, there is.
	expect(names(plan({ back: true, mostJumps: 20 }, all, [station]))).toContain("East 3");
	// Nothing can be left again: only a trip without a return, which says so.
	const oneWay = plan({ back: true, mostJumps: 12, tankJumps: 2 }, leadsOf(systemRow("9", [40, 0, 0], { bodies: 5, star: "L", name: "Synthuea Trap" })));
	expect(oneWay).toMatchObject({ missingReturn: true, itinerary: { jumps: 2, home: { jumps: 2, distanceLy: 40 } } });
	expect(oneWay.itinerary!.legs.every(({ kind }) => kind !== "return")).toBe(true);
});

test("a target out of reach is skipped with the reason", () => {
	const result = plan({ mostJumps: 12 }, [...all, ...leadsOf(far)]);
	expect(result.skipped[0]).toMatchObject({ lead: { name: "Synthuea Far" }, reason: "far", jumps: 25 });
	expect(skipText(result.skipped[0], { ...rules, mostJumps: 12 })).toBe("Too far: at least 25 jumps, and 12 are allowed");
	const alone = plan({}, leadsOf(far));
	expect(alone.itinerary).toBeUndefined();
	expect(alone.missingReturn).toBe(false);
	expect(plan({}, [])).toEqual({ itinerary: undefined, missingReturn: false, skipped: [], stopped: false });
	// 1 point is not worth a detour of two more jumps.
	const poor = plan({}, [...leadsOf(east[0]), ...leadsOf(systemRow("6", [36, 0, 30], { bodies: 1, name: "Synthuea Aside" }))]);
	expect(reasons(poor)).toEqual({ Aside: "poor" });
	expect(reasons(plan({ mostStops: 1, mostJumps: 12 }, leadsOf(...north)))).toEqual({ "North 2": "stops", "North 3": "poor" });
});

test("equal trips are told apart in the same way, in whatever order the targets come", () => {
	// Four targets around the start, all alike.
	const ring = leadsOf(...([[18, 0, 0], [0, 0, 18], [-18, 0, 0], [0, 0, -18]] as [number, number, number][]).map((at, i) => systemRow(String(90000000600 + i), at, { bodies: 4, name: `Synthuea Ring ${i}` })));
	expect(names(plan({ mostStops: 1 }, ring))).toEqual(["Ring 0"]);
	const next = random(11), usual = plan({ mostJumps: 12 }, [...ring, ...all], [station]), first = plan({ mostStops: 3 }, ring);
	for (let i = 0; i < 12; i++) {
		const mixed = <T>(list: readonly T[]) => list.map(item => ({ item, at: next() })).sort((a, b) => a.at - b.at).map(({ item }) => item);
		expect(plan({ mostStops: 3 }, mixed(ring))).toEqual(first);
		expect(plan({ mostJumps: 12 }, mixed([...ring, ...all]), [station])).toEqual(usual);
	}
	// Addresses are longer than a number is exact for. The shorter one is the smaller one.
	const close = leadsOf(systemRow("9007199254740993", [18, 0, 0], { bodies: 4 }), systemRow("9007199254740992", [-18, 0, 0], { bodies: 4 }), systemRow("10000000000000000", [0, 0, 18], { bodies: 4 }));
	expect(plan({ mostStops: 1 }, close).itinerary!.leads[0].address).toBe("9007199254740992");
});

test("the search stops at its budget, says so and calls nothing unreachable that it did not try", () => {
	const next = random(5);
	const many = leadsOf(...Array.from({ length: 200 }, (_, i) => systemRow(String(91000000000 + i), [next() * 200, 0, next() * 200], { bodies: 1 + Math.floor(next() * 20) })));
	const whole = plan({ mostJumps: 40 }, many), part = plan({ mostJumps: 40 }, many, [], 3000);
	expect(whole.stopped).toBe(false);
	expect(part.stopped).toBe(true);
	expect(part.itinerary!.points - part.itinerary!.jumps * jumpPrice).toBeLessThan(whole.itinerary!.points - whole.itinerary!.jumps * jumpPrice);
	const nothing = plan({ mostJumps: 40 }, many, [], 1);
	expect(nothing.stopped).toBe(true);
	expect(new Set(nothing.skipped.map(({ reason }) => reason)).has("unchecked")).toBe(true);
	expect(plan({ mostJumps: 40 }, many, [], 3000)).toEqual(part);
});

test("on small regions the trip is the best one that there is", () => {
	const next = random(21), net = (points: number, jumps: number) => points - jumpPrice * jumps;
	for (let round = 0; round < 60; round++) {
		const leads = leadsOf(...Array.from({ length: 6 }, (_, i) => systemRow(String(92000000000 + i), [next() * 90 - 45, 0, next() * 90 - 45],
			{ bodies: 1 + Math.floor(next() * 6), star: (["K", "L", null] as const)[Math.floor(next() * 3)] })));
		const back = round % 2 > 0, limits = { ...rules, back, mostJumps: 9, mostStops: 4 };
		let best = -Infinity;
		const go = (at: Place, since: number, jumps: number, points: number, left: readonly Lead[], stops: number) => {
			if (stops) {
				const home = leastJumps(distance(at.position, origin.position), limits.rangeLy);
				if (!back) best = Math.max(best, net(points, jumps));
				else if (jumps + home <= limits.mostJumps && since + home <= limits.tankJumps) best = Math.max(best, net(points, jumps + home));
			}
			if (stops === limits.mostStops) return;
			for (const lead of left) {
				const more = leastJumps(distance(at.position, lead.position), limits.rangeLy);
				if (since + more > limits.tankJumps || jumps + more > limits.mostJumps) continue;
				go(lead, fuelAt(lead) === "yes" ? 0 : since + more, jumps + more, points + pointsOf(lead.finds), left.filter(other => other !== lead), stops + 1);
			}
		};
		go(origin, 0, 0, 0, leads, 0);
		const { itinerary, missingReturn } = planExpedition(origin, leads, [], limits);
		expect(itinerary && !missingReturn ? net(itinerary.points, itinerary.jumps) : -Infinity).toBeCloseTo(best, 6);
	}
});

test("jumps are lower bounds for a straight line, and only one jump is within reach by distance alone", () => {
	expect([0, 0.001, 0.5, 20, 20.0001, 40, 41].map(ly => leastJumps(ly, 20))).toEqual([0, 0, 1, 1, 2, 2, 3]);
	const { legs } = plan({ mostJumps: 12 }).itinerary!;
	for (const { unverified, jumps } of legs) expect(unverified).toBe(jumps > 1);
});

test("rows give a target only with a real position and address, and two reads of one system are not added up", () => {
	expect(parseLead(north[0])).toMatchObject({ address: "90000000101", position: { x: 0, y: 0, z: 18 }, star: "M", finds: { bodies: 2, noTotal: false } });
	for (const broken of [null, {}, { ...north[0], position_ly: null }, { ...north[0], position_ly: [1, 2] }, { ...north[0], position_ly: [1, 2, "3"] }, { ...north[0], address: 5 }, { ...north[0], address: "x" }]) expect(parseLead(broken)).toBeUndefined();
	expect(parseLead(systemRow("5", [0, 0, 0], { undated: true, star: null }))).toMatchObject({ star: undefined, seenAt: undefined, finds: { noTotal: true, bodies: 0 } });
	const [catalog, survey] = [parseLead(east[0])!, parseLead({ ...east[0], catalog: undefined, survey: { unmapped: 2, footfalls: 1, oldest_claim: "2026-10-01T00:00:00Z" } })!];
	const [merged, ...others] = mergeLeads([survey, catalog]);
	expect(others).toEqual([]);
	expect(merged.finds).toEqual({ bodies: 9, noTotal: false, details: 0, unmapped: 2, footfalls: 1 });
});

test("an area without a verified star has a nearest and a farthest distance, and never one of its middle", () => {
	const cube = { low: [15, -25, 15], high: [95, 55, 95] } as const;
	const { least, most } = reach(cube, origin.position);
	expect(least).toBeCloseTo(Math.hypot(15, 15), 6);
	expect(most).toBeCloseTo(Math.hypot(95, 55, 95), 6);
	expect(reach(cube, { x: 55, y: 15, z: 55 }).least).toBe(0);
	expect(contains(cube, { x: 95, y: 0, z: 20 })).toBe(false);
	expect(contains(cube, { x: 15, y: 0, z: 20 })).toBe(true);
});

const area = { low: [-65, -25, -65], high: [95, 55, 95] } as const;
const signal = new AbortController().signal;
test("a region is read with four bounded searches, one after the other, from its point nearest to the start", async () => {
	const start = { x: -200, y: 0, z: 0 }, asked: SearchRequest[] = [];
	let running = 0;
	const region = await readRegion(area, start, async request => {
		expect(++running).toBe(1);
		asked.push(request);
		await Bun.sleep(1);
		running--;
		return systemsAnswer(request.body!, [...north, ...east, fuelStop, far]);
	}, signal);
	expect(asked).toEqual(regionRequests(area, start).requests);
	expect(asked).toHaveLength(4);
	for (const { path, body } of asked) {
		expect(path).toBe("/v1/dashboard/search/galaxy/systems");
		expect(body).toMatchObject({ center: [-65, 0, 0], limit: 100 });
	}
	// The one 500 ly away is outside. Nobody has to survey the fuel star.
	expect(region.leads.map(({ address }) => address).sort()).toEqual([...north, ...east].map(({ address }) => address).sort());
	expect(region.stations.map(({ name }) => name)).toContain("Synthuea Lantern");
	expect(region.coverage.every(({ complete }) => complete)).toBe(true);
});

test("a search that fails, is busy or is cut off is named, and what the others found stays", async () => {
	let calls = 0;
	const region = await readRegion(area, origin.position, async request => {
		calls++;
		const filter = request.body!.filter as { catalog?: string[]; survey?: string; star_classes?: string[] };
		if (filter.catalog?.[0] === "missing_bodies" && calls === 1) throw new SearchFailure("busy");
		if (filter.survey) throw new SearchFailure("timeout");
		if (filter.star_classes) return { rows: Array.from({ length: 100 }, (_, i) => systemRow(String(93000000000 + i), [0, 0, i / 10])), search_complete: false, searched_radius_ly: 200 };
		return systemsAnswer(request.body!);
	}, signal, 1);
	expect(calls).toBe(5);
	expect(region.leads.length).toBe(6);
	expect(region.coverage.map(({ kind, complete, failed }) => [kind, complete, failed])).toEqual([["gaps", true, undefined], ["undated", true, undefined], ["surface", false, "timeout"], ["fuel", false, undefined]]);
	expect(region.coverage[3].readLy).toBeCloseTo(9.9, 5);
	// Without any answer about targets there is nothing to plan, and a refusal ends it at once.
	const failing = (reason: "timeout" | "unauthorized") => {
		let asked = 0;
		return { run: async () => { asked++; throw new SearchFailure(reason); }, asked: () => asked };
	};
	const timeout = failing("timeout"), refused = failing("unauthorized");
	await expect(readRegion(area, origin.position, timeout.run, signal, 1)).rejects.toMatchObject({ reason: "timeout" });
	await expect(readRegion(area, origin.position, refused.run, signal, 1)).rejects.toMatchObject({ reason: "unauthorized" });
	expect(refused.asked()).toBe(1);
});

test("a candidate name counts only once the catalog has its address with a position", () => {
	const asked = ["90000000701", "90000000702", "90000000703"];
	expect(checkRequest(asked)).toEqual({ path: "/v1/dashboard/search/galaxy/read-systems", body: { systems: asked } });
	const { catalog: _, ...row } = systemRow("90000000701", [30, 0, 0], { undated: true, star: null });
	const other = systemRow("90000000999", [31, 0, 0]);
	const found = confirmedLeads({ systems: [row, null, { ...row, address: "90000000703", position_ly: null }, other] }, asked);
	expect(found).toMatchObject([{ address: "90000000701", position: { x: 30, y: 0, z: 0 }, finds: { noTotal: true } }]);
	expect(confirmedLeads({ systems: [null, null, null] }, asked)).toEqual([]);
	expect(confirmedLeads(null, asked)).toEqual([]);
});

test("the form takes numbers in their limits, and has no jump range of its own", () => {
	expect(readForm(usualForm)).toEqual({ problems: { range: "Enter a jump range." } });
	expect(readForm({ ...usualForm, range: "34.5" })).toEqual({ rules: { rangeLy: 34.5, tankJumps: 4, refuel: "known", back: false, mostJumps: 60, mostStops: 10 } });
	expect(readForm({ range: "0", tank: "2.5", refuel: "none", back: true, jumps: "9999", stops: "x" })).toEqual({ problems: {
		range: "Enter a number from 1 to 500.", tank: "Enter a whole number from 1 to 100.", jumps: "Enter a whole number from 1 to 500.", stops: "Enter a whole number from 1 to 20.",
	} });
});
