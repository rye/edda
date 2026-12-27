// Search modes. Each declares its fields, its request and its columns; the
// form, URL state, results and error handling are shared.
import type { ReactNode } from "react";
import { biology, hotspotsReportedAt, kindFilters, reportedAt, type BodyKind, type FoundBody } from "./bodies";
import { starClasses } from "./explorer/stellar";
import type { SearchRequest } from "./search-api";
import { bodyColumns, farmingColumns, marketColumns, pocket, sortRows, stationColumns, systemColumns, type CatalogState, type Column, type Farming, type PadSize, type Position, type Presence, type Row, type Sort, type Survey } from "./search-columns";
import type { Draft, Field, FieldSet, Values } from "./search-fields";
import { colonyPresets, commodityPresets, stationPresets, type Preset } from "./search-presets";
import { planetClasses, serviceLook } from "./places/names";
import { Panel, SystemName, type IconName } from "./ui";
import { words } from "./words";

export interface Mode extends FieldSet {
	label: string;
	icon: IconName;
	/** What the search is for, in one sentence. */
	about: string;
	/** Shortcuts that fill the form. */
	presets?: { label: string; items: readonly Preset[] };
	/** Advice for what the form asks for. */
	advice?: (draft: Draft) => string | undefined;
	/** Singular and plural of a result. */
	noun: readonly [string, string];
	request: (values: Values, center?: Position) => SearchRequest;
	rows: (payload: unknown, values: Values) => Row[];
	/** The most rows the request can return. */
	limit: (values: Values) => number;
	/** With the rows, the best of them can be marked. */
	columns: (values: Values, rows?: readonly Row[]) => readonly Column[];
	/** Too many facts for a table. */
	cards?: (values: Values) => boolean;
	/** The order the API returns, in words and as a column when one matches it. */
	order: (values: Values) => { text: string; sort?: Sort; /** What the numbers mean. */ note?: string };
	/** What to try when nothing in the whole area matches. */
	widen: string;
	/** Which matches the data cannot show. */
	unknown?: string;
	/** How far a request looks, if not the radius of the form. Undefined is without a limit. */
	reach?: (values: Values) => number | undefined;
	/** What to fill in for the nearest first, if the search can rank by something else. */
	nearest?: (draft: Draft) => Draft;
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
// The minerals that ships mine in hotspots, 20 to 32 in BODY_SIGNAL there; a test compares them.
export const minerals = [
	"alexandrite", "benitoite", "bromellite", "grandidierite", "low_temperature_diamond", "monazite", "musgravite", "painite", "platinum",
	"rhodplumsite", "serendibite", "tritium", "void_opal",
] as const;

// Fields shared by modes. Switching modes keeps the values of the ones both declare.
const radius: Field = { key: "radius_ly", label: "Radius (ly)", main: true, kind: "number", min: 0, max: 100_000, initial: "100" };
const limit: Field = { key: "limit", label: "Results to show", kind: "choice", initial: "20", options: [["20", "20"], ["50", "50"], ["100", "100"]] };
const minPad: Field = {
	key: "min_pad", label: "Smallest pad that will do", kind: "choice", initial: "",
	options: [["", "Any"], ["small", "Small"], ["medium", "Medium"], ["large", "Large"]],
};
const maxArrival: Field = { key: "max_arrival_ls", label: "Farthest from the star (ls)", kind: "number", min: 0, initial: "", hint: "Leaves out stations with an unknown distance." };
const maxAge: Field = { key: "max_age_days", label: "Oldest report (days)", kind: "number", min: 0, max: 36_500, initial: "" };
const carriers = (initial: "true" | "false"): Field => ({ key: "include_carriers", label: "Include carriers", kind: "toggle", initial });
/** The API takes whole numbers of 32 bits. */
const most = 2_147_483_647;
const buying = (draft: Readonly<Record<string, string>>) => draft.side !== "sell";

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
	station_type: found.type,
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

const orders = [["distance", "Nearest first"], ["price", "Best price first"]] as const;

const commodities: Mode = {
	id: "commodities", label: "Commodities", icon: "store", near: true, noun: ["market", "markets"],
	about: "Find where to buy or sell a commodity.",
	presets: { label: "Quick picks", items: commodityPresets },
	fields: [
		{ key: "side", label: "I want to", main: true, kind: "choice", initial: "buy", options: [["buy", "Buy"], ["sell", "Sell"]] },
		{ key: "commodity", label: "Commodity", hint: "Start typing, then choose a name.", main: true, kind: "text", maxBytes: 128, pattern: /[a-z\d]/i, suggest: "commodity", required: true, initial: "" },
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
	columns: marketColumns,
	order: ({ side, buy_order, sell_order }) => (buy_order ?? sell_order) !== "price" ? nearest :
		{ text: side === "sell" ? "Highest price first." : "Lowest price first.", sort: { column: "price", descending: side === "sell" } },
	nearest: (draft): Draft => buying(draft) ? { buy_order: "distance" } : { sell_order: "distance" },
	widen: "Try a larger radius and looser limits.",
};

const stations: Mode = {
	id: "stations", label: "Stations", icon: "warehouse", near: true, noun: ["station", "stations"],
	about: "Find a station by what it offers.",
	presets: { label: "Quick picks", items: stationPresets },
	fields: [
		{ key: "services", label: "Services", hint: "A station must offer every service you choose.", main: true, kind: "many", options: stationServices, look: serviceLook, initial: "" },
		{ key: "name", label: "Name contains", hint: "Finds carriers too, by call sign or name.", kind: "text", maxBytes: 128, initial: "" },
		{ key: "material_trader", label: "Material trader", kind: "choice", initial: "", options: [["", "Any station"], ["raw", "Raw"], ["manufactured", "Manufactured"], ["encoded", "Encoded"]] },
		{ key: "module", label: "Sells module", hint: "Part of the name, for example Frame Shift Drive.", kind: "text", maxBytes: 128, pattern: /[a-z\d]/i, suggest: "module", initial: "" },
		{ key: "module_class", label: "Module class", kind: "choice", initial: "", active: draft => draft.module !== "", options: [["", "Any"], ...Array.from({ length: 9 }, (_, size) => [String(size), String(size)] as const)] },
		{ key: "module_rating", label: "Module rating", kind: "choice", initial: "", active: draft => draft.module !== "", options: [["", "Any"], ...[..."ABCDEFGHI"].map(rating => [rating, rating] as const)] },
		{ key: "ship", label: "Sells ship", hint: "Start typing, then choose a name.", kind: "text", maxBytes: 128, pattern: /[a-z\d]/i, suggest: "ship", initial: "" },
		radius, minPad, maxArrival,
		{ ...maxAge, hint: "Of the lists of what you search for." },
		carriers("false"), limit,
	],
	request: (values, center) => nearRequest("stations", values, center, {
		...(values.name !== undefined && { name: values.name }),
		...(values.services !== undefined && { services: values.services }),
		...(values.material_trader !== undefined && { material_trader: values.material_trader }),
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
	columns: stationColumns,
	order: () => nearest,
	widen: "Try a larger radius or looser limits.",
};

// Each has to be a spelling of CatalogState in edd-galaxy-search/src/system/catalog.rs; a test compares them.
// The first three are where a honk or FSS scans can add the most.
export const catalogStates: Readonly<Record<CatalogState, { label: string; popular?: boolean }>> = {
	missing_bodies: { label: "Fewer bodies known than reported", popular: true },
	no_total: { label: "No body total reported", popular: true },
	undated: { label: "No dated visit", popular: true },
	zero_total: { label: "Total reported as zero" },
	inconsistent: { label: "More bodies known than reported" },
	count_matches: { label: "Total matches" },
};

const leadsNote = "Leads are landable bodies with no footfall reported in a scan within 180 days. Totals within 30 ly count the system itself and only the systems found here, so they overlap. Credits are an estimate for high-value bodies, without bonuses.";
const catalogNote = "A honk supplies the body total, and FSS scans identify the bodies. Mapping is a separate opportunity. The total counts stars, planets and moons, not belt clusters, barycenters or rings, and nobody recorded when it was reported. " +
	"These are gaps in public reports: others may have been there without reporting it, and your own scans are on the Commander page.";

const systems: Mode = {
	id: "systems", label: "Systems", icon: "orbit", near: true, noun: ["system", "systems"],
	about: "Find systems by name, faction, power or what is left to explore.",
	presets: { label: "Fill in", items: colonyPresets },
	advice: ({ colonizable, survey, rocky }) => colonizable === "true" && survey && rocky === "true" ? "Before claiming, check for an orbital site for a Dodec or another T2/T3 port with outfitting. " +
		"On the rocky world, look for a Civilian surface port site and room for a Refinery Hub. Keep Refinery in the port’s top two economies for CMM Composite and steel. " +
		"Eddington can’t verify free sites, production or Powerplay acquisition." : undefined,
	cards: values => systemColumns(values).length > 8,
	fields: [
		{ key: "q", label: "Name starts with", main: true, kind: "text", maxBytes: 256, initial: "" },
		{
			key: "survey", label: "Exploration", main: true, kind: "choice", initial: "",
			options: [["", "Any activity"], ["overview", "Survey including unknown footfalls"], ["footfall", "First-footfall pockets"], ["scanned_only", "Scanned only"], ["no_activity_reported", "No maps or footfalls reported (includes gaps)"]],
			hint: "Scanned only requires a full body count and explicit reports. Pockets can include mapped worlds.",
		},
		{
			key: "catalog", label: "Gaps in the catalog", main: true, kind: "many", initial: "", options: Object.keys(catalogStates),
			look: state => catalogStates[state as CatalogState], hint: "Any you choose matches. The first three are where a honk or FSS scans can add what nobody has reported.",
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
			key: "max_age_days", label: "Oldest report (days)", kind: "number", min: 0, max: 36_500, initial: "",
			notBelow: { key: "min_age_days", problem: "Enter at least the days it has not been seen." },
		},
		{ key: "radius_ly", label: "Radius (ly)", main: true, hint: "Blank means 100 ly, or no limit with a name.", kind: "number", min: 0, max: 100_000, initial: "" },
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
	columns: systemColumns,
	order: values => values.survey || values.catalog ? {
		sort: values.survey === "footfall" ? { column: "pocket", descending: true } : nearest.sort,
		text: values.survey === "footfall" ? "Most leads first among the nearest matches." : "Nearest first.",
		note: [...(values.catalog ? [catalogNote] : []), ...(values.survey ? [leadsNote] : [])].join(" "),
	} : nearest,
	reach: ({ radius_ly, q }) => radius_ly as number | undefined ?? (q === undefined ? 100 : undefined),
	widen: "Try looser cutoffs or a larger radius.",
	unknown: "Most systems have no known star class, body count or population, and unknown values never match a cutoff.",
};

const kind = (wanted: string) => (draft: Readonly<Record<string, string>>) => draft.kind === wanted;
const anyOf = (names: readonly string[]) => [["", "Any"], ...names.map(name => [name, words(name)] as const)] as const;

/** Genera and their number are separate facts, so each is a filter of its own. */
const biologyFilter = ({ genus, include_unconfirmed, min_bio_count }: Values) => [
	...(genus === undefined ? [] : [{ name: genus, ...(include_unconfirmed === true && { include_unconfirmed }) }]),
	...(genus !== undefined && min_bio_count === undefined ? [] :
		[{ ...kindFilters.biology.signals[0], ...(min_bio_count !== undefined && { min_count: min_bio_count }) }]),
];

function bodyRow(found: FoundBody, { kind, mineral }: Values): Row {
	const { count, genera } = biology(found.signals);
	return {
		system_address: found.system.address,
		system_name: found.system.name,
		coords: found.system.position_ly,
		distance_ly: found.distance_ly,
		body_id: String(found.body_id),
		body_name: found.name,
		sub_type: found.class,
		body: found,
		landable: found.landable,
		distance_to_arrival_ls: found.arrival_ls,
		terraforming: found.terraforming && words(found.terraforming),
		value_cr: found.value_cr,
		biological_count: count,
		genera,
		gravity_g: found.gravity_g,
		atmosphere: found.atmosphere && words(found.atmosphere),
		observed: kind === "hotspot" ? hotspotsReportedAt(String(mineral), found) : reportedAt(kind === "class" ? "value" : kind as BodyKind, found),
	};
}

const exploration: Mode = {
	id: "exploration", label: "Exploration", icon: "telescope", near: true, noun: ["body", "bodies"],
	about: "Find bodies to be the first on, to scan or to look for life on, a type of planet, or a ring to mine.",
	fields: [
		{
			key: "kind", label: "Look for", main: true, kind: "choice", initial: "first_footfall",
			options: [["first_footfall", "No footfall reported", "flag"], ["value", "High scan value", "coins"], ["biology", "Biological signals", "dna"], ["class", "A type of planet", "globe"], ["hotspot", "Mining hotspot", "gem"]],
		},
		{ key: "body_class", label: "Type of planet", main: true, kind: "choice", options: Object.entries(planetClasses), initial: "earth_like", active: kind("class") },
		{ key: "mineral", label: "Mineral", main: true, kind: "choice", options: minerals.map(name => [name, words(name)] as const), initial: "platinum", active: kind("hotspot") },
		{ key: "genus", label: "Genus", main: true, kind: "choice", options: anyOf(genera), initial: "", active: kind("biology") },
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
		{ key: "sort", label: "Order", kind: "choice", options: [["distance", "Nearest first"], ["value", "Highest value first"]], initial: "distance", active: draft => draft.kind === "value" || draft.kind === "class" },
		{
			key: "landable_only", label: "Landable only", hint: "Leaves out bodies not known to be landable.", kind: "toggle", initial: "false",
			active: draft => draft.kind !== "first_footfall" && draft.kind !== "hotspot",
		},
		{ key: "max_arrival_ls", label: "Farthest from the star (ls)", kind: "number", min: 0, initial: "", hint: "Leaves out bodies with an unknown distance." },
		maxAge, radius, limit,
	],
	request: (values, center) => nearRequest("bodies", values, center, {
		...(values.kind === "class" ? { classes: [values.body_class] } : values.kind === "hotspot" ? { signals: [{ name: values.mineral }] } : kindFilters[values.kind as BodyKind]),
		...(values.kind === "biology" && { signals: biologyFilter(values) }),
		...(values.min_value !== undefined && { min_value_cr: values.min_value }),
		...(values.sort !== undefined && { order: values.sort }),
		...(values.landable_only === true && { landable: true }),
		...(values.atmosphere !== undefined && { atmospheres: [values.atmosphere] }),
		...(values.max_gravity_g !== undefined && { max_gravity_g: values.max_gravity_g }),
		...(values.max_arrival_ls !== undefined && { max_arrival_ls: values.max_arrival_ls }),
		...(values.max_age_days !== undefined && { max_age_hours: daysToHours(values.max_age_days) }),
	}),
	rows: (payload, values) => rowsOf<FoundBody>(payload, found => bodyRow(found, values), "rows"),
	limit: values => Number(values.limit),
	columns: bodyColumns,
	order: values => values.sort === "value" ? { text: "Highest value first.", sort: { column: "value", descending: true } } :
		values.kind === "first_footfall" ? { ...nearest, note: "A public scan reported no footfall at the time shown; someone may have landed since." } :
		values.kind === "hotspot" ? { ...nearest, note: "A hotspot is where a ring has more of the mineral. It does not say how much there is to mine." } : nearest,
	nearest: () => ({ sort: "distance" }),
	widen: "Try a larger radius or looser cutoffs.",
	unknown: "Only bodies from public scans are known, and unknown values never match.",
};

// MATERIALS in edd-galaxy-model/src/report.rs; a test compares them.
export const rawMaterials = [
	"antimony", "arsenic", "cadmium", "carbon", "chromium", "germanium", "iron", "manganese", "mercury", "molybdenum",
	"nickel", "niobium", "phosphorus", "polonium", "ruthenium", "selenium", "sulfur", "technetium", "tellurium", "tin",
	"tungsten", "vanadium", "yttrium", "zinc", "zirconium",
] as const;

export interface Source { title: string; url: string; published: string; game_version: string | null }
export interface Farm {
	evidence: "documented_farm";
	system_address: string | null;
	position_ly?: Position | null;
	distance_ly: number | null;
	farm: {
		material: string; system: string; body: string; coordinates: readonly [number, number] | null; landmark: string | null;
		headings: string | null; method: string; also_drops: readonly string[]; reported_yield: string | null; source: Source;
	};
}
interface Method {
	name: string; found_at: string; rule: string; sources: readonly Source[]; caveats: readonly string[];
}
export interface FarmingAnswer { farm_lookup_complete?: boolean; ranking?: string; method?: Method | null; documented_farms?: readonly Farm[] }

export const sourceText = (source: Source) => <><a href={source.url} rel="noreferrer noopener" target="_blank">{source.title}</a>
	{`, ${source.published}${source.game_version ? `, game version ${source.game_version}` : ""}`}</>;

function FarmingNotes({ payload }: { payload: unknown }) {
	const { ranking, method, documented_farms: farms = [], farm_lookup_complete } = (payload ?? {}) as FarmingAnswer;
	return <>
		<Panel className="search-farms" title="Documented farms">
			<p>Places that players reported, with their sources. Eddington has not checked them, and a report does not
				guarantee the same yield today.</p>
			{farm_lookup_complete === false && <p>Farm lookup timed out. Some reports may be missing.</p>}
			{farms.length === 0 && farm_lookup_complete !== false && <p>No documented farm of this material within the radius.</p>}
			{farms.length > 0 && <ul>{farms.map(({ farm, distance_ly, system_address }) => <li key={farm.body}>
				<strong>{farm.body}</strong>{" "}
				<SystemName name={farm.system} address={system_address} />
				{" · "}{distance_ly == null ? "Not in Eddington’s catalog, so its distance is unknown" : `${distance_ly.toLocaleString("en-US", { maximumFractionDigits: 1 })} ly`}
				<br />{farm.method}
				{farm.coordinates && ` at ${farm.coordinates[0]}, ${farm.coordinates[1]}`}
				{farm.landmark && `, near the landmark ${farm.landmark}`}
				{farm.headings && ` (headings ${farm.headings})`}
				{farm.also_drops.length > 0 && <>. Also drops {farm.also_drops.map(words).join(", ")}</>}
				{farm.reported_yield && <>. Reported: {farm.reported_yield}</>}
				<br /><small>Source: {sourceText(farm.source)}</small>
			</li>)}</ul>}
		</Panel>
		<Panel className="search-farms" title="How these are ranked">
			<p>Landable bodies whose public scans report the material. {ranking}</p>
			{method ? <>
				<p>{method.name} at {method.found_at}. {method.rule}</p>
				<ul>{method.caveats.map(caveat => <li key={caveat}>{caveat}</li>)}</ul>
				<p><small>Sources: {method.sources.map((source, index) => <span key={source.url}>{index > 0 && "; "}{sourceText(source)}</span>)}</small></p>
			</> : <p>No collection method is documented for this material, so the surface share only orders the bodies.</p>}
			<p>Composition does not give node density, drops per hour or a guaranteed yield.</p>
		</Panel>
	</>;
}

interface FarmingBody extends FoundBody { farming?: Farming }

const farming: Mode = {
	id: "farming", label: "Material farming", icon: "pickaxe", near: true, noun: ["candidate", "candidates"],
	about: "Find the best ground for a raw material.",
	cards: () => true,
	fields: [
		{ key: "material", label: "Raw material", main: true, kind: "choice", options: rawMaterials.map(name => [name, words(name)] as const), initial: "selenium" },
		{ key: "farming_order", label: "Order", main: true, kind: "choice", options: [["rank", "Best ranked first"], ["distance", "Nearest first"]], initial: "rank" },
		{ key: "max_gravity_g", label: "Maximum gravity (g)", kind: "number", min: 0, initial: "" },
		{ key: "max_arrival_ls", label: "Farthest from the star (ls)", kind: "number", min: 0, initial: "", hint: "Leaves out bodies with an unknown distance." },
		radius, limit,
	],
	request: (values, center) => nearRequest("materials", values, center, {
		materials: [{ name: values.material }],
		farming: true,
		...(values.farming_order === "distance" && { farming_order: "distance" }),
		...(values.max_gravity_g !== undefined && { max_gravity_g: values.max_gravity_g }),
		...(values.max_arrival_ls !== undefined && { max_arrival_ls: values.max_arrival_ls }),
	}),
	rows: payload => rowsOf<FarmingBody>(payload, found => ({ ...bodyRow(found, { kind: "value" }), farming: found.farming, signals_at: found.signals_at }), "rows"),
	limit: values => Number(values.limit),
	columns: farmingColumns,
	order: values => values.farming_order === "distance" ? nearest :
		{ text: "Best ranked first, and each says why. Pool share estimates how often this material drops from the same kind of deposit." },
	nearest: () => ({ farming_order: "distance" }),
	widen: "Try a larger radius or looser cutoffs.",
	unknown: "Only bodies from public scans are known, and unknown values never match.",
	extra: payload => <FarmingNotes payload={payload} />,
};

/** Tabs in display order. The first is the default. */
export const modes: readonly Mode[] = [commodities, stations, systems, exploration, farming];
