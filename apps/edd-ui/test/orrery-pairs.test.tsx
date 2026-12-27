import { afterEach, beforeEach, expect, test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";
import { Engine } from "../src/next/orrery/engine";
import { bodyFacts, exactTime, kindName, pairDistance, pairPeriod, placeNote } from "../src/next/orrery/facts";
import { FactsPanel } from "../src/next/orrery/facts-panel";
import { speedFor, speeds, usualOptions, type Scale } from "../src/next/orrery/settings";
import { BodyStrip } from "../src/next/orrery/strip";
import { readSystem, type OrreryRecord, type SystemModel } from "../src/next/orrery/system";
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
	const selected: number[] = [], written: string[] = [];
	const ink = new Proxy({}, { get: (_, key) => key === "measureText" ? (text: string) => ({ width: text.length * 6.5 }) : key === "fillText" ? (text: string) => { written.push(text); } : ignore, set: () => true });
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
			written.length = 0;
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
	return { engine, scene, model, selected, settle, written, pixel, inside, at: (name: string) => named(model, name), marks: () => engine["marks"](scene, engine["view"]!).map(({ index }) => model.entries[index]!.name) };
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
		"Orbit of the pair": "38,379 ls", "Year of the pair": "5,685 years",
	});
	expect(facts(triple, "AB + C")["Share of mass"]).toBe("AB 82%, C 18%");
	expect(facts(triple, "AB + C")["Orbit of the pair"]).toBeUndefined();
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
	expect(bodyFacts(lost, 0).map(({ label }) => label)).toContain("Average distance");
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
