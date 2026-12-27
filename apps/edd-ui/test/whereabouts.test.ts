/** Which ports are in space and which on the ground, and the words for them. */
import { expect, test } from "bun:test";
import { groupOf, portKind, portLook, portNoun } from "../src/next/places/names";
import { coordinates, isOnGround, placeWord, portCount, whereIs, type Placed } from "../src/next/places/whereabouts";

const typed = (type: string | null, rest: Placed = {}) => ({ type, name: "Test Halt", ...rest });

test("a port is in space or on the ground by its type, or by reports from the ground", () => {
	for (const type of ["coriolis", "orbis", "ocellus", "dodec", "asteroid_base", "outpost", "mega_ship", "fleet_carrier", "squadron_carrier", "space_construction_depot"]) expect([type, whereIs(typed(type, { body_id: 3 }))]).toEqual([type, "space"]);
	for (const type of ["planetary_port", "planetary_outpost", "settlement", "surface_settlement", "dockable_planet_station", "planetary_construction_depot"]) expect([type, whereIs(typed(type))]).toEqual([type, "ground"]);
	expect(whereIs(typed(null, { body_id: 15 }))).toBe("ground");
	expect(whereIs(typed(null, { latitude_deg: 0 }))).toBe("ground");
	// Without such a report, nobody knows.
	for (const type of [null, "construction_depot", "something_new"]) expect([type, whereIs(typed(type))]).toEqual([type, undefined]);
	// Ships that the game calls outposts on the ground.
	for (const name of ["System Colonisation Ship", "$EXT_PANEL_ColonisationShip; Test", "Stronghold Carrier"]) expect([name, whereIs({ type: "planetary_outpost", name, body_id: 3 })]).toEqual([name, "space"]);
});

test("each kind has its own word, group and picture", () => {
	const all = [typed("dodec"), typed("planetary_port"), typed("settlement"), typed(null, { body_id: 1 }), typed("fleet_carrier"), { type: "planetary_outpost", name: "Stronghold Carrier" }, typed("planetary_construction_depot"), typed(null)];
	expect(all.map(portKind)).toEqual(["Dodec starport", "Surface port", "Settlement", "Port or settlement", "Fleet carrier", "Ship", "Surface construction site", "Kind unknown"]);
	expect(all.map(groupOf)).toEqual(["stations", "surface", "settlements", "ground", "ships", "ships", "building", "other"]);
	expect(all.map(portNoun)).toEqual(["station", "port", "settlement", "port", "carrier", "ship", "port", "port"]);
	expect(all.map(portLook)).toEqual(["dodec", "planetary_port", "settlement", "planetary_port", "fleet_carrier", "mega_ship", "planetary_construction_depot", undefined]);
});

test("a count keeps the two apart, and says ports where somebody doesn't know", () => {
	const space = typed("orbis"), ground = typed("settlement");
	expect([[space], [space, space], [ground], [ground, ground], [space, ground, ground], [space, typed(null)], [typed(null)]].map(portCount)).toEqual([
		"1 station", "2 stations", "1 port or settlement", "2 ports and settlements", "1 station and 2 on the surface", "2 ports", "1 port",
	]);
	expect([space, ground, { ...space, guess: "near" as const }].map(placeWord)).toEqual(["at", "on", "near"]);
	expect([space, ground].map(isOnGround)).toEqual([false, true]);
});

test("coordinates are only there if both were reported, also at 0", () => {
	expect(coordinates({ latitude_deg: 0, longitude_deg: -12.345678 })).toBe("0, -12.3457");
	expect(coordinates({ latitude_deg: 4 })).toBeUndefined();
});
