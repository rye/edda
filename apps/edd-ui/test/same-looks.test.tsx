/** One planet has to look the same wherever it is drawn. */
import { afterEach, expect, test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";
import { Disc } from "../src/next/orrery/disc";
import { css, pictureOf, ringSolidity } from "../src/next/orrery/looks";
import { giantStrip, ringStrip, shorten } from "../src/next/orrery/profiles";
import { readSystem, type SystemBody } from "../src/next/orrery/system";
import { BodyArt } from "../src/next/places/bodies";
import { drawnRings, Planet } from "../src/next/ui/system-art";
import type { CommanderReads } from "../src/next/commander-api";
import { openCommander, type CommanderPage } from "./commander-page";

const sol = "10477373803";
/** A giant that is drawn by hand, because it is in Sol, with one ring. */
const saturn: SystemBody = {
	body_id: 13, parent_id: 0, name: "Saturn", kind: "planet", class: "gas_giant_class_1", radius_km: 58_232, temperature_k: 97, rotation_days: 0.44, gas_helium_pct: 25, arrival_ls: 5_000,
	rings: [{ ordinal: 1, name: "Saturn A Ring", class: "icy", mass_mt: 3e10, inner_radius_km: 74_500, outer_radius_km: 140_000 }],
};
const jupiter: SystemBody = { ...saturn, body_id: 7, name: "Jupiter", radius_km: 69_911, arrival_ls: 2_600, rings: null };
/** One whose air hides more than half of its ground. */
const veiled: SystemBody = { body_id: 40, parent_id: 0, name: "Test 40", kind: "planet", class: "rocky", radius_km: 5_000, temperature_k: 520, atmosphere: "thick_nitrogen", pressure_atm: 6, landable: false, arrival_ls: 7_000, rings: null };
const record = { address: sol, name: "Sol", position_ly: [0, 0, 0], updated_at: "2026-01-02T00:00:00Z", bodies: [{ body_id: 0, name: "Sun", kind: "star", class: "G", arrival_ls: 0 }, jupiter, saturn] };

/** The colors of a drawing, for each planet with bands: from the south to the north, and of its rings from the inside. */
function drawn(html: string) {
	const stops = (gradient: string) => [...gradient.matchAll(/<stop[^>]*?stop-color="([^"]+)"(?: stop-opacity="([^"]+)")?/g)].map(([, color, opacity]) => opacity ? `${color} ${opacity}` : color!);
	return html.split("<linearGradient").filter(part => /^[^>]*id="[^"]*light"/.test(part)).map(part => {
		const [bands, rest] = part.split("</linearGradient>") as [string, string];
		const [, from, to] = /y1="([^"]+)" x2="0" y2="([^"]+)"/.exec(bands)!;
		// The top of a drawing has the smaller numbers.
		expect(Number(from)).toBeGreaterThan(Number(to));
		return { bands: stops(bands), rings: rest.split("<radialGradient").filter(gradient => /^[^>]*ring\d/.test(gradient)).map(stops) };
	});
}
/** What `drawn` has to find for a body, in as many steps as it did. */
function expected(body: SystemBody, bands: number, strands: number) {
	const { look, rings } = pictureOf(body, sol);
	const color = ([red, green, blue]: readonly number[]) => css([red!, green!, blue!]);
	return { bands: shorten(giantStrip(look), bands).map(color), rings: rings!.map(ring => shorten(ringStrip(ring), strands).map(part => `${color(part)} ${(part[3] ** 0.7).toFixed(3)}`)) };
}
const same = (found: ReturnType<typeof drawn>[number] | undefined, body: SystemBody) => {
	expect(found).toBeDefined();
	expect(found!.bands.length).toBeGreaterThan(8);
	expect(found).toEqual(expected(body, found!.bands.length, found!.rings[0]?.length ?? 1));
};

let page: CommanderPage | undefined;
afterEach(async () => { await page?.close(); page = undefined; found = foundOf(saturn); bodies = record.bodies; });
const foundOf = (body: SystemBody) => ({ ...body, kind: undefined, system: { address: sol, name: "Sol", position_ly: [0, 0, 0] }, distance_ly: 0, gravity_g: 1, landable: false, claims: null, signals: null, scanned_at: null });
let found = foundOf(saturn), bodies = record.bodies;
const visit = async (path: string, change?: (reads: CommanderReads) => void) => {
	page = await openCommander(path, change, undefined, asked => asked === `/v1/galaxy/system/${sol}` ? { ...record, bodies } : asked.endsWith("/galaxy/bodies") ? { rows: [found], limit: 100, search_complete: true } : undefined);
	return page;
};
const pictures = (selector: string) => page!.all(selector).map(element => element.outerHTML.replaceAll("lineargradient", "linearGradient").replaceAll("radialgradient", "radialGradient"));

/** Both planets at the top of a page, in any order. */
const hero = () => {
	const planets = drawn(pictures("header svg").join("")).toSorted((one, other) => one.rings.length - other.rings.length);
	expect(planets).toHaveLength(2);
	same(planets[0], jupiter);
	same(planets[1], saturn);
};

test("the fixture is one that a wrong address, a missing name and missing rings would change", () => {
	const { bands, rings } = expected(saturn, 22, 12);
	expect(shorten(giantStrip(pictureOf(saturn, "1").look), 22).map(([red, green, blue]) => css([red, green, blue]))).not.toEqual(bands);
	expect(bands).not.toEqual(bands.toReversed());
	expect(rings).toHaveLength(1);
	expect(ringSolidity).toBe(0.62);
});

test("the lists of the orrery and of a system draw the same bands and rings, with the north up", () => {
	const { entries } = readSystem(record);
	for (const body of [saturn, jupiter]) {
		same(drawn(renderToStaticMarkup(<Disc entry={entries.find(entry => entry.body === body)!} />))[0], body);
		for (const tight of [false, true]) same(drawn(renderToStaticMarkup(<BodyArt body={body as Parameters<typeof BodyArt>[0]["body"]} address={sol} tight={tight} />))[0], body);
	}
});

test("the page of a system draws its planets the same at the top and in the list", async () => {
	const { until } = await visit(`/system/${sol}?tab=bodies`);
	await until.call(page!, () => page!.all("details summary svg linearGradient").length === 2);
	hero();
	const [one, other] = drawn(pictures("details summary svg").join(""));
	same(one, jupiter);
	same(other, saturn);
});

const inSol = (reads: CommanderReads) => {
	Object.assign(reads.context.confirmed_location!, { system_address: sol, system_name: "Sol" });
	Object.assign(reads.survey.current_system!, { system_address: sol, name: "Sol" });
	const { system, last_scanned_body: last } = reads.bodyContext;
	Object.assign(system!, { system_address: sol, system_name: "Sol" });
	reads.bodyContext.current_body = null;
	Object.assign(last!, { body_id: "13" });
	Object.assign(last!.dossier!.scan!, { planet_class: "Sudarsky class I gas giant" });
};
test("the commander's pages draw the system and the last scanned body the same", async () => {
	for (const path of ["/commander", "/commander?tab=exploration"]) {
		await visit(path, inSol);
		await page!.until(() => page!.all("header svg linearGradient[id$=light]").length === 2);
		hero();
		if (path.endsWith("exploration")) same(drawn(pictures("main svg[viewBox='-60 -60 120 120']").join(""))[0], saturn);
		await page!.close();
		page = undefined;
	}
});

test("search draws a giant with its rings and what it knows of it", async () => {
	await visit(`/search?mode=exploration&system=${sol}`);
	await page!.until(() => page!.all("main linearGradient").length > 0);
	same(drawn(pictures("main svg").join(""))[0], saturn);
});

test("the only ring of a planet is always drawn, and one that is left out takes no room", () => {
	const far = { ...saturn.rings![0]!, ordinal: 2, inner_radius_km: 900_000, outer_radius_km: 1_000_000 };
	const spans = (rings: SystemBody["rings"]) => drawnRings(pictureOf({ ...saturn, rings }, sol)).map(({ ring }) => ring.to);
	expect(spans([far])).toEqual([1_000_000]);
	expect(spans([...saturn.rings!, far])).toEqual([140_000]);
	expect(spans([{ ...far, outer_radius_km: 2_000_000 }, far])).toEqual([1_000_000]);
	const wide = (rings: SystemBody["rings"], radius_km: number | null = saturn.radius_km!) => {
		const html = renderToStaticMarkup(<Planet {...pictureOf({ ...saturn, rings, radius_km }, sol)} r={10} />);
		return Math.max(0, ...[...html.matchAll(/d="M-([\d.]+) 0A/g)].map(match => +match[1]!));
	};
	expect(wide([far])).toBeCloseTo(24, 5);
	expect(wide([...saturn.rings!, far])).toBeCloseTo(24, 5);
	expect(wide([far], null)).toBe(0);
	const size = (rings: SystemBody["rings"], radius_km: number | null = saturn.radius_km!) => /<circle r="([\d.]+)"/.exec(renderToStaticMarkup(<BodyArt body={{ ...saturn, rings, radius_km } as Parameters<typeof BodyArt>[0]["body"]} address={sol} />))![1];
	expect(size([far], null)).toBe(size(null));
	expect(size([far])).not.toBe(size(null));
});

test("a page that draws again does not work out the looks again", () => {
	const body = structuredClone(saturn);
	expect(pictureOf(body, sol)).toBe(pictureOf(body, sol));
	expect(pictureOf(body, "1")).not.toBe(pictureOf(body, sol));
	expect(pictureOf(body, "1").look).not.toEqual(pictureOf(body, sol).look);
	const { entries } = readSystem({ ...record, bodies: [body] });
	expect(entries[0]!.look).toBe(pictureOf(body, sol).look);
});

/** The colors of worlds without bands, and what is on top of their ground. */
const ground = (html: string) => html.split("<defs>").slice(1).filter(part => /<radialGradient id="[^"]*light"/.test(part)).map(part => {
	const light = /<radialGradient id="[^"]*light".*?<\/radialGradient>/.exec(part)![0];
	return { light: [...light.matchAll(/stop-color="([^"]+)"/g)].map(([, color]) => color), over: [...part.matchAll(/stroke="([^"]+)"[^>]*? opacity="([^"]+)"/g)].map(([, ...found]) => found) };
});
const worldOf = (body: SystemBody) => ground(renderToStaticMarkup(<Planet {...pictureOf(body, sol)} r={20} />))[0]!;

test("a world with air looks the same in the lists, on the page of its system and in search", async () => {
	const drawing = worldOf(veiled);
	expect(drawing.over.length).toBeGreaterThan(3);
	// Without these, the pictures would differ.
	for (const missing of ["pressure_atm", "atmosphere", "temperature_k"] as const) expect(worldOf({ ...veiled, [missing]: null })).not.toEqual(drawing);
	expect(ground(renderToStaticMarkup(<BodyArt body={veiled as Parameters<typeof BodyArt>[0]["body"]} address={sol} />))).toEqual([drawing]);
	expect(ground(renderToStaticMarkup(<Disc entry={readSystem({ ...record, bodies: [veiled] }).entries[0]!} />))).toEqual([drawing]);
	bodies = [record.bodies[0]!, veiled];
	await visit(`/system/${sol}?tab=bodies`);
	await page!.until(() => page!.all("details summary svg defs").length > 0);
	expect(ground(pictures("details summary svg").join(""))).toEqual([drawing]);
	await page!.close();
	found = foundOf(veiled);
	await visit(`/search?mode=exploration&system=${sol}`);
	await page!.until(() => page!.all("main svg defs").length > 0);
	expect(ground(pictures("main svg").join(""))[0]).toEqual(drawing);
});

test("a world that only the commander has scanned has the air of the scan", async () => {
	const scanned = async (landable: boolean) => {
		await visit("/commander?tab=exploration", reads => {
			inSol(reads);
			const { last_scanned_body: last } = reads.bodyContext;
			Object.assign(last!, { body_id: "41" });
			Object.assign(last!.dossier!.scan!, { planet_class: "Rocky body", atmosphere_type: "SilicateVapour", temperature_k: 310, landable });
		});
		const drawn = () => ground(pictures("main svg[viewBox='-60 -60 120 120']").join(""));
		await page!.until(() => drawn().length > 0);
		const found = drawn();
		await page!.close();
		page = undefined;
		return found;
	};
	for (const landable of [true, false]) {
		const body: SystemBody = { body_id: 41, kind: "planet", class: "Rocky body", atmosphere: "silicate_vapour", temperature_k: 310, landable };
		expect(worldOf(body).over.length).toBeGreaterThan(0);
		expect(await scanned(landable)).toEqual([worldOf(body)]);
	}
});
