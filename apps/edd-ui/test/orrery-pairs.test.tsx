import { afterEach, beforeEach, expect, test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";
import { Engine } from "../src/next/orrery/engine";
import { bodyFacts, exactTime, kindName, pairDistance, pairMoves, pairNote, pairOrbit, pairPeriod, placeNote } from "../src/next/orrery/facts";
import { FactsPanel } from "../src/next/orrery/facts-panel";
import { speedFor, speeds, tooFast, usualOptions, type Scale } from "../src/next/orrery/settings";
import { BodyStrip } from "../src/next/orrery/strip";
import { orbitOf, readSystem, type OrreryRecord, type SystemModel } from "../src/next/orrery/system";
import { apart, binary, eccentric, quadruple, scanned, showcase, triple } from "./orrery-showcase";

/** What a browser gives the engine. Nothing asks for a picture by itself: the tests do. */
const start = Date.parse(scanned);
const browser = { orreryHeld: { time: start }, requestAnimationFrame: () => 0, cancelAnimationFrame() {}, setTimeout: () => 0, clearTimeout() {} };
const before = Object.getOwnPropertyDescriptor(globalThis, "window");
beforeEach(() => { Object.defineProperty(globalThis, "window", { value: browser, configurable: true, writable: true }); });
afterEach(() => { if (before) Object.defineProperty(globalThis, "window", before); else Reflect.deleteProperty(globalThis, "window"); });

const large = { width: 1_600, height: 836 }, phone = { width: 390, height: 729 };
const scales: Scale[] = ["true", "larger", "compressed"];
const named = (model: SystemModel, name: string) => model.entries.findIndex(entry => entry.name === name);
const ignore = () => {};
/** An engine that has arrived in a system, with a graphics card that draws nothing. */
function open(record: OrreryRecord, viewport = large, scale: Scale = "true") {
	const selected: number[] = [], written: string[] = [], arcs: { x: number; y: number; radius: number }[] = [];
	const ink = new Proxy({}, { get: (_, key) => key === "measureText" ? (text: string) => ({ width: text.length * 6.5 }) : key === "fillText" ? (text: string) => { written.push(text); } : key === "arc" ? (x: number, y: number, radius: number) => { arcs.push({ x, y, radius }); } : ignore, set: () => true });
	const canvas = { getContext: () => ink, addEventListener: ignore, removeEventListener: ignore } as unknown as HTMLCanvasElement;
	const engine = new Engine(canvas, canvas, { select: index => { selected.push(index); }, hover: ignore, report: ignore, leave: ignore, drawn: ignore, lost: ignore, restored: ignore });
	engine["renderer"] = { draw: () => true, dispose: ignore } as unknown as Engine["renderer"];
	engine.setOptions({ ...usualOptions, scale });
	engine.resize(viewport, 1);
	engine.setInsets(viewport === large ? { left: 0, right: 0, top: 60, bottom: 150 } : { left: 0, right: 0, top: 100, bottom: 250 });
	const model = readSystem(record);
	engine.setSystem(model);
	engine.setApproach({ share: 1 }, { yaw: 20, pitch: 30 });
	const scene = engine["scene"]!;
	/** Ends what is moving, and returns the words in the last picture. */
	const settle = () => {
		if (engine["flight"]) engine["flight"].start = -1e9;
		engine["morph"].start = -1e9;
		for (let picture = 0; picture < 30; picture++) {
			written.length = arcs.length = 0;
			engine["paint"](performance.now() + picture * 50);
		}
		return written;
	};
	settle();
	const pixel = (index: number) => ({ x: scene.shown.screen[index * 3]!, y: scene.shown.screen[index * 3 + 1]! });
	const free = engine["insets"];
	const inside = (index: number) => {
		const { x, y } = pixel(index);
		return x > 0 && x < viewport.width && y > free.top && y < viewport.height - free.bottom;
	};
	return { engine, scene, model, selected, settle, written, arcs, pixel, inside, at: (name: string) => named(model, name), marks: () => engine["marks"](scene, engine["view"]!).map(({ index }) => model.entries[index]!.name) };
}

test("two stars around a common center are a pair, and so are a pair and a star, or two pairs", () => {
	const pairs = (record: OrreryRecord) => readSystem(record).entries.filter(({ pair }) => pair).map(({ name, fullName, index }) => [name, fullName, kindName(readSystem(record), index)]);
	expect(pairs(triple)).toEqual([["AB + C", "Amber Verge AB + C", "Group of 3 stars"], ["A + B", "Amber Verge A + B", "Pair of stars"]]);
	expect(pairs(quadruple).map(([name]) => name)).toEqual(["AB + CD", "A + B", "C + D"]);
	expect(pairs(quadruple)[0]![2]).toBe("Group of 4 stars");
	// Two planets around each other are none, nor is a star alone.
	expect(pairs(showcase)).toEqual([]);
	// Stars with names of their own, and a barycenter with one.
	const renamed = { ...eccentric, bodies: eccentric.bodies!.map(body => body.body_id === 1 ? { ...body, name: "Wick" } : body.body_id === 2 ? { ...body, name: "Tallow" } : body) };
	expect(pairs(renamed)[0]!.slice(0, 2)).toEqual(["Wick + Tallow", "Wick + Tallow"]);
	expect(pairs({ ...renamed, bodies: renamed.bodies.map(body => body.body_id ? body : { ...body, name: "The Lamp" }) })[0]![0]).toBe("The Lamp");
	// Bodies are counted and listed as before. Only the tour has the pairs, each before its two.
	const model = readSystem(triple);
	expect(model.order.every(index => model.entries[index]!.kind !== "barycenter")).toBe(true);
	expect(model.tour.map(index => model.entries[index]!.name)).toEqual(["AB + C", "A + B", "A", "A 1", "B", "B 1", "B 2", "AB 1", "AB 2", "AB 3", "C", "C 1"]);
});

test("the first view shows both stars of the pair with the main star, their orbits, and the name of their barycenter", () => {
	for (const [record, pair] of [[triple, "A + B"], [binary, "A + B"], [apart, "A + B"], [eccentric, "A + B"]] as const) for (const viewport of [large, phone]) for (const scale of scales) {
		const { scene, at, marks, written, inside, engine } = open(record, viewport, scale);
		const what = [record.name, viewport.width, scale];
		if (scale !== "compressed") expect([...what, engine["camera"].focus]).toEqual([...what, at(pair)]);
		for (const star of ["A", "B"]) {
			expect([...what, star, scene.shown.visible[at(star)], inside(at(star))]).toEqual([...what, star, 1, true]);
			expect(scene.orbitShows(at(star), engine["view"]!)).toBeGreaterThan(0.7);
		}
		expect([...what, marks().includes(pair), written.includes(pair), written.includes("barycenter")]).toEqual([...what, true, true, true]);
		const [one, other] = ["A", "B"].map(name => at(name)) as [number, number], [from, to] = [scene.shown.screen.slice(one * 3, one * 3 + 2), scene.shown.screen.slice(other * 3, other * 3 + 2)];
		expect(Math.hypot(from[0]! - to[0]!, from[1]! - to[1]!)).toBeGreaterThan(scene.shown.pixels[one]! + scene.shown.pixels[other]!);
	}
});

test("what orbits both stars is in the first view too, as far as that leaves the two apart", () => {
	for (const record of [triple, binary]) for (const viewport of [large, phone]) for (const scale of ["true", "larger"] as const) {
		const { scene, at, inside } = open(record, viewport, scale);
		expect(["AB 1", "AB 2", "AB 3"].map(name => [scene.shown.visible[at(name)], inside(at(name))])).toEqual([[1, true], [1, true], [1, true]]);
		expect(inside(at("C")) && scene.shown.visible[at("C")] === 1).toBe(false);
	}
	// All four stars, where the window has room for both pairs, or else the pair with the main star.
	const all = open(quadruple), small = open(quadruple, phone);
	expect(all.engine["camera"].focus).toBe(all.at("AB + CD"));
	expect(["A", "B", "C", "D"].map(name => all.scene.shown.visible[all.at(name)])).toEqual([1, 1, 1, 1]);
	expect(small.engine["camera"].focus).toBe(small.at("A + B"));
});

test("a selected pair fills the view with its two orbits, and not with all that is around it", () => {
	for (const viewport of [large, phone]) for (const scale of scales) {
		for (const [record, names] of [[triple, ["A + B", "AB + C"]], [eccentric, ["A + B"]], [apart, ["A + B"]], [quadruple, ["AB + CD", "A + B", "C + D"]]] as const) for (const name of names) {
			const { engine, scene, settle, model, at, inside } = open(record, viewport, scale);
			engine.select(at(name));
			const words = settle();
			const { focus, distance } = engine["camera"];
			expect(focus).toBe(at(name));
			const { focal } = engine["view"]!;
			// The farther of the two orbits takes a good part of the window.
			const reach = Math.max(...model.entries[focus]!.pair!.map(one => model.orrery.nodes[one]!.semiMajorAxis * (1 + model.orrery.nodes[one]!.eccentricity) * scene.layout.orbit[one]!)) * focal / distance;
			const what = [record.name, name, viewport.width, scale];
			expect([...what, reach > Math.min(viewport.width, viewport.height - 210) * 0.24]).toEqual([...what, true]);
			expect(words).toContain(name);
			// Both stay in the window wherever they are on their orbits.
			const days = pairPeriod(model, focus)!;
			for (let step = 0; step < 24; step++) {
				engine.setClock({ time: start + step / 24 * days * 86_400_000, playing: false });
				engine["paint"](0);
				expect([...what, step, ...model.entries[focus]!.pair!.map(inside)]).toEqual([...what, step, true, true]);
			}
		}
	}
});

test("a tap on the mark or its name selects the pair, and one on a star that stands for two does too", () => {
	for (const viewport of [large, phone]) {
		const { engine, model, selected, pixel, at, settle, scene, written } = open(triple, viewport);
		engine.tap(pixel(at("A + B")), true);
		engine.tap(pixel(at("A")), true);
		engine.tap(pixel(at("B")), true);
		const label = engine["labels"].find(({ id }) => id === at("A + B"))!;
		engine.tap({ x: (label.box.left + label.box.right) / 2, y: label.box.top + 8 });
		expect(selected.map(index => model.entries[index]!.name)).toEqual(["A + B", "A", "B", "A + B"]);
		// From so far away that the two are one point, it has the name of both, and doesn't count the other one as hidden.
		engine.select(at("AB + C"));
		settle();
		expect([scene.shown.visible[at("A")], scene.shown.visible[at("B")]]).toEqual([1, 0]);
		engine.tap(pixel(at("A")), true);
		expect(model.entries[selected.at(-1)!]!.name).toBe("A + B");
		expect(written).toContain("A + B");
		expect(written).not.toContain("A");
		expect(written.some(words => /star/.test(words))).toBe(false);
	}
});

test("the facts of a pair say how the two circle each other, and nothing that nobody reported", () => {
	const facts = (record: OrreryRecord, name: string) => {
		const model = readSystem(record);
		return Object.fromEntries(bodyFacts(model, named(model, name)).map(({ label, value }) => [label, value]));
	};
	expect(facts(triple, "A + B")).toEqual({
		"Average distance": "589 ls", Closest: "395 ls", Farthest: "783 ls", Period: "329.4 days", Eccentricity: "0.33", "Share of mass": "A 60%, B 40%",
	});
	const trip = (name: string) => pairOrbit(readSystem(triple), named(readSystem(triple), name));
	expect([trip("A + B")?.around, trip("A + B")?.facts.map(({ label, value }) => `${label} ${value}`), trip("AB + C"), trip("A")]).toEqual(["AB + C", ["Distance 38,379 ls", "Time for one orbit 5,685 years"], undefined, undefined]);
	expect(facts(triple, "AB + C")["Share of mass"]).toBe("AB 82%, C 18%");
	// Their distance now is between the closest and the farthest one, which they reach.
	const model = readSystem(eccentric), pair = named(model, "A + B"), days = pairPeriod(model, pair)!;
	const distances = Array.from({ length: 400 }, (_, step) => Number(/([\d.]+) au/.exec(pairDistance(model, pair, start + step / 400 * days * 86_400_000)!.title!)![1]));
	expect(Math.min(...distances)).toBeCloseTo(9.2 * 0.22, 1);
	expect(Math.max(...distances)).toBeCloseTo(9.2 * 1.78, 1);
	expect(placeNote(model, pair, start)).toBeUndefined();
	expect(placeNote(model, pair, start + 1e10)).toBe("Their places at this time are estimates.");
	// Of these two nobody has reported an orbit.
	const bare = readSystem({ address: "5", name: "Bare", bodies: [{ body_id: 0, kind: "barycenter" }, { body_id: 1, parent_id: 0, kind: "star", name: "Bare A" }, { body_id: 2, parent_id: 0, kind: "star", name: "Bare B" }] });
	expect([bare.entries[0]!.name, bodyFacts(bare, 0), pairPeriod(bare, 0), pairDistance(bare, 0, start)]).toEqual(["A + B", [], undefined, undefined]);
	expect(placeNote(bare, 0)).toStartWith("Nobody has reported the orbits of both");
	// Nor where these are on theirs.
	const lost = readSystem({ ...eccentric, bodies: eccentric.bodies!.map(body => ({ ...body, mean_anomaly_deg: undefined })) });
	expect([pairDistance(lost, 0, start), placeNote(lost, 0)]).toEqual([undefined, "Nobody knows where on their orbits they are, so only the orbits are shown."]);
	// What was reported still counts: how long an orbit takes, also of a body.
	expect(bodyFacts(lost, 0).map(({ label }) => label)).toEqual(["Average distance", "Closest", "Farthest", "Period", "Eccentricity", "Share of mass"]);
	expect(bodyFacts(lost, 0)[3]).toEqual(bodyFacts(readSystem(eccentric), 0)[3]!);
	expect(bodyFacts(lost, 1).find(({ label }) => label === "Year")).toEqual(bodyFacts(readSystem(eccentric), 1).find(({ label }) => label === "Year")!);
	expect([pairMoves(lost, 0), pairMoves(readSystem(eccentric), 0)]).toEqual([false, true]);
});

test("a pair and its members lead to each other, and the time can go as fast as they need it to", () => {
	const model = readSystem(triple);
	const panel = (name: string, orrery = true) => renderToStaticMarkup(<FactsPanel model={model} index={named(model, name)} select={ignore} close={ignore} orrery={orrery} listen={() => ignore} setClock={ignore} />)
		.replace(/<[^>]*>/g, "|").replace(/\|+/g, "|");
	expect(panel("A + B")).toContain("|Pair of stars|Made of |A| and |B|Orbits in |AB + C|");
	expect(panel("A + B")).toContain("|Watch them move|");
	expect(panel("A + B", false)).not.toContain("Watch");
	expect(panel("A")).toContain("|Orbits in |A + B|");
	expect(panel("AB 2")).toContain("|Orbits |A + B|");
	// From hours to many thousands of years, an orbit takes from a few seconds to a minute.
	for (const days of [0.2, 3, 60, 330, 4_000, 90_000, 2_100_000, 30_000_000]) {
		const seconds = days * 86_400 / speedFor(days);
		expect([days, seconds > 4 && seconds < 90]).toEqual([days, true]);
	}
	expect(speedFor(-330)).toBe(speedFor(330));
});

test("the time stops before there are no more dates, and years with five digits are whole", () => {
	const { engine } = open(triple);
	const rate = speeds.at(-1)!.rate;
	for (const by of [1, -1]) {
		engine["started"] = true;
		engine.setClock({ time: by * 7.9999e15, rate: rate * by, playing: true });
		for (let picture = 1; picture < 200; picture++) engine["paint"](picture * 50);
		const { time, playing } = engine["clock"];
		expect([Math.abs(time), playing]).toEqual([8e15, false]);
		expect(exactTime(time)).toMatch(/^[+-]\d{6}-\d\d-\d\d \d\d:\d\d UTC$/);
	}
	expect(exactTime(start)).toBe("2026-12-20 00:00 UTC");
});

test("the strip has each pair before its two, under a line that ends with what orbits the second one", () => {
	const lines = (record: OrreryRecord) => {
		const model = readSystem(record);
		const text = renderToStaticMarkup(<BodyStrip model={model} selected={-1} select={ignore} />);
		return [...text.matchAll(/<li data-kind="(\w+)">(.*?)<\/li>/g)].map(([, kind, inner]) =>
			`${kind} ${/orr-strip-name">([^<]*)/.exec(inner!)![1]} ${[...inner!.matchAll(/orr-strip-pair"( data-first="true")?( data-last="true")?/g)].map(([, first, last]) => first ? "[" : last ? "]" : "-").join("")}`.trim());
	};
	expect(lines(triple)).toEqual(["pair AB + C [", "pair A + B -[", "star A --", "planet A 1 --", "star B --", "planet B 1 --", "planet B 2 -]", "planet AB 1 -", "planet AB 2 -", "planet AB 3 -", "star C -", "planet C 1 ]"]);
	expect(lines(showcase).every(line => !/[[\]-]$/.test(line))).toBe(true);
});

/** The eccentric pair with another report of its second star. */
const reportedAs = (change: Record<string, unknown>) => readSystem({ ...eccentric, bodies: eccentric.bodies!.map(body => body.body_id === 2 ? { ...body, ...change } : body) });
test("reports that don't match are said to be that, and give no distance", () => {
	const { orbital_period_days: days, eccentricity } = eccentric.bodies![2]!;
	const said = (change: Record<string, unknown>) => {
		const model = reportedAs(change);
		expect([pairDistance(model, 0, start), pairMoves(model, 0)]).toEqual([undefined, false]);
		return [pairNote(model, 0), bodyFacts(model, 0).map(({ label }) => label)];
	};
	expect(said({ orbital_period_days: days! * 1.4 })).toEqual(["The reports of their two orbits don't match, so their distance and period aren't shown.", []]);
	expect(said({ eccentricity: eccentricity! / 2 })).toEqual(["The reports of their two orbits don't match, so their distance isn't shown.", ["Period"]]);
	expect(said({ periapsis_deg: undefined })).toEqual(["Nobody has reported all about their two orbits, so their distance isn't shown.", ["Period"]]);
	expect(said({ semi_major_axis_au: undefined })[0]).toBeUndefined();
	for (const record of [triple, binary, eccentric, quadruple, showcase]) readSystem(record).entries.forEach(({ index }, _, { length }) => expect([length, pairNote(readSystem(record), index)]).toEqual([length, undefined]));
	const model = reportedAs({ orbital_period_days: days! * 1.4 });
	const text = renderToStaticMarkup(<FactsPanel model={model} index={0} select={ignore} close={ignore} orrery={false} listen={() => ignore} />);
	expect(text).toContain("The reports of their two orbits don&#x27;t match");
	expect(text).not.toContain("Share of mass");
});

test("the panel explains the barycenter once, and has the way of the pair around another star apart", () => {
	const model = readSystem(triple);
	const panel = (name: string) => renderToStaticMarkup(<FactsPanel model={model} index={named(model, name)} select={ignore} close={ignore} orrery listen={() => ignore} setClock={ignore} />).replace(/<[^>]*>/g, "|").replace(/\|+/g, "|");
	expect(panel("A + B")).toContain("|Their barycenter is the point that both stars circle.|Around AB + C|Distance|38,379 ls|Time for one orbit|5,685 years|");
	expect(panel("AB + C")).toContain("|Their barycenter is the point that both of them circle.|");
	expect(panel("AB + C")).not.toContain("Around");
	for (const name of ["A + B", "AB + C", "A", "AB 2"]) expect([name, panel(name).match(/barycenter/gi)?.length ?? 0]).toEqual([name, +name.includes("+")]);
});

test("three stars around one barycenter without a matching pair are no pair, and each stands for itself", () => {
	const { bodies } = triple;
	const loose: OrreryRecord = { address: "6", name: "Loose", bodies: [
		{ body_id: 0, kind: "barycenter" },
		...[2, 3, 4].map((from, place) => ({ ...bodies![from]!, body_id: place + 1, parent_id: 0, name: `Loose ${"ABC"[place]}`, main_star: !place, orbital_period_days: 900 * (place + 1), semi_major_axis_au: 2 * (place + 1) })),
	] };
	const { engine, scene, model, at, marks, written, selected, pixel, settle } = open(loose);
	expect([model.entries.some(({ pair }) => pair), model.entries.map(({ name }) => name), model.tour.length]).toEqual([false, ["Barycenter", "A", "B", "C"], 3]);
	expect([marks(), written.includes("barycenter"), ["A", "B", "C"].map(name => scene.shown.visible[at(name)])]).toEqual([[], false, [1, 1, 1]]);
	// How they lie to each other is only a guess.
	expect(["A ≈", "B ≈", "C ≈"].every(name => written.includes(name))).toBe(true);
	for (const name of ["A", "B", "C"]) engine.tap(pixel(at(name)), true);
	engine.tap(pixel(0));
	expect(selected.map(index => model.entries[index]!.name)).toEqual(["A", "B", "C"]);
	// At a speed at which none of them can be followed, none jumps around.
	engine.setClock({ rate: speeds.at(-1)!.rate, playing: true });
	settle();
	expect(["A", "B", "C"].map(name => scene.shown.visible[at(name)])).toEqual([0, 0, 0]);
	expect(scene.orbitShows(at("C"), engine["view"]!)).toBeGreaterThan(0.7);
});

test("the one with the main star stands for a pair, or else the larger one, in every pair of pairs", () => {
	const stands = (record: OrreryRecord, name: string) => {
		const { scene, model, at } = open(record);
		return model.entries[scene.standIn(at(name))]!.name;
	};
	expect(["AB + CD", "A + B", "C + D"].map(name => stands(quadruple, name))).toEqual(["A", "A", "C"]);
	const change = (record: OrreryRecord, by: (name: string) => object): OrreryRecord => ({ ...record, bodies: record.bodies!.map(body => ({ ...body, ...by(body.name?.split(" ").at(-1) ?? "") })) });
	// Even if the main star is the smaller one, or in the pair with less mass.
	expect(["AB + CD", "A + B", "C + D"].map(name => stands(change(quadruple, name => ({ main_star: name === "D" })), name))).toEqual(["D", "A", "D"]);
	expect(stands(change(quadruple, name => name === "D" ? { radius_km: 900_000 } : {}), "C + D")).toBe("D");
	expect(["AB + C", "A + B"].map(name => stands(triple, name))).toEqual(["A", "A"]);
});

test("a selected pair has its ring on its mark, or on the one point that stands for both", () => {
	for (const viewport of [large, phone]) {
		const { engine, scene, at, arcs, settle, pixel } = open(triple, viewport);
		const ringed = (index: number, radius: number) => {
			const { x, y } = pixel(index);
			expect(arcs.length).toBeGreaterThan(0);
			for (const arc of arcs) expect([arc.x - x, arc.y - y, arc.radius - radius].every(off => Math.abs(off) < 1e-6)).toBe(true);
		};
		engine.select(at("A + B"));
		settle();
		ringed(at("A + B"), 12);
		// From where the two are one point.
		engine.select(at("AB + C"));
		settle();
		engine.select(at("A + B"), false);
		settle();
		expect(scene.shown.visible[at("B")]).toBe(0);
		ringed(at("A"), scene.shown.pixels[at("A")]! + 7);
	}
});

test("both orbits of a chosen pair light up, and one of a chosen star", () => {
	const model = readSystem(triple);
	const lit = (name: string) => model.entries.filter(({ index }) => orbitOf(model, index, named(model, name))).map(({ name }) => name);
	// The orbit of the pair itself leads to where it is.
	expect(lit("A + B").toSorted()).toEqual(["A", "A + B", "B"]);
	expect(lit("AB + C").toSorted()).toEqual(["A + B", "AB + C", "C"]);
	expect([lit("A"), lit("AB 2"), lit("nothing")]).toEqual([["A"], ["AB 2"], []]);
});

test("a mark that doesn't show catches no tap", () => {
	const { engine, scene, at, settle, pixel, marks } = open(triple);
	engine.select(at("AB + C"));
	settle();
	const mark = pixel(at("A + B"));
	expect([marks(), scene.markShows(at("A + B"), engine["view"]!)]).toEqual([["AB + C"], 0]);
	scene.shown.pixels.fill(0);
	engine["labels"] = [];
	expect(engine["at"](mark, 0)).toBe(-1);
	// Nor one that only begins to show.
	const { markShows } = scene;
	for (const [shows, found] of [[0.3, -1], [0.5, at("A + B")]] as const) {
		scene.markShows = index => index === at("A + B") ? shows : 0;
		expect(engine["at"](mark, 0)).toBe(found);
	}
	scene.markShows = markShows;
});

test("two stars that circle each other too fast to follow are one point that holds still, and two again when the time stops", () => {
	const { engine, scene, model, at, settle, pixel, written, marks } = open(quadruple, large, "compressed");
	const all = at("AB + CD"), shown = (...names: string[]) => names.map(name => scene.shown.visible[at(name)]);
	engine.select(all);
	settle();
	expect([shown("A", "B", "C", "D"), marks()]).toEqual([[1, 1, 1, 1], ["AB + CD", "A + B", "C + D"]]);
	// The speed to watch all four: the inner pairs would go around 24 and 6 times in a second.
	const rate = speedFor(pairPeriod(model, all)!);
	expect(["A", "C"].map(name => Math.round(rate / 86_400 / Math.abs(model.orrery.nodes[at(name)]!.period)))).toEqual([24, 6]);
	engine.setClock({ rate, playing: true });
	settle();
	expect([shown("A", "B", "C", "D"), marks()]).toEqual([[1, 0, 1, 0], ["AB + CD"]]);
	expect(["A + B ≈", "C + D ≈"].every(name => written.includes(name))).toBe(true);
	expect(["A", "B"].map(name => scene.orbitShows(at(name), engine["view"]!) > 0.7)).toEqual([true, true]);
	expect(model.entries[engine["at"](pixel(at("A")), 10)]!.name).toBe("A + B");
	// It goes along the wide orbit from picture to picture, and not around the barycenter of the two.
	for (let picture = 0, last = pixel(at("A")); picture < 60; picture++, last = pixel(at("A"))) {
		engine["paint"](1e7 + picture * 17);
		if (picture > 1) expect(Math.hypot(pixel(at("A")).x - last.x, pixel(at("A")).y - last.y)).toBeLessThan(6);
		expect(scene.placeOf(at("A"))).toEqual(scene.placeOf(at("A + B"))!);
	}
	expect(placeNote(model, at("A + B"), start, rate)).toBe("At this speed A and B circle each other too fast to follow, so one point stands for both.");
	expect(placeNote(model, at("D"), start, rate)).toStartWith("At this speed C and D circle");
	expect([placeNote(model, all, start, rate), placeNote(model, at("AB 1"), start, rate)]).toEqual([undefined, undefined]);
	engine.setClock({ playing: false });
	settle();
	expect([shown("A", "B", "C", "D"), marks()]).toEqual([[1, 1, 1, 1], ["AB + CD", "A + B", "C + D"]]);
});

test("at no speed do two stars show that turn more than once in a second, or in three with less motion", () => {
	for (const still of [false, true]) {
		Object.assign(browser, { matchMedia: () => ({ matches: still }) });
		try {
			for (const record of [triple, quadruple, eccentric, binary]) for (const scale of ["true", "compressed"] as const) {
				const { engine, scene, model, settle } = open(record, large, scale);
				for (const { rate } of speeds) {
					engine.setClock({ time: start, rate, playing: true });
					settle();
					for (const { index, name, pair } of model.entries) {
						if (!pair) continue;
						const seconds = pairPeriod(model, index)! * 86_400 / rate;
						if (scene.resolved(index)) expect([record.name, name, rate, seconds >= (still ? 3 : 1)]).toEqual([record.name, name, rate, true]);
						// Nobody who wants to watch a pair gets one that is too fast.
						expect(tooFast(pairPeriod(model, index)!, speedFor(pairPeriod(model, index)!), still)).toBe(false);
					}
					// Planets don't flicker either, unless the camera goes along with them.
					for (const index of model.order) if (scene.shown.visible[index]) expect(Math.abs(model.orrery.nodes[index]!.period || Infinity) * 86_400 / rate).toBeGreaterThanOrEqual(scene.standIn(model.orrery.nodes[index]!.parent) === index ? 0 : still ? 0.5 : 1 / 6);
				}
			}
		} finally { Reflect.deleteProperty(browser, "matchMedia"); }
	}
});

test("a planet that the camera goes along with stays, however fast the time passes", () => {
	const { engine, scene, at, settle } = open(triple);
	engine.select(at("AB 1"));
	engine.setClock({ rate: 3_153_600_000, playing: true });
	settle();
	expect(["AB 1", "AB 2", "AB 3"].map(name => scene.shown.visible[at(name)])).toEqual([1, 0, 0]);
});

test("the orbits of what is too fast to follow stay where they are, and as bright all around", () => {
	for (const still of [false, true]) {
		Object.assign(browser, { matchMedia: () => ({ matches: still }) });
		try {
			for (const [record, focus, fast] of [[triple, "A + B", ["A", "B"]], [quadruple, "AB + CD", ["A", "B", "C", "D"]], [showcase, "Halcyon Drift", ["1", "2", "3"]]] as const) for (const scale of scales) {
				const { engine, scene, model, at, settle } = open(record, large, scale);
				engine.select(Math.max(0, at(focus)));
				settle();
				// The line is drawn from where it starts, so that says where its middle is, and where the orbit is around its parent.
				const line = (name: string, time: number) => {
					const index = at(name), { axes, eccentricity, parent } = model.orrery.nodes[index]!, by = scene.layout.orbit[index]!;
					const { start, anomaly, trail } = scene.orbitLine(index, time);
					const middle = start.map((from, axis) => from - by * (axes[axis]! * Math.cos(anomaly) + axes[axis + 3]! * Math.sin(anomaly)));
					const off = middle.map((from, axis) => (from - scene.shown.place[parent * 3 + axis]! + axes[axis]! * eccentricity * by) / by / Math.hypot(axes[0]!, axes[1]!, axes[2]!));
					return { off: Math.hypot(...off), trail };
				};
				for (const playing of [false, true]) {
					engine.setClock({ rate: 315_360_000, playing });
					for (let picture = 0; picture < 12; picture++) {
						engine["paint"](2e7 + picture * 23);
						for (const name of fast) {
							const { off, trail } = line(name, engine["clock"].time);
							expect([record.name, scale, name, playing, picture, off < 1e-3, trail]).toEqual([record.name, scale, name, playing, picture, true, playing ? 0 : 1]);
						}
					}
				}
			}
		} finally { Reflect.deleteProperty(browser, "matchMedia"); }
	}
});

test("a chosen planet that is too fast to show has no ring, and the panel says how to see it", () => {
	for (const [viewport, scale] of [[large, "true"], [large, "compressed"], [phone, "compressed"]] as const) {
		const { engine, scene, model, at, arcs, settle, written } = open(showcase, viewport, scale), name = "3";
		const planet = at(name), report = () => engine["reportOf"](scene, engine["camera"], engine["view"]!).left;
		engine.select(planet, false);
		engine.key("0");
		settle();
		const shows = scene.orbitShows(planet, engine["view"]!);
		expect([scene.shown.visible[planet], arcs.length > 0, written.includes(name), report()]).toEqual([1, true, true, { any: false, selected: false }]);
		engine.setClock({ rate: 315_360_000, playing: true });
		engine["hovered"] = planet;
		settle();
		expect([scene.shown.visible[planet], arcs.length, written.includes(name), report()]).toEqual([0, 0, false, { any: true, selected: true }]);
		// Its orbit is still there.
		expect(shows).toBeGreaterThan(0.3);
		expect(scene.orbitShows(planet, engine["view"]!)).toBeCloseTo(shows, 6);
		expect(placeNote(model, planet, start + 1e12, 315_360_000, true)).toBe("It moves too fast to show at this speed. Pause, or choose a slower speed, to see it.");
		engine.setClock({ playing: false });
		settle();
		expect([scene.shown.visible[planet], arcs.length > 0, report()]).toEqual([1, true, { any: false, selected: false }]);
	}
	// Of two stars that are one point, the point has the ring, and the panel has said why.
	const { engine, scene, model, at, arcs, settle, pixel } = open(triple);
	engine.select(at("A + B"));
	engine.setClock({ rate: 315_360_000, playing: true });
	settle();
	engine.select(at("B"), false);
	settle();
	expect([scene.shown.visible[at("B")], arcs.length > 0]).toEqual([0, true]);
	for (const arc of arcs) expect(Math.hypot(arc.x - pixel(at("A")).x, arc.y - pixel(at("A")).y)).toBeLessThan(1e-6);
	expect(placeNote(model, at("B"), start, 315_360_000, true)).toStartWith("At this speed A and B circle");
});

test("only what one could see otherwise is said to be left out", () => {
	const { engine, scene, at, settle } = open(showcase);
	const leavesOut = (rate: number) => {
		engine.setClock({ rate, playing: true });
		settle();
		return scene.leavesOut;
	};
	engine.select(0);
	settle();
	const moon = at("4 a"), days = Math.abs(scene.model.orrery.nodes[moon]!.period);
	expect(scene.shown.visible[moon]).toBe(0);
	// Fast enough for the moons, which are too close to their planets to show here, but not for a planet.
	const slow = 86_400 * days * 7;
	expect([leavesOut(slow), scene.away[moon]]).toEqual([false, 1]);
	expect([leavesOut(315_360_000), scene.away[at("1")]]).toEqual([true, 1]);
	engine.setClock({ playing: false });
	settle();
	expect(scene.leavesOut).toBe(false);
});

test("a selected pair still fills the view when the time bar takes some of its room, unless somebody has moved it", () => {
	const { engine, at, inside, settle, model } = open(triple, phone);
	engine.select(at("A + B"));
	settle();
	const { distance } = engine["camera"], insets = engine["insets"];
	engine.setInsets({ ...insets, bottom: insets.bottom + 90 });
	settle();
	expect(engine["camera"].distance).toBeGreaterThan(distance * 1.05);
	for (let step = 0; step < 24; step++) {
		engine.setClock({ time: start + step / 24 * pairPeriod(model, at("A + B"))! * 86_400_000, playing: false });
		engine["paint"](0);
		expect([step, inside(at("A")), inside(at("B"))]).toEqual([step, true, true]);
	}
	engine.zoomBy(0.5);
	const moved = engine["camera"].distance;
	engine.setInsets(insets);
	expect([engine["camera"].distance, engine["flight"]]).toEqual([moved, undefined]);
});
