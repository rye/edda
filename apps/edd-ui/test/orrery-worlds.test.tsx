/** The look of worlds with seas, and the map of Earth. */
import { describe, expect, test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";
import { earthHeight, earthMap, earthOutlines, earthWidth } from "../src/next/orrery/earth";
import { lookOf, pictureOf } from "../src/next/orrery/looks";
import type { SystemBody } from "../src/next/orrery/system";
import { worldOf } from "../src/next/orrery/worlds";
import { Planet } from "../src/next/ui/system-art";

const sol = "10477373803";
const body = (rest: Partial<SystemBody> = {}): SystemBody =>
	({ body_id: 3, parent_id: 0, name: "Test 3", kind: "planet", class: "earth_like", radius_km: 6_000, rotation_days: 1, arrival_ls: 500, atmosphere: "earth_like", temperature_k: 288, pressure_atm: 1, ...rest });
const at = (rest?: Partial<SystemBody>, water = false) => worldOf(body(rest), 0.4, water).world;

describe("worlds with seas", () => {
	test("have less ice and less green the hotter they are", () => {
		const worlds = [200, 255, 288, 320].map(temperature_k => at({ temperature_k }));
		for (const [index, { ice, dry }] of worlds.entries()) if (index) {
			expect(ice).toBeGreaterThan(worlds[index - 1]!.ice);
			expect(dry).toBeGreaterThanOrEqual(worlds[index - 1]!.dry);
		}
		// None at all where it is hot.
		expect(worlds.at(-1)!.ice).toBeGreaterThan(1.1);
		expect(worlds.at(-1)!.dry).toBeGreaterThan(worlds[2]!.dry);
	});
	test("have more clouds the more air there is, and none without air", () => {
		const clouds = [0.05, 0.5, 1, 5, 60].map(pressure_atm => at({ pressure_atm }).cloud);
		for (const [index, cloud] of clouds.entries()) if (index) expect(cloud).toBeGreaterThan(clouds[index - 1]!);
		expect(at({ pressure_atm: null, atmosphere: "none" })).toMatchObject({ cloud: 0, dense: 0 });
	});
	test("are mostly sea if they are called water worlds", () => {
		for (const seed of [0, 0.3, 0.7, 0.99]) expect(worldOf(body(), seed, true).world.sea).toBeGreaterThan(worldOf(body(), seed, false).world.sea);
	});
	test("look like Earth where nobody reported how hot they are", () => {
		expect(at({ temperature_k: null, pressure_atm: null })).toEqual(at());
	});
	test("have the coasts of Earth only on Earth", () => {
		expect(lookOf(body(), sol).world!.earth).toBe(true);
		expect(lookOf(body(), "1").world!.earth).toBeUndefined();
		expect(lookOf(body({ body_id: 5 }), sol).world!.earth).toBeUndefined();
	});
	test("have a sky without a gap if their air weighs more than that of ten Earths", () => {
		const water = (pressure_atm: number) => lookOf(body({ class: "water_world", atmosphere: "thick_nitrogen", pressure_atm }), "1");
		expect(water(5).sky).toBeUndefined();
		expect(water(500).sky!.cover).toBe(1);
	});
	test("have ice in the small picture if they are cold", () => {
		const art = (temperature_k: number) => renderToStaticMarkup(<svg><Planet kind="earth_like" {...pictureOf(body({ temperature_k }), "1")} radius={6_000} r={20} /></svg>);
		expect(art(330)).not.toContain("<ellipse");
		expect(art(260).match(/<ellipse/g)!.length).toBe(2);
	});
});

describe("the map of Earth", () => {
	const map = earthMap();
	const land = (longitude: number, latitude: number) => {
		const x = Math.floor((longitude / 360 + 0.5) * earthWidth), y = Math.floor((latitude / 180 + 0.5) * earthHeight);
		return map[(y * earthWidth + x) * 4]! > 127;
	};
	test("has land and sea where they are", () => {
		expect(map.length).toBe(earthWidth * earthHeight * 4);
		for (const [x, y] of [[20, 5], [100, 60], [-100, 45], [-60, -10], [135, -25], [47, -20], [10, 50]]) expect(land(x!, y!)).toBe(true);
		for (const [x, y] of [[-30, 30], [-150, 0], [80, -30], [-20, -30], [170, 30]]) expect(land(x!, y!)).toBe(false);
	});
	test("has the larger islands, too, and is drawn only once", () => {
		for (const [x, y] of [[175.5, -39], [170.5, -44], [-19, 65], [-79, 22], [110, -7.3], [121, 16], [125, 7.5], [146.5, -42]]) expect(land(x!, y!), `${x}, ${y}`).toBe(true);
		expect(earthMap()).toBe(map);
	});
	test("has a third of the planet as land", () => {
		let above = 0, all = 0;
		for (let y = 0; y < earthHeight; y++) for (let x = 0; x < earthWidth; x++) {
			const share = Math.cos(((y + 0.5) / earthHeight - 0.5) * Math.PI);
			all += share;
			if (map[(y * earthWidth + x) * 4]! > 127) above += share;
		}
		expect(above / all).toBeGreaterThan(0.24);
		expect(above / all).toBeLessThan(0.36);
	});
	test("stays on the globe", () => {
		for (const outline of earthOutlines()) for (const [longitude, latitude] of outline) {
			expect(Math.abs(longitude)).toBeLessThanOrEqual(190);
			expect(Math.abs(latitude)).toBeLessThanOrEqual(90);
		}
	});
});
