// Search modes. Each declares its fields, its request and its columns; the
// form, URL state, results table and error handling are shared.
import type { ReactNode } from "react";
import { biology, kindFilters, reportedAt, type BodyKind, type FoundBody } from "./bodies";
import type { SearchRequest } from "./search-api";
import type { Field, FieldSet, Values } from "./search-fields";
import { observedTime } from "./system-directory";
import { words } from "./words";

export type Position = readonly [x: number, y: number, z: number];
type PadSize = "small" | "medium" | "large";

/** One result, as any search reports it. Absent and null fields are unknown. */
export interface Row {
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
}

// Each has to be a spelling in STATION_SERVICE in edda-galaxy-model/src/vocabulary/lists.rs; a test compares them.
export const stationServices = [
	"Apex Interstellar", "Auto Dock", "Bartender", "Black Market", "Commodities", "Contacts", "Crew Lounge", "Docking",
	"Engineering", "Fleet Carrier Fuel", "Fleet Carrier Management", "Fleet Carrier Vendor", "Flight Control",
	"Frontline Solutions", "Interstellar Factors", "Material Trader", "Mission Board", "Outfitting", "Pioneer Supplies",
	"Powerplay", "Redemption Office", "Refuel", "Repair", "Restock", "Search and Rescue", "Shipyard", "Social Space",
	"Squadron Bank", "Station Menu", "Station Operations", "Technology Broker", "Universal Cartographics", "Vista Genomics",
] as const;

// The stars of BODY_CLASS in edda-galaxy-model/src/vocabulary/lists.rs; a test compares them.
export const starClasses = [
	"O", "B", "A", "F", "G", "K", "M", "L", "T", "Y",
	"B_supergiant", "A_supergiant", "F_supergiant", "G_supergiant", "K_giant", "M_giant", "M_supergiant",
	"TTS", "AeBe", "W", "WN", "WNC", "WC", "WO", "C", "CN", "CJ", "CH", "CHd", "CS", "MS", "S",
	"D", "DA", "DAB", "DAO", "DAZ", "DAV", "DB", "DBZ", "DBV", "DO", "DOV", "DQ", "DC", "DCV", "DX",
	"neutron_star", "black_hole", "supermassive_black_hole", "exotic",
] as const;
const allegiances = ["Alliance", "Empire", "Federation", "Independent", "Pilots Federation"] as const;

// Keep in step with the genera in BODY_SIGNAL in edda-galaxy-model/src/vocabulary/lists.rs; a test compares them.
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

const systems: Mode = {
	id: "systems", label: "Systems", near: true, noun: ["system", "systems"],
	fields: [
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
	request: ({ q, min_age_days, max_age_days, radius_ly, limit, ...values }, center) => nearRequest("systems", { radius_ly, limit }, center, {
		...values,
		...(q !== undefined && { name_prefix: q }),
		...(min_age_days !== undefined && { min_age_hours: Math.floor(Number(min_age_days) * 24) }),
		...(max_age_days !== undefined && { max_age_hours: daysToHours(max_age_days) }),
	}),
	rows: payload => rowsOf<System>(payload, ({ address, name, position_ly, updated_at, ...found }) => ({
		...found, system_address: address, system_name: name, coords: position_ly, observed: updated_at,
	}), "rows"),
	limit: values => Number(values.limit),
	columns: () => [
		system, distance,
		{ key: "star", label: "Main star", value: row => row.star_class ? words(row.star_class) : null },
		amount("bodies", "Bodies", row => row.body_count), amount("population", "Population", row => row.population),
		{ key: "allegiance", label: "Allegiance", value: row => row.allegiance ? words(row.allegiance) : null },
		observed,
	],
	order: () => nearest,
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

/** Tabs in display order. The first is the default. */
export const modes: readonly Mode[] = [commodities, stations, systems, exploration];
