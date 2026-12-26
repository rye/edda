// Made-up answers for every feed that a page reads. No name, number or place in here is from a real journal.
import { json } from "../src/http";
import { outcomes } from "../test/eddn-fixtures";
import { capture, gap, liveFeed, liveWorker } from "../test/eddn-timeline-fixtures";
import { buildPyramid, encodeLeaf, random, syntheticGalaxy, type Pyramid } from "../test/explorer-fixtures";
import { feedFixtures } from "../test/next-fixtures";
import { largeSystem, missingElements } from "../test/orrery-fixtures";
import { binary, scanned, showcase, wide } from "../test/orrery-showcase";
import { importsFeed, type Scenario } from "./imports-fixtures";

/** Who opens the page: an administrator, a normal user, nobody yet, or someone at a server without accounts, which may ask for its token. */
export type Persona = "admin" | "user" | "signed-out" | "open" | "token";

const now = Date.now();
const ago = (days: number) => new Date(now - days * 86_400_000).toISOString();
const seconds = (days: number) => Math.floor((now - days * 86_400_000) / 1000);
const system = { address: "7207301546731", name: "Velloran Reach", position_ly: [412.5, -38.25, 1907.75], updated_at: ago(5) };

/** Systems with orbits, all of them in the same place and as if scanned a few days ago. */
const unplaced = { ...missingElements, bodies: missingElements.bodies.map(({ body_id, parent_id, name, kind, class: type }) => ({ body_id, parent_id, name, kind, class: type })) };
const orbits = new Map([wide, showcase, binary, largeSystem, unplaced].map(record =>
	[record.address, { ...JSON.parse(JSON.stringify(record).replaceAll(scanned, ago(5))) as object, position_ly: system.position_ly, updated_at: ago(5) }]));

const age = (days: number) => ({ source_age_seconds: Math.round(days * 86400), source_age_status: "known", receipt_age_seconds: Math.round(days * 86400), receipt_age_status: "known", stale: days > 1 });
const evidence = (days: number) => ({ observation: { ...age(days), observed_at: ago(days) }, sequence: "4812", observed_at: ago(days), event_kind: "Scan" });
const policy = { version: 1, basis: "source_observation_age", max_age_seconds: 86400 };

const commander: Record<string, unknown> = {
	context: {
		confirmed_location: { system_name: system.name, system_address: system.address, star_pos_ly: system.position_ly, observation: { ...age(.12), observed_at: ago(.12), source: "journal" } },
		location_confidence: "confirmed", transport_gap: false, freshness_policy: policy, parser_version: "5",
	},
	inventory: {
		materials: {
			Raw: { carbon: 212, iron: 300, nickel: 148, sulphur: 95, vanadium: 61, germanium: 40, selenium: 12, polonium: 3, yttrium: 0 },
			Manufactured: { chemicalstorageunits: 88, heatconductionwiring: 143, shieldemitters: 72, focuscrystals: 31, exquisitefocuscrystals: 6 },
			Encoded: { shieldcyclerecordings: 254, legacyfirmware: 118, scandatabanks: 40, embeddedfirmware: 9 },
		},
		category_status: { Raw: { ...age(.12), complete: true }, Manufactured: { ...age(.12), complete: true }, Encoded: { ...age(3), complete: true } },
		category_complete: { Raw: true, Manufactured: true, Encoded: true }, freshness_policy: policy, transport_gap: false,
	},
	opportunities: { system_address: system.address, transport_gap: false, opportunities: [
		{ body_name: "Velloran Reach B 4 a", body_id: "14", biological_signals: 5, was_mapped: false, footfall_status: "not_reported", observed_at: ago(.12), explanation: "Five biological signals and no reported footfall." },
		{ body_name: "Velloran Reach 7", body_id: "9", biological_signals: 3, was_mapped: true, footfall_status: "not_reported", observed_at: ago(.12), explanation: "Three biological signals." },
	] },
	"body-context": {
		system: { system_name: system.name, system_address: system.address }, journal_coverage: { complete: true }, transport_gap: false,
		current_body: { body_name: "Velloran Reach B 4", body_id: "13", evidence: evidence(.12), dossier: { body_name: "Velloran Reach B 4", scan: {
			planet_class: "High metal content body", landable: true, atmosphere_type: "ThinCarbonDioxide", temperature_k: 187.4, distance_from_arrival_ls: 1840.2,
			was_discovered: true, was_mapped: false, was_footfalled: false, evidence: evidence(.12),
		}, signal_reports: [{ evidence: evidence(.12), signals: [{ display_name: "Biological", category: "biological", count: 5 }, { display_name: "Geological", category: "geological", count: 2 }] }] } },
	},
	"unsold-data": {
		schema_version: 1, unsold: {
			estimated_credits: 38_400_000, oldest: evidence(9), last_death: null, discovery_scan_only_systems: 4,
			exploration: { systems: 31, bodies: 214, estimated_credits: 11_400_000, oldest: evidence(9) },
			exobiology: { organisms: 7, estimated_credits: 27_000_000, oldest: evidence(4) },
		},
		coverage: { processed_through: "4812", received_through: "4812", transport_gap: false }, caveat: "Estimates. The game decides the price when you sell.",
	},
};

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

const place = (index: number, ly: number) => ({ address: String(7207301546731n + BigInt(index)), name: ["Velloran Reach", "Osk Tarrin", "Hiluwa", "Praxis 41", "Nemora", "Tau Serrat"][index % 6], position_ly: [ly, 2, 3] });
const market = (index: number) => ({
	id: String(3_700_000_000 + index), name: ["Calloway Dock", "Merrin Hub", "Ostrava Gate", "Sable Terminal", "Pike's Rest", "Nyx Anchorage"][index % 6],
	type: ["orbis", "coriolis", "outpost", "planetary_port", "ocellus", "fleet_carrier"][index % 6], system: place(index, 4.2 * index), distance_ly: 4.21 * (index + 1), arrival_ls: 180 + index * 733,
	pads: { small: 4, medium: 6, large: index % 3 === 2 ? 0 : 8 }, largest_pad: index % 3 === 2 ? "medium" : "large",
	updated_at: ago(index / 3), docked_at: ago(index / 2), market_at: ago(index / 2), modules_at: null, ships_at: null,
	commodity: "Gold", buy_price: 9200 + index * 317, sell_price: 0, supply: 41_000 - index * 5200, demand: 0,
});
const center_context = { kind: "last_confirmed_commander", transport_gap: false, location: { system_name: system.name, observation: { observed_at: ago(.12) } } };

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
	pyramid = buildPyramid(systems, { leafCap: 128, weight: clusterSize });
	pyramid.manifestJson.leaf_cap = 128 * clusterSize;
	return pyramid;
};

/** Expand weighted samples only for requested leaves. Every record stays
 * inside the same parent cell so refinement conserves density and ages. */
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
			seenDay: tile.seenDays[i], flags: tile.systemFlags[i],
		};
	}));
};

/** The answer to a request, or undefined if the server has none. */
export function answer(request: Request, persona: Persona, commanders: number, scenario: Scenario = "covered", asked = 0): Response | undefined {
	const { pathname, searchParams } = new URL(request.url);
	const reply = (body: unknown, status = 200) => json(JSON.stringify(body), status);
	if (pathname === "/dashboard/session") return reply({ trusted_devices: persona === "open", accounts: persona !== "open" && persona !== "token" });
	if (persona === "signed-out") return reply({ error: "signed_out" }, 401);
	if (pathname === "/v1/account") return reply(person(persona === "admin"));
	if (pathname === "/v1/account/people") return reply(people);
	if (pathname === "/v1/account/collectors") return reply(collectors);
	if (persona === "user" && /^\/v1\/dashboard\/(?:eddn|database|maintenance|galaxy\/(?!explorer|density))/.test(pathname)) return reply({ error: "admin_required" }, 403);
	if (pathname === "/v1/dashboard/commanders") return reply({ commanders: [
		{ id: "vesper", name: "Vesper Lane", is_available: true }, { id: "ines", name: "Ines Corvane", is_available: true },
	].slice(0, commanders) });
	if (pathname.startsWith("/v1/dashboard/commander/")) {
		const view = commander[pathname.slice("/v1/dashboard/commander/".length)];
		return view ? reply(view) : undefined;
	}
	if (pathname === "/v1/galaxy/systems") return searchParams.size ? reply({ systems: [system], search_complete: true }) : reply({ error: "missing_query" }, 400);
	const known = orbits.get(pathname.slice("/v1/galaxy/system/".length));
	if (known) return reply(known);
	if (pathname.startsWith("/v1/galaxy/system/")) return reply({
		...system, population: 1_840_000, allegiance: "alliance", body_count: 22,
		stations: [{ id: "1", name: "Calloway Dock", type: "orbis", updated_at: ago(1) }, { id: "2", name: "Sable Terminal", type: "planetary_port", updated_at: ago(6) }],
		bodies: [
			{ body_id: 0, name: "Velloran Reach A", kind: "star", class: "K", scanned_at: ago(5) }, { body_id: 1, name: "Velloran Reach 1", kind: "planet", class: "metal_rich_body" },
			{ body_id: 2, name: "Velloran Reach 2", kind: "planet", class: "earthlike_world" }, { body_id: 3, name: "Velloran Reach 3", kind: "planet", class: "class_i_gas_giant" },
		],
	});
	if (pathname === "/v1/dashboard/galaxy/explorer") return reply({
		status: "available", generation: "7", format: 1, started_at: ago(.6), completed_at: ago(.5), manifest: galaxy().manifestJson,
	});
	const tile = pathname.match(/^\/v1\/dashboard\/galaxy\/explorer\/tiles\/\d+\/(\d+\/\d+\/\d+)$/);
	if (tile) {
		const bytes = galaxyTile(tile[1]);
		return bytes && new Response(bytes.slice(0));
	}
	if (pathname === "/v1/dashboard/galaxy/imports") return scenario === "stale" && asked ? reply({ error: "unavailable" }, 503) : reply(importsFeed(scenario, now));
	if (pathname === "/v1/dashboard/galaxy/eddn-status") return reply(workers(scenario));
	if (pathname === "/v1/dashboard/galaxy/density") return reply(feeds().coverage);
	if (pathname.startsWith("/v1/dashboard/galaxy/")) {
		const feed = feeds()[pathname.slice("/v1/dashboard/galaxy/".length) as keyof ReturnType<typeof feeds>];
		return feed && reply(feed);
	}
	if (pathname === "/v1/dashboard/search/galaxy/terms") return reply({ terms: ["Gold", "Palladium", "Silver"] });
	if (pathname === "/v1/dashboard/search/galaxy/markets") return reply({ rows: Array.from({ length: 6 }, (_, index) => market(index)), search_complete: true, searched_radius_ly: 40, center_context });
	if (pathname.startsWith("/v1/dashboard/search/")) return reply({ rows: [], search_complete: true, searched_radius_ly: 40, center_context });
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
			+ 'data: {"type":"event","event":{"kind":"FSDJump","payload":{"StarSystem":"Velloran Reach","JumpDist":38.2}}}\n\n')),
	}), { headers: { "content-type": "text/event-stream" } });
}

export interface Page { name: string; path: string; as?: Persona; commanders?: number; scenario?: Scenario;
	/** A selector of what to press first. */
	press?: string;
	/** How long nothing may change before the picture, in milliseconds. */
	quiet?: number;
	/** Wider windows have no such state. */
	widest?: number;
	/** Stops at this part of the way from the galaxy map, 0, into the selected system, 1. */
	share?: number }

const inside = (address: string, view: string) => `/explorer?m=3d&t=${system.position_ly.join(",")}&d=2&yaw=20&pitch=30&system=${address}${view && `&view=${view}`}`;

/** Every page, and the states that look different. */
export const pages: Page[] = [
	{ name: "components", path: "/components" },
	{ name: "galaxy", path: "/explorer" },
	{ name: "galaxy-3d", path: "/explorer?m=3d" },
	{ name: "galaxy-user", path: "/explorer", as: "user" },
	{ name: "galaxy-color", path: "/explorer", press: '[aria-label^="Color by:"]' },
	{ name: "galaxy-fly-to", path: "/explorer", press: ".explorer-toolbar > :nth-child(3) > button" },
	{ name: "galaxy-options", path: "/explorer", press: ".explorer-toolbar > :nth-child(4) > button" },
	{ name: "galaxy-system", path: `/explorer?system=${system.address}` },
	{ name: "system-on-the-way", path: inside(wide.address, ""), share: 0.55 },
	{ name: "system-orrery", path: inside(wide.address, "orrery") },
	{ name: "system-orrery-body", path: inside(showcase.address, "orrery&body=5") },
	{ name: "system-orrery-options", path: inside(wide.address, "orrery"), press: ".orr-more > button", widest: 1100 },
	{ name: "system-orrery-stars", path: inside(binary.address, "orrery") },
	{ name: "system-orrery-large", path: inside(largeSystem.address, "orrery") },
	{ name: "system-map", path: inside(showcase.address, "map") },
	{ name: "system-map-body", path: inside(showcase.address, "map&body=3") },
	{ name: "system-map-stars", path: inside(binary.address, "map") },
	{ name: "system-map-unplaced", path: inside(missingElements.address, "orrery") },
	{ name: "search", path: "/search" },
	{ name: "search-results", path: "/search?mode=commodities&commodity=Gold" },
	{ name: "commander", path: "/commander" },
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
	{ name: "maintenance-status", path: "/backend/status", as: "open" },
	{ name: "maintenance-status-broken", path: "/backend/status", scenario: "broken" },
	{ name: "maintenance-ingest", path: "/backend/ingest" },
	{ name: "maintenance-ingest-rejected", path: "/backend/ingest", scenario: "broken" },
	{ name: "maintenance-events", path: "/backend/events" },
	{ name: "maintenance-backfill", path: "/backend/backfill" },
	{ name: "maintenance-backfill-broken", path: "/backend/backfill", scenario: "broken" },
	{ name: "maintenance-timing", path: "/backend/timing" },
	{ name: "maintenance-queries", path: "/backend/query-performance" },
	{ name: "maintenance-snapshots", path: "/backend/snapshots" },
	{ name: "maintenance-storage", path: "/backend/storage" },
];
