import { expect, test } from "bun:test";
import { parseExact } from "../src/next/feeds";
import { homeCamera } from "../src/next/explorer/camera";
import { drawOverlay } from "../src/next/explorer/overlay";
import { parseTargets, shortBodyName, targetLimit, targetRequest, targetsPath } from "../src/next/explorer/targets";

const row = (fields: Record<string, unknown>) => ({
	system_address: "1001", system_name: "Fixture Reach", body_id: "3", body_name: "Fixture Reach 3", coords: [10, -2, 30], distance_ly: 12.5,
	sub_type: "Rocky body", distance_to_arrival_ls: 412.4, observed_at: "2026-12-10T00:00:00Z", ...fields,
});

test("a request names the kind and radius, and a center only when one is chosen", () => {
	expect(targetRequest("first_footfall", 500)).toEqual({ path: targetsPath, body: { kind: "first_footfall", radius_ly: 500, limit: targetLimit } });
	expect(targetRequest("value", 100, { x: 1.5, y: -2, z: 3 }).body).toEqual({ kind: "value", radius_ly: 100, limit: targetLimit, center: [1.5, -2, 3] });
});

test("bodies are grouped under their system in the order the API returned them", () => {
	const answer = parseTargets({
		results: [
			row({}),
			row({ system_address: "1002", system_name: null, body_id: "1", body_name: null, coords: [40, 0, 50], distance_ly: 30 }),
			row({ body_id: "7", body_name: "Fixture Reach 7 a", observed_at: null, distance_to_arrival_ls: null }),
		],
		search_complete: true, searched_radius_ly: 500, limitations: ["Only bodies in recent public scans.", 7],
	}, "first_footfall");
	expect(answer.systems).toEqual([
		{
			address: "1001", name: "Fixture Reach", position: { x: 10, y: -2, z: 30 }, distanceLy: 12.5, bodies: [
				{ id: "3", name: "3", subType: "Rocky body", arrivalLs: 412.4, observedAt: "2026-12-10T00:00:00Z", fact: "No footfall reported" },
				{ id: "7", name: "7 a", subType: "Rocky body", arrivalLs: undefined, observedAt: undefined, fact: "No footfall reported" },
			],
		},
		{
			address: "1002", name: undefined, position: { x: 40, y: 0, z: 50 }, distanceLy: 30, bodies: [
				{ id: "1", name: undefined, subType: "Rocky body", arrivalLs: 412.4, observedAt: "2026-12-10T00:00:00Z", fact: "No footfall reported" },
			],
		},
	]);
	expect([answer.bodies, answer.complete, answer.searchedRadiusLy, answer.commander]).toEqual([3, true, 500, undefined]);
	expect(answer.limitations).toEqual(["Only bodies in recent public scans."]);
});

test("each kind says what makes a body a match", () => {
	const facts = (kind: Parameters<typeof parseTargets>[1], fields: Record<string, unknown>) =>
		parseTargets({ results: [row(fields)] }, kind).systems[0].bodies[0].fact;
	expect(facts("value", { est_value_mapped: 1_234_567.4, terraform_state: "Terraformable" })).toBe("About 1,234,567 cr mapped · Terraformable");
	expect(facts("value", { est_value_mapped: null })).toBe("Value unknown");
	expect(facts("biology", { biological_count: 3, genus_names: ["Stratum", "Bacterium"], confirmation: "dss" })).toBe("3 biological signals · Stratum, Bacterium");
	expect(facts("biology", { biological_count: 1, genus_names: [], confirmation: "fss_only" })).toBe("1 biological signal · genera not reported");
	expect(facts("biology", {})).toBe("Biological signals · genera not reported");
});

test("rows that cannot be placed are dropped, and 64-bit addresses stay exact", () => {
	const payload = parseExact(`{"results":[
		{"system_address":18446744073709551615,"body_id":"2","coords":[1,2,3],"distance_ly":4},
		{"system_address":"0","body_id":"1","coords":[1,2,3]},
		{"system_address":"12","body_id":"1","coords":[1,2]},
		{"system_address":"13","body_id":"1","coords":[1,null,3]},
		{"system_address":"14","body_id":"1","coords":[1,2,300000]},
		{"system_address":15,"body_id":"1","coords":[1,2,3]},
		"junk"
	],"search_complete":false,"searched_radius_ly":null}`, new Set(["system_address"]));
	const answer = parseTargets(payload, "value");
	expect(answer.systems.map(system => system.address)).toEqual(["18446744073709551615", "15"]);
	expect([answer.bodies, answer.complete, answer.searchedRadiusLy]).toEqual([2, false, undefined]);
	for (const junk of [undefined, null, [], "text", { results: "none" }]) expect(parseTargets(junk, "value").systems).toEqual([]);
});

test("an answer measured from the commander says where that was", () => {
	const context = (fields: Record<string, unknown>) => parseTargets({ results: [], center_context: fields }, "value").commander;
	expect(context({ kind: "last_confirmed_commander", transport_gap: true, location: { system_name: "Fixture Deep", observation: { observed_at: "2026-12-12T00:00:00Z" } } }))
		.toEqual({ system: "Fixture Deep", observedAt: "2026-12-12T00:00:00Z", gap: true });
	expect(context({ kind: "last_confirmed_commander" })).toEqual({ system: undefined, observedAt: undefined, gap: false });
	expect(context({ kind: "explicit" })).toBeUndefined();
});

test("a body's name drops its system's name", () => {
	expect(shortBodyName("Fixture Reach AB 2 c", "fixture reach")).toBe("AB 2 c");
	expect(shortBodyName("Fixture Reach", "Fixture Reach")).toBe("Fixture Reach");
	expect(shortBodyName("Moon of Elsewhere", "Fixture Reach")).toBe("Moon of Elsewhere");
	expect(shortBodyName(undefined, "Fixture Reach")).toBeUndefined();
});

test("the map numbers each target in view, with the nearest drawn last", () => {
	const labels: string[] = [];
	const ignore = () => {};
	const context = new Proxy({ fillText: (text: string) => labels.push(text), measureText: () => ({ width: 10 }) } as Record<string, unknown>, {
		get: (target, key: string) => target[key] ?? ignore,
		set: () => true,
	}) as unknown as CanvasRenderingContext2D;
	const viewport = { width: 800, height: 600 };
	const camera = { ...homeCamera({ root: { x0: -500, z0: -500, edgeLy: 1000 } }, viewport, "2d"), target: { x: 0, y: 0, z: 0 } };
	drawOverlay(context, {
		camera, viewport, dpr: 1, landmarks: [],
		targets: [
			{ position: { x: 10, y: 0, z: 20 }, label: "1" },
			{ position: { x: 90_000, y: 0, z: 0 }, label: "2" },
			{ position: { x: -40, y: 5, z: 60 }, label: "3" },
		],
		colors: { text: "#fff", halo: "#000", grid: "#111", marker: "#ff0", box: "#0ff" },
	});
	expect(labels).toEqual(["3", "1"]);
});
