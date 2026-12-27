import { expect, test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";
import { bodyFacts, gaps, landingText, placeNote } from "../src/next/orrery/facts";
import { compressedLayout, trueLayout } from "../src/next/orrery/layout";
import { chartOf, groundText, namesOn, spotAt, stepOn, type Chart } from "../src/next/orrery/map-layout";
import { bringIn, farthest, firstView, wholeZoom, zoomAt } from "../src/next/orrery/map-view";
import { readSystem, type OrreryRecord, type SystemStation } from "../src/next/orrery/system";
import { SystemMap } from "../src/next/orrery/system-map";
import { hiddenAt } from "../src/next/orrery/scene";
import { closeBinary, largeSystem, missingElements, singleStar } from "./orrery-fixtures";
import { binary, eccentric, quadruple, showcase, triple } from "./orrery-showcase";

const records: OrreryRecord[] = [showcase, binary, singleStar, closeBinary, largeSystem, missingElements, triple, eccentric, quadruple];
const models = records.map(readSystem);
const [halcyon] = models as [ReturnType<typeof readSystem>];
const at = (model: typeof halcyon, name: string) => model.entries.findIndex(entry => entry.name === name);

test("compressed orbits keep their order and never cross, and both scales fill the same space", () => {
	for (const model of models.filter(({ drawable }) => drawable)) {
		const real = trueLayout(model), small = compressedLayout(model, real);
		const { nodes, root } = model.orrery;
		if (root >= 0) expect(small.extent[root]! / real.extent[root]!).toBeCloseTo(1, 6);
		for (const { index, children } of model.entries) {
			const around = children.filter(child => nodes[child]!.semiMajorAxis > 0 && nodes[child]!.partner < 0);
			around.slice(1).forEach((child, place) => {
				const before = around[place]!;
				const reach = (one: number) => small.orbit[one]! * nodes[one]!.semiMajorAxis;
				expect(reach(child) - small.extent[child]!).toBeGreaterThan(reach(before) + small.extent[before]! * 0.999);
				expect(reach(before) - small.extent[before]!).toBeGreaterThan(small.radius[index]!);
			});
		}
		for (const values of [small.orbit, small.radius, small.extent]) expect([...values].every(Number.isFinite)).toBe(true);
	}
});

const screens = [[1_390, 780], [900, 600], [340, 560]] as const;
const shortNames = (model: typeof halcyon) => (index: number) => model.entries[index]!.name === model.name ? "" : model.entries[index]!.name;

test("every body has a place of its own on the map and its name in the first view", () => {
	for (const model of models) for (const [width, height] of screens) for (const names of [false, true]) {
		const chart = chartOf(model, width, height, names);
		expect(chart.down).toBe(width < height);
		expect([...chart.bodies.keys()].toSorted((a, b) => a - b)).toEqual(model.order.toSorted((a, b) => a - b));
		const bodies = [...chart.bodies.values()];
		for (const [place, one] of bodies.entries()) for (const other of bodies.slice(place + 1)) {
			expect(Math.hypot(one.x - other.x, one.y - other.y)).toBeGreaterThan(one.r + other.r);
		}
		const area = { left: 0, top: 0, right: width, bottom: height };
		const shown = namesOn(chart, firstView(chart, area).zoom, shortNames(model));
		expect([model.name, width, bodies.filter(({ index }) => shortNames(model)(index) && !shown.has(index)).map(({ index }) => model.entries[index]!.name)]).toEqual([model.name, width, []]);
	}
});

test("a small system starts whole and in the middle, and a view never loses it", () => {
	const area = { left: 20, top: 60, right: 1_380, bottom: 760 };
	const chart = chartOf(halcyon, 1_360, 700);
	const view = firstView(chart, area);
	expect(view.zoom).toBe(wholeZoom(chart, area));
	expect(view.x + chart.left * view.zoom - area.left).toBeCloseTo(area.right - view.x - chart.right * view.zoom, 6);
	expect(view.y + chart.top * view.zoom - area.top).toBeCloseTo(area.bottom - view.y - chart.bottom * view.zoom, 6);
	const near = zoomAt(chart, area, view, 3, { x: 700, y: 400 });
	expect((700 - near.x) / near.zoom).toBeCloseTo((700 - view.x) / view.zoom, 6);
	expect(zoomAt(chart, area, view, 1e-6, { x: 0, y: 0 }).zoom).toBe(farthest(chart, area));
	const giant = chart.bodies.get(at(halcyon, "4"))!;
	const aside = { ...area, right: 700 };
	const moved = bringIn(chart, aside, near, giant);
	const x = giant.x * moved.zoom + moved.x;
	expect(x > aside.left && x < aside.right).toBe(true);
});

test("arrow keys go along the lines of the map, on a phone too", () => {
	const go = (chart: Chart, name: string, key: Parameters<typeof stepOn>[2]): string | undefined => halcyon.entries[stepOn(chart, at(halcyon, name), key)]?.name;
	const wide = chartOf(halcyon, 1_360, 700), tall = chartOf(halcyon, 340, 560);
	expect([go(wide, "1", "ArrowRight"), go(wide, "3", "ArrowDown"), go(wide, "3 a", "ArrowUp"), go(wide, "4 c", "ArrowRight")]).toEqual(["2", "3 a", "3", "4 c a"]);
	expect(go(wide, "2", "ArrowDown")).toBeUndefined();
	expect([go(tall, "1", "ArrowDown"), go(tall, "3", "ArrowRight"), go(tall, "3 a", "ArrowLeft"), go(tall, "4 c", "ArrowDown")]).toEqual(["2", "3 a", "3", "4 c a"]);
	const twin = models[1]!;
	expect(twin.entries[stepOn(chartOf(twin, 1_360, 700), at(twin, "A"), "ArrowDown")]?.name).toBe("B");
});

test("the keys go from a star to the name of its pair, on to the pair around that, and back to either star", () => {
	const model = readSystem(quadruple);
	for (const [width, height, [back, on, up, down]] of [[1_360, 700, ["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown"]], [340, 560, ["ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight"]]] as const) {
		const chart = chartOf(model, width, height);
		const go = (name: string, key: Parameters<typeof stepOn>[2]) => model.entries[stepOn(chart, at(model, name), key)]?.name;
		expect([go("A", back), go("A + B", back)]).toEqual(["A + B", "AB + CD"]);
		expect(go("AB + CD", back)).toBeUndefined();
		expect([go("AB + CD", on), go("AB + CD", down), go("C + D", up), go("C + D", down), go("D", back)]).toEqual(["A + B", "C + D", "C", "D", "C + D"]);
	}
});

test("the name of each pair of stars is on its bracket, clear of all bodies, of other brackets and of other names", () => {
	for (const model of models) for (const [width, height] of screens) for (const names of [false, true]) {
		const chart = chartOf(model, width, height, names), { zoom } = firstView(chart, { left: 0, top: 0, right: width, bottom: height });
		expect([...chart.pairs.keys()]).toHaveLength(model.entries.filter(({ pair }) => pair).length);
		const pairs = [...chart.pairs.values()];
		for (const pair of pairs) {
			// Names keep their size on the screen, whatever the zoom.
			const [halfX, halfY] = [(model.entries[pair.index]!.name.length * 7 + 14) / 2 / zoom, 9 / zoom];
			for (const { x, y, r } of chart.bodies.values()) expect(Math.hypot(Math.max(0, Math.abs(x - pair.x) - halfX), Math.max(0, Math.abs(y - pair.y) - halfY))).toBeGreaterThan(r);
			for (const other of pairs) if (other !== pair) expect(Math.abs(other.x - pair.x) > halfX || Math.abs(other.y - pair.y) > halfY).toBe(true);
			// It is on the line that goes from one of the two to the other, and no other such line crosses it.
			const across = chart.down ? "y" : "x", along = chart.down ? "x" : "y", [halfAcross, halfAlong] = chart.down ? [halfY, halfX] : [halfX, halfY];
			const on = chart.links.filter(({ kind, points: [from, to] }) => kind === "pair" && from![across] === to![across] && Math.abs(from![across] - pair[across]) < halfAcross
				&& Math.min(from![along], to![along]) < pair[along] + halfAlong && Math.max(from![along], to![along]) > pair[along] - halfAlong);
			expect([model.name, width, on.length, on[0]?.points[0]![across]]).toEqual([model.name, width, 1, pair[across]]);
			for (const one of pair.joins) expect(spotAt(chart, one)).toBeDefined();
		}
	}
});

test("somebody can select a pair on the map, which says what it is", () => {
	const model = readSystem(triple);
	const text = renderToStaticMarkup(<SystemMap model={model} selected={at(model, "A + B")} select={() => {}} engine={{ current: undefined }} drawn frame={{ width: 1_440, height: 840, above: 60, below: 0, right: 0, low: 0 }} names={false} zoomOut={() => {}} />);
	const labels = [...text.matchAll(/class="orr-spot-pair" data-index="\d+" aria-pressed="(\w+)" aria-label="([^"]*)"/g)].map(([, pressed, label]) => [pressed, label]);
	expect(labels.toSorted()).toEqual([["false", "Amber Verge AB + C, Group of 3 stars"], ["true", "Amber Verge A + B, Pair of stars, circles a barycenter with C"]]);
	expect(text).toContain("Amber Verge A, G0 V star, circles a barycenter with B");
	expect(text).toContain("Amber Verge AB 3, Icy body, orbits A + B, ships can land");
});

const station = (id: string, type: string, body_id: number): SystemStation => ({ id, name: `Place ${id}`, type, body_id });
/** The map of a star with one moonless planet, as markup. */
const planetWith = (stations: SystemStation[], landable: boolean | null = true) => {
	const model = readSystem({
		address: "1", name: "Mark", stations, bodies: [
			{ body_id: 0, name: "Mark", kind: "star", class: "G", main_star: true },
			{ body_id: 1, parent_id: 0, name: "Mark 1", kind: "planet", class: "rocky", landable, arrival_ls: 499, semi_major_axis_au: 1, orbital_period_days: 365 },
		],
	});
	const text = renderToStaticMarkup(<SystemMap model={model} selected={-1} select={() => {}} engine={{ current: undefined }} drawn frame={{ width: 1_440, height: 840, above: 60, below: 0, right: 0, low: 0 }} names={false} zoomOut={() => {}} />);
	const index = at(model, "1");
	return {
		arcs: text.match(/class="orr-lands"/g)?.length ?? 0, towers: text.match(/orr-ports/g)?.length ?? 0, marks: chartOf(model, 1_390, 780).stations,
		text, says: landingText(model.entries[index]!), fact: bodyFacts(model, index).find(({ label }) => label === "On the surface")?.value,
		label: /aria-label="(Mark 1,[^"]*)"/.exec(text)![1]!,
	};
};

test("a body on which ships can land has an arc, with towers only for what is on its surface", () => {
	const none = planetWith([]);
	expect(none).toMatchObject({ arcs: 1, towers: 0, says: "Ships can land", fact: undefined });
	expect(none.label).toContain("ships can land");
	expect(none.label).not.toContain("port");
	for (const type of ["planetary_port", "planetary_outpost", "settlement"]) {
		const one = planetWith([station("1", type, 1)]);
		expect([type, one.arcs, one.towers, one.says, one.fact]).toEqual([type, 1, 1, "Ships can land, with a port or settlement", "1 port or settlement"]);
		expect(one.label).toContain("ships can land, with a port or settlement");
	}
	for (const type of ["orbis", "outpost", "fleet_carrier", "mega_ship"]) {
		expect([type, planetWith([station("1", type, 1)])]).toMatchObject([type, { arcs: 1, towers: 0, says: "Ships can land", fact: undefined }]);
	}
	// Not possible, or not reported.
	for (const landable of [false, null]) expect(planetWith([station("1", "settlement", 1)], landable)).toMatchObject({ arcs: 0, towers: 0, says: undefined });
});

test("a place on the ground without a type is one, and worked out places look and read different", () => {
	const bare = planetWith([{ id: "1", name: "Bare Rest", body_id: 1 }]);
	expect(bare).toMatchObject({ arcs: 1, towers: 1, fact: "1 port or settlement" });
	expect(bare.label).toContain("on the surface: Bare Rest");
	const [known, guessed] = [{ body_id: 1 }, { arrival_ls: 499.3, docked_at: "2026-12-20T00:00:00Z" }].map(rest => planetWith([{ id: "1", name: "Test Halt", type: "orbis", ...rest }]));
	expect(known!.label).toMatch(/in space: Test Halt$/);
	expect(known!.text).not.toContain("stroke-dasharray");
	expect(guessed!.label).toContain("in space: Test Halt (worked out)");
	expect(guessed!.text).toContain("stroke-dasharray");
});

test("what has no body is listed for space, the ground and neither, and nobody is said to have reported nothing", () => {
	const { text } = planetWith([{ id: "1", name: "A", type: "orbis" }, { id: "2", name: "B", type: "settlement" }, { id: "3", name: "C" }]);
	for (const note of ["In space, reported without a planet", "On the surface, reported without a planet", ">Reported without a planet<"]) expect(text).toContain(note);
	expect(text).not.toContain("Nobody has reported where");
});

test("many settlements on a body share one mark with their number", () => {
	const settlements = Array.from({ length: 12 }, (_, place) => station(`${place}`, "settlement", 1));
	const many = planetWith([station("a", "orbis", 1), ...settlements]);
	expect(many).toMatchObject({ arcs: 1, towers: 1, fact: "12 ports and settlements" });
	expect(many.marks.map(({ station: { type }, rest, ground }) => [type, rest.length, ground])).toEqual([["orbis", 0, false], ["settlement", 11, true]]);
	expect(many.text).toContain(groundText(12));
	expect(planetWith(settlements.slice(0, 3)).marks.map(({ ground }) => ground)).toEqual([false, false, false]);
});

test("the count of what is on the surface is beside its mark, and in no other row", () => {
	for (const [width, height] of screens) {
		const { stations, bodies } = chartOf(halcyon, width, height);
		const mark = stations.find(({ ground }) => ground)!;
		expect(mark.side).toBe("right");
		expect([...bodies.values()].some(({ x, y, r }) => y + r > mark.y - 8 && y - r < mark.y + 8 && x + r > mark.x + mark.r && x - r < mark.x + mark.r + 7 * groundText(12).length)).toBe(false);
	}
});

test("a system says what nobody reported, and shows no number for it", () => {
	const model = readSystem(missingElements);
	expect(gaps(model, { ...missingElements, body_count: 12 }).join("\n")).toMatch(/not reported yet[\s\S]*without a known orbit[\s\S]*nobody has reported where/);
	expect(gaps(halcyon, showcase)).toEqual(["1 dashed orbit: nobody has reported where the body is on it"]);
	expect(bodyFacts(model, at(model, "4"))).toEqual([]);
	expect(placeNote(model, at(model, "4"))).toContain("Nobody has reported its orbit");
	expect(placeNote(model, at(model, "2"))).toContain("only the orbit is shown");
	expect(placeNote(halcyon, at(halcyon, "4"))).toBeUndefined();
	const empty = readSystem({ address: "1", name: "Empty" });
	expect([empty.drawable, empty.order.length, chartOf(empty, 800, 600).bodies.size]).toEqual([false, 0, 0]);
});

test("a body stands for all that is too close to it to show, however that is arranged", () => {
	const body = (body_id: number, parent_id: number | undefined, kind: string, name: string) => ({ body_id, parent_id, kind, name });
	const orbit = { semi_major_axis_au: 1, orbital_period_days: 300, eccentricity: 0, inclination_deg: 0, ascending_node_deg: 0, periapsis_deg: 0, mean_anomaly_deg: 0, mean_anomaly_at: "2026-03-01T00:00:00Z" };
	const model = readSystem({ address: "1", name: "Hidden", bodies: [
		body(0, undefined, "star", "Hidden"),
		// Two planets around each other, one of which has a moon, and a planet with a pair of moons.
		{ ...body(1, 0, "barycenter", "Hidden 1+2"), ...orbit }, { ...body(2, 1, "planet", "Hidden 1"), ...orbit }, { ...body(3, 1, "planet", "Hidden 2"), ...orbit, periapsis_deg: 180 }, { ...body(4, 2, "planet", "Hidden 1 a"), ...orbit },
		{ ...body(5, 0, "planet", "Hidden 3"), ...orbit, semi_major_axis_au: 4 }, { ...body(6, 5, "barycenter", "Hidden 3 a+b"), ...orbit }, { ...body(7, 6, "planet", "Hidden 3 a"), ...orbit }, { ...body(8, 6, "planet", "Hidden 3 b"), ...orbit, periapsis_deg: 180 },
	] });
	const index = (id: number) => model.orrery.indexOf.get(id)!;
	const hidden = (of: number, ...shown: number[]) => hiddenAt(model, model.entries.map(({ body }) => shown.includes(body.body_id) ? 1 : 0), index(of)).map(at => model.entries[at]!.body.body_id).toSorted((a, b) => a - b);
	expect(hidden(0, 0, 5)).toEqual([2, 3]);
	expect(hidden(0, 0, 2, 5)).toEqual([]);
	expect(hidden(2, 0, 2, 5)).toEqual([3, 4]);
	expect(hidden(5, 0, 5)).toEqual([7, 8]);
	expect(hidden(5, 0, 5, 7)).toEqual([]);
	expect(hidden(7, 0, 5, 7)).toEqual([8]);
});

test("the place of a body is called an estimate when its scan is far from the time that shows", () => {
	const planet = at(halcyon, "4"), scan = halcyon.orrery.nodes[planet]!.earliest;
	expect(placeNote(halcyon, planet, scan + 86_400_000)).toBeUndefined();
	expect(placeNote(halcyon, planet, scan + 400 * 86_400_000)).toBe("Its scan is more than 45 days from this time, so its place is an estimate.");
});
