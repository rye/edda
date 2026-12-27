import { afterEach, beforeEach, expect, test } from "bun:test";
import { chartOf } from "../src/next/orrery/map-layout";
import { markerRadius } from "../src/next/orrery/scene";
import { Engine, type Report } from "../src/next/orrery/engine";
import { usualOptions, type Scale } from "../src/next/orrery/settings";
import { readSystem, type OrreryRecord } from "../src/next/orrery/system";
import { largeSystem } from "./orrery-fixtures";
import { apart, binary, compact, scanned, showcase, triple, wide } from "./orrery-showcase";

/** What a browser gives the engine. Nothing asks for a picture by itself: the tests do. */
const browser = { orreryHeld: { time: Date.parse(scanned) }, requestAnimationFrame: () => 0, cancelAnimationFrame() {}, setTimeout: () => 0, clearTimeout() {} };
const before = Object.getOwnPropertyDescriptor(globalThis, "window");
beforeEach(() => { Object.defineProperty(globalThis, "window", { value: browser, configurable: true, writable: true }); });
afterEach(() => { if (before) Object.defineProperty(globalThis, "window", before); else Reflect.deleteProperty(globalThis, "window"); });

const large = { width: 1_440, height: 900 }, phone = { width: 390, height: 844 };
const ignore = () => {};
const canvas = { getContext: () => null, addEventListener: ignore, removeEventListener: ignore } as unknown as HTMLCanvasElement;
/** An engine that has arrived in a system, with a graphics card that draws nothing. */
function open(record: OrreryRecord, viewport = large, scale: Scale = "larger", report: (report: Report) => void = ignore) {
	const selected: number[] = [];
	const engine = new Engine(canvas, canvas, { select: index => { selected.push(index); }, hover: ignore, report, leave: ignore, drawn: ignore, lost: ignore, restored: ignore });
	engine["renderer"] = { draw: () => true, dispose: ignore } as unknown as Engine["renderer"];
	engine.setOptions({ ...usualOptions, scale });
	engine.resize(viewport, 1);
	engine.setInsets({ left: 0, right: 0, top: 70, bottom: 150 });
	engine.setSystem(readSystem(record));
	engine.setApproach({ share: 1 }, { yaw: 20, pitch: 30 });
	const scene = engine["scene"]!;
	const paint = () => {
		engine["paint"](performance.now());
		return scene.shown;
	};
	/** Ends what is moving. */
	const settle = () => {
		if (engine["flight"]) engine["flight"].start = -1e9;
		engine["morph"].start = -1e9;
		paint();
		return paint();
	};
	settle();
	const at = (id: number) => scene.model.orrery.indexOf.get(id)!;
	return { engine, scene, selected, paint, settle, at };
}

/** Of planets that are as large as they want to be, the radius in pixels at the same distance from the eye. */
const planetSize = ({ scene, engine, at }: ReturnType<typeof open>, id: number) => {
	const depth = scene.shown.screen[at(id) * 3 + 2]!, { distance } = engine["camera"];
	return scene.shown.pixels[at(id)]! * depth / distance / (depth < distance ? Math.sqrt(depth / distance) : 1);
};

test("the flat map shows its bodies although nobody reported an orbit", () => {
	const star = (body_id: number, name: string) => ({ body_id, name, kind: "star" as const, class: "K", radius_km: 500_000, parent_id: 0 });
	const { engine, scene, settle, at } = open({ address: "1", name: "Ossa", bodies: [
		{ body_id: 0, kind: "barycenter", name: "Barycenter" }, star(1, "Ossa A"), star(2, "Ossa B"), { body_id: 3, name: "Ossa A 1", kind: "planet", class: "rocky", radius_km: 3_000, parent_id: 1 },
	] });
	engine.setOpen(false);
	engine.setMap(chartOf(scene.model, 1_200, 600, true), { x: 40, y: 80, zoom: 1 });
	engine["open"].now = 0;
	const { size, pixels, visible } = settle();
	// The size in the scene is what the graphics card draws.
	for (const id of [1, 2, 3]) expect([id, size[at(id)]! > 0, pixels[at(id)]! > 0, visible[at(id)]]).toEqual([id, true, true, 1]);
});

test("all planets keep their size when everything is in view", () => {
	for (const viewport of [large, phone]) {
		const view = open(wide, viewport);
		const first = view.engine["camera"].distance;
		view.engine.visit(-1);
		view.settle();
		expect(view.engine["camera"].distance).toBeGreaterThan(first * 2);
		const shown = view.scene.shown.pixels.slice();
		for (const id of [6, 11, 12, 13]) expect([id, planetSize(view, id) > (viewport === large ? 9.5 : 6)]).toEqual([id, true]);
		// Exactly as large as if bodies never had to grow.
		view.scene.view(view.engine["camera"], viewport, view.engine["center"]);
		expect([...view.scene.shown.pixels]).toEqual([...shown]);
	}
});

test("nothing inside a system is farther away than where bodies have all of their size", () => {
	for (const record of [wide, showcase, compact, binary, apart, largeSystem]) for (const viewport of [large, phone, { width: 2_400, height: 700 }]) {
		const { engine, scene, paint } = open(record, viewport);
		const view = scene.view.bind(scene);
		let full = 0;
		scene.view = (...given) => {
			full = given[5]!;
			return view(...given);
		};
		for (let yaw = 0; yaw < 360; yaw += 45) for (const pitch of [20, 48, 70, 89]) {
			engine["camera"] = { ...engine["camera"], yaw, pitch };
			paint();
			expect(engine["everything"]).toBeLessThanOrEqual(full);
			expect(full / engine["everything"]).toBeLessThan(4);
		}
	}
});

test("turning changes the size of a planet only by how near it is", () => {
	const view = open(wide);
	view.engine.visit(-1);
	view.settle();
	const sizes: number[] = [];
	for (let yaw = 0; yaw < 360; yaw += 15) for (const pitch of [20, 50, 85]) {
		view.engine["camera"] = { ...view.engine["camera"], yaw, pitch };
		view.paint();
		sizes.push(planetSize(view, 11));
	}
	expect(Math.max(...sizes) / Math.min(...sizes)).toBeLessThan(1.03);
});

test("a window that is one pixel wider has bodies of the same size", () => {
	const sizes = (width: number) => {
		const view = open(showcase, { width, height: 760 });
		view.engine.visit(-1);
		view.settle();
		return [5, 10, 16].map(id => planetSize(view, id));
	};
	for (const width of [600, 700, 767, 900, 1_000, 1_199, 1_300]) {
		const [one, other] = [sizes(width), sizes(width + 1)];
		one.forEach((size, index) => expect(Math.abs(other[index]! / size - 1)).toBeLessThan(0.01));
	}
});

test("bodies change to the compressed sizes and back without a jump", () => {
	const view = open(wide);
	const { engine, scene, paint, settle } = view;
	engine.visit(-1);
	settle();
	for (const compressed of [true, false]) {
		const sizes = [scene.shown.pixels.slice()];
		engine.setOptions({ ...usualOptions, scale: compressed ? "compressed" : "larger" });
		// The clocks of the two movements stand at each of these parts of the way.
		for (let share = 0; share <= 1; share += 0.02) {
			const { flight } = engine as unknown as { flight?: { path: { duration: number }; start: number } };
			const lasts = flight?.path.duration ?? 1;
			engine["morph"].start = performance.now() - share * lasts;
			if (flight) flight.start = performance.now() - share * lasts;
			sizes.push(paint().pixels.slice());
		}
		// On the way back to the first view, the camera passes the outermost ones.
		for (const id of compressed ? [5, 6, 11, 12, 13] : [5, 6, 11]) sizes.slice(1).forEach((now, step) => {
			const change = Math.abs(now[view.at(id)]! / sizes[step]![view.at(id)]! - 1);
			expect([id, step, change < (step ? 0.2 : 0.02)]).toEqual([id, step, true]);
		});
		settle();
	}
});

test("on the way in planets start as points and end with all of their size", () => {
	const { engine, paint, at } = open(wide);
	const giant = () => paint().pixels[at(6)]!;
	const end = giant();
	const away = (share: number) => (last: number) => last * 600 ** (1 - share);
	const seen = [0.3, 0.4, 0.5, 0.6, 0.7, 0.8].map(share => {
		engine.setApproach({ share, distance: away(share), star: { x: 720, y: 400 } });
		return giant();
	});
	expect(seen[0]!).toBeLessThan(2.8);
	seen.slice(1).forEach((size, index) => expect(size).toBeGreaterThanOrEqual(seen[index]! * 0.98));
	expect(end).toBeGreaterThan(10);
});

test("a system opens to scale, and the way in ends with the points that it began with", () => {
	expect(usualOptions.scale).toBe("true");
	for (const record of [wide, showcase, binary]) {
		const { engine, scene, paint } = open(record, large, usualOptions.scale);
		const end = paint().pixels.slice(), main = scene.model.order[0]!;
		for (const share of [0.6, 0.7, 0.8, 0.9, 0.97, 0.999]) {
			engine.setApproach({ share, distance: last => last * 600 ** (1 - share), star: { x: 720, y: 400 } });
			const { pixels } = paint();
			scene.model.entries.forEach(({ index, kind, moon }) => {
				if (kind === "planet" && pixels[index]) expect(pixels[index]!).toBe(moon ? markerRadius.moon : markerRadius.planet);
			});
			expect(pixels[main]!).toBeLessThanOrEqual(markerRadius.star);
		}
		expect(paint().pixels[main]!).toBeCloseTo(end[main]!, 1);
	}
});

test("changing between the scales has no jump, even in the middle of another change", () => {
	const view = open(wide, large, "true");
	const { engine, paint, settle, scene } = view;
	const step = (share: number) => {
		engine["morph"].start = performance.now() - share * 900;
		const { flight } = engine as unknown as { flight?: { path: { duration: number }; start: number } };
		if (flight) flight.start = performance.now() - share * flight.path.duration;
		return paint().pixels.slice();
	};
	let before: Float64Array = scene.shown.pixels.slice();
	const smooth = (now: Float64Array) => {
		for (const id of [0, 5, 6, 11]) expect(Math.abs(Math.log(now[view.at(id)]! / before[view.at(id)]!))).toBeLessThan(0.2);
		before = now;
	};
	for (const [scale, until] of [["larger", 1], ["true", 0.5], ["larger", 0.4], ["compressed", 0.5], ["larger", 0.3], ["compressed", 1], ["true", 1]] as const) {
		const from = engine["camera"].distance;
		engine.setOptions({ ...usualOptions, scale });
		for (let share = 0; share <= until; share += 0.02) smooth(step(share));
		if (until === 1) {
			settle();
			before = scene.shown.pixels.slice();
		}
		// Between the two with real distances the view stays where it is.
		if (scale === "larger" && until === 1) expect(engine["camera"].distance).toBe(from);
	}
	expect(before[view.at(6)]!).toBe(markerRadius.planet);
});

test("the note says that everything has its real size only where that is so", () => {
	const reports: Report[] = [];
	const { engine, settle, at } = open(wide, large, "true", report => { reports.push(report); });
	const real = () => {
		engine["reported"] = -1e9;
		settle();
		return reports.at(-1)!.real;
	};
	expect(real()).toBe(false);
	engine.visit(at(6), true);
	settle();
	// Looking straight down on it, there is nothing else.
	engine["camera"] = { ...engine["camera"], pitch: 89 };
	expect(real()).toBe(true);
});

test("a finger reaches farther past the edge of a body than a mouse", () => {
	const { engine, scene, selected, at } = open(wide);
	const [x, y] = [scene.shown.screen[at(6) * 3]!, scene.shown.screen[at(6) * 3 + 1]!], radius = scene.shown.pixels[at(6)]!;
	const by = (away: number) => ({ x, y: y + radius + away });
	const mouse = (away: number) => {
		engine.pointerDown(1, by(away), false);
		engine.pointerUp(1, by(away), true);
	};
	const tried = (go: () => void) => {
		selected.length = 0;
		go();
		return selected[0];
	};
	expect(tried(() => mouse(13.5))).toBe(at(6));
	expect(tried(() => mouse(14.5))).toBeUndefined();
	expect(tried(() => engine.tap(by(21.5), true))).toBe(at(6));
	expect(tried(() => engine.tap(by(22.5), true))).toBeUndefined();
});

test("listening follows the framed body, not a pending selection or a distant system", () => {
	for (const viewport of [large, phone]) {
		const { engine, at, settle } = open(showcase, viewport);
		expect(engine.listeningFocus()?.amount).toBe(0);
		for (const id of [0, 5, 4]) {
			engine.visit(at(id), true);
			settle();
			const focus = engine.listeningFocus();
			expect(focus?.entry?.body.body_id).toBe(id);
			expect(focus?.amount).toBeGreaterThan(.95);
		}
		engine.select(at(1), false);
		expect(engine.listeningFocus()?.entry?.body.body_id).toBe(4);
		engine.setOpen(false);
		expect(engine.listeningFocus()?.entry?.body.body_id).toBe(1);
		engine.setApproach({ share: 0 });
		expect(engine.listeningFocus()).toBeUndefined();
	}
});

test("a selected pair never gives the barycenter or a hidden member a voice", () => {
	for (const scale of ["true", "larger"] as const) {
		const { engine, scene, at, settle } = open(triple, large, scale);
		engine.select(at(1));
		for (const [rate, resolved] of [[2_592_000, true], [315_360_000, false]] as const) {
			engine.setClock({ rate, playing: true });
			settle();
			expect(scene.resolved(at(1))).toBe(resolved);
			const focus = engine.listeningFocus()!;
			expect(focus.amount).toBeGreaterThanOrEqual(0);
			expect(focus.amount).toBeLessThanOrEqual(1);
			if (focus.entry) {
				expect(focus.entry.kind).not.toBe("barycenter");
				expect(scene.shown.visible[focus.entry.index]).toBeGreaterThanOrEqual(.9);
			}
		}
	}
});

test("the voice of a framed planet releases when it moves too fast to show", () => {
	for (const scale of ["true", "larger"] as const) {
		const { engine, at, settle } = open(showcase, large, scale);
		const planet = at(3);
		engine.select(planet);
		engine.visit(planet, true);
		settle();
		// Keep the same framing, but stop following the orbit so it can be hidden.
		engine["focusOn"](at(0));
		settle();
		expect(engine.listeningFocus()?.entry?.index).toBe(planet);
		engine.setClock({ rate: 315_360_000, playing: true });
		expect(settle().visible[planet]).toBe(0);
		expect(engine.listeningFocus()?.amount).toBe(0);
	}
});
