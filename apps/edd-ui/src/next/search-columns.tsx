// What a search result holds, and the columns that show it.
import { Link } from "@tanstack/react-router";
import type { ReactNode } from "react";
import { bodyPlace, stationPlace, systemPlace } from "./bookmarks/api";
import { BookmarkButton } from "./bookmarks/button";
import type { Body } from "./places/api";
import { BodyArt } from "./places/bodies";
import { hotspots } from "./places/body-tree";
import { nameOf, type Kind } from "./stances/api";
import { WithStance } from "./stances/button";
import { arrival as lightSeconds, classWords, people, portKind, portLook, powerName, stationName } from "./places/names";
import { StationLink } from "./places/stations";
import type { Colony } from "./search-colony";
import type { Opportunity } from "./search-opportunity";
import type { Values } from "./search-fields";
import { Ago, Badge, StationIcon, SystemName, type Column as TableColumn } from "./ui";
import { pastTime } from "./ui/time";
import { words } from "./words";

export type Position = readonly [x: number, y: number, z: number];
export type PadSize = "small" | "medium" | "large";

export interface Presence {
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

export interface Survey {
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

export type CatalogState = "undated" | "no_total" | "zero_total" | "missing_bodies" | "count_matches" | "inconsistent";

/** How the cataloged stars, planets and moons compare with the reported number of them. */
export interface Catalog {
	state: CatalogState;
	reported_total: number | null;
	cataloged: number;
	stars: number;
	planets: number;
	/** Null unless the total is above what is cataloged. */
	gap: number | null;
	/** So many of the gap have no record at all. */
	no_record_at_least: number | null;
	/** Cataloged ones without a class or a scan. */
	lacking_detail: number;
	/** Records of which nobody said whether they are a star or a planet. */
	unknown_kind: number;
	/** Undated, and nothing but plotted routes names it. */
	route_only: boolean;
	newest_scan_at: string | null;
	oldest_scan_at: string | null;
	unmapped: number;
	/** Null where people live. */
	footfalls: number | null;
	oldest_claim_at: string | null;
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
	catalog?: Catalog;
	departure?: Neighbor;
	support?: Neighbor;
	system_address: string;
	system_name?: string | null;
	coords?: readonly (number | null)[];
	distance_ly?: number | null;
	market_id?: string;
	station_name?: string | null;
	station_type?: string | null;
	/** Where it is on the ground. */
	latitude_deg?: number | null;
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
	/** What its picture needs. */
	body?: Body;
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
	/** The scores of a system as a colony and what is behind them (Colonization). */
	colony?: Colony;
	/** What to do there for or against somebody (Politics). A system can have several. */
	opportunity?: Opportunity;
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

export interface Sort { column: string; descending: boolean }

/** The first column names the result and the second says where it is. */
export interface Column extends TableColumn<Row> {
	value: (row: Row) => string | number | null;
	/** What it is about, for the results with too many facts for a table. */
	group?: string;
	/** One of the few facts to choose a result by. */
	big?: boolean;
	/** Sentences, which need the whole width. */
	wide?: boolean;
}

const padRank: Record<PadSize, number> = { small: 1, medium: 2, large: 3 };
const finite = (value: unknown) => typeof value === "number" && Number.isFinite(value) ? value : null;
const digits = (value: number, most = 1) => value.toLocaleString("en-US", { maximumFractionDigits: most });

const seen = (id: string, label: string, time: (row: Row) => string | null | undefined): Column => ({
	id, label,
	// Sort by age, so ascending means newest first.
	value: row => { const at = pastTime(time(row)); return at === undefined ? null : -at; },
	cell: row => pastTime(time(row)) === undefined ? undefined : <Ago time={time(row)} />,
});
const amount = (id: string, label: string, value: (row: Row) => unknown, { unit = "", most = 0, descending = true } = {}): Column => ({
	id, label, end: true, descending, value: row => finite(value(row)),
	cell: row => { const known = finite(value(row)); return known === null ? undefined : `${digits(known, most)}${unit}`; },
});
const percent = (id: string, label: string, value: (row: Row) => unknown) => amount(id, label, value, { unit: "%", most: 1 });
const text = (id: string, label: string, value: (row: Row) => string | null | undefined): Column => ({ id, label, value: row => value(row) || null });
/** The names of powers or factions, each with the buttons for its side. */
const parties = (kind: Kind, id: string, label: string, names: (row: Row) => readonly (string | null | undefined)[] | null | undefined): Column => ({
	...text(id, label, row => names(row)?.filter(Boolean).map(name => nameOf({ kind, name: name! })).join(", ")),
	cell: row => { const all = names(row)?.filter(Boolean); return all?.length ? all.map(name => <WithStance key={name} kind={kind} name={name}>{nameOf({ kind, name: name! })}</WithStance>) : undefined; },
});
const inGroup = (group: string, columns: readonly Column[]): Column[] => columns.map(column => ({ ...column, group }));

/**
 * Opens the explorer at the system, looking from 60 ly away. Without
 * coordinates the explorer finds the system by its address.
 */
export function explorerSearch({ system_address: system, coords = [] }: Row) {
	const target = coords.filter(value => typeof value === "number" && Number.isFinite(value)).map(value => Number(value!.toFixed(1)));
	return target.length === 3 ? { system, t: target.join(","), d: 60 } : { system };
}

/** The system of a result, for a bookmark. */
export const inSystem = ({ system_address, system_name, coords }: Row) => ({ address: system_address, name: system_name, position: coords });

const system: Column = {
	id: "system", label: "System", value: row => row.system_name ?? null,
	cell: row => {
		const name = row.system_name ?? "Unnamed system";
		return <div className="search-place"><span><SystemName name={name} address={row.system_address} />
			{/* A station or a body has its own, beside its name. */}
			{!row.market_id && !row.body_id && <BookmarkButton place={systemPlace(inSystem(row))} />}</span>
			<Link to="/explorer" search={explorerSearch(row) as never} aria-label={`Show ${name} on the galaxy map`}>On the map</Link></div>;
	},
};
const named = (picture: ReactNode, name: ReactNode, note: ReactNode, button?: ReactNode) =>
	<div className="search-name">{picture}<div>{name}{button}{note && <small>{note}</small>}</div></div>;
export const portOf = ({ station_type, station_name, market_id, body_id, latitude_deg }: Row) => ({ type: station_type, name: station_name, body_id: market_id ? body_id : undefined, latitude_deg });
const station: Column = {
	id: "station", label: "Port", value: row => row.station_name ?? null,
	cell: row => {
		const name = stationName({ name: row.station_name });
		return named(<StationIcon type={portLook(portOf(row))} size="2rem" />, row.market_id ? <StationLink station={{ id: row.market_id }}>{name}</StationLink> : name, portKind(portOf(row)),
			row.market_id && <BookmarkButton place={stationPlace(row.market_id, name, inSystem(row))} />);
	},
};
const body: Column = {
	id: "body", label: "Body", value: row => row.body_name ?? null,
	cell: row => named(<BodyArt body={row.body ?? { body_id: Number(row.body_id), name: row.body_name, kind: "planet", class: row.sub_type }} address={row.system_address} size="2rem" tight />,
		<Link to="/system/$address" params={{ address: row.system_address }} search={{ tab: "bodies" } as never}>{row.body_name ?? "Unnamed body"}</Link>, classWords({ class: row.sub_type }),
		row.body_id && <BookmarkButton place={bodyPlace(inSystem(row), row.body_id, row.body_name)} />),
};

/** The columns that name a place, without the links to its page, by their ids. */
export const places: Readonly<Record<string, Column["cell"]>> = {
	system: row => <SystemName name={row.system_name ?? "Unnamed system"} />,
	station: row => named(<StationIcon type={portLook(portOf(row))} size="2rem" />, <strong>{stationName({ name: row.station_name })}</strong>, portKind(portOf(row))),
	body: row => named(<BodyArt body={row.body ?? { body_id: Number(row.body_id), name: row.body_name, kind: "planet", class: row.sub_type }} address={row.system_address} size="2rem" tight />,
		<strong>{row.body_name ?? "Unnamed body"}</strong>, classWords({ class: row.sub_type })),
	claim_port: undefined, departure: undefined, support: undefined,
};

const distance = amount("distance", "Distance", row => row.distance_ly, { unit: " ly", most: 1, descending: false });
const arrival: Column = { ...amount("arrival", "Arrival", row => row.distance_to_arrival_ls, { descending: false }), cell: row => lightSeconds(row.distance_to_arrival_ls) };
const pad: Column = {
	id: "pad", label: "Largest pad", descending: true, value: row => row.largest_pad ? padRank[row.largest_pad] : null,
	cell: row => row.largest_pad && <>{words(row.largest_pad)}{row.pad_inferred && <small title="Nobody reported the pads. Every port of this type has them.">By its type</small>}</>,
};
const observed = seen("observed", "Reported", row => row.observed);

/** Marks the best price of the list, unless all are the same. */
function price(label: string, value: (row: Row) => unknown, highest: boolean, rows: readonly Row[]): Column {
	const prices = rows.map(row => finite(value(row))).filter(price => price !== null);
	const [least, most] = [Math.min(...prices), Math.max(...prices)];
	return {
		...amount("price", label, value, { descending: highest }), big: true,
		cell: row => {
			const price = finite(value(row));
			return price === null ? undefined : <span className="search-price">
				{least !== most && price === (highest ? most : least) && <Badge tone="ok">{highest ? "Highest" : "Lowest"}</Badge>}<strong>{digits(price)}</strong> Cr</span>;
		},
	};
}

export const marketColumns = (values: Values, rows: readonly Row[] = []): Column[] => values.side === "sell" ? [
	station, system, price("Sell price", row => row.sell_price, true, rows), amount("demand", "Demand", row => row.demand, { unit: " t" }),
	...(values.quantity === undefined ? [] : [{
		id: "covers", label: "Takes all your cargo", value: row => row.demand == null ? null : row.demand >= Number(values.quantity) ? "Yes" : "No",
		cell: row => row.demand == null ? undefined : row.demand >= Number(values.quantity) ? <Badge tone="ok">Yes</Badge> : <Badge tone="warn">No</Badge>,
	} satisfies Column]),
	distance, pad, arrival, observed,
] : [station, system, price("Buy price", row => row.buy_price, false, rows), amount("stock", "Stock", row => row.supply, { unit: " t" }), distance, pad, arrival, observed];

// Each list has its own clock, and what was searched for decides which ones count.
export const stationColumns = ({ services, module, ship }: Values): Column[] => [
	station, system, distance, pad, arrival,
	...(services === undefined ? [] : [seen("docked", "Services reported", row => row.docked_at)]),
	...(module === undefined ? [] : [seen("outfitting", "Outfitting reported", row => row.modules_at)]),
	...(ship === undefined ? [] : [seen("shipyard", "Shipyard reported", row => row.ships_at)]),
	...((services ?? module ?? ship) === undefined ? [observed] : []),
];

const states = (names?: string[] | null) => names?.map(words).join(", ");
export const pocket: Column = { ...amount("pocket", "Leads within 30 ly", row => row.survey?.footfalls_within_30_ly), big: true };
// Only older searches for systems ask for these. Colonization has cards.
const claimColumns = inGroup("Claim from", [
	{ ...text("claim_port", "Claim port", row => row.departure?.claim_station && stationName(row.departure.claim_station)),
		cell: row => row.departure?.claim_station && <StationLink station={row.departure.claim_station}>{stationName(row.departure.claim_station)}</StationLink> },
	parties("faction", "claim_owner", "Port owner", row => [row.departure?.claim_station?.faction]),
	text("claim_pad", "Port’s largest pad", row => row.departure?.claim_station?.largest_pad && words(row.departure.claim_station.largest_pad)),
	{ ...amount("claim_arrival", "Port arrival", row => row.departure?.claim_station?.arrival_ls, { descending: false }), cell: row => lightSeconds(row.departure?.claim_station?.arrival_ls) },
	seen("claim_age", "Contact reported", row => row.departure?.claim_station?.docked_at),
]);
const departureColumns = inGroup("Depart from", [
	{ ...text("departure", "Departure system", row => row.departure && (row.departure.name ?? "Unnamed system")),
		cell: row => row.departure && <SystemName name={row.departure.name ?? "Unnamed system"} address={row.departure.address} /> },
	amount("leg", "Jump from there", row => row.departure?.distance_ly, { unit: " ly", most: 2, descending: false }),
	parties("faction", "origin_owner", "In charge there", row => [row.departure?.controlling_faction]),
	seen("control", "Leader reported", row => row.departure?.factions_at),
	parties("power", "power", "Departure power", row => [row.departure?.power]),
	seen("power_age", "Departure power reported", row => row.departure?.power_at),
]);
const influenceColumns: Column[] = [
	{ ...percent("influence", "Influence", row => row.presence?.influence_percent), big: true },
	text("active", "Faction state", row => states(row.presence?.active_states) || row.presence?.state && words(row.presence.state)),
	text("pending", "Pending", row => states(row.presence?.pending_states)),
	seen("local_age", "Factions reported", row => row.factions_at),
];
const powerColumns = inGroup("Powerplay", [
	text("state", "Powerplay state", row => row.power_state && words(row.power_state)),
	parties("power", "powers", "Powers", row => row.powers),
	seen("target_power_age", "Powers reported", row => row.power_at),
]);
const supportColumns = inGroup("Powerplay", [
	{ ...text("support", "Support", row => row.support && (row.support.name ?? "Unnamed system")),
		cell: row => row.support && <><SystemName name={row.support.name ?? "Unnamed system"} address={row.support.address} />
			<small>{row.support.power_state && `${words(row.support.power_state)}, `}{digits(row.support.distance_ly, 2)} ly away</small></> },
	seen("support_age", "Support reported", row => row.support?.power_at),
]);
const surveyColumns = [pocket, ...inGroup("Survey", [
	amount("neighbors", "Systems within 30 ly", row => row.survey?.systems_within_30_ly),
	amount("leads", "Leads here", row => row.survey?.footfalls),
	amount("unmapped", "Unmapped", row => row.survey?.unmapped),
	amount("rocky", "Landable rocky", row => row.survey?.rocky),
	text("rocky_body", "Nearest rocky world", row => row.survey?.nearest_rocky),
	{ ...amount("rocky_ls", "Rocky world arrival", row => row.survey?.nearest_rocky_ls, { descending: false }), cell: row => lightSeconds(row.survey?.nearest_rocky_ls) },
	amount("hmc", "High metal content", row => row.survey?.high_metal_content),
	amount("value", "Scan and map value", row => row.survey?.value_cr, { unit: " Cr" }),
	amount("classified", "Classified", row => row.survey?.classified),
	amount("bodies", "Bodies", row => row.body_count),
	amount("unknown", "Unknown claims", row => row.survey?.unknown_claims, { descending: false }),
	seen("claim", "Oldest claim report", row => row.survey?.oldest_claim),
])];

const catalogText: Record<CatalogState, string> = {
	undated: "No dated visit", no_total: "No body total", zero_total: "Reported as zero", missing_bodies: "Bodies missing",
	count_matches: "Total matches", inconsistent: "More known than reported",
};
/** What a visit could add first. */
const catalogStep: Record<CatalogState, string> = {
	undated: "A honk gives a date and a total", no_total: "A honk gives the total", zero_total: "A honk can correct the total",
	missing_bodies: "FSS scans identify bodies", count_matches: "Check for missing scan details", inconsistent: "A honk can correct the total",
};
const catalogColumns = (survey: boolean): Column[] => [
	{
		...text("catalog", "Catalog", ({ catalog }) => catalog && catalogText[catalog.state]), big: true,
		cell: ({ catalog }) => catalog && <>{catalog.route_only ? "Known only from routes" : catalogText[catalog.state]}<small>{catalogStep[catalog.state]}</small></>,
	},
	{ ...amount("gap", "Bodies not cataloged", row => row.catalog?.gap), big: true },
	...inGroup("Catalog", [
		// The survey has this one already.
		...(survey ? [] : [amount("bodies", "Reported total", row => row.catalog?.reported_total)]),
		{
			...amount("cataloged", "Stars and planets known", row => row.catalog?.cataloged),
			cell: ({ catalog }) => catalog && <>{digits(catalog.cataloged)}{catalog.cataloged > 0 && <small> ({digits(catalog.stars)} {catalog.stars === 1 ? "star" : "stars"}, {digits(catalog.planets)} {catalog.planets === 1 ? "planet or moon" : "planets and moons"})</small>}</>,
		},
		amount("detail", "Known without details", row => row.catalog?.lacking_detail),
		amount("kind", "Bodies of unknown type", row => row.catalog?.unknown_kind),
		amount("absent", "Minimum bodies without a record", row => row.catalog?.no_record_at_least),
		seen("newest_scan", "Newest scan", row => row.catalog?.newest_scan_at),
		seen("oldest_scan", "Oldest scan", row => row.catalog?.oldest_scan_at),
		{ ...observed, label: "System last seen" },
	]),
	...(survey ? [] : inGroup("Mapping and footfall", [
		amount("unmapped", "Unmapped", row => row.catalog?.unmapped),
		amount("leads", "First-footfall leads", row => row.catalog?.footfalls),
		seen("claim", "Oldest claim report", row => row.catalog?.oldest_claim_at),
	])),
];

const star: Column = {
	...text("star", "Main star", row => row.star_class && classWords({ kind: "star", class: row.star_class })),
	cell: row => row.star_class && <span className="search-star"><BodyArt body={{ body_id: 0, kind: "star", class: row.star_class }} size="1.5rem" tight />{classWords({ kind: "star", class: row.star_class })}</span>,
};
export const systemColumns = (values: Values): Column[] => [
	system, { ...distance, big: true },
	...(values.claim_faction || values.claim_allegiance ? claimColumns : []),
	...(values.departure_faction || values.departure_power || values.claim_faction || values.claim_allegiance ? departureColumns : []),
	...(values.faction || values.power_states ? [parties("faction", "target_owner", "In charge", row => [row.controlling_faction])] : []),
	...(values.faction ? influenceColumns : []),
	...(values.power_states ? powerColumns : []),
	...(values.acquisition_power ? supportColumns : []),
	...(values.catalog ? catalogColumns(Boolean(values.survey)) : []),
	...(values.survey ? surveyColumns : values.catalog ? [] : [
		star, amount("bodies", "Bodies", row => row.body_count),
		{ ...amount("population", "Population", row => row.population), cell: row => row.population == null ? undefined : row.population === 0 ? "None" : people(row.population) } satisfies Column,
		{ ...text("allegiance", "Allegiance", row => row.allegiance && words(row.allegiance)), cell: row => row.allegiance ? <WithStance kind="superpower" name={row.allegiance}>{words(row.allegiance)}</WithStance> : undefined } satisfies Column,
		observed,
	]),
];

const landable: Column = {
	id: "landable", label: "Landable", value: row => row.landable == null ? null : row.landable ? "Yes" : "No",
	cell: row => row.landable == null ? undefined : row.landable ? <Badge tone="ok">Yes</Badge> : "No",
};
const gravity = amount("gravity", "Gravity", row => row.gravity_g, { unit: " g", most: 2, descending: false });
const life = (row: Row) => row.genera?.map(words).join(", ") || "Not reported yet";
const ringsWith = (mineral: string): Column => {
	const rings = (row: Row) => row.body ? hotspots(row.body, mineral) : [];
	return {
		id: "hotspots", label: `${words(mineral)} hotspots`, big: true, end: true, descending: true,
		value: row => rings(row).reduce<number | null>((sum, { count }) => count === null ? sum : (sum ?? 0) + count, null),
		cell: row => rings(row).length ? rings(row).map(({ ring, type, count }) => <div key={ring}>{count ?? "Unknown number"} in {ring}{type && <small>{words(type)}</small>}</div>) : undefined,
	};
};
export const bodyColumns = (values: Values): Column[] => [
	body, system,
	...(values.kind === "hotspot" ? [ringsWith(String(values.mineral))] : []),
	...(values.kind === "value" || values.kind === "class" ? [
		{ ...amount("value", "Mapped value", row => row.value_cr, { unit: " Cr" }), big: true },
		text("terraform", "Terraforming", row => row.terraforming), landable,
	] : []),
	...(values.kind === "biology" ? [
		{ ...text("genera", "Life", life), cell: (row: Row) => <span className="search-genera">{life(row)}</span> },
		amount("signals", "Signals", row => row.biological_count),
		gravity, text("atmosphere", "Atmosphere", row => row.atmosphere), landable,
	] : []),
	distance, arrival, observed,
];

const geologyRank = { reported: 0, unknown: 1, none_reported: 2 } as const;
const geologyText = { reported: "Reported", unknown: "No report", none_reported: "None reported" } as const;
export const farmingColumns = (): Column[] => [
	body, system,
	{ ...percent("surface", "On the surface", row => row.farming?.surface_percent), big: true },
	{ ...percent("share", "Estimated pool share", row => row.farming?.pool_share_percent), big: true },
	{ ...distance, big: true },
	{
		id: "method", label: "Collect", value: row => row.farming?.method?.collect ?? null,
		cell: row => row.farming?.method && <>{row.farming.method.collect}<small>at {row.farming.method.at}</small></>,
	},
	{
		id: "geology", label: "Geological sites", value: row => row.farming ? geologyRank[row.farming.geological_sites] : null,
		cell: row => row.farming && <>{geologyText[row.farming.geological_sites]}
			{row.farming.geological_sites === "reported" && row.farming.geological_signals != null && <small>{row.farming.geological_signals} signals</small>}</>,
	},
	text("competing", "Drops with it", row => row.farming?.competing_materials && (row.farming.competing_materials.map(other => words(other.name)).join(", ") || "None")),
	gravity, arrival,
	{
		id: "reasons", label: "Why this place", wide: true, value: row => row.farming?.reasons.join(" ") || null,
		cell: row => row.farming?.reasons.length ? <ul className="search-reasons">{row.farming.reasons.map(reason => <li key={reason}>{reason}</li>)}</ul> : undefined,
	},
	seen("observed", "Materials scanned", row => row.observed), seen("signals", "Signals scanned", row => row.signals_at),
];

/** Sorts a copy. Ties keep the API's order and unknown values stay last both ways. */
export function sortRows(rows: readonly Row[], { value }: Column, descending: boolean) {
	const compare = new Intl.Collator("en", { numeric: true, sensitivity: "base" }).compare;
	return rows.map(row => ({ row, key: value(row) })).sort((a, b) => {
		if (a.key === null || b.key === null) return Number(a.key === null) - Number(b.key === null);
		const order = typeof a.key === "number" && typeof b.key === "number" ? a.key - b.key : compare(String(a.key), String(b.key));
		return descending ? -order : order;
	}).map(({ row }) => row);
}
