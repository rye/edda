import { expect, test } from "bun:test";
import { bodiesPath } from "../src/next/bodies";
import { homeCamera, project, projection } from "../src/next/explorer/camera";
import { drawOverlay, landmarks, pickMark, pressReach, sides } from "../src/next/explorer/overlay";
import { parseTargets, shortBodyName, targetDraft, targetKinds, targetLimit, targetRequest } from "../src/next/explorer/targets";
import { decodeSearch, encodeSearch } from "../src/next/search-fields";
import { modes } from "../src/next/search-modes";

const at = (address: unknown, name: string | null, position_ly: unknown) => ({ address, name, position_ly });
const row = (fields: Record<string, unknown>) => ({
	system: at("1001", "Fixture Reach", [10, -2, 30]), distance_ly: 12.5, body_id: 3, name: "Fixture Reach 3", class: "rocky_body", arrival_ls: 412.4,
	claims: { footfall: false, observed_at: "2026-12-10T00:00:00Z" }, scanned_at: "2026-12-09T00:00:00Z",
	signals_at: "2026-12-07T00:00:00Z", genera_at: "2026-12-08T00:00:00Z", ...fields,
});

const kind = (id: string) => targetKinds.find(kind => kind.id === id)!;
const request = (id: string, choices = {}, center?: { x: number; y: number; z: number }) => targetRequest(kind(id), targetDraft(kind(id), 500, choices), center);
const parsed = (payload: unknown, id: string, choices = {}) => parseTargets(payload, kind(id), targetDraft(kind(id), 500, choices));
const near = { radius_ly: 500, limit: targetLimit };

test("every kind of target is a search of the Search page, and names a center only when one is chosen", () => {
	expect(request("first_footfall")).toEqual({ path: bodiesPath, body: { filter: { no_footfall: true }, ...near } });
	expect(request("biology").body!.filter).toEqual({ signals: [{ name: "biological" }] });
	expect(request("value", {}, { x: 1.5, y: -2, z: 3 }).body).toEqual({ filter: { min_value_cr: 0, order: "distance" }, ...near, center: [1.5, -2, 3] });
	expect(request("hotspot").body!.filter).toEqual({ signals: [{ name: "platinum" }] });
	expect(request("hotspot", { mineral: "painite", material: "tin" }).body!.filter).toEqual({ signals: [{ name: "painite" }] });
	expect(request("farm", { material: "tellurium" })).toEqual({
		path: "/v1/dashboard/search/galaxy/materials", body: { ...near, filter: { materials: [{ name: "tellurium" }], farming: true, farming_order: "distance" } },
	});
	const station = (id: string, choices?: object) => {
		const { path, body } = request(id, choices);
		expect(path).toBe("/v1/dashboard/search/galaxy/stations");
		return body!.filter as object;
	};
	const services = (...services: string[]) => ({ services, include_carriers: false });
	expect(station("cartographics")).toEqual(services("Universal Cartographics"));
	expect(station("genomics")).toEqual(services("Vista Genomics"));
	expect(station("broker", { min_pad: "medium" })).toEqual({ ...services("Technology Broker"), min_pad: "medium" });
	expect(station("factors")).toEqual(services("Interstellar Factors"));
	for (const material of ["raw", "manufactured", "encoded"]) expect(station(`trader-${material}`)).toEqual({ material_trader: material, include_carriers: false });
	// Whatever pad another kind was asked for, this one is about large ones.
	expect(station("repair", { min_pad: "small" })).toEqual({ ...services("Refuel", "Repair"), min_pad: "large" });
});

test("the link to the Search page opens the same search", () => {
	for (const kind of targetKinds) {
		const draft = targetDraft(kind, 2000, { min_pad: "medium", material: "tin", mineral: "tritium" }, "1001");
		const { mode, draft: opened, invalid } = decodeSearch(modes, encodeSearch(kind.mode, draft));
		expect([mode.id, invalid]).toEqual([kind.mode.id, {}]);
		expect(opened).toEqual(draft);
		for (const key of kind.asks) expect(mode.fields.find(field => field.key === key)?.kind).toBe("choice");
	}
	expect(new Set(targetKinds.map(({ id }) => id)).size).toBe(targetKinds.length);
});

test("bodies are grouped under their system in the order the API returned them", () => {
	const answer = parsed({
		rows: [
			row({}),
			row({ system: at("1002", null, [40, 0, 50]), body_id: 1, name: null, distance_ly: 30 }),
			row({ body_id: 7, name: "Fixture Reach 7 a", claims: null, arrival_ls: null }),
		],
		search_complete: true, searched_radius_ly: 500,
	}, "first_footfall");
	expect(answer.systems.map(({ places, ...system }) => ({ ...system, places: places.map(({ name, place, facts, observedAt }) => [name, place.place, facts.join(" · "), observedAt]) }))).toEqual([
		{
			address: "1001", name: "Fixture Reach", position: { x: 10, y: -2, z: 30 }, distanceLy: 12.5, places: [
				["3", "body-1001-3", "Rocky body · 412 ls · No footfall reported", "2026-12-10T00:00:00Z"],
				["7 a", "body-1001-7", "Rocky body · No footfall reported", undefined],
			],
		},
		{
			address: "1002", name: undefined, position: { x: 40, y: 0, z: 50 }, distanceLy: 30, places: [["Body 1", "body-1002-1", "Rocky body · 412 ls · No footfall reported", "2026-12-10T00:00:00Z"]],
		},
	]);
	expect([answer.found, answer.farms, answer.complete, answer.searchedRadiusLy, answer.commander]).toEqual([3, 0, true, 500, undefined]);
});

test("each kind says what makes a body a match, and when that was reported", () => {
	const body = (kind: string, fields: Record<string, unknown>) => {
		const { facts, observedAt } = parsed({ rows: [row({ class: null, arrival_ls: null, ...fields })] }, kind).systems[0].places[0];
		return { fact: facts.join(" · "), observedAt };
	};
	const signal = (name: string, count: number | null = null, ring: number | null = null) => ({ name, count, ring });
	expect(body("value", { value_cr: 1_234_567, terraforming: "terraformable" }).fact).toBe("About 1,234,567 cr mapped · Terraformable");
	expect(body("value", { value_cr: 400_000, terraforming: "none" }).fact).toBe("About 400,000 cr mapped");
	expect(body("value", { value_cr: null }).fact).toBe("Value unknown");
	expect(body("biology", { signals: [signal("biological", 3), signal("geological", 2), signal("brain_trees"), signal("bacterium"), signal("platinum", null, 1)] }).fact)
		.toBe("3 biological signals · Brain trees, Bacterium");
	expect(body("biology", { signals: [signal("biological", 1)] }).fact).toBe("1 biological signal · genera not reported");
	expect(body("biology", { signals: null }).fact).toBe("Biological signals · genera not reported");
	expect(body("hotspot", {
		rings: [{ ordinal: 1, name: "Fixture Reach 3 A Ring", class: "metallic" }], signals: [signal("platinum", 2, 1), signal("painite", 3, 1), signal("platinum", 1, 2), signal("platinum", null, 3)],
	}).fact).toBe("2 platinum hotspots in A Ring (metallic) · 1 platinum hotspot in B Ring · Platinum hotspots in C Ring");
	const farming = (fields: object) => body("farm", { farming: { surface_percent: 4.44, geological_sites: "reported", ...fields } }).fact;
	expect(farming({})).toBe("4.4% selenium · geological sites reported");
	expect(farming({ surface_percent: null, geological_sites: "unknown" })).toBe("Share of selenium unknown · no report about geological sites");
	expect(farming({ geological_sites: "none_reported" })).toBe("4.4% selenium · no geological sites reported");
	expect(["first_footfall", "value", "biology", "farm"].map(kind => body(kind, {}).observedAt))
		.toEqual(["2026-12-10T00:00:00Z", "2026-12-09T00:00:00Z", "2026-12-08T00:00:00Z", "2026-12-09T00:00:00Z"]);
	// The body's own time is about its surface. The older of two rings counts, and one without a time leaves it unknown.
	const mined = (...times: (string | undefined)[]) => body("hotspot", {
		signals_at: "2026-12-07T00:00:00Z", rings: times.map((signals_at, index) => ({ ordinal: index + 1, signals_at })), signals: [...times.map((_, index) => signal("platinum", 1, index + 1)), signal("painite", 1, 9)],
	}).observedAt;
	expect([mined("2026-12-02T00:00:00Z"), mined("2026-12-02T00:00:00Z", "2026-11-02T00:00:00Z"), mined("2026-12-02T00:00:00Z", undefined)]).toEqual(["2026-12-02T00:00:00Z", "2026-11-02T00:00:00Z", undefined]);
	expect(body("biology", { genera_at: null }).observedAt).toBe("2026-12-07T00:00:00Z");
});

test("a station keeps what is unknown about it apart from what it lacks", () => {
	const station = (fields: object) => parsed({ rows: [{
		id: "3700000001", name: "Fixture Port", type: "coriolis", system: at("1001", "Fixture Reach", [10, -2, 30]), distance_ly: 12.5, arrival_ls: 412.4,
		pads: { small: 4, medium: 6, large: 8 }, largest_pad: "large", updated_at: "2026-12-10T00:00:00Z", docked_at: "2026-12-06T00:00:00Z", ...fields,
	}] }, "trader-raw").systems[0].places[0];
	expect(station({})).toEqual({
		place: { place: "station-3700000001", name: "Fixture Port", system_address: "1001", system_name: "Fixture Reach", position: [10, -2, 30] },
		name: "Fixture Port", station: "3700000001", facts: ["Coriolis starport", "412 ls", "large pad"], seen: "services reported", observedAt: "2026-12-06T00:00:00Z",
	});
	expect(station({ pads: { small: null, medium: null, large: null } }).facts.at(-1)).toBe("large pad, going by its type");
	expect(station({ type: null, arrival_ls: null, pads: { small: null, medium: null, large: null }, largest_pad: null, docked_at: null }))
		.toMatchObject({ facts: ["Kind unknown", "distance from the star unknown", "pads unknown"], observedAt: undefined });
});

test("farms that players reported come first, and one in the results is one place with both reports", () => {
	const farm = (system: string, body: string, address: string | null, position_ly: number[] | null) => ({
		evidence: "documented_farm", system_address: address, position_ly, distance_ly: address && 80, farm: { material: "selenium", system, body, method: "Brain tree patch", coordinates: null, source: {} },
	});
	const answer = parsed({
		rows: [row({ farming: { surface_percent: 4, geological_sites: "reported" } }), row({ system: at("1003", "Fixture Far", [0, 0, 80]), distance_ly: 80, body_id: 9, name: "Fixture Far 9" })],
		documented_farms: [farm("Fixture Deep", "Fixture Deep 2 a", "1002", [0, 80, 0]), farm("Fixture Far", "Fixture Far 9", "1003", [0, 0, 80]), farm("Fixture Lost", "Fixture Lost 1", null, null)],
	}, "farm");
	expect(answer.systems.map(({ name, places }) => [name, places.map(({ name, place, farm, observedAt }) => [name, place.place, farm?.method, observedAt])])).toEqual([
		// Nobody says which body ID a farm has, so only its system can be kept until a scan tells.
		["Fixture Deep", [["2 a", "system-1002", "Brain tree patch", undefined]]],
		["Fixture Far", [["9", "body-1003-9", "Brain tree patch", "2026-12-09T00:00:00Z"]]],
		["Fixture Reach", [["3", "body-1001-3", undefined, "2026-12-09T00:00:00Z"]]],
	]);
	expect([answer.farms, answer.found, answer.unplaced.map(({ body }) => body), answer.farmsComplete]).toEqual([2, 2, ["Fixture Lost 1"], true]);
	expect(parsed({ rows: [], documented_farms: [], farm_lookup_complete: false }, "farm").farmsComplete).toBe(false);
});

test("rows that cannot be placed are dropped, and 64-bit addresses stay exact", () => {
	const place = (address: unknown, position: unknown) => ({ system: at(address, null, position), body_id: 1 });
	const answer = parsed({
		rows: [
			{ ...place("18446744073709551615", [1, 2, 3]), distance_ly: 4 },
			place("0", [1, 2, 3]), place("12", [1, 2]), place("13", [1, null, 3]), place("14", [1, 2, 300_000]), place(15, [1, 2, 3]), place("16", [1, 2, 3]),
		],
		search_complete: false, searched_radius_ly: null,
	}, "value");
	expect(answer.systems.map(system => system.address)).toEqual(["18446744073709551615", "16"]);
	expect([answer.found, answer.complete, answer.searchedRadiusLy]).toEqual([2, false, undefined]);
	for (const junk of [undefined, null, [], "text", { rows: "none" }]) expect(parsed(junk, "value").systems).toEqual([]);
});

test("an answer measured from the commander says where that was", () => {
	const context = (fields: Record<string, unknown>) => parsed({ rows: [], center_context: fields }, "value").commander;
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

test("the map numbers each target in view, reserving space for the nearest first", () => {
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
	expect(labels).toEqual(["1", "3"]);
});

test("3D keeps every clustered target number at its original offset", () => {
	const viewport = { width: 390, height: 500 };
	const camera = homeCamera({ root: { x0: -195, z0: -195, edgeLy: 390 } }, viewport, "3d");
	const labels: [string, number, number][] = [];
	const ctx = new Proxy({
		fillText: (text: string, x: number, y: number) => labels.push([text, Math.round(x), Math.round(y)]),
		measureText: () => ({ width: 12 }),
	} as Record<string, unknown>, { get: (target, key: string) => target[key] ?? (() => {}) }) as unknown as CanvasRenderingContext2D;
	drawOverlay(ctx, {
		camera, viewport, dpr: 1, landmarks: [{ position: camera.target, name: "Sol" }],
		targets: Array.from({ length: 20 }, (_, i) => ({ position: camera.target, label: String(i + 1) })),
		colors: { text: "#fff", halo: "#000", grid: "#111", marker: "#ff0", box: "#0ff" },
	});
	expect(labels).toEqual([["Sol", 202, 244], ...Array.from({ length: 20 }, (_, i): [string, number, number] => [String(20 - i), 204, 244])]);
});

test("collocated commander and selection keep separate labels at the phone edge", () => {
	const viewport = { width: 390, height: 500 };
	const camera = homeCamera({ root: { x0: -195, z0: -195, edgeLy: 390 } }, viewport);
	const position = { x: 194, y: 0, z: 194 };
	const labels: { text: string; x: number; y: number }[] = [];
	const ctx = new Proxy({
		fillText: (text: string, x: number, y: number) => labels.push({ text, x, y }),
		measureText: (text: string) => ({ width: 7 * text.length }),
	} as Record<string, unknown>, { get: (target, key: string) => target[key] ?? (() => {}) }) as unknown as CanvasRenderingContext2D;
	drawOverlay(ctx, {
		camera, viewport, dpr: 2, selected: { position, label: "Selected" },
		landmarks: [{ position, name: "Sol" }, { position, name: "Commander", priority: true }],
		targets: Array.from({ length: 50 }, (_, i) => ({ position, label: String(i + 1) })),
		colors: { text: "#fff", halo: "#000", grid: "#111", marker: "#ff0", box: "#0ff" },
	});
	for (let n = 1; n <= 50; n++) expect(labels.map(l => l.text)).toContain(String(n));
	expect(labels.map(l => l.text)).toContain("Selected");
	expect(labels.map(l => l.text)).toContain("Commander");
	for (const a of labels) for (const b of labels) if (a !== b && Math.abs(a.y - b.y) < 18) {
		expect(a.x + 7 * a.text.length < b.x || b.x + 7 * b.text.length < a.x).toBe(true);
	}
});

test("a long name stays beside its own mark, where a number may move over", () => {
	const viewport = { width: 900, height: 600 };
	const camera = { ...homeCamera({ root: { x0: -100, z0: -100, edgeLy: 200 } }, viewport, "2d"), target: { x: 0, y: 0, z: 0 } };
	const drawn: { text: string; x: number }[] = [];
	const ctx = new Proxy({
		fillText: (text: string, x: number) => drawn.push({ text, x }), measureText: (text: string) => ({ width: 7 * text.length }),
	} as Record<string, unknown>, { get: (target, key: string) => target[key] ?? (() => {}) }) as unknown as CanvasRenderingContext2D;
	const p = projection(camera, viewport);
	const targets = [-20, 0, 20].map((x, i) => ({ position: { x, y: 0, z: 0 }, label: `Stop ${i + 1} · plotted only` }));
	drawOverlay(ctx, { camera, viewport, dpr: 1, landmarks: [], targets, colors: { text: "#fff", halo: "#000", grid: "#111", marker: "#ff0", box: "#0ff" } });
	expect(drawn).toHaveLength(3);
	for (const { position, label } of targets) {
		const { x } = project(p, position)!, left = drawn.find(({ text }) => text === label)!.x;
		expect(Math.min(Math.abs(left - x), Math.abs(left + 7 * label.length - x))).toBeLessThan(12);
	}
});

test("in 3D the names of the selected system and of the commander in it do not cover each other", () => {
	const viewport = { width: 800, height: 600 };
	const camera = homeCamera({ root: { x0: -195, z0: -195, edgeLy: 390 } }, viewport, "3d");
	const drawn = (elsewhere: number) => {
		const labels: { text: string; x: number; y: number }[] = [];
		const ctx = new Proxy({
			fillText: (text: string, x: number, y: number) => labels.push({ text, x: Math.round(x), y: Math.round(y) }),
			measureText: (text: string) => ({ width: 7 * text.length }),
		} as Record<string, unknown>, { get: (target, key: string) => target[key] ?? (() => {}) }) as unknown as CanvasRenderingContext2D;
		drawOverlay(ctx, {
			camera, viewport, dpr: 1, selected: { position: camera.target, label: "Selected" },
			landmarks: [{ position: { ...camera.target, x: camera.target.x + elsewhere }, name: "Commander", priority: true }],
			colors: { text: "#fff", halo: "#000", grid: "#111", marker: "#ff0", box: "#0ff" },
		});
		expect(labels.map(({ text }) => text).toSorted()).toEqual(["Commander", "Selected"]);
		return labels;
	};
	const [a, b] = drawn(0);
	expect(Math.abs(a.y - b.y) >= 18 || a.x + 7 * a.text.length < b.x || b.x + 7 * b.text.length < a.x).toBe(true);
	// Anywhere else the names stay where they were.
	expect(drawn(60).find(({ text }) => text === "Selected")).toEqual({ text: "Selected", x: 413, y: 290 });
});

test.each(["2d", "3d"] as const)("a selected landmark has its name once in %s", mode => {
	const viewport = { width: 800, height: 600 };
	const camera = homeCamera({ root: { x0: -195, z0: -195, edgeLy: 390 } }, viewport, mode);
	const labels: string[] = [];
	const ctx = new Proxy({ fillText: (text: string) => labels.push(text), measureText: () => ({ width: 20 }) } as Record<string, unknown>, {
		get: (target, key: string) => target[key] ?? (() => {}),
	}) as unknown as CanvasRenderingContext2D;
	drawOverlay(ctx, {
		camera, viewport, dpr: 1, selected: { position: camera.target, label: "Sol" }, landmarks: [{ position: camera.target, name: "Sol" }],
		colors: { text: "#fff", halo: "#000", grid: "#111", marker: "#ff0", box: "#0ff" },
	});
	expect(labels).toEqual(["Sol"]);
});

test.each(["2d", "3d"] as const)("a press on a landmark or its name selects it in %s, unless a star is much nearer", mode => {
	const viewport = { width: 390, height: 600 };
	const camera = { ...homeCamera({ root: { x0: -195, z0: -195, edgeLy: 390 } }, viewport, mode), target: { x: 0, y: 0, z: 0 } };
	const ctx = new Proxy({ measureText: (text: string) => ({ width: 7 * text.length }) } as Record<string, unknown>, {
		get: (target, key: string) => target[key] ?? (() => {}),
	}) as unknown as CanvasRenderingContext2D;
	const colors = { text: "#fff", halo: "#000", grid: "#111", marker: "#ff0", box: "#0ff" };
	// From this near, the other landmarks are out of the view.
	const marks = drawOverlay(ctx, { camera, viewport, dpr: 2, landmarks, colors });
	expect(marks.map(({ address, x, y }) => [address, Math.round(x), Math.round(y)])).toEqual([["10477373803", 195, 300]]);
	const press = (dx: number, dy: number, reach: number, star?: number) => pickMark(marks, { x: 195 + dx, y: 300 + dy }, reach, star)?.address;
	const { finger, mouse } = pressReach;
	expect(press(-15, 15, finger)).toBe("10477373803");
	expect(press(-15, 15, mouse)).toBeUndefined();
	expect(press(-20, 20, finger)).toBeUndefined();
	// The name is to the right of the mark and above it.
	expect(press(26, -10, mouse, 1)).toBe("10477373803");
	expect(press(-11, 0, finger, 1)).toBe("10477373803");
	expect(press(-16, 0, finger, 9)).toBe("10477373803");
	expect(press(-16, 0, finger, 7)).toBeUndefined();
	expect(press(-7, 0, mouse, 2)).toBeUndefined();
	// A finger can also land beside the name, but not when it is on a star.
	expect(press(26, 8, finger, 9)).toBe("10477373803");
	expect(press(26, 8, finger, 5)).toBeUndefined();
	expect(press(26, 8, mouse)).toBeUndefined();
	// The name of the selection means that system as well, so a second press finds it again.
	const selected = drawOverlay(ctx, { camera, viewport, dpr: 2, landmarks, colors, selected: { position: landmarks[0]!.position, address: "10477373803", label: "Sol" } });
	const { left, right, baseline } = selected.findLast(({ name }) => name)!.name!;
	// Later, a star under that long name can be selected.
	const onName = (star: number, again: boolean) => pickMark(selected, { x: (left + right) / 2, y: baseline - 4 }, mouse, star, again)?.address;
	expect([onName(1, true), onName(1, false), onName(8, false)]).toEqual(["10477373803", undefined, "10477373803"]);
});

test("a press on a mark means that mark, even under the name of another", () => {
	const at = (address: string, x: number, name?: { left: number; right: number; baseline: number }) => ({ address, position: { x: 0, y: 0, z: 0 }, x, y: 100, name });
	const marks = [at("1", 100, { left: 107, right: 180, baseline: 104 }), at("2", 140)];
	expect(pickMark(marks, { x: 143, y: 102 }, pressReach.finger)?.address).toBe("2");
	expect(pickMark(marks, { x: 160, y: 100 }, pressReach.finger)?.address).toBe("1");
});

test("names take the side where they cover nothing, and stay there", () => {
	const name = (x: number, wasLeft = false, width = 60) => ({ x, baseline: 100, width, wasLeft });
	expect(sides([name(200), name(210)])).toEqual([true, false]);
	expect(sides([name(200, true), name(210)])).toEqual([true, false]);
	expect(sides([name(200, false), name(210, true)])).toEqual([true, false]);
	expect(sides([name(200, true), name(400)])).toEqual([true, false]);
	// No room to the left of the first.
	expect(sides([name(40), name(120)])).toEqual([false, false]);
	expect(sides([name(40), name(90)])).toEqual([false, false]);
	expect(sides([])).toEqual([]);
});

test("in 3D the names of the commander and of a landmark close by go to both sides", () => {
	const viewport = { width: 390, height: 600 };
	const camera = { ...homeCamera({ root: { x0: -195, z0: -195, edgeLy: 390 } }, viewport, "3d"), target: { x: 0, y: 0, z: 0 } };
	const ctx = new Proxy({ measureText: (text: string) => ({ width: 7 * text.length }) } as Record<string, unknown>, {
		get: (target, key: string) => target[key] ?? (() => {}),
	}) as unknown as CanvasRenderingContext2D;
	const [sol, commander] = drawOverlay(ctx, {
		camera, viewport, dpr: 2, colors: { text: "#fff", halo: "#000", grid: "#111", marker: "#ff0", box: "#0ff" },
		landmarks: [landmarks[0]!, { name: "Commander", position: { x: 3, y: 0, z: 0 }, address: "7" }],
	});
	expect(sol!.name!.left).toBeGreaterThan(sol!.x);
	expect(commander!.name!.right).toBeLessThan(commander!.x);
});
