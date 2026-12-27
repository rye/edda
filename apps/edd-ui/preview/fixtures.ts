// Made-up answers for every feed that a page reads. No name, number or place in here is from a real journal.
import { json } from "../src/http";
import { outcomes } from "../test/eddn-fixtures";
import { capture, gap, liveFeed, liveWorker } from "../test/eddn-timeline-fixtures";
import { buildPyramid, encodeLeaf, random, syntheticGalaxy, withUnscanned, type Pyramid } from "../test/explorer-fixtures";
import { comparisonFixture, feedFixtures } from "../test/next-fixtures";
import { largeSystem, missingElements } from "../test/orrery-fixtures";
import { expeditionsPath, type ExpeditionsFeed, type TrailFeed } from "../src/next/explorer/expedition/progress";
import { systemsAnswer } from "../test/expedition-fixtures";
import { activeExpedition, changedExpedition, changedTrail, finishedExpedition, noExpeditions, pastExpeditions, uncheckedExpedition } from "../test/expedition-progress-fixtures";
import { tourAnswer } from "../test/tour-fixtures";
import { estimatesAnswer, gapsAnswer, neighborhood } from "../test/potential-fixtures";
import { isTileScenario, tilesFeed, tileScenarios, type TileScenario } from "../test/tiles-fixtures";
import { binary, eccentric, quadruple, scanned, showcase, triple, wide } from "../test/orrery-showcase";
import type { Bookmark } from "../src/next/bookmarks/api";
import { bookmarkServer, bookmarksNear, manyBookmarks, someBookmarks } from "./bookmarks";
import { colony, colonyAnswer, colonyPages, colonyRecord, emptyColony, emptyColonyRecord } from "./colonies";
import { commanderAnswer, type State } from "./commander";
import { someStances, stanceServer } from "./stances";
import { importsFeed, type Scenario } from "./imports-fixtures";
import { answerPlace, placePages } from "./places";
import { answerDeepSearch, answerPublic, answerSearch, find, searchPages } from "./search";

/** Who opens the page: an administrator, a normal user, nobody yet, or someone at a server without accounts, which may ask for its token. */
export type Persona = "admin" | "user" | "signed-out" | "open" | "token";

const now = Date.now();
const ago = (days: number) => new Date(now - days * 86_400_000).toISOString();
const seconds = (days: number) => Math.floor((now - days * 86_400_000) / 1000);
const system = { address: "7207301546731", name: "Velloran Reach", position_ly: [412.5, -38.25, 1907.75], updated_at: ago(5) };

/** Systems with orbits, all of them in the same place and as if scanned a few days ago. */
const unplaced = { ...missingElements, bodies: missingElements.bodies.map(({ body_id, parent_id, name, kind, class: type }) => ({ body_id, parent_id, name, kind, class: type })) };
const lone = { address: "7207301546790", name: "Cinder Post", body_count: 1, bodies: [{ body_id: 0, name: "Cinder Post", kind: "star" as const, class: "M", subclass: 5, luminosity: "V", radius_km: 251_000, arrival_ls: 0, scanned_at: scanned }] };
/** Somebody was there, and nobody has reported what they found. */
const unseen = { address: "7207301546999", name: "Hollow Meridian", bodies: null };
const orbits = new Map([wide, showcase, binary, triple, eccentric, quadruple, largeSystem, unplaced, lone, unseen].map(record =>
	[record.address, { ...JSON.parse(JSON.stringify(record).replaceAll(scanned, ago(5))) as object, position_ly: system.position_ly, updated_at: ago(5) }]));

const person = (admin: boolean) => ({
	account: { id: "p1", name: admin ? "Maren Holt" : "Tobin Ames", email: admin ? "maren@example.test" : "tobin@example.test", is_admin: admin },
	can: { manage_people: admin, maintain: admin }, session: "s1", recently_verified: admin, sends_mail: false, moved: null,
	passkeys: [
		{ id: "k1", name: "Laptop", domain: "edd.example.test", created_at_unix: seconds(40), last_used_at_unix: seconds(.02) },
		{ id: "k2", name: "Phone", domain: "edd.example.test", created_at_unix: seconds(12), last_used_at_unix: null },
	],
	sessions: [
		{ id: "s1", device: "Firefox on Linux", created_at_unix: seconds(6), last_seen_at_unix: seconds(0) },
		{ id: "s2", device: "Safari on iPhone", created_at_unix: seconds(20), last_seen_at_unix: seconds(2) },
	],
});
const people = { moving_to: null, people: [
	{ id: "p1", name: "Maren Holt", email: "maren@example.test", is_admin: true, is_disabled: false, is_verified: true, passkeys: 2, is_ready: true, link_expires_at_unix: null },
	{ id: "p2", name: "Tobin Ames", email: "tobin@example.test", is_admin: false, is_disabled: false, is_verified: true, passkeys: 1, is_ready: true, link_expires_at_unix: null },
] };
const collectors = { collectors: [{ id: "c1", name: "Gaming PC", approved_by: "Maren Holt", approved_at_unix: seconds(30), last_used_at_unix: seconds(.01), is_revoked: false,
	commanders: [{ frontier_id: "F0000001", name: "Vesper Lane", commander: "vesper", is_accepted: true }] }] };

const tables = ["system", "body", "station", "market_offer"].map((name, index) => ({
	schema: "galaxy", name, total_bytes: 8.4e10 / (index + 1), table_bytes: 6e10 / (index + 1), index_bytes: 2.4e10 / (index + 1),
	live_rows_estimate: Math.round(1.6e8 / (index + 1)), dead_rows_estimate: Math.round(1.1e6 / (index + 1)), last_vacuum: null, last_autovacuum: ago(index), last_analyze: null, last_autoanalyze: ago(.4 * index), can_maintain: true,
}));

const indexes = [["system", "system_pkey", 18_400, 91_250_000], ["system", "system_name_idx", 14_900, 1_204_000], ["market_offer", "market_offer_commodity_idx", 9_300, 402_000],
	["body", "body_pkey", 8_700, 73_100_000], ["body", "body_ring_idx", 2_100, 0], ["station", "station_system_idx", 310, 5_480_000]]
	.map(([table, name, megabytes, scans]) => ({ schema: "edda_galaxy", table, name, bytes: Number(megabytes) * 1e6, scans }));

/** Every answer has a new sample time, as a running server gives. */
const feeds = () => {
	const all = feedFixtures();
	all["search-requests"].comparisons = comparisonFixture(seconds(1));
	const { store } = all.coverage.snapshots!;
	store!.source = "Galaxy database";
	Object.assign(store!.data, { systems: 162_400_000, populated: 21_300, people: "6804000000000" });
	// Coverage & imports has a current chain. This one is older.
	store!.data.spansh_coverage = undefined;
	return all;
};
const workers = (scenario: Scenario) => {
	const at = Date.now(), since = (at - Date.parse("2026-12-13T12:00:00Z")) / 3_600_000;
	const worker = liveWorker({ at, capture: capture(-60 + since, [gap(since - 20, 5400, "disconnected")]) });
	const kinds = outcomes().kinds!.filter(({ classification }) => scenario === "broken" || classification !== "rejected").map((kind, index) => ({ ...kind, last_at: new Date(at - index * 3_900_000).toISOString() }));
	const listener = { ...worker.listener!, endpoint: "tcp://eddn.example:9500", channel_depth_bytes: 2048, channel_byte_limit: 67_108_864, channel_high_water_bytes: 1_048_576, channel_dropped_messages: 0, max_receive_to_durable_ms: 640, last_batch_records: 12 };
	return liveFeed([{ ...worker, listener, outcomes: outcomes({ counts: { rejected: scenario === "broken" ? 12 : 0 }, kinds,
		spool: { bytes: 4_300_000_000, quota_bytes: 10_000_000_000, file_bytes: 4_600_000_000, oldest_sequence: 900_000, oldest_at: ago(3) } }) }], at);
};

let pyramid: Pyramid | undefined;
const clusterSize = 128;
/** A diffuse disk, compact bulge and uneven arms exercise crowded and sparse tiles. */
const galaxy = () => {
	if (pyramid) return pyramid;
	const next = random(4);
	const normal = () => Math.sqrt(-2 * Math.log(1 - next())) * Math.cos(2 * Math.PI * next());
	const systems = syntheticGalaxy(320_000).map((entry, index) => {
		if (index % 45 === 0) return entry;
		const kind = next();
		const radius = kind < .24 ? Math.abs(normal()) * 2800 : -6500 * Math.log((1 - next()) * (1 - next()));
		const arm = index % 4;
		const angle = kind < .54 ? next() * 2 * Math.PI
			: arm * Math.PI / 2 + 2.9 * Math.log1p(radius / 4800) + .28 * Math.sin(radius / 3000 + arm)
				+ normal() * (.14 + 1700 / (radius + 1000));
		return {
			...entry, x: Math.fround(25 + radius * Math.cos(angle)),
			y: Math.fround(normal() * (250 + 1100 * Math.exp(-radius / 4000))),
			z: Math.fround(25_900 + radius * Math.sin(angle)),
		};
	});
	// Around the commander, so that something is near enough to go to.
	const [x, y, z] = system.position_ly, near = [[70, -20, 60], [-150, 30, 20], [30, 60, -190], [-90, -40, -120], [160, 10, 130]]
		.map(([dx, dy, dz], i) => ({ address: BigInt(700_001 + i) << 24n, x: x + dx, y: y + dy, z: z + dz, seenDay: i % 2 ? 65_535 : 4000, flags: 4 }));
	pyramid = buildPyramid([...withUnscanned(systems), ...near], { format: 3, leafCap: 128, weight: clusterSize });
	pyramid.manifestJson.leaf_cap = 128 * clusterSize;
	return pyramid;
};

/** Expand weighted samples only for requested leaves. Every record stays
 * inside the same parent cell so refinement conserves density and ages. One in six has a scan where the
 * others have none, or the other way around. */
function galaxyTile(key: string) {
	const data = galaxy(), tile = data.tiles.get(key);
	if (tile?.kind !== "leaf") return data.bytes.get(key);
	const next = random(tile.level + tile.x * 101 + tile.z * 10007);
	const edge = data.manifest.root.edgeLy / 2 ** tile.level / 32;
	const scatter = (value: number) => (Math.floor(value / edge) + .01 + .98 * next()) * edge;
	return encodeLeaf(tile, Array.from({ length: tile.count * clusterSize }, (_, n) => {
		const i = Math.floor(n / clusterSize);
		return {
			address: (tile.addresses[i] / BigInt(clusterSize)) * BigInt(clusterSize) + BigInt(n % clusterSize),
			x: scatter(tile.positions[i * 3]), y: tile.positions[i * 3 + 1], z: scatter(tile.positions[i * 3 + 2]),
			seenDay: tile.seenDays[i], flags: tile.systemFlags[i] & 2 || next() > 1 / 6 ? tile.systemFlags[i] : tile.systemFlags[i] ^ 4,
		};
	}), { format: 3 });
};

/** What the catalog has about a system of the map, as if every seventh had a scan by now. */
const readUnscanned = (address: string, i: number) => {
	const code = Number(BigInt(address) % 65_521n), letter = (at: number) => String.fromCharCode(65 + (code >> at) % 26);
	return {
		address, name: `Synthuea ${letter(0)}${letter(3)}-${letter(6)} d${code % 14}-${code % 97}`, position_ly: [0, 0, 0], star_class: ["K", "M", "G", "F", "TTS", "N", undefined][code % 7],
		body_count: i % 7 === 6 ? 9 : null, updated_at: code % 3 ? ago(30 + code % 900) : null,
		population: null, society_at: null, factions_at: null, power_at: null, known_bodies: 0, bodies: null, known_stations: code % 9 ? 0 : 1, stations: null,
	};
};

/** The answer to a request, or undefined if the server has none. */
export async function answer(request: Request, persona: Persona, commanders: number, state: State, asScenario: Scenario | TileScenario = "covered", asked = 0): Promise<Response | undefined> {
	const [scenario, tiles]: [Scenario, TileScenario] = isTileScenario(asScenario) ? ["covered", asScenario] : [asScenario, "tiles-live"];
	const { pathname, searchParams } = new URL(request.url);
	const reply = (body: unknown, status = 200) => json(JSON.stringify(body), status);
	if (pathname === "/dashboard/session") return reply({ trusted_devices: persona === "open", accounts: persona !== "open" && persona !== "token" });
	if (persona === "signed-out") {
		const found = pathname.startsWith("/v1/public/") && answerPublic(pathname, request.method === "POST" ? await request.json() as Record<string, unknown> : undefined);
		return found ? reply(found.body, found.status) : reply({ error: "signed_out" }, 401);
	}
	if (pathname === "/v1/account") return reply(person(persona === "admin"));
	if (pathname === "/v1/account/people") return reply(people);
	if (pathname === "/v1/account/collectors") return reply(collectors);
	if (persona === "user" && /^\/v1\/dashboard\/(?:eddn|database|maintenance|deep-searches|galaxy\/(?!explorer|density))/.test(pathname)) return reply({ error: "admin_required" }, 403);
	if (pathname === "/v1/dashboard/commanders") return reply({ commanders: [
		{ id: "vesper", name: "Vesper Lane", is_available: true }, { id: "ines", name: "Ines Corvane", is_available: true },
	].slice(0, commanders) });
	const body = request.method !== "GET" ? await request.clone().json().catch(() => ({})) as Record<string, unknown> : {};
	if (pathname === expeditionsPath) return reply(noExpeditions);
	if (pathname.startsWith("/v1/galaxy/system/") && state === "down") return reply({ error: "unavailable" }, 503);
	const known = orbits.get(pathname.slice("/v1/galaxy/system/".length));
	if (known) return reply(known);
	if (pathname.endsWith("/boxel-estimates")) return state === "down" ? undefined
		: reply(estimatesAnswer(body, state === "old" ? () => ({ state: "unavailable" }) : neighborhood));
	if (pathname.endsWith("/galaxy/grand-tour")) return reply(tourAnswer(body, state === "old" ? { is_best_so_far: true, is_plotted: false } : {}));
	if (pathname.endsWith("/boxel-gaps")) return reply(gapsAnswer(body, neighborhood));
	if (pathname === "/v1/galaxy/system/90000000001") return reply({ address: "90000000001", name: "Synthuea Start", position_ly: [0, 0, 0], updated_at: ago(2) });
	const { center, filter } = body as { center?: number[]; filter?: { catalog?: string[]; survey?: string; star_classes?: string[] } };
	// Only the planner of trips asks for these around a place without a name.
	if (pathname.endsWith("/galaxy/systems") && Array.isArray(center) && (filter?.catalog || filter?.survey === "overview" || filter?.star_classes?.includes("B_supergiant"))) {
		return state === "old" && filter.survey ? reply({ error: "galaxy_query_timeout" }, 503) : reply({ ...systemsAnswer(body), ...state === "old" && filter.catalog?.[0] === "undated" && { search_complete: false, searched_radius_ly: 41.2 } });
	}
	if (pathname.startsWith("/v1/dashboard/bookmarks")) {
		const kept = persona === "open" ? { status: 200, body: { kept: "browser", most: 1000 } }
			: bookmarkServer(state === "empty" ? [] : state === "long" ? manyBookmarks(500) : someBookmarks, 1000, "p1")(pathname, request.method, body)!;
		return reply(kept.body, kept.status);
	}
	if (pathname === "/v1/dashboard/stances") {
		const kept = persona === "open" ? { status: 200, body: { kept: "browser", commander: "synthetic", most: 200 } } : stanceServer(state === "empty" || state === "old" ? [] : someStances, 200, "p1")(pathname, request.method, body)!;
		return reply(kept.body, kept.status);
	}
	if (pathname.startsWith("/v1/dashboard/colony-plans")) {
		const kept = persona === "open" ? { status: 200, body: { kept: "browser", most: 100 } } : colonyAnswer(state, pathname, request.method, body);
		return reply(kept.body, kept.status);
	}
	if (pathname.endsWith("/galaxy/read-systems")) return reply({ systems: (body.systems as string[]).map((system, i) => system === colony.address ? colonyRecord : system === emptyColony.address ? emptyColonyRecord : readUnscanned(system, i)) });
	const place = answerPlace(pathname, searchParams, body) ?? answerDeepSearch(pathname, request.method) ?? answerSearch(pathname, body);
	if (place) return reply(place.body, place.status);
	if (pathname.startsWith("/v1/dashboard/commander/")) {
		const read = commanderAnswer(new URL(request.url), state);
		return read && reply(read.body, read.status);
	}
	if (pathname === "/v1/galaxy/systems") return searchParams.size ? reply({ systems: [system].filter(({ name }) => name.toLowerCase().startsWith((searchParams.get("q") ?? "").toLowerCase())), search_complete: true }) : reply({ error: "missing_query" }, 400);
	if (pathname === "/v1/dashboard/galaxy/explorer") return reply({
		status: "available", generation: "7", format: 3, started_at: ago(.6), completed_at: ago(.5), manifest: galaxy().manifestJson,
	});
	const tile = pathname.match(/^\/v1\/dashboard\/galaxy\/explorer\/tiles\/\d+\/(\d+\/\d+\/\d+)$/);
	if (tile) {
		const bytes = galaxyTile(tile[1]);
		return bytes && new Response(bytes.slice(0));
	}
	if (pathname === "/v1/dashboard/galaxy/tiles") return reply(tilesFeed(tiles, now));
	if (pathname === "/v1/dashboard/galaxy/imports") return scenario === "stale" && asked ? reply({ error: "unavailable" }, 503) : reply(importsFeed(scenario, now));
	if (pathname === "/v1/dashboard/galaxy/eddn-status") return reply(workers(scenario));
	if (pathname === "/v1/dashboard/galaxy/density") return reply(feeds().coverage);
	if (pathname.startsWith("/v1/dashboard/galaxy/")) {
		const feed = feeds()[pathname.slice("/v1/dashboard/galaxy/".length) as keyof ReturnType<typeof feeds>];
		return feed && reply(feed);
	}
	if (pathname === "/v1/dashboard/database") return reply({
		status: "available", sampled_at_unix: seconds(0), tables, indexes,
		database: { name: "example", size_bytes: 1.9e11, maintenance_user: "maintainer", connections: 9, cache_hit_ratio: .984, deadlocks: 0 },
		activity: { active: 2, waiting: 0, idle_in_transaction: 0, autovacuum: 1 },
	});
	if (pathname === "/v1/dashboard/eddn/capture") return reply({ running: true, connected: true, failed: false, last_frame_at: new Date().toISOString(), channel_depth_bytes: 0 });
	if (pathname === "/v1/dashboard/eddn") return reply({ status: "available", source_id: "a", through: "12", pending: "0", filter: { scope: "nearby", location: { system_name: system.name } }, events: [
		{ source: "eddn", sequence: "12", id: "eddn:12", kind: "FSDJump", payload: { StarSystem: "Osk Tarrin" }, observed_at: ago(0) },
	] });
	if (pathname === "/v1/dashboard/events") return new Response(new ReadableStream({
		start: controller => controller.enqueue(new TextEncoder().encode('data: {"type":"ready","latest_sequence":4812}\n\n'
			+ 'data: {"type":"event","event":{"kind":"FSDJump","payload":{"StarSystem":"Velloran Reach","JumpDist":38.2}}}\n\n'
			+ [["Scan", { BodyName: "Velloran Reach 4" }], ["ScanOrganic", { Species_Localised: "Bacterium Aurasus" }], ["MaterialCollected", { Name: "zinc", Count: 3 }], ["Docked", { StationName: "Calloway Dock" }], ["FuelScoop", {}]]
				.map(([kind, payload]) => `data: ${JSON.stringify({ type: "event", event: { kind, payload } })}\n\n`).join(""))),
	}), { headers: { "content-type": "text/event-stream" } });
}

export interface Page { name: string; path: string; as?: Persona; commanders?: number; state?: State; scenario?: Scenario | TileScenario;
	/** A selector of what to press first. */
	press?: string;
	/** A script that runs before the page's own. */
	before?: string;
	/** Only in windows of these sizes. */
	at?: [width: number, height: number][];
	/** A script that does something else on the page first. It can give a list of what is wrong. */
	act?: string;
	/** How long nothing may change before the picture, in milliseconds. */
	quiet?: number;
	/** Wider windows have no such state. */
	widest?: number;
	/** Also in windows that are wide and low, such as those of a phone on its side. */
	low?: boolean;
	/** Shows only what is in the window without scrolling, and not the whole page. */
	fold?: boolean;
	/** Stops at this part of the way from the galaxy map, 0, into the selected system, 1. */
	share?: number }

const inside = (address: string, view: string) => `/explorer?m=3d&t=${system.position_ly.join(",")}&d=2&yaw=20&pitch=30&system=${address}${view && `&view=${view}`}`;

/** The estimates of unlisted systems are an advanced part, which this browser has switched on. */
const estimates = 'localStorage.setItem("eddington.explorer.estimates", "true");';
/** Opens the planner of a trip, plans one for a ship with this range, and shows its names to try if asked to. */
const planTrip = (range = "", then = "") => `(async () => {
	const wait = async find => { for (let i = 0; i < 160; i++) { const found = find(); if (found) return found; await new Promise(done => setTimeout(done, 50)); } };
	const button = text => () => [...document.querySelectorAll(".explorer-panels button")].find(button => button.textContent.startsWith(text) && !button.disabled);
	if (document.querySelector(".explorer-potential h2 [aria-expanded=false]")) button("Estimated")().click();
	// The start is the selected system, which is there once its record is.
	(await wait(() => [...document.querySelectorAll(".explorer-potential button")].find(button => button.textContent === "Plan expedition"))).click();
	const form = await wait(() => document.querySelector(".explorer-panels form"));
	// The system's own panel would hide the plan on a phone.
	const set = (field, value) => { Object.getOwnPropertyDescriptor(Object.getPrototypeOf(field), "value").set.call(field, value); field.dispatchEvent(new Event(field.tagName === "SELECT" ? "change" : "input", { bubbles: true })); };
	const start = await wait(() => form.querySelector("select option[value=selected]"));
	set(start.parentElement, "selected");
	if (!${JSON.stringify(range)}) return form.closest("section").scrollIntoView();
	set(form.querySelector("input[type=number]"), ${JSON.stringify(range)});
	await new Promise(done => setTimeout(done, 50));
	form.requestSubmit();
	await wait(() => /known target/.test(form.closest("section").querySelector("[role=status]").textContent));
	if (${JSON.stringify(then)} === "names") { (await wait(button("Names to try"))).click(); (await wait(() => document.querySelector(".explorer-panels ul [aria-label^='Copy Synthuea AB']"))).scrollIntoView({ block: "center" }); }
	else form.closest("section").scrollIntoView();
	if (${JSON.stringify(then)} === "trip") (await wait(button("Show the trip"))).click();
	if (${JSON.stringify(then)} === "stops") await new Promise(done => setTimeout(done, 1500)), document.querySelector("ol[aria-label='Stops in order'] > li:nth-child(3)").scrollIntoView();
})()`;

/** Opens the nearest targets and looks for this kind, near the middle of the view. */
const findTargets = (kind: string) => `(async () => {
	const wait = async find => { for (let i = 0; i < 160; i++) { const found = find(); if (found) return found; await new Promise(done => setTimeout(done, 50)); } };
	(await wait(() => document.querySelector(".explorer-map"))).dispatchEvent(new KeyboardEvent("keydown", { key: "t", bubbles: true }));
	const select = await wait(() => document.querySelector(".explorer-targets select"));
	Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value").set.call(select, ${JSON.stringify(kind)});
	select.dispatchEvent(new Event("change", { bubbles: true }));
	await new Promise(done => setTimeout(done, 50));
	[...document.querySelectorAll(".explorer-targets button")].find(button => button.textContent === "Find targets").click();
	await wait(() => document.querySelector(".explorer-target-list"));
})()`;

/** What a search finds is here, a few light-years apart. */
const foundNear = (at: readonly number[]) => `{ const { fetch } = window; window.fetch = async (input, init) => {
	const response = await fetch(input, init);
	if (!String(input?.url ?? input).includes("/search/galaxy/stations")) return response;
	const answer = await response.json();
	answer.rows.forEach(({ system }, index) => { system.position_ly = ${JSON.stringify(at)}.map((axis, side) => axis + [7 * index - 14, 0, 4 * (index % 3)][side]); });
	return Response.json(answer);
}; }`;
/** The server keeps this trip, and where it went. The times are moved near today. */
const following = (feed: ExpeditionsFeed, trail?: TrailFeed) => {
	const later = Date.now() - 1_800_000 - Date.parse("2026-01-01T01:30:00Z");
	const moved = (body: unknown) => JSON.stringify(body).replaceAll(/"20\d\d-\d\d-\d\dT[\d:]+Z"/g, time => JSON.stringify(new Date(Date.parse(JSON.parse(time)) + later).toISOString()));
	return `{ const { fetch } = window; window.fetch = (input, init) => { const path = String(input?.url ?? input); return path.startsWith(${JSON.stringify(`${expeditionsPath}/trail`)}) ? Promise.resolve(${trail ? `Response.json(${moved(trail)})` : 'new Response(null, { status: 503 })'})
		: path.startsWith(${JSON.stringify(expeditionsPath)}) ? Promise.resolve(Response.json(${moved(feed)})) : fetch(input, init); }; }`;
};
/** The same trip somewhere else. */
const movedBy = (by: readonly number[], feeds: [ExpeditionsFeed, TrailFeed]): typeof feeds => JSON.parse(JSON.stringify(feeds, (key, value) =>
	key === "position_ly" && value ? value.map((axis: number, index: number) => axis + by[index]) : value));
/** Lists the stars without a scan in the middle, and folds the list again on a phone and moves them out from under the panels. */
const openUnscanned = `(async () => {
	const wait = async find => { for (let i = 0; i < 160; i++) { const found = find(); if (found) return found; await new Promise(done => setTimeout(done, 50)); } };
	const fold = await wait(() => document.querySelector(".explorer-nearest h2 button"));
	if (fold.ariaExpanded === "false") fold.click();
	if (!await wait(() => document.querySelector(".explorer-unscanned li"))) return ["lists stars without a scan"];
	const field = document.querySelector(".explorer-nearest select"), rows = () => document.querySelector(".explorer-unscanned li")?.textContent, before = rows();
	if (field.value !== "view") {
		Object.getOwnPropertyDescriptor(Object.getPrototypeOf(field), "value").set.call(field, "view");
		field.dispatchEvent(new Event("change", { bubbles: true }));
		await wait(() => rows() && rows() !== before);
	}
	if (innerWidth >= 832) return;
	fold.click();
	for (let i = 0; i < 3; i++) document.querySelector(".explorer-map").dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true }));
})()`;
/** Presses a shortcut of the search form. */
const pressPreset = (label: string) => `[...document.querySelectorAll(".search-form button")].find(button => button.textContent.startsWith(${JSON.stringify(label)})).click()`;
/** These bookmarks, wherever the page is. */
const keeping = (bookmarks: readonly Bookmark[]) => `{ const { fetch } = window; window.fetch = (input, init) => String(input?.url ?? input).startsWith("/v1/dashboard/bookmarks")
	? Promise.resolve(Response.json(${JSON.stringify({ kept: "account", account: "p1", most: 1000, bookmarks })})) : fetch(input, init); }`;
/** Opens the panel of the trip, and what this finds in it. */
const openTrip = (then = "") => `(async () => {
	const wait = async find => { for (let i = 0; i < 160; i++) { const found = find(); if (found) return found; await new Promise(done => setTimeout(done, 50)); } };
	const panel = await wait(() => [...document.querySelectorAll(".explorer-panels section")].find(section => section.querySelector("h2")?.textContent === "Expedition"));
	const fold = await wait(() => panel.querySelector(".system-panel-header [aria-expanded]"));
	if (fold.ariaExpanded === "false") fold.click();
	await wait(() => panel.querySelector("ol")?.checkVisibility());
	const button = text => [...panel.querySelectorAll("button")].find(button => button.textContent.startsWith(text));
	${then}
})()`;

/** Where little room is left beside the map, and with room. */
const mapSizes: Page["at"] = [[320, 568], [390, 844], [667, 375], [768, 1024], [820, 1180], [1440, 900]];
const mapButtons = 'localStorage.setItem("eddington.explorer.mapButtons", "true");';
/** Only the coarsest tile of the map arrives. */
const slowTiles = `{ const { fetch } = window; window.fetch = (input, init) => /\\/tiles\\/\\d+\\/[1-9]/.test(String(input?.url ?? input)) ? new Promise(() => {}) : fetch(input, init); }`;

/** Plans a Grand Tour with this aim, from the selected system, and does this with the panel. */
const planGrandTour = (aim = "", then = "") => `(async () => {
	const wait = async find => { for (let i = 0; i < 60; i++) { const found = find(); if (found) return found; await new Promise(done => setTimeout(done, 50)); } };
	const panel = await wait(() => [...document.querySelectorAll(".explorer-panels section")].find(section => section.querySelector("h2")?.textContent === "Grand Tour"));
	const button = text => [...panel.querySelectorAll("button")].find(button => button.textContent.startsWith(text) && !button.disabled);
	const set = (field, value) => { Object.getOwnPropertyDescriptor(Object.getPrototypeOf(field), "value").set.call(field, value); field.dispatchEvent(new Event(field.tagName === "SELECT" ? "change" : "input", { bubbles: true })); };
	const start = await wait(() => panel.querySelector("select option[value=selected]"));
	set(start.parentElement, "selected");
	// The range comes from the ship, unless the server has none.
	if (!await wait(() => panel.querySelector("input[step=any]").value)) set(panel.querySelector("input[step=any]"), "42.5");
	if (${JSON.stringify(aim)}) {
		panel.querySelector("input[value=" + ${JSON.stringify(aim)} + "]").click();
		await new Promise(done => setTimeout(done, 50));
		if (${JSON.stringify(aim)} === "scenic_route") button("To ").click();
		await new Promise(done => setTimeout(done, 50));
		panel.querySelector("form").requestSubmit();
		await wait(() => panel.querySelector("ol[aria-label='Stops of the tour']") ?? /busy|planned right now/.test(panel.querySelector("[role=status]").textContent));
	}
	panel.scrollIntoView();
	${then}
})()`;
const tourPath = "/explorer?m=2d&t=30,0,20&d=260&system=90000000001&trip=plan";

/** Every page, and the states that look different. */
export const pages: Page[] = [
	{ name: "components", path: "/components" },
	{ name: "galaxy", path: "/explorer" },
	{ name: "galaxy-3d", path: "/explorer?m=3d" },
	{ name: "galaxy-user", path: "/explorer", as: "user" },
	{ name: "galaxy-color", path: "/explorer", press: '[aria-label^="Color by:"]' },
	{ name: "galaxy-fly-to", path: "/explorer", press: ".explorer-toolbar > :nth-child(3) > button" },
	{ name: "galaxy-options", path: "/explorer", press: ".explorer-toolbar > :nth-child(4) > button" },
	...[["", ""], ["-options", ""], ["-search", `await wait(300); key("/", false); await wait(100); await ${find("vel")}; await wait(900);`],
		["-filters", `await wait(300); key("/", false); await wait(100); await ${find("", true)}; await wait(300);`]]
		.map(([more, then]): Page => ({ name: `galaxy-clear${more}`, path: "/explorer", low: true, press: more === "-options" ? ".explorer-toolbar button" : undefined, act: `(async () => {
			const wait = ms => new Promise(done => setTimeout(done, ms));
			const key = (key, shiftKey) => document.body.dispatchEvent(new KeyboardEvent("keydown", { key, shiftKey, bubbles: true, cancelable: true }));
			// The keyboard is on a link of the header, which goes away.
			[...document.querySelectorAll("header a")].find(link => link.checkVisibility()).focus();
			key("H", true);
			await wait(100);
			const lost = document.activeElement !== document.querySelector(".explorer-toolbar button");
			${then}
			return lost ? ["loses the focus with the header"] : [];
		})()` })),
	...["2d", "3d"].flatMap((mode): Page[] => {
		const path = `/explorer?m=${mode}&t=100,0,250&d=1100&yaw=20&pitch=50&layer=potential`;
		return [
			{ name: `galaxy-potential-${mode}`, path, before: estimates, low: true },
			{ name: `galaxy-potential-cube-${mode}`, path, before: estimates, low: true, act: `(async () => {
				// The panel waits until the map is still before it asks.
				const press = async text => {
					for (let i = 0; i < 100; i++) {
						const found = [...document.querySelectorAll(".explorer-potential button")].find(button => button.textContent.startsWith(text));
						if (found) return found.click();
						await new Promise(done => setTimeout(done, 50));
					}
				};
				if (document.querySelector(".explorer-potential h2 [aria-expanded=false]")) await press("Estimated");
				await press("About");
				await press("Find names");
				for (let i = 0; i < 100 && !document.querySelector(".explorer-names ul"); i++) await new Promise(done => setTimeout(done, 50));
				document.querySelector(".explorer-cube").scrollIntoView();
			})()` },
			{ name: `galaxy-potential-unread-${mode}`, path, before: estimates, state: "old" },
			{ name: `galaxy-potential-missing-${mode}`, path, before: estimates, state: "down" },
		];
	}),
	{ name: "grand-tour-form", path: tourPath, low: true, act: planGrandTour() },
	{ name: "grand-tour-more", path: tourPath, act: planGrandTour("", 'const more = [...panel.querySelectorAll("details")].at(-1); more.open = true; more.scrollIntoView();') },
	{ name: "grand-tour-payday", path: tourPath, low: true, act: planGrandTour("payday"), quiet: 1000 },
	{ name: "grand-tour-stops", path: tourPath, act: planGrandTour("payday", 'panel.querySelector("ol details").open = true; panel.querySelector("ol").scrollIntoView();'), quiet: 1000 },
	{ name: "grand-tour-first", path: tourPath, act: planGrandTour("first_light", 'panel.querySelector("ol").scrollIntoView();'), quiet: 1000 },
	{ name: "grand-tour-scenic", path: tourPath, act: planGrandTour("scenic_route"), quiet: 1000 },
	{ name: "grand-tour-sights", path: tourPath, act: planGrandTour("scenic_route", 'panel.querySelector("ol").scrollIntoView();'), quiet: 1000 },
	{ name: "grand-tour-map", path: "/explorer?m=3d&t=30,0,20&d=260&yaw=20&pitch=50&system=90000000001&trip=plan", act: planGrandTour("payday", 'button("Show on the map").click();'), quiet: 1500 },
	{ name: "grand-tour-cut", path: tourPath, state: "old", act: planGrandTour("payday"), quiet: 1000 },
	{ name: "grand-tour-busy", path: tourPath, before: `{ const { fetch } = window; window.fetch = (input, init) => String(input?.url ?? input).endsWith("/galaxy/grand-tour") ? Promise.resolve(Response.json({ error: "grand_tour_busy" }, { status: 503 })) : fetch(input, init); }`, act: planGrandTour("payday"), quiet: 1000 },
	...["2d", "3d"].map((mode): Page => ({ name: `galaxy-expedition-${mode}`, path: `/explorer?m=${mode}&t=45,0,20&d=260&yaw=20&pitch=50&layer=potential&system=90000000001`, before: estimates, low: true, act: planTrip("20"), quiet: 1500 })),
	{ name: "galaxy-expedition-form", path: "/explorer?m=2d&t=45,0,20&d=260&layer=potential&system=90000000001", before: estimates, low: true, act: planTrip() },
	{ name: "galaxy-expedition-names", path: "/explorer?m=2d&t=45,0,20&d=260&layer=potential&system=90000000001", before: estimates, act: planTrip("20", "names") },
	...["stops", "trip"].map((part): Page => ({ name: `galaxy-expedition-${part}`, path: "/explorer?m=3d&t=45,0,20&d=260&yaw=20&pitch=50&layer=potential&system=90000000001", before: estimates, act: planTrip("20", part), quiet: 1500 })),
	{ name: "galaxy-expedition-none", path: "/explorer?m=2d&t=45,0,20&d=260&layer=potential&system=90000000001", before: estimates, act: planTrip("2") },
	{ name: "galaxy-expedition-unread", path: "/explorer?m=2d&t=45,0,20&d=260&layer=potential&system=90000000001", before: estimates, state: "old", act: planTrip("20") },
	...["2d", "3d"].map((mode): Page => ({ name: `galaxy-trip-${mode}`, path: `/explorer?m=${mode}&t=45,0,20&d=200&yaw=20&pitch=50`, low: true, before: following(activeExpedition), act: openTrip(), quiet: 1000 })),
	{ name: "galaxy-trip-folded", path: "/explorer?m=2d&t=45,0,20&d=200", before: following(changedExpedition, changedTrail), quiet: 1000 },
	{ name: "galaxy-trip-stops", path: "/explorer?m=2d&t=45,0,20&d=200", before: following(activeExpedition), act: openTrip('panel.querySelectorAll("ol details").forEach(details => { details.open = true; }); panel.querySelector("ol[aria-label^=Stops]").scrollIntoView();'), quiet: 1000 },
	{ name: "galaxy-trip-reasons", path: "/explorer?m=2d&t=45,0,20&d=200", before: following(activeExpedition), act: openTrip('const table = panel.querySelector("table"); table.closest("details").open = true; table.scrollIntoView();'), quiet: 1000 },
	{ name: "galaxy-trip-map", path: "/explorer?m=3d&t=45,0,20&d=200&yaw=20&pitch=50", before: following(changedExpedition, changedTrail), act: openTrip('button("Show the trip").click();'), quiet: 1500 },
	...([["", ""], ["-aim", 'button("Change aim").click();'], ["-add", 'button("Add a stop").click();'],
		["-trail", 'const back = await wait(() => button("Back the way")); back.click(); back.scrollIntoView();']] as const).map(([more, then]): Page =>
		({ name: `galaxy-trip-changed${more}`, path: "/explorer?m=2d&t=30,0,30&d=110&trip=open", before: following(changedExpedition, changedTrail), act: openTrip(then), quiet: 1000 })),
	{ name: "galaxy-trip-start", path: "/explorer?m=2d&t=45,0,20&d=200&trip=open", before: following(pastExpeditions), quiet: 1000 },
	{ name: "commander-trip", path: "/commander?tab=travel", before: following(changedExpedition), quiet: 1000 },
	{ name: "galaxy-trip-unchecked", path: "/explorer?m=2d&t=45,0,20&d=200", as: "user", before: following(uncheckedExpedition), act: openTrip(), quiet: 1000 },
	{ name: "galaxy-trip-finished", path: "/explorer?m=2d&t=45,0,20&d=200", before: following(finishedExpedition), act: openTrip('button("Delete").click();'), quiet: 1000 },
	...[["whole", "m=2d"], ["whole-3d", "m=3d&d=70000&t=0,0,20000&yaw=20&pitch=45"], ["pockets", "m=2d&t=3000,0,9000&d=9000"], ["pockets-3d", "m=3d&t=3000,0,9000&d=9000&yaw=20&pitch=35"],
		["local", "m=2d&t=3000,0,9000&d=700"], ["local-3d", "m=3d&t=3000,0,9000&d=400&yaw=20&pitch=30"], ["stars", "m=3d&t=3480,80,8720&d=90&yaw=20&pitch=25"], ["bubble", "m=2d&t=0,0,0&d=4000"]]
		.map(([part, view]): Page => ({ name: `galaxy-unscanned-${part}`, path: `/explorer?${view}&layer=potential`, quiet: 1500 })),
	{ name: "galaxy-unscanned-list", path: "/explorer?m=2d&t=480,0,1960&d=500&layer=potential", at: [[390, 844]], press: ".explorer-nearest h2 button", quiet: 1000 },
	// All marks at once, where the stars are not so close that their numbers would only cover the map.
	...["2d", "3d"].map((mode): Page => ({ name: `galaxy-marks-${mode}`, path: `/explorer?m=${mode}&t=3480,80,8720&d=${mode === "2d" ? 60 : 80}&yaw=20&pitch=50&layer=potential`,
		before: following(...movedBy([3450, 80, 8690], [changedExpedition, changedTrail])) + keeping(bookmarksNear([[3464, 80, 8734], [3498, 84, 8702], [3476, 80, 8722], [3508, 77, 8742]])), act: openUnscanned, quiet: 1500 })),
	// The numbers of targets and of stars without a scan stay apart.
	...["2d", "3d"].map((mode): Page => ({ name: `targets-unscanned-${mode}`, path: `/explorer?m=${mode}&t=3480,80,8720&d=80&yaw=20&pitch=50&layer=potential`,
		before: foundNear([3480, 80, 8740]), act: `(async () => { await ${findTargets("repair")}; return ${openUnscanned}; })()`, quiet: 1500 })),
	{ name: "galaxy-potential-wide", path: "/explorer?m=2d&t=100,0,250&d=9000&layer=potential", before: estimates },
	{ name: "galaxy-potential-legend", path: "/explorer?m=2d&t=100,0,250&d=1100&layer=potential", act: 'document.querySelector(".explorer-map").dispatchEvent(new KeyboardEvent("keydown", { key: "?", bubbles: true }))' },
	{ name: "galaxy-system", path: `/explorer?system=${system.address}` },
	...(["", "?m=3d&t=0,0,25000&d=6600&yaw=0&pitch=30", `?m=3d&system=${system.address}`] as const).flatMap((view, index) => ["", slowTiles].map((slow): Page => ({
		name: `map-notes${["-far", "-near", "-system"][index]}${slow && "-loading"}`, path: `/explorer${view}`, before: mapButtons + slow, at: mapSizes,
	}))),
	...(["", `?m=3d&system=${system.address}`, "?m=3d&t=100,0,250&d=1100&yaw=20&pitch=50&layer=potential"] as const).map((view, index): Page => ({
		name: `map-notes-clear${["", "-system", "-potential"][index]}`, path: `/explorer${view}`, at: mapSizes,
		before: `${mapButtons}localStorage.setItem("eddington.explorer.toolbar", "false");${slowTiles}`,
	})),
	{ name: "orrery-on-the-way", path: inside(wide.address, ""), share: 0.55 },
	{ name: "orrery", path: inside(wide.address, "orrery") },
	{ name: "orrery-body", path: inside(showcase.address, "orrery&body=5"), low: true },
	{ name: "orrery-none", path: inside(unseen.address, "orrery") },
	{ name: "orrery-options", path: inside(wide.address, "orrery"), press: ".orr-more > button", widest: 1240 },
	{ name: "orrery-stars", path: inside(binary.address, "orrery") },
	{ name: "orrery-pair", path: inside(triple.address, "orrery&body=1"), low: true },
	// Long after the scans, when all places are estimates and the time bar says so.
	{ name: "orrery-moving", path: inside(triple.address, "orrery"), low: true, act: `(() => {
		const speed = document.querySelector(".orr-time select");
		speed.value = "315360000";
		speed.dispatchEvent(new Event("change", { bubbles: true }));
	})()` },
	{ name: "orrery-pair-moving", path: inside(quadruple.address, "orrery&body=0"), act: 'document.querySelector(".orr-passing button").click()', low: true },
	{ name: "orrery-long-orbits", path: inside(eccentric.address, "orrery") },
	{ name: "orrery-large", path: inside(largeSystem.address, "orrery") },
	{ name: "orrery-map", path: inside(showcase.address, "map") },
	{ name: "orrery-map-body", path: inside(showcase.address, "map&body=3"), low: true },
	{ name: "orrery-map-stars", path: inside(binary.address, "map") },
	{ name: "orrery-map-pair", path: inside(triple.address, "map&body=1") },
	{ name: "orrery-map-pairs", path: inside(quadruple.address, "map") },
	{ name: "orrery-map-unplaced", path: inside(missingElements.address, "orrery") },
	...[["", showcase.address], ["-body", `${showcase.address}?body=5`], ["-map", `${showcase.address}?view=map`], ["-one-star", lone.address], ["-large", largeSystem.address], ["-unplaced", unplaced.address], ["-none", "7207301546800"]]
		.map(([more, where]): Page => ({ name: `system-view${more}`, path: `/system/${where}${where.includes("?") ? "&" : "?"}tab=map`, quiet: 2000 })),
	{ name: "system-view-fold", path: `/system/${showcase.address}?tab=map`, quiet: 2000, fold: true }, { name: "system-view-body-fold", path: `/system/${showcase.address}?body=5&tab=map`, quiet: 2000, fold: true },
	{ name: "system-view-options", path: `/system/${showcase.address}?tab=map`, quiet: 2000, press: ".orr-more > button", at: [[320, 568], [1000, 1000], [1240, 700]] },
	{ name: "system-view-body-wide", path: `/system/${showcase.address}?body=5&tab=map`, quiet: 2000, at: [[961, 900], [1281, 800], [1920, 1080]] },
	{ name: "system-view-body-buttons", path: `/system/${showcase.address}?body=5&tab=map`, quiet: 2000, before: mapButtons, at: [[961, 900], [1281, 800]] },
	{ name: "orrery-body-wide", path: inside(showcase.address, "orrery&body=5"), at: [[1281, 800]] },
	...searchPages,
	...placePages,
	{ name: "bookmarks", path: "/bookmarks" },
	{ name: "bookmarks-empty", path: "/bookmarks", state: "empty" },
	{ name: "bookmarks-browser", path: "/bookmarks", as: "open" },
	{ name: "bookmarks-edit", path: "/bookmarks?edit=body-7207301546801-7" },
	{ name: "bookmarks-select", path: "/bookmarks?tag=farm", act: 'document.querySelectorAll("article input[type=checkbox]").forEach(box => box.click())' },
	{ name: "bookmarks-removed", path: "/bookmarks", act: 'document.querySelector("article [aria-pressed=true]").click()' },
	{ name: "bookmarks-body", path: `/system/${showcase.address}?tab=bodies`, act: `(() => {
		document.querySelector("details [aria-pressed]").click();
		return document.querySelector("details[open]") ? ["opens the row of a body with its bookmark button"] : [];
	})()` },
	{ name: "bookmarks-map", path: "/explorer?m=3d&t=440,-38,1890&d=260&yaw=20&pitch=50" },
	{ name: "bookmarks-map-many", path: "/explorer?m=2d&t=412,-38,1908&d=1400", state: "long" },
	...["first_footfall", "genomics", "farm", "trader-raw", "repair", "hotspot"].map((kind): Page => ({ name: `targets-${kind}`, path: "/explorer?m=2d&t=425,-38,1908&d=120", act: findTargets(kind), quiet: 1000 })),
	{ name: "targets-trip", path: "/explorer?m=2d&t=425,-38,1908&d=120", before: following(activeExpedition), act: findTargets("repair"), quiet: 1000 },
	{ name: "bookmarks-map-found", path: "/explorer?m=2d&t=440,-38,1890&d=260", act: find("field") },
	{ name: "stances", path: "/commander?tab=ranks&view=reputation" },
	{ name: "stances-removed", path: "/commander?tab=ranks&view=reputation", act: `document.querySelector('[aria-label="Remove Alliance from your list"]').click(); document.querySelector('[aria-label="Oppose Aisling Duval"]').focus()` },
	{ name: "stances-none", path: "/commander?tab=ranks&view=reputation", state: "old" },
	{ name: "stances-form", path: "/search?mode=politics" },
	{ name: "stances-presets-systems", path: "/search?mode=systems", act: pressPreset("Systems my power") },
	{ name: "stances-presets-colonies", path: "/search?mode=colonies", act: pressPreset("Colonies from my faction") },
	{ name: "stances-presets-ask", path: "/search?mode=colonies", state: "old", act: pressPreset("Colonies in my power") },
	{ name: "commander", path: "/commander" },
	{ name: "commander-ships", path: "/commander?tab=ships" },
	{ name: "commander-ship", path: "/commander?tab=ships&ship=21" },
	...([["small", 18], ["large", 12], ["other-slots", 4], ["unknown-type", 9]] as const).map(([name, id]): Page => ({ name: `commander-ship-${name}`, path: `/commander?tab=ships&ship=${id}` })),
	{ name: "commander-stored-modules", path: "/commander?tab=ships&view=modules" },
	{ name: "commander-materials", path: "/commander?tab=inventory" },
	{ name: "commander-materials-list", path: "/commander?tab=inventory&look=list" },
	{ name: "commander-cargo", path: "/commander?tab=inventory&view=cargo" },
	{ name: "commander-locker", path: "/commander?tab=inventory&view=locker" },
	{ name: "commander-ranks", path: "/commander?tab=ranks" },
	{ name: "commander-reputation", path: "/commander?tab=ranks&view=reputation" },
	{ name: "commander-engineers", path: "/commander?tab=ranks&view=engineers" },
	{ name: "commander-milestones", path: "/commander?tab=ranks&view=milestones" },
	{ name: "commander-missions", path: "/commander?tab=missions" },
	{ name: "commander-exploration", path: "/commander?tab=exploration" },
	{ name: "commander-goals", path: "/commander?tab=missions&view=goals" },
	{ name: "commander-history", path: "/commander?tab=missions&view=history" },
	{ name: "commander-travel", path: "/commander?tab=travel" },
	{ name: "commander-routes", path: "/commander?tab=travel&view=routes" },
	{ name: "commander-voice", path: "/commander", press: "[aria-label=Commander] + div > button" },
	{ name: "commander-journal", path: "/commander?tab=travel&view=live", as: "user" },
	...["", "ships", "inventory", "ranks", "missions", "exploration", "travel"].flatMap(tab => (["empty", "old", "failing", "down"] as const).flatMap((state): Page[] =>
		// A few states say the same on every section.
		tab && (state === "down" || state === "old") ? [] : [{ name: `commander-${state}${tab && `-${tab}`}`, path: `/commander${tab && `?tab=${tab}`}`, state }])),
	...["", "ships", "ships&ship=21", "ships&view=modules", "inventory&view=cargo", "inventory&view=locker", "ranks", "ranks&view=reputation", "ranks&view=engineers", "missions", "missions&view=goals", "missions&view=history", "exploration", "travel"]
		.map((tab): Page => ({ name: `commander-long${tab && `-${tab.replace(/&(?:view|ship)=/, "-")}`}`, path: `/commander${tab && `?tab=${tab}`}`, state: "long" })),
	...colonyPages,
	{ name: "commander-user", path: "/commander", as: "user", commanders: 2 },
	{ name: "account", path: "/account" },
	{ name: "account-user", path: "/account", as: "user" },
	{ name: "sign-in", path: "/", as: "signed-out" },
	{ name: "reader-token", path: "/explorer", as: "token" },
	{ name: "administrators-only", path: "/backend", as: "user" },
	{ name: "maintenance-coverage", path: "/backend/coverage" },
	{ name: "maintenance-coverage-gap", path: "/backend/coverage", scenario: "gap" },
	{ name: "maintenance-coverage-later-gap", path: "/backend/coverage", scenario: "later-gap" },
	{ name: "maintenance-coverage-older-gap", path: "/backend/coverage", scenario: "older-gap" },
	{ name: "maintenance-coverage-part", path: "/backend/coverage", scenario: "part" },
	{ name: "maintenance-coverage-busy", path: "/backend/coverage", scenario: "busy" },
	{ name: "maintenance-coverage-unsupported", path: "/backend/coverage", scenario: "unsupported" },
	{ name: "maintenance-coverage-no-full", path: "/backend/coverage", scenario: "no-full" },
	{ name: "maintenance-coverage-active", path: "/backend/coverage", scenario: "active" },
	{ name: "maintenance-coverage-downloading", path: "/backend/coverage", scenario: "downloading" },
	{ name: "maintenance-coverage-everything", path: "/backend/coverage", scenario: "everything" },
	{ name: "maintenance-coverage-failed", path: "/backend/coverage", scenario: "failed" },
	{ name: "maintenance-coverage-stale", path: "/backend/coverage", scenario: "stale", quiet: 6500 },
	{ name: "maintenance-coverage-absent", path: "/backend/coverage", scenario: "absent" },
	{ name: "maintenance-coverage-unknown", path: "/backend/coverage", scenario: "unknown" },
	{ name: "maintenance-coverage-forbidden", path: "/backend/coverage", scenario: "forbidden" },
	{ name: "maintenance-coverage-fresh", path: "/backend/coverage", scenario: "fresh" },
	{ name: "maintenance-coverage-short", path: "/backend/coverage", scenario: "short" },
	{ name: "maintenance-coverage-broken", path: "/backend/coverage", scenario: "broken" },
	...tileScenarios.map((scenario): Page => ({ name: `maintenance-${scenario}`, path: "/backend/map-tiles", scenario })),
	{ name: "maintenance-tiles-confirm", path: "/backend/map-tiles", scenario: "tiles-problems", act: `(() => { [...document.querySelectorAll("button")].find(button => button.textContent === "Publish").click(); return []; })()` },
	{ name: "maintenance-status", path: "/backend/status", as: "open" },
	{ name: "maintenance-status-tiles", path: "/backend/status", scenario: "tiles-review" },
	{ name: "maintenance-status-broken", path: "/backend/status", scenario: "broken" },
	{ name: "maintenance-ingest", path: "/backend/ingest" },
	{ name: "maintenance-ingest-rejected", path: "/backend/ingest", scenario: "broken" },
	{ name: "maintenance-events", path: "/backend/events" },
	{ name: "maintenance-backfill", path: "/backend/backfill" },
	{ name: "maintenance-backfill-broken", path: "/backend/backfill", scenario: "broken" },
	{ name: "maintenance-timing", path: "/backend/timing" },
	{ name: "maintenance-queries", path: "/backend/query-performance" },
	{ name: "maintenance-searches", path: "/backend/search-requests" },
	{ name: "maintenance-snapshots", path: "/backend/snapshots" },
	{ name: "maintenance-storage", path: "/backend/storage" },
];
