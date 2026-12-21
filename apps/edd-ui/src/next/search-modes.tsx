// Search modes. Each declares its fields, its request and its columns; the
// form, URL state, results table and error handling are shared.
import { Link } from "@tanstack/react-router";
import type { ReactNode } from "react";
import { biology, kindFilters, reportedAt, type BodyKind, type FoundBody } from "./bodies";
import type { SearchRequest } from "./search-api";
import type { Field, FieldSet, Values } from "./search-fields";
import { observedTime } from "./system-directory";
import { words } from "./words";

export type Position = readonly [x: number, y: number, z: number];
type PadSize = "small" | "medium" | "large";

interface Presence {
	name: string;
	influence_percent: number | null;
	state: string | null;
	active_states: string[] | null;
	pending_states: string[] | null;
}

interface Neighbor {
	controlling_faction?: string | null;
	claim_station?: {
		id: string;
		name: string | null;
		faction: string | null;
		largest_pad: PadSize | null;
		arrival_ls: number | null;
		docked_at: string | null;
	};
	name: string | null;
	address: string;
	distance_ly: number;
	factions_at: string | null;
	power_at: string | null;
	power_state: string | null;
	power: string | null;
}

interface Survey {
	rocky: number;
	nearest_rocky: string | null;
	nearest_rocky_ls: number | null;
	classified: number;
	high_metal_content: number;
	unmapped: number;
	unknown_claims: number;
	footfalls: number;
	footfalls_within_30_ly: number;
	systems_within_30_ly: number;
	value_cr: number | null;
	oldest_claim: string | null;
}

/** One result, as any search reports it. Absent and null fields are unknown. */
export interface Row {
	presence?: Presence;
	factions_at?: string | null;
	controlling_faction?: string | null;
	power_state?: string | null;
	power_at?: string | null;
	powers?: string[] | null;
	survey?: Survey;
	departure?: Neighbor;
	support?: Neighbor;
	system_address: string;
	system_name?: string | null;
	coords?: readonly (number | null)[];
	distance_ly?: number | null;
	market_id?: string;
	station_name?: string | null;
	station_type?: string | null;
	largest_pad?: PadSize | null;
	/** Nobody reported the pads, but every station of the type has this one. */
	pad_inferred?: boolean;
	distance_to_arrival_ls?: number | null;
	buy_price?: number | null;
	sell_price?: number | null;
	supply?: number | null;
	demand?: number | null;
	star_class?: string | null;
	body_count?: number | null;
	population?: number | null;
	allegiance?: string | null;
	body_id?: string;
	body_name?: string | null;
	sub_type?: string | null;
	landable?: boolean | null;
	terraforming?: string | null;
	value_cr?: number | null;
	biological_count?: number | null;
	/** Genera that a surface scan reported. */
	genera?: readonly string[];
	gravity_g?: number | null;
	atmosphere?: string | null;
	/** Source time of the observation the search relies on. */
	observed?: string | null;
	/** Source times of the services, the outfitting and the shipyard. */
	docked_at?: string | null;
	modules_at?: string | null;
	ships_at?: string | null;
	/** How a body would be farmed for a material (Material farming). */
	farming?: Farming;
	signals_at?: string | null;
}

/** What the `materials` search with `farming` says about one catalog candidate. */
export interface Farming {
	method: { collect: string; at: string } | null;
	geological_sites: "reported" | "unknown" | "none_reported";
	geological_signals: number | null;
	surface_percent: number | null;
	pool_share_percent: number | null;
	competing_materials: readonly { name: string; surface_percent: number }[] | null;
	reasons: readonly string[];
}

export interface Column {
	key: string;
	label: string;
	numeric?: boolean;
	/** Sorts by this value. Null is unknown and always sorts last. */
	value: (row: Row) => string | number | null;
	/** Shows this instead of the value. */
	cell?: (row: Row) => ReactNode;
	/** The first click sorts from the highest value. */
	highestFirst?: boolean;
}

export interface Sort { column: string; descending: boolean }

export interface Mode extends FieldSet {
	label: string;
	/** Singular and plural of a result. */
	noun: readonly [string, string];
	request: (values: Values, center?: Position) => SearchRequest;
	rows: (payload: unknown, values: Values) => Row[];
	/** The most rows the request can return. */
	limit: (values: Values) => number;
	columns: (values: Values) => readonly Column[];
	/** The order the API returns, in words and as a column when one matches it. */
	order: (values: Values) => { text: string; sort?: Sort };
	/** What to try when nothing matches. */
	widen: string;
	/** More of the answer, shown below the table. */
	extra?: (payload: unknown) => ReactNode;
}

// Each has to be a spelling in STATION_SERVICE in edd-galaxy-model/src/vocabulary/lists.rs; a test compares them.
export const stationServices = [
	"Apex Interstellar", "Auto Dock", "Bartender", "Black Market", "Commodities", "Contacts", "Crew Lounge", "Docking",
	"Engineering", "Fleet Carrier Fuel", "Fleet Carrier Management", "Fleet Carrier Vendor", "Flight Control",
	"Frontline Solutions", "Interstellar Factors", "Material Trader", "Mission Board", "Outfitting", "Pioneer Supplies",
	"Powerplay", "Redemption Office", "Refuel", "Repair", "Restock", "Search and Rescue", "Shipyard", "Social Space",
	"Squadron Bank", "Station Menu", "Station Operations", "System Colonisation", "Technology Broker", "Universal Cartographics", "Vista Genomics",
] as const;

// The stars of BODY_CLASS in edd-galaxy-model/src/vocabulary/lists.rs; a test compares them.
export const starClasses = [
	"O", "B", "A", "F", "G", "K", "M", "L", "T", "Y",
	"B_supergiant", "A_supergiant", "F_supergiant", "G_supergiant", "K_giant", "M_giant", "M_supergiant",
	"TTS", "AeBe", "W", "WN", "WNC", "WC", "WO", "C", "CN", "CJ", "CH", "CHd", "CS", "MS", "S",
	"D", "DA", "DAB", "DAO", "DAZ", "DAV", "DB", "DBZ", "DBV", "DO", "DOV", "DQ", "DC", "DCV", "DX",
	"neutron_star", "black_hole", "supermassive_black_hole", "exotic",
] as const;
const allegiances = ["Alliance", "Empire", "Federation", "Independent", "Pilots Federation"] as const;

// Keep in step with the genera in BODY_SIGNAL in edd-galaxy-model/src/vocabulary/lists.rs; a test compares them.
export const genera = [
	"Aleoida", "Amphora Plant", "Anemone", "Bacterium", "Bark Mounds", "Brain Trees", "Cactoida", "Clypeus", "Concha",
	"Crystalline Shards", "Electricae", "Fonticulua", "Frutexa", "Fumerola", "Fungoida", "Osseus", "Radicoida",
	"Recepta", "Sinuous Tubers", "Stratum", "Tubus", "Tussock",
] as const;
// The atmospheres of landable bodies. Each has to be a name in ATMOSPHERE there.
export const atmospheres = [
	"none", "hot thin carbon dioxide", "hot thin silicate vapor", "hot thin sulfur dioxide", "thin ammonia", "thin argon",
	"thin argon-rich", "thin carbon dioxide", "thin carbon dioxide-rich", "thin helium", "thin methane",
	"thin methane-rich", "thin neon", "thin neon-rich", "thin nitrogen", "thin oxygen", "thin sulfur dioxide",
	"thin water", "thin water-rich",
] as const;

// Fields shared by modes. Switching modes keeps the values of the ones both declare.
const radius: Field = { key: "radius_ly", label: "Radius (ly)", kind: "number", min: 0, max: 100_000, initial: "100" };
const limit: Field = { key: "limit", label: "Show up to", kind: "choice", initial: "20", options: [["20", "20 results"], ["50", "50 results"], ["100", "100 results"]] };
const minPad: Field = {
	key: "min_pad", label: "Minimum pad", kind: "choice", initial: "",
	options: [["", "Any"], ["small", "Small"], ["medium", "Medium"], ["large", "Large"]],
};
const maxArrival: Field = { key: "max_arrival_ls", label: "Max arrival distance (ls)", kind: "number", min: 0, initial: "", hint: "Leaves out stations with an unknown distance." };
const maxAge: Field = { key: "max_age_days", label: "Max age (days)", kind: "number", min: 0, max: 36_500, initial: "" };
const carriers = (initial: "true" | "false"): Field => ({ key: "include_carriers", label: "Include carriers", kind: "toggle", initial });
/** The API takes whole numbers of 32 bits. */
const most = 2_147_483_647;
const buying = (draft: Readonly<Record<string, string>>) => draft.side !== "sell";

const padRank: Record<PadSize, number> = { small: 1, medium: 2, large: 3 };

/** A source clock ahead of this one by more than clock skew says nothing about age. */
function pastTime(observed: string | null | undefined, now = Date.now()) {
	const timestamp = observedTime(observed);
	return timestamp === undefined || timestamp > now + 300_000 ? undefined : timestamp;
}

export function ageText(observed: string | null | undefined, now = Date.now()) {
	const timestamp = pastTime(observed, now);
	if (timestamp === undefined) return undefined;
	const minutes = Math.max(0, Math.floor((now - timestamp) / 60_000));
	const [count, unit] = minutes < 60 ? [minutes, "minute"] : minutes < 2880 ? [Math.floor(minutes / 60), "hour"] : [Math.floor(minutes / 1440), "day"];
	return count === 0 ? "Just now" : `${count.toLocaleString("en-US")} ${unit}${count === 1 ? "" : "s"} ago`;
}

const finite = (value: unknown) => typeof value === "number" && Number.isFinite(value) ? value : null;
const decimal = (value: number) => value.toLocaleString("en-US", { maximumFractionDigits: 1 });

// The view adds links to every system cell.
const system: Column = { key: "system", label: "System", value: row => row.system_name ?? null };
const station: Column = {
	key: "station", label: "Station", value: row => row.station_name ?? null,
	cell: row => <>{row.station_name ?? "Unknown"}{row.station_type && <small>{row.station_type}</small>}</>,
};
const distance: Column = { key: "distance", label: "Distance (ly)", numeric: true, value: row => finite(row.distance_ly), cell: row => row.distance_ly != null && decimal(row.distance_ly) };
const pad: Column = {
	key: "pad", label: "Largest pad", highestFirst: true, value: row => row.largest_pad ? padRank[row.largest_pad] : null,
	cell: row => row.largest_pad && <>{words(row.largest_pad)}{row.pad_inferred && <small>Inferred</small>}</>,
};
const arrival: Column = {
	key: "arrival", label: "Arrival (ls)", numeric: true, value: row => finite(row.distance_to_arrival_ls),
	cell: row => row.distance_to_arrival_ls != null && decimal(row.distance_to_arrival_ls),
};
const seen = (key: string, label: string, time: (row: Row) => string | null | undefined): Column => ({
	key, label,
	// Sort by age, so ascending means newest first.
	value: row => { const timestamp = pastTime(time(row)); return timestamp === undefined ? null : -timestamp; },
	cell: row => {
		const timestamp = pastTime(time(row));
		if (timestamp === undefined) return undefined;
		const iso = new Date(timestamp).toISOString();
		return <time dateTime={iso} title={`${iso.slice(0, 16).replace("T", " ")} UTC`}>{ageText(iso)}</time>;
	},
});
const observed = seen("observed", "Observed", row => row.observed);
const amount = (key: string, label: string, value: (row: Row) => unknown, highestFirst = true): Column =>
	({ key, label, numeric: true, highestFirst, value: row => finite(value(row)) });

const nearest = { text: "Nearest first.", sort: { column: "distance", descending: false } };
const rowsOf = <Raw,>(payload: unknown, row: (raw: Raw) => Row, list = "results") => {
	const results = (payload as Record<string, unknown> | null)?.[list];
	return Array.isArray(results) ? results.map(row) : [];
};

/** A station as the searches of the typed galaxy tables give it. */
interface Station {
	id: string;
	name: string | null;
	type: string | null;
	system: { address: string; name: string | null; position_ly: readonly number[] } | null;
	distance_ly: number;
	arrival_ls: number | null;
	pads: Record<PadSize, number | null>;
	largest_pad: PadSize | null;
	buy_price?: number;
	sell_price?: number;
	supply?: number;
	demand?: number;
	updated_at: string;
	docked_at: string | null;
	market_at: string | null;
	modules_at: string | null;
	ships_at: string | null;
}
const stationRows = (payload: unknown, time: "market_at" | "updated_at") => rowsOf<Station>(payload, ({ system, pads, ...found }) => ({
	...found,
	system_address: system?.address ?? "",
	system_name: system?.name,
	coords: system?.position_ly,
	market_id: found.id,
	station_name: found.name,
	station_type: found.type && words(found.type),
	pad_inferred: pads.large === null,
	distance_to_arrival_ls: found.arrival_ls,
	observed: found[time],
}), "rows");

/** A system as the search of the typed galaxy tables gives it. */
interface System {
	factions?: Presence[] | null;
	survey?: Survey;
	address: string;
	name: string | null;
	position_ly: readonly number[];
	distance_ly: number;
	star_class: string | null;
	body_count: number | null;
	population: number | null;
	allegiance: string | null;
	/** Null if it is known only from plotted routes. */
	updated_at: string | null;
}

/** Ages are whole hours there, and rounding up leaves nothing out. */
const daysToHours = (days: unknown) => Math.ceil(Number(days) * 24);
const stationFilter = ({ min_pad, max_arrival_ls, include_carriers }: Values) => ({
	include_carriers,
	...(min_pad !== undefined && { min_pad }),
	...(max_arrival_ls !== undefined && { max_arrival_ls }),
});
const nearRequest = (search: string, { radius_ly, limit }: Values, center: Position | undefined, filter: object): SearchRequest => ({
	path: `/v1/dashboard/search/galaxy/${search}`,
	body: { radius_ly, limit: Number(limit), ...(center && { center }), filter },
});

/** Sorts a copy. Ties keep the API's order and unknown values stay last both ways. */
export function sortRows(rows: readonly Row[], { value }: Column, descending: boolean) {
	const compare = new Intl.Collator("en", { numeric: true, sensitivity: "base" }).compare;
	return rows.map(row => ({ row, key: value(row) })).sort((a, b) => {
		if (a.key === null || b.key === null) return Number(a.key === null) - Number(b.key === null);
		const order = typeof a.key === "number" && typeof b.key === "number" ? a.key - b.key : compare(String(a.key), String(b.key));
		return descending ? -order : order;
	}).map(({ row }) => row);
}

const orders = [["distance", "Nearest first"], ["price", "Best price first"]] as const;

const commodities: Mode = {
	id: "commodities", label: "Commodities", near: true, noun: ["market", "markets"],
	fields: [
		{ key: "commodity", label: "Commodity", hint: "The full name, for example Gold.", kind: "text", maxBytes: 128, pattern: /[a-z\d]/i, suggest: "commodity", required: true, initial: "" },
		{ key: "side", label: "I want to", kind: "choice", initial: "buy", options: [["buy", "Buy"], ["sell", "Sell"]] },
		{ key: "min_stock", label: "Minimum stock", kind: "number", min: 0, max: most, integer: true, initial: "1", active: buying },
		{ key: "min_demand", label: "Minimum demand", kind: "number", min: 0, max: most, integer: true, initial: "1", active: draft => !buying(draft) },
		{ key: "quantity", label: "Units to sell", hint: "Shows whether demand covers your cargo.", kind: "number", min: 0, integer: true, initial: "", active: draft => !buying(draft) },
		{ key: "buy_order", label: "Order", kind: "choice", options: orders, initial: "distance", active: buying },
		{ key: "sell_order", label: "Order", kind: "choice", options: orders, initial: "price", active: draft => !buying(draft) },
		radius, minPad, maxArrival, maxAge, carriers("true"), limit,
	],
	request: (values, center) => nearRequest("markets", values, center, {
		commodity: values.commodity,
		side: values.side,
		min_quantity: values.min_stock ?? values.min_demand,
		order: values.buy_order ?? values.sell_order,
		...(values.max_age_days !== undefined && { max_market_age_hours: daysToHours(values.max_age_days) }),
		station: stationFilter(values),
	}),
	rows: payload => stationRows(payload, "market_at"),
	limit: values => Number(values.limit),
	columns: values => values.side === "sell" ? [
		station, system, distance, amount("price", "Sell price (Cr)", row => row.sell_price), amount("demand", "Demand", row => row.demand),
		...(values.quantity === undefined ? [] : [{
			key: "covers", label: "Covers cargo", value: row => row.demand == null ? null : row.demand >= Number(values.quantity) ? "Yes" : "No",
		} satisfies Column]),
		pad, arrival, observed,
	] : [
		station, system, distance, amount("price", "Buy price (Cr)", row => row.buy_price, false),
		amount("stock", "Stock", row => row.supply), pad, arrival, observed,
	],
	order: ({ side, buy_order, sell_order }) => (buy_order ?? sell_order) !== "price" ? nearest :
		{ text: side === "sell" ? "Highest price first." : "Lowest price first.", sort: { column: "price", descending: side === "sell" } },
	widen: "Try a larger radius and looser limits.",
};

const stations: Mode = {
	id: "stations", label: "Stations", near: true, noun: ["station", "stations"],
	fields: [
		{ key: "services", label: "Services", hint: "A station must offer every service you choose.", kind: "many", options: stationServices, initial: "" },
		{ key: "module", label: "Sells module", hint: "Part of the name, for example Frame Shift Drive.", kind: "text", maxBytes: 128, pattern: /[a-z\d]/i, suggest: "module", initial: "" },
		{ key: "module_class", label: "Module class", kind: "choice", initial: "", active: draft => draft.module !== "", options: [["", "Any"], ...Array.from({ length: 9 }, (_, size) => [String(size), String(size)] as const)] },
		{ key: "module_rating", label: "Module rating", kind: "choice", initial: "", active: draft => draft.module !== "", options: [["", "Any"], ...[..."ABCDEFGHI"].map(rating => [rating, rating] as const)] },
		{ key: "ship", label: "Sells ship", hint: "The full name, for example Anaconda.", kind: "text", maxBytes: 128, pattern: /[a-z\d]/i, suggest: "ship", initial: "" },
		radius, minPad, maxArrival,
		{ ...maxAge, hint: "Of the lists of what you search for." },
		carriers("false"), limit,
	],
	request: (values, center) => nearRequest("stations", values, center, {
		...(values.services !== undefined && { services: values.services }),
		...(values.module !== undefined && { modules: [{
			name: values.module,
			...(values.module_class !== undefined && { class: Number(values.module_class) }),
			...(values.module_rating !== undefined && { rating: values.module_rating }),
		}] }),
		...(values.ship !== undefined && { ships: [values.ship] }),
		...(values.max_age_days !== undefined && { max_age_hours: daysToHours(values.max_age_days) }),
		...stationFilter(values),
	}),
	rows: payload => stationRows(payload, "updated_at"),
	limit: values => Number(values.limit),
	// Each list has its own clock, and what was searched for decides which ones count.
	columns: ({ services, module, ship }) => [
		station, system, distance, pad, arrival,
		...(services === undefined ? [] : [seen("docked", "Services seen", row => row.docked_at)]),
		...(module === undefined ? [] : [seen("outfitting", "Outfitting seen", row => row.modules_at)]),
		...(ship === undefined ? [] : [seen("shipyard", "Shipyard seen", row => row.ships_at)]),
		...((services ?? module ?? ship) === undefined ? [observed] : []),
	],
	order: () => nearest,
	widen: "Try a larger radius or looser limits.",
};

const pocket = amount("pocket", "Leads within 30 ly", row => row.survey?.footfalls_within_30_ly);
const departureColumns: Column[] = [
	{ key: "departure", label: "Depart from", value: row => row.departure?.name ?? row.departure?.address ?? null },
	{ ...amount("leg", "Leg (ly)", row => row.departure?.distance_ly, false), cell: row => row.departure?.distance_ly.toFixed(2) },
	{ key: "origin_owner", label: "System controller", value: row => row.departure?.controlling_faction ?? null },
	seen("control", "Faction reported", row => row.departure?.factions_at),
	{ key: "power", label: "Departure power", value: row => row.departure?.power ? words(row.departure.power) : null },
	seen("power_age", "Power reported", row => row.departure?.power_at),
];
const claimColumns: Column[] = [
	{ key: "claim_port", label: "Claim at", value: row => row.departure?.claim_station?.name ?? row.departure?.claim_station?.id ?? null },
	{ key: "claim_owner", label: "Station owner", value: row => row.departure?.claim_station?.faction ?? null },
	{ key: "claim_pad", label: "Largest pad", value: row => row.departure?.claim_station?.largest_pad ?? null },
	amount("claim_arrival", "Station (ls)", row => row.departure?.claim_station?.arrival_ls, false),
	seen("claim_age", "Contact reported", row => row.departure?.claim_station?.docked_at),
];
const controller: Column = { key: "target_owner", label: "Local faction", value: row => row.controlling_faction ?? null };
const influenceColumns: Column[] = [
	amount("influence", "Influence (%)", row => row.presence?.influence_percent),
	{ key: "active", label: "Faction state", value: row => row.presence?.active_states?.map(words).join(", ") ||
		(row.presence?.state ? words(row.presence.state) : null) },
	{ key: "pending", label: "Pending", value: row => row.presence?.pending_states?.map(words).join(", ") || null },
	seen("local_age", "Faction report", row => row.factions_at),
];
const powerColumns: Column[] = [
	{ key: "state", label: "Target power state", value: row => row.power_state ? words(row.power_state) : null },
	{ key: "powers", label: "Powers reported", value: row => row.powers?.map(p => words(p)).join(", ") || null },
	seen("target_power_age", "Target power report", row => row.power_at),
];
const supportColumns: Column[] = [
	{ key: "support", label: "Powerplay support", value: row => row.support?.name ?? row.support?.address ?? null,
		cell: row => row.support && <>{row.support.name ?? row.support.address}<small>{words(row.support.power_state ?? "")} · {row.support.distance_ly.toFixed(2)} ly</small></> },
	seen("support_age", "Support reported", row => row.support?.power_at),
];
const surveyColumns = [
	pocket,
	amount("neighbors", "Systems within 30 ly", row => row.survey?.systems_within_30_ly),
	amount("leads", "Local leads", row => row.survey?.footfalls),
	amount("unmapped", "Unmapped", row => row.survey?.unmapped),
	amount("rocky", "Landable rocky", row => row.survey?.rocky),
	{ key: "rocky_body", label: "Nearest rocky world", value: row => row.survey?.nearest_rocky ?? null } satisfies Column,
	amount("rocky_ls", "Rocky world (ls)", row => row.survey?.nearest_rocky_ls),
	amount("hmc", "High metal content", row => row.survey?.high_metal_content),
	amount("value", "Est. scan + map (Cr)", row => row.survey?.value_cr),
	amount("classified", "Classified", row => row.survey?.classified),
	amount("bodies", "Bodies", row => row.body_count),
	amount("unknown", "Unknown claims", row => row.survey?.unknown_claims, false),
	seen("claim", "Oldest claim report", row => row.survey?.oldest_claim),
];

const systems: Mode = {
	id: "systems", label: "Systems", near: true, noun: ["system", "systems"],
	fields: [
		{
			key: "survey", label: "Exploration", kind: "choice", initial: "",
			options: [["", "Any activity"], ["overview", "Survey including unknown footfalls"], ["footfall", "First-footfall pockets"], ["scanned_only", "Scanned only"], ["no_activity_reported", "No maps or footfalls reported (includes gaps)"]],
			hint: "Scanned only requires a full body count and explicit reports. Pockets can include mapped worlds.",
		},
		{ key: "faction", label: "Local faction", kind: "text", initial: "", maxBytes: 128,
			hint: "Find systems where the faction is present and compare its influence with local control." },
		{ key: "claim_faction", label: "Claim station owner", kind: "text", initial: "", maxBytes: 128,
			hint: "Require a station with a System Colonisation contact owned by this faction under 15 ly away." },
		{ key: "claim_allegiance", label: "Claim station allegiance", kind: "choice", initial: "",
			options: [["", "Any"], ...allegiances.map(name => [name.toLowerCase().replaceAll(" ", "_"), name] as const)] },
		{ key: "departure_faction", label: "Departure faction", kind: "text", initial: "", maxBytes: 128,
			hint: "Find destinations under 15 ly from a system controlled by this faction, such as East India Company." },
		{ key: "departure_power", label: "Departure power", kind: "text", initial: "", maxBytes: 128,
			hint: "Must control the same departure system. Use arissa_lavigny_duval for the Emperor." },
		{ key: "acquisition_power", label: "Powerplay support", kind: "text", initial: "", maxBytes: 128,
			hint: "A Fortified system within 20 ly or a Stronghold within 30 ly. May differ from the departure system." },
		{ key: "power_states", label: "Target Powerplay state", kind: "many", initial: "",
			options: ["unoccupied", "contested", "exploited", "fortified", "stronghold"],
			hint: "Unoccupied with population above zero finds potential acquisitions. Check the Powerplay map for this cycle." },
		{ key: "colonizable", label: "Potential colony sites only", kind: "toggle", initial: "false",
			hint: "No known population or permanent station. Check claims in game." },
		{ key: "min_leads", label: "Minimum leads per system", kind: "number", min: 1, max: 512, integer: true, initial: "", active: draft => draft.survey !== "" },
		{ key: "rocky", label: "Require a landable rocky world", kind: "toggle", initial: "false", active: draft => draft.survey !== "",
			hint: "Check surface sites for a Refinery market and orbital sites for a primary port in game. Production and outfitting depend on the build." },
		{ key: "metal", label: "Require a high metal content world", kind: "toggle", initial: "false", active: draft => draft.survey !== "" },
		{ key: "q", label: "Name starts with", kind: "text", maxBytes: 256, initial: "" },
		{ key: "min_population", label: "Minimum population", kind: "number", min: 0, integer: true, initial: "" },
		{
			key: "max_population", label: "Maximum population", hint: "0 finds systems observed to have no population.", kind: "number", min: 0, integer: true, initial: "",
			notBelow: { key: "min_population", problem: "Enter at least the minimum population." },
		},
		{ key: "min_bodies", label: "Minimum bodies", kind: "number", min: 0, max: 32_767, integer: true, initial: "" },
		{
			key: "max_bodies", label: "Maximum bodies", kind: "number", min: 0, max: 32_767, integer: true, initial: "",
			notBelow: { key: "min_bodies", problem: "Enter at least the minimum number of bodies." },
		},
		{ key: "min_age_days", label: "Not seen for (days)", kind: "number", min: 0, max: 36_500, initial: "" },
		{
			key: "max_age_days", label: "Max age (days)", kind: "number", min: 0, max: 36_500, initial: "",
			notBelow: { key: "min_age_days", problem: "Enter at least the days it has not been seen." },
		},
		{ key: "radius_ly", label: "Radius (ly)", hint: "Blank means 100 ly, or no limit with a name.", kind: "number", min: 0, max: 100_000, initial: "" },
		limit,
		{ key: "star_classes", label: "Main star class", hint: "Any class you choose matches.", kind: "many", options: starClasses, initial: "" },
		{ key: "allegiances", label: "Allegiance", hint: "Any allegiance you choose matches.", kind: "many", options: allegiances, initial: "" },
	],
	// A search without a radius is one for a name at any distance, or within 100 ly.
	request: ({ q, min_leads, metal, rocky, colonizable, min_age_days, max_age_days, radius_ly, limit, ...values }, center) => nearRequest("systems", { radius_ly, limit }, center, {
		...values,
		...(colonizable && { colonizable }),
		...((min_leads || metal || rocky) && { bodies: [
			...(rocky ? [{ like: { classes: ["rocky"], landable: true } }] : []),
			...(min_leads ? [{ like: { no_footfall: true }, min_count: min_leads }] : []),
			...(metal ? [{ like: { classes: ["high_metal_content"] } }] : []),
		] }),
		...(q !== undefined && { name_prefix: q }),
		...(min_age_days !== undefined && { min_age_hours: Math.floor(Number(min_age_days) * 24) }),
		...(max_age_days !== undefined && { max_age_hours: daysToHours(max_age_days) }),
	}),
	rows: (payload, values) => {
		const faction = String(values.faction ?? "").toLowerCase();
		const rows = rowsOf<System>(payload, ({ address, name, position_ly, updated_at, factions, ...found }) => ({
			presence: factions?.find(p => p.name === values.faction) ?? factions?.find(p => p.name.toLowerCase() === faction),
			...found, system_address: address, system_name: name, coords: position_ly, observed: updated_at,
		}), "rows");
		return values.survey === "footfall" ? sortRows(rows, pocket, true) : rows;
	},
	limit: values => Number(values.limit),
	columns: values => [
		system, distance,
		...(values.claim_faction || values.claim_allegiance ? claimColumns : []),
		...(values.departure_faction || values.departure_power || values.claim_faction || values.claim_allegiance ? departureColumns : []),
		...(values.faction || values.power_states ? [controller] : []),
		...(values.faction ? influenceColumns : []),
		...(values.power_states ? powerColumns : []),
		...(values.acquisition_power ? supportColumns : []),
		...(values.survey ? surveyColumns : [
			{ key: "star", label: "Main star", value: row => row.star_class ? words(row.star_class) : null },
			amount("bodies", "Bodies", row => row.body_count), amount("population", "Population", row => row.population),
			{ key: "allegiance", label: "Allegiance", value: row => row.allegiance ? words(row.allegiance) : null },
			observed,
		] satisfies Column[]),
	],
	order: values => values.survey ? {
		sort: values.survey === "footfall" ? { column: "pocket", descending: true } : nearest.sort,
		text: (values.survey === "footfall" ? "Most leads first among the nearest matches. " : "Nearest first. ") +
			"30 ly totals include the row itself and only the systems returned. Pockets overlap. Leads are landable bodies with no footfall reported in a scan within 180 days. Credit estimates cover high-value bodies only and exclude bonuses.",
	} : nearest,
	widen: "Try looser cutoffs or a larger radius. Most systems have no known star class, body count or population, and unknown values never match.",
};

const kind = (wanted: string) => (draft: Readonly<Record<string, string>>) => draft.kind === wanted;
const anyOf = (names: readonly string[]) => [["", "Any"], ...names.map(name => [name, words(name)] as const)] as const;

const body: Column = {
	key: "body", label: "Body", value: row => row.body_name ?? (row.body_id === undefined ? null : `Body ${row.body_id}`),
	cell: row => <>{row.body_name ?? `Body ${row.body_id}`}{row.sub_type && <small>{row.sub_type}</small>}</>,
};
const landable: Column = { key: "landable", label: "Landable", value: row => row.landable == null ? null : row.landable ? "Yes" : "No" };
const mapped = amount("value", "Mapped value (Cr)", row => row.value_cr);
const genusColumn: Column = {
	key: "genera", label: "Genera",
	value: row => row.genera?.map(words).join(", ") || "Not reported yet",
};

/** Genera and their number are separate facts, so each is a filter of its own. */
const biologyFilter = ({ genus, include_unconfirmed, min_bio_count }: Values) => [
	...(genus === undefined ? [] : [{ name: genus, ...(include_unconfirmed === true && { include_unconfirmed }) }]),
	...(genus !== undefined && min_bio_count === undefined ? [] :
		[{ ...kindFilters.biology.signals[0], ...(min_bio_count !== undefined && { min_count: min_bio_count }) }]),
];

function bodyRow(found: FoundBody, kind: BodyKind): Row {
	const { count, genera } = biology(found.signals);
	return {
		system_address: found.system.address,
		system_name: found.system.name,
		coords: found.system.position_ly,
		distance_ly: found.distance_ly,
		body_id: String(found.body_id),
		body_name: found.name,
		sub_type: found.class && words(found.class),
		landable: found.landable,
		distance_to_arrival_ls: found.arrival_ls,
		terraforming: found.terraforming && words(found.terraforming),
		value_cr: found.value_cr,
		biological_count: count,
		genera,
		gravity_g: found.gravity_g,
		atmosphere: found.atmosphere && words(found.atmosphere),
		observed: reportedAt(kind, found),
	};
}

const exploration: Mode = {
	id: "exploration", label: "Exploration", near: true, noun: ["body", "bodies"],
	fields: [
		{
			key: "kind", label: "Look for", kind: "choice", initial: "first_footfall",
			options: [["first_footfall", "No footfall reported"], ["value", "High scan value"], ["biology", "Biological signals"]],
		},
		{ key: "genus", label: "Genus", kind: "choice", options: anyOf(genera), initial: "", active: kind("biology") },
		{
			key: "include_unconfirmed", label: "Include unconfirmed", hint: "Adds bodies with biological signals whose genera are not reported yet.",
			kind: "toggle", initial: "false", active: draft => draft.kind === "biology" && draft.genus !== "",
		},
		{ key: "min_bio_count", label: "Minimum biological signals", kind: "number", min: 1, max: 32_767, integer: true, initial: "", active: kind("biology") },
		{ key: "max_gravity_g", label: "Maximum gravity (g)", kind: "number", min: 0, initial: "", active: kind("biology") },
		{ key: "atmosphere", label: "Atmosphere", kind: "choice", options: anyOf(atmospheres), initial: "", active: kind("biology") },
		{
			key: "min_value", label: "Minimum mapped value (Cr)", hint: "An estimate that assumes others scanned and mapped the body first.",
			kind: "number", min: 0, max: most, integer: true, initial: "", active: kind("value"),
		},
		{ key: "sort", label: "Order", kind: "choice", options: [["distance", "Nearest first"], ["value", "Highest value first"]], initial: "distance", active: kind("value") },
		{
			key: "landable_only", label: "Landable only", hint: "Leaves out bodies not known to be landable.", kind: "toggle", initial: "false",
			active: draft => draft.kind !== "first_footfall",
		},
		{ key: "max_arrival_ls", label: "Max arrival distance (ls)", kind: "number", min: 0, initial: "", hint: "Leaves out bodies with an unknown distance." },
		maxAge, radius, limit,
	],
	request: (values, center) => nearRequest("bodies", values, center, {
		...kindFilters[values.kind as BodyKind],
		...(values.kind === "biology" && { signals: biologyFilter(values) }),
		...(values.min_value !== undefined && { min_value_cr: values.min_value }),
		...(values.sort !== undefined && { order: values.sort }),
		...(values.landable_only === true && { landable: true }),
		...(values.atmosphere !== undefined && { atmospheres: [values.atmosphere] }),
		...(values.max_gravity_g !== undefined && { max_gravity_g: values.max_gravity_g }),
		...(values.max_arrival_ls !== undefined && { max_arrival_ls: values.max_arrival_ls }),
		...(values.max_age_days !== undefined && { max_age_hours: daysToHours(values.max_age_days) }),
	}),
	rows: (payload, values) => rowsOf<FoundBody>(payload, found => bodyRow(found, values.kind as BodyKind), "rows"),
	limit: values => Number(values.limit),
	columns: values => [
		body, system, distance, arrival,
		...(values.kind === "value" ? [mapped, { key: "terraform", label: "Terraforming", value: row => row.terraforming || null } satisfies Column, landable] : []),
		...(values.kind === "biology" ? [
			genusColumn, amount("signals", "Biological signals", row => row.biological_count),
			{ ...amount("gravity", "Gravity (g)", row => row.gravity_g, false), cell: row => row.gravity_g?.toLocaleString("en-US", { maximumFractionDigits: 2 }) } satisfies Column,
			{ key: "atmosphere", label: "Atmosphere", value: row => row.atmosphere || null } satisfies Column, landable,
		] : []),
		observed,
	],
	order: values => values.sort === "value" ? { text: "Highest value first.", sort: { column: "value", descending: true } } :
		values.kind === "first_footfall" ? { ...nearest, text: "Nearest first. A public scan reported no footfall at the time shown; someone may have landed since." } : nearest,
	widen: "Try a larger radius or looser cutoffs. Only bodies from public scans are known, and unknown values never match.",
};

// MATERIALS in edd-galaxy-model/src/report.rs; a test compares them.
export const rawMaterials = [
	"antimony", "arsenic", "cadmium", "carbon", "chromium", "germanium", "iron", "manganese", "mercury", "molybdenum",
	"nickel", "niobium", "phosphorus", "polonium", "ruthenium", "selenium", "sulfur", "technetium", "tellurium", "tin",
	"tungsten", "vanadium", "yttrium", "zinc", "zirconium",
] as const;

const percent = (value: number | null | undefined) => value == null ? null : `${value.toLocaleString("en-US", { maximumFractionDigits: 1 })}%`;
const geologyRank = { reported: 0, unknown: 1, none_reported: 2 } as const;
const geologyText = { reported: "Reported", unknown: "No signal scan", none_reported: "None reported" } as const;

const farmingColumns: readonly Column[] = [
	{
		key: "method", label: "Collect", value: row => row.farming?.method?.collect ?? null,
		cell: row => row.farming?.method && <>{row.farming.method.collect}<small>at {row.farming.method.at}</small></>,
	},
	{
		key: "geology", label: "Geological sites", value: row => row.farming ? geologyRank[row.farming.geological_sites] : null,
		cell: row => row.farming && <>{geologyText[row.farming.geological_sites]}
			{row.farming.geological_sites === "reported" && row.farming.geological_signals != null && <small>{row.farming.geological_signals} signals</small>}</>,
	},
	{
		...amount("share", "Estimated pool share", row => row.farming?.pool_share_percent),
		cell: row => percent(row.farming?.pool_share_percent),
	},
	{
		key: "competing", label: "Competing materials",
		value: row => row.farming?.competing_materials ? row.farming.competing_materials.map(other => words(other.name)).join(", ") || "None" : null,
	},
	{ ...amount("surface", "Surface share", row => row.farming?.surface_percent), cell: row => percent(row.farming?.surface_percent) },
	{ ...amount("gravity", "Gravity (g)", row => row.gravity_g, false), cell: row => row.gravity_g?.toLocaleString("en-US", { maximumFractionDigits: 2 }) },
	{
		key: "reasons", label: "Why this place", value: row => row.farming?.reasons.join(" ") || null,
		cell: row => <ul className="search-reasons">{row.farming?.reasons.map(reason => <li key={reason}>{reason}</li>)}</ul>,
	},
];

interface Source { title: string; url: string; published: string; game_version: string | null }
interface Farm {
	evidence: "documented_farm";
	system_address: string | null;
	distance_ly: number | null;
	farm: {
		material: string; system: string; body: string; coordinates: readonly [number, number] | null; landmark: string | null;
		headings: string | null; method: string; also_drops: readonly string[]; reported_yield: string | null; source: Source;
	};
}
interface Method {
	name: string; found_at: string; rule: string; sources: readonly Source[]; caveats: readonly string[];
}
interface FarmingAnswer { farm_lookup_complete?: boolean; ranking?: string; method?: Method | null; documented_farms?: readonly Farm[] }

const sourceText = (source: Source) => <><a href={source.url} rel="noreferrer noopener" target="_blank">{source.title}</a>
	{`, ${source.published}${source.game_version ? `, game version ${source.game_version}` : ""}`}</>;

function FarmingNotes({ payload }: { payload: unknown }) {
	const { ranking, method, documented_farms: farms = [], farm_lookup_complete } = (payload ?? {}) as FarmingAnswer;
	return <>
		<section className="panel search-farms" aria-label="Documented farms">
			<h2>Documented farms</h2>
			<p>Places that players reported, with their sources. Eddington has not checked them, and a report does not
				guarantee the same yield today.</p>
			{farm_lookup_complete === false && <p>Farm lookup timed out. Some reports may be missing.</p>}
			{farms.length === 0 && farm_lookup_complete !== false && <p>No documented farm of this material within the radius.</p>}
			{farms.length > 0 && <ul>{farms.map(({ farm, distance_ly, system_address }) => <li key={farm.body}>
				<strong>{farm.body}</strong>{" "}
				{system_address ? <Link to="/galaxy" search={{ system: system_address }}>{farm.system}</Link> : farm.system}
				{" · "}{distance_ly == null ? "Not in Eddington’s catalog, so its distance is unknown" : `${decimal(distance_ly)} ly`}
				<br />{farm.method}
				{farm.coordinates && ` at ${farm.coordinates[0]}, ${farm.coordinates[1]}`}
				{farm.landmark && `, near the landmark ${farm.landmark}`}
				{farm.headings && ` (headings ${farm.headings})`}
				{farm.also_drops.length > 0 && <>. Also drops {farm.also_drops.map(words).join(", ")}</>}
				{farm.reported_yield && <>. Reported: {farm.reported_yield}</>}
				<br /><small>Source: {sourceText(farm.source)}</small>
			</li>)}</ul>}
		</section>
		<section className="panel search-farms" aria-label="How candidates are ranked">
			<h2>Catalog candidates</h2>
			<p>Landable bodies whose public scans report the material. {ranking}</p>
			{method ? <>
				<p>{method.name} at {method.found_at}. {method.rule}</p>
				<ul>{method.caveats.map(caveat => <li key={caveat}>{caveat}</li>)}</ul>
				<p><small>Sources: {method.sources.map((source, index) => <span key={source.url}>{index > 0 && "; "}{sourceText(source)}</span>)}</small></p>
			</> : <p>No collection method is documented for this material, so the surface share only orders the bodies.</p>}
			<p>Composition does not give node density, drops per hour or a guaranteed yield.</p>
		</section>
	</>;
}

interface FarmingBody extends FoundBody { farming?: Farming }

const farming: Mode = {
	id: "farming", label: "Material farming", near: true, noun: ["candidate", "candidates"],
	fields: [
		{ key: "material", label: "Raw material", kind: "choice", options: rawMaterials.map(name => [name, words(name)] as const), initial: "selenium" },
		{ key: "farming_order", label: "Order", kind: "choice", options: [["rank", "Best ranked first"], ["distance", "Nearest first"]], initial: "rank" },
		{ key: "max_gravity_g", label: "Maximum gravity (g)", kind: "number", min: 0, initial: "" },
		{ key: "max_arrival_ls", label: "Max arrival distance (ls)", kind: "number", min: 0, initial: "", hint: "Leaves out bodies with an unknown distance." },
		radius, limit,
	],
	request: (values, center) => nearRequest("materials", values, center, {
		materials: [{ name: values.material }],
		farming: true,
		...(values.farming_order === "distance" && { farming_order: "distance" }),
		...(values.max_gravity_g !== undefined && { max_gravity_g: values.max_gravity_g }),
		...(values.max_arrival_ls !== undefined && { max_arrival_ls: values.max_arrival_ls }),
	}),
	rows: payload => rowsOf<FarmingBody>(payload, found => ({ ...bodyRow(found, "value"), farming: found.farming, signals_at: found.signals_at }), "rows"),
	limit: values => Number(values.limit),
	columns: () => [body, system, distance, arrival, ...farmingColumns, seen("observed", "Composition scan", row => row.observed), seen("signals", "Signal scan", row => row.signals_at)],
	order: values => values.farming_order === "distance" ? nearest :
		{ text: "Each row explains its rank. Choose Nearest first to search by distance." },
	widen: "Try a larger radius or looser cutoffs. Only bodies from public scans are known, and unknown values never match.",
	extra: payload => <FarmingNotes payload={payload} />,
};

/** Tabs in display order. The first is the default. */
export const modes: readonly Mode[] = [commodities, stations, systems, exploration, farming];
