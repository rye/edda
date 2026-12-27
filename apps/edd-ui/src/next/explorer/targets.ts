// What the map's "Nearest targets" can look for ("Interaction model", Nearest
// targets). Each is a search of the Search page with its form filled in, so the
// request, the results and the link to that page all come from there. This
// groups the results by system. The searches run in the API (docs/GALAXY-SEARCH.md).
import { bodyPlace, stationPlace, systemPlace, type Place } from "../bookmarks/api";
import { hotspots } from "../places/body-tree";
import { arrival, classWords, stationName, stationType } from "../places/names";
import type { Row } from "../search-columns";
import { emptyDraft, readDraft, type Draft, type Values } from "../search-fields";
import { modes, type Farm, type FarmingAnswer, type Mode } from "../search-modes";
import type { SearchRequest } from "../search-api";
import { words } from "../words";
import type { Vec3 } from "./camera";
import { maxCoordinate, validAddress } from "./url-state";

export interface TargetKind {
	id: string;
	group: string;
	label: string;
	/** What a match means. */
	note: string;
	/** The search, and what its form is filled in with. */
	mode: Mode;
	fields: Draft;
	/** Fields that the panel asks for too. All of them are choices. */
	asks: readonly string[];
	/** Singular and plural of a result. */
	noun: readonly [string, string];
}

const mode = (id: string) => modes.find(mode => mode.id === id)!;
type Entry = readonly [id: string, label: string, note: string, fields: Draft, asks?: readonly string[]];
const kinds = (group: string, search: Mode, noun: TargetKind["noun"], entries: readonly Entry[]) => entries.map(([id, label, note, fields, asks = []]): TargetKind =>
	({ id, group, label, note, mode: search, fields, asks, noun }));
const bodies = (group: string, search: Mode, ...entries: Entry[]) => kinds(group, search, ["body", "bodies"], entries);
const stations = (group: string, ...entries: Entry[]) => kinds(group, mode("stations"), ["station", "stations"],
	entries.map(([id, label, note, fields, asks = ["min_pad"]]) => [id, label, `${note} Fleet carriers are left out.`, fields, asks]));
const trader = (material: string) => [`trader-${material}`, `${words(material)} material trader`, `Stations whose trader should exchange ${material} materials. Reports do not say what a trader takes, so this is a guess from the station’s economy.`, { material_trader: material }] as const;

export const targetKinds: readonly TargetKind[] = [
	...bodies("Explore", mode("exploration"),
		["first_footfall", "No footfall reported",
			"Landable bodies whose latest public scan reported no footfall. Someone may have landed since, so check each scan's age.", { kind: "first_footfall" }],
		["biology", "Biological signals", "Bodies with at least one biological signal. Genera are listed once a surface scan has reported them.", { kind: "biology" }],
		["value", "Valuable to map", "Bodies with a high estimated mapping value, assuming others have already discovered and mapped them.", { kind: "value" }]),
	...stations("Sell discoveries",
		["cartographics", "Sell exploration data", "Stations with Universal Cartographics, which buys your scans and maps.", { services: "Universal Cartographics" }],
		["genomics", "Sell biological samples", "Stations with Vista Genomics, which buys what you sampled on foot.", { services: "Vista Genomics" }]),
	...bodies("Materials", mode("farming"),
		["farm", "Place to farm a raw material", "Places where players reported farming it, then the nearest landable bodies whose scans report it.", { farming_order: "distance" }, ["material"]]),
	...stations("Materials", trader("raw"), trader("manufactured"), trader("encoded")),
	...stations("Services",
		["repair", "Large pad with repair and refuel", "Stations with a large pad that repair and refuel your ship.", { services: "Refuel,Repair", min_pad: "large" }, []],
		["broker", "Technology broker", "Stations that unlock Guardian or human technology. The reports do not say which of the two.", { services: "Technology Broker" }],
		["factors", "Interstellar Factors", "Stations where you can pay fines and bounties from elsewhere, for a fee.", { services: "Interstellar Factors" }]),
	...bodies("Mining", mode("exploration"),
		["hotspot", "Mining hotspot", "Bodies with a ring where a scan found a hotspot of the mineral.", { kind: "hotspot" }, ["mineral"]]),
];
/** Search radii offered, in light years. The search stops when its time is up, however wide. */
export const targetRadii = [100, 500, 2_000, 20_000] as const;
export const defaultTargetRadius = 500;
/** Results asked for. Several often share a system. */
export const targetLimit = 50;

/** The filled-in form. Of `choices` it takes only what the kind asks for. `system` is the address of the center, if that is a system. */
export const targetDraft = ({ mode, fields, asks }: TargetKind, radiusLy: number, choices: Draft = {}, system = ""): Draft => ({
	...emptyDraft(mode), ...fields, ...Object.fromEntries(Object.entries(choices).filter(([key]) => asks.includes(key))),
	radius_ly: String(radiusLy), limit: String(targetLimit), system,
});
/** Without a center the API measures from the commander's last confirmed position. */
export const targetRequest = ({ mode }: TargetKind, draft: Draft, center?: Vec3): SearchRequest =>
	mode.request(readDraft(mode, draft).values, center && [center.x, center.y, center.z]);

export interface TargetPlace {
	/** What the bookmark is for. */
	place: Place;
	/** Without the name of its system, which is above it. */
	name: string;
	/** Set for a station, which has a page. */
	station?: string;
	facts: string[];
	/** What was reported, and when. */
	seen: string;
	observedAt?: string;
	/** Set where players reported farming the material. */
	farm?: Farm["farm"];
}
export interface TargetSystem {
	/** Decimal string: addresses exceed 2^53. */
	address: string;
	name?: string;
	position: Vec3;
	distanceLy?: number;
	places: TargetPlace[];
}
export interface TargetAnswer {
	systems: TargetSystem[];
	/** Results on the map, without the farms. */
	found: number;
	/** Farms on the map that players reported. */
	farms: number;
	/** Farms that cannot be on the map, because the catalog does not know where they are. */
	unplaced: Farm["farm"][];
	/** False when the time was up before all reported farms were looked up. */
	farmsComplete: boolean;
	/** False when the time was up: nothing is known beyond `searchedRadiusLy`. */
	complete: boolean;
	searchedRadiusLy?: number;
	/** Set when the API measured from the commander's last confirmed position. */
	commander?: { system?: string; observedAt?: string; gap: boolean };
}

type Raw = Readonly<Record<string, unknown>>;
const record = (value: unknown): Raw | undefined => typeof value === "object" && value !== null && !Array.isArray(value) ? value as Raw : undefined;
const text = (value: unknown) => typeof value === "string" && value.trim() ? value.trim() : undefined;
const finite = (value: unknown) => typeof value === "number" && Number.isFinite(value) ? value : undefined;
const digits = (value: number, most = 0) => value.toLocaleString("en-US", { maximumFractionDigits: most });
const count = (value: number, unit: string) => `${digits(value)} ${unit}${value === 1 ? "" : "s"}`;
const listed = (facts: readonly (string | false | undefined)[]) => facts.filter(fact => typeof fact === "string");

const geology = { reported: "geological sites reported", unknown: "no report about geological sites", none_reported: "no geological sites reported" } as const;
/** What makes a body a match, in words. */
function bodyFacts(row: Row, { kind, mineral, material }: Values): (string | false | undefined)[] {
	if (material !== undefined) return [
		row.farming?.surface_percent == null ? `Share of ${material} unknown` : `${digits(row.farming.surface_percent, 1)}% ${material}`,
		row.farming && geology[row.farming.geological_sites],
	];
	if (kind === "hotspot") return hotspots(row.body!, String(mineral)).map(({ ring, type, count: many }) =>
		`${many === null ? `${words(String(mineral))} hotspots` : count(many, `${words(String(mineral)).toLowerCase()} hotspot`)} in ${ring}${type ? ` (${words(type).toLowerCase()})` : ""}`);
	if (kind === "value") return [
		row.value_cr == null ? "Value unknown" : `About ${digits(row.value_cr)} cr mapped`,
		row.terraforming !== "None" && (row.terraforming ?? undefined),
	];
	if (kind === "biology") return [
		row.biological_count == null ? "Biological signals" : count(row.biological_count, "biological signal"),
		row.genera?.length ? row.genera.map(words).join(", ") : "genera not reported",
	];
	return ["No footfall reported"];
}

/** A body's name without its system's name, which the row above it already shows. */
export function shortBodyName(body: string | undefined, system: string | undefined) {
	if (!body || !system || !body.toLowerCase().startsWith(system.toLowerCase() + " ")) return body;
	return body.slice(system.length + 1);
}

function targetPlace(row: Row, values: Values): TargetPlace {
	const system = { address: row.system_address, name: row.system_name, position: row.coords };
	if (row.market_id) {
		const name = stationName({ name: row.station_name });
		return {
			place: stationPlace(row.market_id, name, system), name, station: row.market_id, seen: "services reported", observedAt: text(row.docked_at),
			facts: [
				stationType(row.station_type), arrival(row.distance_to_arrival_ls) ?? "distance from the star unknown",
				row.largest_pad ? `${row.largest_pad} pad${row.pad_inferred ? ", going by its type" : ""}` : "pads unknown",
			],
		};
	}
	return {
		place: bodyPlace(system, row.body_id!, row.body_name), name: shortBodyName(text(row.body_name), text(row.system_name)) ?? `Body ${row.body_id}`,
		facts: listed([classWords({ class: row.sub_type }), arrival(row.distance_to_arrival_ls), ...bodyFacts(row, values)]), seen: "scanned", observedAt: text(row.observed),
	};
}

/** Where something can be on the map. Undefined without a usable address or position. */
function located(address: unknown, coords: unknown): { address: string; position: Vec3 } | undefined {
	const [x, y, z] = Array.isArray(coords) && coords.length === 3 ? coords.map(finite) : [];
	if (typeof address !== "string" || !validAddress(address) || x === undefined || y === undefined || z === undefined) return undefined;
	return [x, y, z].some(value => Math.abs(value) > maxCoordinate) ? undefined : { address, position: { x, y, z } };
}

/** Reads an answer to the filled-in form. Systems with a reported farm come first, and otherwise all keep the order of the API. */
export function parseTargets(payload: unknown, { mode }: TargetKind, draft: Draft): TargetAnswer {
	const answer = record(payload) ?? {};
	const { values } = readDraft(mode, draft);
	const systems = new Map<string, TargetSystem>();
	const systemOf = (at: { address: string; position: Vec3 }, name: unknown, distance: unknown) => {
		const system = systems.get(at.address) ?? { ...at, name: text(name), distanceLy: finite(distance), places: [] };
		systems.set(at.address, system);
		return system;
	};
	const { documented_farms: reported = [], farm_lookup_complete } = answer as FarmingAnswer;
	const unplaced: Farm["farm"][] = [];
	for (const { farm, system_address, position_ly, distance_ly } of reported) {
		const at = located(system_address, position_ly);
		if (!at) {
			unplaced.push(farm);
			continue;
		}
		systemOf(at, farm.system, distance_ly).places.push({
			place: systemPlace({ address: at.address, name: farm.system, position: position_ly }), name: shortBodyName(farm.body, farm.system)!,
			facts: [], seen: "scanned", farm,
		});
	}
	let found = 0;
	for (const row of mode.rows(payload, values)) {
		const at = located(row.system_address, row.coords);
		if (!at) continue;
		found++;
		const system = systemOf(at, row.system_name, row.distance_ly), place = targetPlace(row, values);
		const farm = system.places.find(({ farm }) => farm && farm.body === row.body_name);
		// A farm comes without the ID of its body, which only a scan of it tells.
		if (farm) Object.assign(farm, { ...place, farm: farm.farm });
		else system.places.push(place);
	}
	const context = record(answer.center_context);
	const location = record(context?.location);
	return {
		systems: [...systems.values()], found, farms: reported.length - unplaced.length, unplaced, farmsComplete: farm_lookup_complete !== false,
		complete: answer.search_complete !== false,
		searchedRadiusLy: finite(answer.searched_radius_ly),
		commander: context?.kind === "last_confirmed_commander" ? {
			system: text(location?.system_name), observedAt: text(record(location?.observation)?.observed_at), gap: context.transport_gap === true,
		} : undefined,
	};
}
