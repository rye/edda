import { expect, spyOn, test } from "bun:test";
import { createRenderer, drawnPixels, longestPreparation } from "../src/next/orrery/renderer";
import { earthHeight, earthMap, earthWidth } from "../src/next/orrery/earth";
import { fitDistance } from "../src/next/orrery/camera";
import { giantStrip, ringStrip, stripLength } from "../src/next/orrery/profiles";
import { Scene } from "../src/next/orrery/scene";
import { Engine, sample } from "../src/next/orrery/engine";
import { bodyFragments, drawnBy } from "../src/next/orrery/shaders";
import * as shaders from "../src/next/orrery/shaders";
import { surface } from "../src/next/orrery/looks";
import { readSystem, type SystemBody, type SystemStation } from "../src/next/orrery/system";
import { singleStar } from "./orrery-fixtures";

/** A graphics card that draws nothing, but keeps the strips it gets and says what each body and ring is drawn with: the layer, the program and all other values. */
function recorder() {
	const strips: Uint8Array[] = [], pictures: Uint8Array[] = [], bodies: { layer: number; ring?: number; kind: number; program: number; values: Values }[] = [], rings: number[] = [], targets: number[][] = [], ratios: number[] = [];
	let layer = -1, first = -1, count = 0, kind = -1, used: string[] = [];
	// Every program has its own.
	const all = new Map<string[], Values>(), keep = (name: string, value: number | number[]) => { all.set(used, { ...all.get(used), [name]: value }); };
	const own: Record<string, unknown> = {
		getUniformLocation: (_: object, name: string) => name,
		getParameter: () => 256, getShaderInfoLog: () => "", checkFramebufferStatus: () => "FRAMEBUFFER_COMPLETE",
		isContextLost: () => false, getSyncParameter: () => "SIGNALED",
		// One of a single point only keeps the place until the real one is there.
		texImage2D: (...given: unknown[]) => { const last = given.at(-1); if (last instanceof Uint8Array && last.length > 4) pictures.push(last); else if (last === null) targets.push(given.slice(3, 5) as number[]); },
		texImage3D: (...given: unknown[]) => { strips.push(given.at(-1) as Uint8Array); },
		uniform1f: (name: string, value: number) => { keep(name, value); if (name === "layer") layer = value; else if (name === "ratio") ratios.push(value); },
		uniform1i: (name: string, value: number) => { keep(name, value); if (name === "ringCount") count = value; else if (name === "kind") kind = value; },
		createProgram: () => [],
		createShader: () => ({}),
		shaderSource: (shader: { source?: string }, source: string) => { shader.source = source; },
		attachShader: (program: string[], shader: { source: string }) => { program.push(shader.source); },
		useProgram: (program: string[]) => { used = program; },
		uniform3f: (name: string, ...values: number[]) => { keep(name, values); },
		uniform4f: (name: string, ...values: number[]) => { keep(name, values); },
		uniform4fv: (name: string, values: Float32Array) => { keep(name, [...values]); if (name === "rings[0]") first = values[2]!; },
		drawArrays: (shape: string, _: number, points: number) => {
			if (shape !== "TRIANGLE_STRIP" || layer < 0) return;
			if (points > 4) rings.push(layer);
			else bodies.push({ layer, kind, values: all.get(used)!, program: bodyFragments.findIndex(fragment => used.includes(fragment)), ...count > 0 && { ring: first } });
			layer = -1;
		},
	};
	const gl = new Proxy({}, { get: (_, name: string) => name in own ? own[name] : /^[A-Z]/.test(name) ? name : () => ({}) });
	const canvas = { width: 0, height: 0, getContext: () => gl, addEventListener() {}, removeEventListener() {} } as unknown as HTMLCanvasElement;
	return { canvas, strips, pictures, bodies, rings, targets, ratios, own };
}
type Values = Record<string, number | number[]>;

/** The values that a planet gets which fills the view, if it is alone with the star that is in the first place. */
function given(planet: Partial<SystemBody>, record: Partial<Parameters<typeof readSystem>[0]> = {}) {
	const { canvas, bodies, pictures } = recorder(), renderer = createRenderer(canvas)!;
	const [star, , first] = singleStar.bodies as SystemBody[];
	const { rings, ...orbit } = first!, body = { ...orbit, signals: [], ...planet };
	const scene = new Scene(readSystem({ ...singleStar, bodies: [star!, body], ...record })), viewport = { width: 1200, height: 900 };
	scene.rescale({ larger: 0, compressed: 0 });
	scene.move(Date.parse("2026-01-03T00:00:00Z"));
	const focus = scene.model.entries.findIndex(entry => entry.body === body);
	const camera = { focus, offset: [0, 0, 0] as const, distance: fitDistance(scene.layout.radius[focus]! / 0.3, viewport, 0), yaw: 40, pitch: 20 };
	renderer.draw({ scene, camera, view: scene.view(camera, viewport), viewport, ratio: 1, time: 0, backdrop: 0, star: 1, detail: 1, grown: 1, grid: 0, measured: true, stalks: false, plane: 0, selected: -1, hovered: -1, flat: { share: 0 } } as unknown as Parameters<typeof renderer.draw>[0]);
	renderer.dispose();
	const { look, lights } = scene.model.entries[focus]!;
	return { look, lights, pictures, values: bodies.find(({ kind }) => kind === look.surface)!.values };
}
/** As the shaders get them. */
const about = (values: readonly number[]) => values.map(value => expect.closeTo(value, 5));

test("the shaders get the air of a world", () => {
	const world = (atmosphere: string | null, pressure_atm: number) => given({ class: "rocky", landable: false, temperature_k: 250, atmosphere, pressure_atm });
	for (const pressure of [0.01, 1.5, 90]) {
		const { look: { sky }, values } = world("carbon_dioxide", pressure);
		expect(values.haze).toEqual(about([...sky!.haze, sky!.cover]));
		expect(values.wisps).toEqual(about([...sky!.other, sky!.stir]));
		expect(values.air).toEqual(about(sky!.rim));
		expect(values.dense).toBeCloseTo(sky!.dense);
	}
	expect((world("carbon_dioxide", 90).values.haze as number[])[3]).toBeGreaterThan(0.9);
	expect((world(null, 90).values.haze as number[])[3]).toBe(0);
});

test("the shaders get what comes out of the ground, and how hot it is", () => {
	const world = (volcanism: string | null, temperature_k: number, more: Partial<SystemBody> = {}) => given({ class: "rocky", landable: true, atmosphere: null, volcanism, temperature_k, ...more });
	const ways = { major_rocky_magma: 1, minor_silicate_vapor_geysers: 2, water_magma: 3, major_nitrogen_geysers: 4 };
	for (const [volcanism, way] of Object.entries(ways)) for (const kelvin of [130, 900]) {
		const { look: { fresh, heat, young, base }, values } = world(volcanism, kelvin);
		expect(values.way).toBe(way);
		expect(values.fresh).toEqual(about([...fresh!.color, fresh!.much]));
		expect(values.young).toBeCloseTo(young!);
		expect(values.heat).toEqual(about(kelvin > 800 ? [...heat!.color, heat!.much] : [...base, 0]));
	}
	const { values } = world(null, 130);
	expect([values.way, (values.fresh as number[])[3], (values.heat as number[])[3], values.young]).toEqual([0, 0, 0, 0]);
	// The lines of Europa are part of its ground.
	const europa = given({ body_id: 10, class: "icy", atmosphere: null }, { address: "10477373803" });
	expect(europa.look.fresh!.kind).toBe("scars");
	expect(europa.values.way).toBe(0);
	const hot = world(null, 2_000, { atmosphere: "hot_thick_silicate_vapor", pressure_atm: 5.5, landable: false });
	expect((hot.values.heat as number[])[3]).toBeGreaterThan(0.5);
	expect((hot.values.haze as number[])[3]).toBeGreaterThan(0.9);
});

test("each giant and each ring is drawn with its own strip", () => {
	const { canvas, strips, bodies, rings } = recorder(), renderer = createRenderer(canvas)!;
	const scene = new Scene(readSystem(singleStar)), viewport = { width: 1200, height: 900 };
	scene.rescale({ larger: 0, compressed: 0 });
	scene.move(Date.parse("2026-01-03T00:00:00Z"));
	const { entries } = scene.model, focus = entries.findIndex(entry => entry.kind === "planet" && entry.rings.length);
	const camera = { focus, offset: [0, 0, 0] as const, distance: fitDistance(scene.layout.radius[focus]! / 0.3, viewport, 0), yaw: 40, pitch: 20 };
	const view = scene.view(camera, viewport);
	expect(renderer.draw({ scene, camera, view, viewport, ratio: 1, time: 0, backdrop: 0, star: 1, detail: 1, grown: 1, grid: 0, measured: true, stalks: false, plane: 0, selected: -1, hovered: -1, flat: { share: 0 } } as unknown as Parameters<typeof renderer.draw>[0])).toBe(true);
	const bytes = (strip: Float32Array) => [...strip].map(part => Math.round(255 * Math.min(1, Math.max(0, part))));
	const layerAt = (layer: number) => [...strips.at(-1)!.subarray(layer * stripLength * 4, (layer + 1) * stripLength * 4)];
	const { look, ringLooks } = entries[focus]!;
	const drawn = bodies.find(({ ring }) => ring !== undefined)!;
	expect(layerAt(drawn.layer)).toEqual(bytes(giantStrip(look)));
	// What casts the shadow on the planet, and what is around it.
	expect(layerAt(drawn.ring!)).toEqual(bytes(ringStrip(ringLooks[0]!)));
	expect(rings.map(layerAt)).toEqual(ringLooks.map(ring => bytes(ringStrip(ring))));
	expect(rings.length).toBeGreaterThan(0);
	renderer.dispose();
});

test("fewer pixels are fewer everywhere, and everything keeps its size", () => {
	const { canvas, targets, ratios } = recorder(), renderer = createRenderer(canvas)!;
	const scene = new Scene(readSystem(singleStar)), viewport = { width: 1200, height: 900 };
	scene.rescale({ larger: 0, compressed: 0 });
	scene.move(Date.parse("2026-01-03T00:00:00Z"));
	const camera = { focus: 0, offset: [0, 0, 0] as const, distance: fitDistance(scene.layout.radius[0]! / 0.3, viewport, 0), yaw: 40, pitch: 20 };
	const draw = (sharp?: number) => {
		targets.length = ratios.length = 0;
		renderer.draw({ scene, camera, view: scene.view(camera, viewport), viewport, ratio: 2, sharp, time: 0, backdrop: 1, star: 1, detail: 1, grown: 1, grid: 0, measured: true, stalks: false, plane: 0, selected: -1, hovered: -1, flat: { share: 0 } } as unknown as Parameters<typeof renderer.draw>[0]);
		return { drawn: [canvas.width, canvas.height], targets: [...targets], ratios: new Set(ratios) };
	};
	for (const sharp of [undefined, 0.8, 0.65, 1]) {
		const { width, height, ratio } = drawnPixels(viewport, 2, sharp), seen = draw(sharp);
		expect(width / viewport.width).toBeCloseTo(2 * (sharp ?? 1) * drawnPixels(viewport, 2).ratio / 2, 2);
		expect(seen.drawn).toEqual([width, height]);
		// The picture itself, and what shines on its surroundings, each half as large as the one before.
		expect(seen.targets).toEqual([0, 1, 2, 3, 4, 5, 6].map(level => [width >> level, height >> level]));
		expect(seen.ratios).toEqual(new Set([ratio]));
	}
	// Nothing new for one that is just as sharp.
	expect(draw(1).targets).toEqual([]);
	renderer.dispose();
});

/** A graphics card that is done with its pictures at these times, with a clock and a page that both do as they are told. */
async function timing(done: (number | undefined)[], scenario: (page: { ask: (at: number) => void; until: (time: number) => Promise<void>; stall: (ms: number) => void; page: { hidden: boolean }; card: { lost: boolean }; told: (number | undefined)[]; kept: () => number; looks: () => number }) => Promise<void>) {
	const { canvas, own } = recorder(), page = { hidden: false }, card = { lost: false }, told: (number | undefined)[] = [], fences = new Set<object>();
	let now = 0, made = 0, timers: { at: number; go: () => void }[] = [];
	own.fenceSync = () => { const fence = { at: done[made++] }; if (fence.at === undefined) return null; fences.add(fence); return fence; };
	own.getSyncParameter = (fence: { at: number }) => fence.at <= now ? "SIGNALED" : "UNSIGNALED";
	own.deleteSync = (fence: object) => { fences.delete(fence); };
	own.isContextLost = () => card.lost;
	const renderer = createRenderer(canvas)!, before = Object.getOwnPropertyDescriptor(globalThis, "document");
	const clock = spyOn(performance, "now").mockImplementation(() => now), later = spyOn(globalThis, "setTimeout").mockImplementation(((go: () => void, after: number) => { timers.push({ at: now + after, go }); return 0; }) as never);
	Object.defineProperty(globalThis, "document", { value: page, configurable: true, writable: true });
	const until = async (time: number) => {
		for (; now < time; now++) {
			const due = timers.filter(({ at }) => at <= now);
			timers = timers.filter(({ at }) => at > now);
			for (const { go } of due) go();
			await Promise.resolve();
			await Promise.resolve();
		}
	};
	try {
		await scenario({
			until, page, card, told, kept: () => fences.size, looks: () => timers.length, stall: ms => { now += ms; },
			ask: at => { now = at; const index = made; told[index] = NaN; void renderer.timed().then(ms => { told[index] = ms; }); },
		});
		// It stops looking once there is nothing to wait for.
		await until(now + 100);
		expect(timers).toEqual([]);
	} finally {
		clock.mockRestore();
		later.mockRestore();
		if (before) Object.defineProperty(globalThis, "document", before); else Reflect.deleteProperty(globalThis, "document");
	}
}

test("each picture is timed on its own, even if the card has several to draw", async () => {
	await timing([40, 80, 120, 160, 300], async ({ ask, until, told, kept, looks }) => {
		for (const at of [0, 16, 32]) {
			await until(at);
			ask(at);
		}
		await until(60);
		expect(looks()).toBe(1);
		expect(told.map(ms => ms! > 0)).toEqual([true, false, false]);
		ask(60);
		await until(280);
		// The card had nothing to do before this one.
		ask(280);
		await until(320);
		for (const [index, ms] of [40, 40, 40, 40, 20].entries()) expect(Math.abs(told[index]! - ms)).toBeLessThanOrEqual(3);
		expect(kept()).toBe(0);
	});
	// Several that are done between two looks share the time.
	await timing([30, 30], async ({ ask, until, told }) => {
		ask(0);
		ask(0);
		await until(50);
		expect(told[0]! + told[1]!).toBeGreaterThan(26);
		expect(told[1]).toBeGreaterThan(0);
	});
});

test("a picture has no time if the page was busy or hidden, or if the card is gone, and nothing is left of it", async () => {
	await timing([40, 45, 200], async ({ ask, until, stall, told, kept }) => {
		ask(0);
		ask(1);
		await until(10);
		stall(80);
		await until(100);
		expect(told).toEqual([undefined, undefined]);
		expect(kept()).toBe(0);
		// The next one is as usual.
		ask(180);
		await until(220);
		expect(Math.abs(told[2]! - 20)).toBeLessThanOrEqual(3);
		expect(kept()).toBe(0);
	});
	await timing([40], async ({ ask, until, page, told, kept }) => {
		ask(0);
		page.hidden = true;
		await until(60);
		expect([told[0], kept()]).toEqual([undefined, 0]);
	});
	await timing([40], async ({ ask, until, card, told }) => {
		ask(0);
		card.lost = true;
		await until(60);
		expect(told[0]).toBeUndefined();
	});
	// Without a fence, it stops as soon as the card is gone or the page is busy, but never says a time.
	await timing([undefined], async ({ ask, until, stall, told }) => {
		ask(0);
		await until(20);
		stall(80);
		await until(120);
		expect(told[0]).toBeUndefined();
	});
});

/** A card that says what a program is like once `ready`. */
function compiler(right: boolean) {
	const state = { ready: false, asked: 0, used: 0 };
	const own: Record<string, unknown> = {
		getExtension: (name: string) => name === "KHR_parallel_shader_compile" ? { COMPLETION_STATUS_KHR: "COMPLETION_STATUS_KHR" } : {},
		getProgramParameter: (_: object, name: string) => {
			if (name === "COMPLETION_STATUS_KHR") return state.ready;
			state.asked++;
			return right;
		},
		useProgram: () => { state.used++; }, getUniformLocation: () => { state.used++; return {}; },
		getAttachedShaders: () => [], getProgramInfoLog: () => "", isContextLost: () => false,
	};
	const gl = new Proxy({}, { get: (_, name: string) => name in own ? own[name] : /^[A-Z]/.test(name) ? name : () => ({}) });
	return { state, canvas: { getContext: () => gl } as unknown as HTMLCanvasElement };
}

test("nothing asks for the programs before the browser has completed them", async () => {
	const { state, canvas } = compiler(true), renderer = createRenderer(canvas)!;
	let done: boolean | undefined;
	const compiled = renderer.compiled(performance.now() + 10_000).then(right => { done = right; });
	await Bun.sleep(30);
	expect(done).toBeUndefined();
	// That would hold up the page until they are there.
	expect([state.asked, state.used]).toEqual([0, 0]);
	state.ready = true;
	await compiled;
	expect(done).toBe(true);
	expect(state.asked).toBeGreaterThan(0);
});

test("a renderer with a program that is wrong says so, and draws nothing", async () => {
	const { state, canvas } = compiler(false), renderer = createRenderer(canvas)!, { warn } = console;
	state.ready = true;
	console.warn = () => {};
	try { expect(await renderer.compiled(performance.now() + 10_000)).toBe(false); } finally { console.warn = warn; }
	expect(renderer.draw({} as Parameters<typeof renderer.draw>[0])).toBe(false);
});

test("there is a program for each kind of ground, and the one with it draws it", () => {
	const { gas, cloud, star, hole, rock, ice, land, water } = surface;
	expect([gas, cloud, star, hole].map(drawnBy)).toEqual([0, 0, 0, 0]);
	expect([rock, ice, land, water].map(drawnBy)).toEqual([1, 1, 2, 2]);
	for (const [index, name] of ["glowing", "bare", "living"].entries()) expect(bodyFragments.map(fragment => fragment.includes(`${name} = true`))).toEqual([0, 1, 2].map(program => program === index));
});

test("only Earth gets its map, with the east on the right and the north up", () => {
	const earth = { body_id: 3, class: "earth_like", landable: false, temperature_k: 288, pressure_atm: 1 }, sol = { address: "10477373803" };
	const { pictures, values } = given(earth, sol), map = earthMap();
	expect(pictures).toEqual([map]);
	expect(values.way).toBe(5);
	for (const [planet, record] of [[earth, {}], [{ ...earth, body_id: 5 }, sol], [{ ...earth, class: "water_world" }, {}]] as const) {
		const other = given(planet, record);
		expect(other.pictures).toEqual([]);
		expect(other.values.way).toBe(0);
	}
	// Where the shader looks for a place on the ground, in the words of the shader.
	const living = bodyFragments[2]!, [, across, up] = /textureLod\(chart, vec2\((atan\(.*?\) \/ [\d.]+ \+ 0\.5), (asin\(clamp\(.*?\)\) \/ [\d.]+ \+ 0\.5)\)/.exec(living)!;
	const clamp = (value: number, from: number, to: number) => Math.min(to, Math.max(from, value));
	const find = new Function("s", "atan", "asin", "clamp", `return [${across}, ${up}]`) as (s: object, ...rest: unknown[]) => [number, number];
	expect(living).toContain("vec3 s = vec3(dot(n, prime), dot(n, cross(pole, prime)), dot(n, pole));");
	const land = (longitude: number, latitude: number) => {
		const [turn, up] = [longitude * Math.PI / 180, latitude * Math.PI / 180];
		const [x, y] = find({ x: Math.cos(up) * Math.cos(turn), y: Math.cos(up) * Math.sin(turn), z: Math.sin(up) }, Math.atan2, Math.asin, clamp);
		return map[(Math.floor(y * earthHeight) * earthWidth + Math.floor(x * earthWidth)) * 4]! > 127;
	};
	// Australia and Siberia, and the sea at their places in a mirror.
	expect([land(135, -25), land(100, 60)]).toEqual([true, true]);
	expect([land(-135, -25), land(100, -60)]).toEqual([false, false]);
});

test("the shaders get the ports and the towns of the world that they draw", () => {
	const port = (id: string, body_id: number, type: string) => ({ id, name: id, type, body_id });
	const stations = [port("1", 4, "settlement"), port("2", 4, "planetary_port"), port("3", 99, "planetary_port")] as unknown as SystemStation[];
	const bare = given({ body_id: 4, class: "rocky", landable: true, atmosphere: null }, { stations, population: 5e9 });
	const { towns } = bare.lights!;
	expect(towns).toHaveLength(2);
	expect(bare.values).toMatchObject({ townCount: 2, "towns[0]": about(towns.flat()), spread: 0 });
	const living = given({ body_id: 4, class: "earth_like", landable: false, temperature_k: 288, pressure_atm: 1 }, { stations, population: 5e9 });
	expect(living.lights!.spread).toBeGreaterThan(0.5);
	expect(living.values).toMatchObject({ townCount: 0, spread: about([living.lights!.spread])[0] });
	expect(given({ body_id: 4, class: "rocky", landable: true, atmosphere: null }).values).toMatchObject({ townCount: 0, spread: 0 });
});

test("lights are out by day, and those behind the edge of a world are hidden", () => {
	for (const fragment of bodyFragments) {
		const [, night] = /float night = ([^;]+);/.exec(fragment)!;
		const at = (sun: number) => new Function("dot", "smoothstep", "n", "light", `return ${night}`)(() => sun, (from: number, to: number, value: number) => { const part = Math.min(1, Math.max(0, (value - from) / (to - from))); return part * part * (3 - 2 * part); }) as number;
		expect([at(1), at(0.3), at(0.04)]).toEqual([0, 0, 0]);
		expect([at(-0.16), at(-1)]).toEqual([1, 1]);
		// Nothing else adds the lamps to the color.
		expect(fragment.match(/c \+= [^;]*lamps[^;]*;/g)!.map(line => line.startsWith("c += lamps * night * "))).toEqual([true]);
		expect(fragment).toContain("middle = vec3(dot(toward, prime), dot(toward, side), dot(toward, pole));");
	}
	const [, behind] = /if \((dot\(towns\[i\]\.xyz, middle\)[^)]*)\) continue;/.exec(bodyFragments[1]!)!;
	// From three radii away in front, one sees as far as 70.5 degrees from the middle.
	const hidden = (degrees: number) => new Function("dot", "towns", "i", "middle", "away", `return ${behind}`)(() => -Math.cos(degrees * Math.PI / 180), [{}], 0, 0, 3) as boolean;
	expect([0, 60, 70, 71, 89, 120, 180].map(hidden)).toEqual([false, false, false, true, true, true, true]);
});

test("no shader has a smooth step with the larger edge first, which can be anything", () => {
	let steps = 0;
	for (const [name, source] of Object.entries(shaders)) for (const text of [source].flat()) if (typeof text === "string") for (const [step, from, to] of text.matchAll(/smoothstep\((-?[\d.]+), (-?[\d.]+),/g)) {
		steps++;
		expect(Number(from), `${step} in ${name}`).toBeLessThan(Number(to));
	}
	expect(steps).toBeGreaterThan(100);
});

test("each body is drawn by the program for its ground, whatever was drawn before it", () => {
	const { canvas, bodies } = recorder(), renderer = createRenderer(canvas)!;
	const scene = new Scene(readSystem(sample)), viewport = { width: 640, height: 400 }, turned = { yaw: 0, pitch: 35 };
	scene.rescale({ larger: 1, compressed: 0 });
	scene.move(0);
	const { focus, limit } = scene.frame(0, viewport), camera = { ...turned, focus, offset: [0, 0, 0] as const, distance: scene.tight(turned, viewport, { focus, limit }) };
	renderer.draw({ scene, camera, view: scene.view(camera, viewport), viewport, ratio: 1, time: 0, backdrop: 0, star: 1, detail: 1, grown: 1, grid: 0, measured: true, stalks: false, plane: 0, selected: -1, hovered: -1, flat: { share: 0 } } as unknown as Parameters<typeof renderer.draw>[0]);
	expect(new Set(bodies.map(({ kind }) => drawnBy(kind))).size).toBe(bodyFragments.length);
	expect(bodies.map(({ program }) => program)).toEqual(bodies.map(({ kind }) => drawnBy(kind)));
	renderer.dispose();
});

test("everything that draws a body or a ring has drawn one before the orrery opens", async () => {
	const { canvas, bodies, rings } = recorder(), renderer = createRenderer(canvas)!;
	const engine = { renderer, home: 0, camera: { focus: 0, offset: [0, 0, 0], distance: 1, yaw: 0, pitch: 35 } };
	await Engine.prototype.prepare.call(engine as unknown as Engine);
	expect(bodies.map(({ program }) => program)).toEqual([...bodyFragments.keys()].flatMap(program => program ? program : [0, 0]));
	expect(rings.length).toBeGreaterThan(0);
	renderer.dispose();
});

/** The programs that get drawn before the orrery opens, if the graphics card takes so many milliseconds for each. */
async function prepared(each: number) {
	let now = 1_000;
	const drawn: (number | undefined)[] = [], clock = spyOn(performance, "now").mockImplementation(() => now);
	const renderer = {
		compiled: async () => true, draw: ({ only }: { only?: number }) => { drawn.push(only); return true; }, dispose() {},
		finish: async (until: number) => { now = Math.min(now + each, until + 1); },
	};
	const engine = { renderer, home: 0, camera: { focus: 0, offset: [0, 0, 0], distance: 1, yaw: 0, pitch: 35 } };
	try { await Engine.prototype.prepare.call(engine as unknown as Engine); } finally { clock.mockRestore(); }
	return { drawn, took: now - 1_000 };
}
test("slow graphics hold up the opening of the orrery once, not again for each program", async () => {
	expect(await prepared(20)).toEqual({ drawn: [-1, 0, 1, 2], took: 80 });
	expect(await prepared(1_500)).toEqual({ drawn: [-1, 0], took: longestPreparation + 1 });
});
