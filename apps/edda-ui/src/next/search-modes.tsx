// Search modes. Each declares its fields, its request and its columns; the
// form, URL state, results table and error handling are shared.
import type { ReactNode } from "react";
import type { Numeric } from "./feeds";
import type { SearchRequest } from "./search-api";
import type { Field, FieldSet, Values } from "./search-fields";
import { observedTime } from "./system-directory";

export type Position = readonly [x: number, y: number, z: number];
type PadSize = "small" | "medium" | "large";
type Pads = Partial<Record<PadSize, Numeric | null>>;

/** One result, as any search reports it. Absent and null fields are unknown. */
export interface Row {
	system_address: string;
	system_name?: string | null;
	coords?: readonly (number | null)[];
	distance_ly?: number | null;
	market_id?: string;
	station_name?: string | null;
	station_type?: string | null;
	landing_pads?: Pads | null;
	pad_inferred_from_type?: string | null;
	pad_basis?: "observed" | "inferred_from_type" | null;
	distance_to_arrival_ls?: number | null;
	commodity?: { stock?: number | null; buyPrice?: number | null };
	sell_price?: number | null;
	demand?: number | null;
	demand_covers?: boolean;
	main_star_class?: string | null;
	body_count?: number | null;
	population?: number | null;
	allegiance?: string | null;
	body_id?: string;
	body_name?: string | null;
	sub_type?: string | null;
	landable?: boolean | null;
	terraform_state?: string | null;
	est_value_mapped?: number | null;
	biological_count?: number | null;
	genus_names?: readonly string[];
	confirmation?: "dss" | "fss_only";
	gravity_g?: number | null;
	atmosphere_type?: string | null;
	/** Source time of the observation the search relies on. */
	observed?: string | null;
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
	rows: (payload: unknown) => Row[];
	/** The most rows the request can return. */
	limit: (values: Values) => number;
	columns: (values: Values) => readonly Column[];
	/** The order the API returns, in words and as a column when one matches it. */
	order: (values: Values) => { text: string; sort?: Sort };
	/** What to try when nothing matches. */
	widen: string;
}

// Keep in step with STATION_SERVICES in edda-domain/src/query.rs; a test compares them.
export const stationServices = [
	"Apex Interstellar", "Auto Dock", "Bartender", "Black Market", "Commodities", "Contacts", "Crew Lounge", "Docking",
	"Engineering", "Fleet Carrier Fuel", "Fleet Carrier Management", "Fleet Carrier Vendor", "Flight Control",
	"Frontline Solutions", "Interstellar Factors", "Material Trader", "Mission Board", "Outfitting", "Pioneer Supplies",
	"Powerplay", "Redemption Office", "Refuel", "Repair", "Restock", "Search and Rescue", "Shipyard", "Social Space",
	"Squadron Bank", "Station Menu", "Station Operations", "Technology Broker", "Universal Cartographics", "Vista Genomics",
] as const;

// Keep in step with STAR_CLASSES in edda-domain/src/query.rs; a test compares them.
export const starClasses = [
	"O", "B", "A", "F", "G", "K", "M", "L", "T", "Y", "TTS", "AeBe",
	"W", "WN", "WNC", "WC", "WO", "CS", "C", "CN", "CJ", "CH", "CHd", "MS", "S",
	"D", "DA", "DAB", "DAO", "DAZ", "DAV", "DB", "DBZ", "DBV", "DO", "DOV", "DQ",
	"DC", "DCV", "DX", "N", "H",
] as const;
const allegiances = ["Alliance", "Empire", "Federation", "Independent", "Pilots Federation"] as const;

// Keep in step with GENERA and ATMOSPHERES in edda-domain/src/query.rs; a test compares them.
export const genera = [
	"Aleoida", "Amphora Plant", "Anemone", "Bacterium", "Bark Mounds", "Brain Trees", "Cactoida", "Clypeus", "Concha",
	"Crystalline Shards", "Electricae", "Fonticulua", "Frutexa", "Fumerola", "Fungoida", "Osseus", "Radicoida",
	"Recepta", "Sinuous Tubers", "Stratum", "Tubus", "Tussock",
] as const;
export const atmospheres = [
	"hot thin carbon dioxide", "hot thin silicate vapour", "hot thin sulphur dioxide", "thin ammonia", "thin argon",
	"thin argon-rich", "thin carbon dioxide", "thin carbon dioxide-rich", "thin helium", "thin methane",
	"thin methane-rich", "thin neon", "thin neon-rich", "thin nitrogen", "thin oxygen", "thin sulphur dioxide",
	"thin water", "thin water-rich",
] as const;

// Fields shared by modes. Switching modes keeps the values of the ones both declare.
const radius: Field = { key: "radius_ly", label: "Radius (ly)", kind: "number", min: 0, max: 100_000, initial: "100" };
const limit: Field = { key: "limit", label: "Show up to", kind: "choice", initial: "20", options: [["20", "20 results"], ["50", "50 results"], ["100", "100 results"]] };
const minPad: Field = {
	key: "min_pad", label: "Minimum pad", kind: "choice", initial: "",
	options: [["", "Any"], ["small", "Small"], ["medium", "Medium"], ["large", "Large"]],
};
const inferredPads: Field = {
	key: "allow_inferred_pads", label: "Allow inferred pads", kind: "toggle", initial: "false", active: draft => draft.min_pad !== "",
	hint: "Accepts a pad size guessed from the station type when no pad count is known.",
};
const maxArrival: Field = { key: "max_arrival_ls", label: "Max arrival distance (ls)", kind: "number", min: 0, initial: "", hint: "Leaves out stations with an unknown distance." };
const maxAge: Field = { key: "max_age_days", label: "Max age (days)", kind: "number", min: 0, max: 36_500, initial: "" };
const carriers = (initial: "true" | "false"): Field => ({ key: "include_carriers", label: "Include carriers", kind: "toggle", initial });
const buying = (draft: Readonly<Record<string, string>>) => draft.side !== "sell";

const padRank: Record<PadSize, number> = { small: 1, medium: 2, large: 3 };
const padNames = ["None observed", "Small", "Medium", "Large"];

function largestPad(row: Row) {
	if (row.pad_basis === "observed" && row.landing_pads) {
		const sizes = Object.entries(row.landing_pads).filter(([, count]) => Number(count) > 0);
		return { rank: Math.max(0, ...sizes.map(([size]) => padRank[size as PadSize] ?? 0)), inferred: false };
	}
	const rank = row.pad_basis === "inferred_from_type" ? padRank[row.pad_inferred_from_type as PadSize] : undefined;
	return rank === undefined ? undefined : { rank, inferred: true };
}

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
	key: "pad", label: "Largest pad", highestFirst: true, value: row => largestPad(row)?.rank ?? null,
	cell: row => {
		const largest = largestPad(row);
		return largest && <>{padNames[largest.rank]}{largest.inferred && <small>Inferred</small>}</>;
	},
};
const arrival: Column = {
	key: "arrival", label: "Arrival (ls)", numeric: true, value: row => finite(row.distance_to_arrival_ls),
	cell: row => row.distance_to_arrival_ls != null && decimal(row.distance_to_arrival_ls),
};
const observed: Column = {
	key: "observed", label: "Observed",
	// Sort by age, so ascending means newest first.
	value: row => { const timestamp = pastTime(row.observed); return timestamp === undefined ? null : -timestamp; },
	cell: row => {
		const timestamp = pastTime(row.observed);
		if (timestamp === undefined) return undefined;
		const iso = new Date(timestamp).toISOString();
		return <time dateTime={iso} title={`${iso.slice(0, 16).replace("T", " ")} UTC`}>{ageText(row.observed)}</time>;
	},
};
const amount = (key: string, label: string, value: (row: Row) => unknown, highestFirst = true): Column =>
	({ key, label, numeric: true, highestFirst, value: row => finite(value(row)) });

const nearest = { text: "Nearest first.", sort: { column: "distance", descending: false } };
const rowsOf = <Raw,>(payload: unknown, row: (raw: Raw) => Row) => {
	const results = Array.isArray(payload) ? payload : (payload as { results?: unknown } | null)?.results;
	return Array.isArray(results) ? results.map(row) : [];
};

/** Sorts a copy. Ties keep the API's order and unknown values stay last both ways. */
export function sortRows(rows: readonly Row[], { value }: Column, descending: boolean) {
	const compare = new Intl.Collator("en", { numeric: true, sensitivity: "base" }).compare;
	return rows.map(row => ({ row, key: value(row) })).sort((a, b) => {
		if (a.key === null || b.key === null) return Number(a.key === null) - Number(b.key === null);
		const order = typeof a.key === "number" && typeof b.key === "number" ? a.key - b.key : compare(String(a.key), String(b.key));
		return descending ? -order : order;
	}).map(({ row }) => row);
}

const commodities: Mode = {
	id: "commodities", label: "Commodities", near: true, noun: ["market", "markets"],
	fields: [
		{ key: "commodity", label: "Commodity", hint: "The full name, for example Gold.", kind: "text", maxBytes: 128, pattern: /[a-z\d]/i, required: true, initial: "" },
		{ key: "side", label: "I want to", kind: "choice", initial: "buy", options: [["buy", "Buy"], ["sell", "Sell"]] },
		{ key: "min_stock", label: "Minimum stock", kind: "number", min: 0, integer: true, initial: "1", active: buying },
		{ key: "min_demand", label: "Minimum demand", kind: "number", min: 0, integer: true, initial: "1", active: draft => !buying(draft) },
		{ key: "quantity", label: "Units to sell", hint: "Shows whether demand covers your cargo.", kind: "number", min: 0, integer: true, initial: "", active: draft => !buying(draft) },
		radius, minPad, inferredPads, maxArrival, maxAge, carriers("true"), limit,
	],
	request: ({ max_age_days, ...values }, center) => ({
		path: "/v1/dashboard/search/commodities",
		body: {
			...values,
			limit: Number(values.limit),
			// Without a minimum this filters nothing, but buy results then report pads and arrival distance.
			...(values.min_pad === undefined && { allow_inferred_pads: true }),
			...(max_age_days !== undefined && { max_age_seconds: Math.round(Number(max_age_days) * 86_400) }),
			...(center && { center }),
		},
	}),
	rows: payload => rowsOf<Row & { timestamp?: string }>(payload, row => ({ ...row, observed: row.timestamp })),
	limit: values => Number(values.limit),
	columns: values => values.side === "sell" ? [
		station, system, distance, amount("price", "Sell price (Cr)", row => row.sell_price), amount("demand", "Demand", row => row.demand),
		...(values.quantity === undefined ? [] : [{
			key: "covers", label: "Covers cargo", value: row => row.demand_covers === undefined ? null : row.demand_covers ? "Yes" : "No",
		} satisfies Column]),
		pad, arrival, observed,
	] : [
		station, system, distance, amount("price", "Buy price (Cr)", row => row.commodity?.buyPrice, false),
		amount("stock", "Stock", row => row.commodity?.stock), pad, arrival, observed,
	],
	order: values => values.side === "sell" ? { text: "Highest price first.", sort: { column: "price", descending: true } } : nearest,
	widen: "Check the commodity name, or try a larger radius and looser limits.",
};

const stations: Mode = {
	id: "stations", label: "Stations", near: true, noun: ["station", "stations"],
	fields: [
		{ key: "services", label: "Services", hint: "A station must offer every service you choose.", kind: "many", options: stationServices, required: true, initial: "" },
		radius, minPad, inferredPads, maxArrival, carriers("false"), limit,
	],
	request: (values, center) => ({
		path: "/v1/dashboard/search/stations",
		body: { ...values, limit: Number(values.limit), ...(center && { center }) },
	}),
	// Each station fact has its own clock; the age shown is the service list's.
	rows: payload => rowsOf<Row & { observed_at?: Record<string, string | null> }>(payload, row => ({ ...row, observed: row.observed_at?.matching_services })),
	limit: values => Number(values.limit),
	columns: () => [station, system, distance, pad, arrival, observed],
	order: () => nearest,
	widen: "Try fewer services, a larger radius or looser limits.",
};

const daysToSeconds = (value: unknown) => Math.round(Number(value) * 86_400);

const systems: Mode = {
	id: "systems", label: "Systems", near: true, noun: ["system", "systems"],
	fields: [
		{ key: "q", label: "Name starts with", kind: "text", maxBytes: 256, initial: "" },
		{ key: "min_population", label: "Minimum population", kind: "number", min: 0, integer: true, initial: "" },
		{
			key: "max_population", label: "Maximum population", hint: "0 finds systems observed to have no population.", kind: "number", min: 0, integer: true, initial: "",
			notBelow: { key: "min_population", problem: "Enter at least the minimum population." },
		},
		{ key: "min_bodies", label: "Minimum bodies", kind: "number", min: 0, max: 4_294_967_295, integer: true, initial: "" },
		{
			key: "max_bodies", label: "Maximum bodies", kind: "number", min: 0, max: 4_294_967_295, integer: true, initial: "",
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
	request: ({ q, min_age_days, max_age_days, ...values }, center) => ({
		path: "/v1/dashboard/search/systems",
		body: {
			...values,
			limit: Number(values.limit),
			...(q !== undefined && { name_prefix: q }),
			...(min_age_days !== undefined && { min_age_seconds: daysToSeconds(min_age_days) }),
			...(max_age_days !== undefined && { max_age_seconds: daysToSeconds(max_age_days) }),
			...(center && { center }),
		},
	}),
	rows: payload => rowsOf<Row & { observed_at?: string | null }>(payload, row => ({ ...row, observed: row.observed_at })),
	limit: values => Number(values.limit),
	columns: () => [
		system, distance,
		{ key: "star", label: "Main star", value: row => row.main_star_class ?? null },
		amount("bodies", "Bodies", row => row.body_count), amount("population", "Population", row => row.population),
		{ key: "allegiance", label: "Allegiance", value: row => row.allegiance || null },
		observed,
	],
	order: () => nearest,
	widen: "Try looser cutoffs or a larger radius. Most systems have no known star class, body count or population, and unknown values never match.",
};

const kind = (wanted: string) => (draft: Readonly<Record<string, string>>) => draft.kind === wanted;
const anyOf = (names: readonly string[]) => [["", "Any"], ...names.map(name => [name, name] as const)] as const;

const body: Column = {
	key: "body", label: "Body", value: row => row.body_name ?? (row.body_id === undefined ? null : `Body ${row.body_id}`),
	cell: row => <>{row.body_name ?? `Body ${row.body_id}`}{row.sub_type && <small>{row.sub_type}</small>}</>,
};
const landable: Column = { key: "landable", label: "Landable", value: row => row.landable == null ? null : row.landable ? "Yes" : "No" };
const mapped = amount("value", "Mapped value (Cr)", row => row.est_value_mapped);
const genusColumn: Column = {
	key: "genera", label: "Genera",
	value: row => row.confirmation === "fss_only" ? "Not reported yet" : row.genus_names?.join(", ") || null,
};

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
		{ key: "min_bio_count", label: "Minimum biological signals", kind: "number", min: 1, max: 4_294_967_295, integer: true, initial: "", active: kind("biology") },
		{ key: "max_gravity_g", label: "Maximum gravity (g)", kind: "number", min: 0, initial: "", active: kind("biology") },
		{ key: "atmosphere", label: "Atmosphere", kind: "choice", options: anyOf(atmospheres), initial: "", active: kind("biology") },
		{
			key: "min_value", label: "Minimum mapped value (Cr)", hint: "An estimate that assumes others scanned and mapped the body first.",
			kind: "number", min: 0, integer: true, initial: "", active: kind("value"),
		},
		{ key: "sort", label: "Order", kind: "choice", options: [["distance", "Nearest first"], ["value", "Highest value first"]], initial: "distance", active: kind("value") },
		{
			key: "landable_only", label: "Landable only", hint: "Leaves out bodies not known to be landable.", kind: "toggle", initial: "false",
			active: draft => draft.kind !== "first_footfall",
		},
		{ key: "max_arrival_ls", label: "Max arrival distance (ls)", kind: "number", min: 0, initial: "", hint: "Leaves out bodies with an unknown distance." },
		maxAge, radius, limit,
	],
	request: ({ max_age_days, ...values }, center) => ({
		path: "/v1/dashboard/search/exploration",
		body: {
			...values,
			limit: Number(values.limit),
			...(max_age_days !== undefined && { max_age_seconds: daysToSeconds(max_age_days) }),
			...(center && { center }),
		},
	}),
	rows: payload => rowsOf<Row & { observed_at?: string | null }>(payload, row => ({ ...row, observed: row.observed_at })),
	limit: values => Number(values.limit),
	columns: values => [
		body, system, distance, arrival,
		...(values.kind === "value" ? [mapped, { key: "terraform", label: "Terraforming", value: row => row.terraform_state || null } satisfies Column, landable] : []),
		...(values.kind === "biology" ? [
			genusColumn, amount("signals", "Biological signals", row => row.biological_count),
			{ ...amount("gravity", "Gravity (g)", row => row.gravity_g, false), cell: row => row.gravity_g?.toLocaleString("en-US", { maximumFractionDigits: 2 }) } satisfies Column,
			{ key: "atmosphere", label: "Atmosphere", value: row => row.atmosphere_type || null } satisfies Column, landable,
		] : []),
		observed,
	],
	order: values => values.sort === "value" ? { text: "Highest value first.", sort: { column: "value", descending: true } } :
		values.kind === "first_footfall" ? { ...nearest, text: "Nearest first. A public scan reported no footfall at the time shown; someone may have landed since." } : nearest,
	widen: "Try a larger radius or looser cutoffs. Only bodies from public scans are known, and unknown values never match.",
};

/** Tabs in display order. The first is the default. */
export const modes: readonly Mode[] = [commodities, stations, systems, exploration];
