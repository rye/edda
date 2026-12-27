// The search modes as visitors get them, and the searches on offer in words.
import { places, type Row } from "./search-columns";
import type { Fields, Offer, PublicRequest } from "./public-search-api";
import type { Field, Values } from "./search-fields";
import { minerals, modes, type Mode } from "./search-modes";
import { words } from "./words";

/** The names to choose from while typing need an account. */
const open = (field: Field): Field => field.kind === "text" && field.suggest ? { ...field, suggest: undefined, hint: "Its name in English." } : field;

/** The pages of systems and stations need an account, so nothing links to them, and the quick picks fill in searches that few servers offer. */
const guest = (mode: Mode): Mode => ({
	...mode, presets: undefined, fields: mode.fields.map(open),
	columns: (values, rows) => mode.columns(values, rows).map(column => Object.hasOwn(places, column.id) ? { ...column, cell: places[column.id] } : column),
	extra: mode.extra && (payload => {
		const { documented_farms: farms, ...rest } = payload as Fields;
		return mode.extra!({ ...rest, documented_farms: Array.isArray(farms) ? farms.map((farm: object) => ({ ...farm, system_address: null })) : undefined });
	}),
});
/** Nobody offers these to visitors, and their results are links to pages that need an account. */
const membersOnly = ["colonies", "politics"];
export const guestModes: readonly Mode[] = modes.filter(({ id }) => !membersOnly.includes(id)).map(guest);
const byId = (id: string) => guestModes.find(mode => mode.id === id)!;

const modeOf: Readonly<Record<string, string>> = { markets: "commodities", stations: "stations", systems: "systems", bodies: "exploration", materials: "farming" };
/** The mode of a kind of search. Some kinds have no page. */
export const kindMode = (kind: string) => Object.hasOwn(modeOf, kind) ? byId(modeOf[kind]) : undefined;

/** The kind of search of a mode, and its request without the place. */
export function publicRequest(mode: Mode, values: Values, center: PublicRequest["center"]) {
	const { path, body } = mode.request(values, center);
	return { kind: path.slice(path.lastIndexOf("/") + 1), request: body as unknown as PublicRequest };
}

const isSet = (value: unknown) => value !== null && value !== undefined && value !== false && !(Array.isArray(value) && !value.length);
const hotspotOf = ({ signals }: Fields) => Array.isArray(signals) ? minerals.find(mineral => signals.some(signal => signal?.name === mineral)) : undefined;
const bodyKind = (filter: Fields) => isSet(filter.classes) ? "class" : filter.no_footfall ? "first_footfall" :
	Array.isArray(filter.signals) && filter.signals.some(signal => signal?.name === "biological") ? "biology" : hotspotOf(filter) ? "hotspot" : "value";

/** The values of the form that are nearest to a request on offer. They choose the columns, and nothing is sent of them. */
function valuesOf(kind: string, { filter, radius_ly, limit }: PublicRequest): Values {
	const shared = { radius_ly, limit: String(limit) };
	const order = filter.order;
	const own: Fields = kind === "markets" ? { ...filter, ...(filter.side === "sell" ? { sell_order: order } : { buy_order: order }) } :
		kind === "bodies" ? { kind: bodyKind(filter), mineral: hotspotOf(filter), sort: order } :
		kind === "materials" ? filter.farming ? { farming_order: filter.farming_order ?? "rank" } : { kind: "value" } :
		kind === "stations" ? { ...filter, module: (filter.modules as Fields[] | undefined)?.[0]?.name, ship: (filter.ships as string[] | undefined)?.[0] } : { ...filter, q: filter.name_prefix };
	return Object.fromEntries(Object.entries({ ...own, ...shared }).filter(([, value]) => isSet(value))) as Values;
}

/** The order that a mode cannot name, in words. */
const known = ["distance", "price", "value", "rank"];

/** How to show the answer to a request that no form made. */
export function presented(kind: string, request: PublicRequest): { mode: Mode; values: Values } {
	const listed = kind === "materials" && !request.filter.farming;
	const mode = listed ? { ...byId("exploration"), label: "Materials" } : kindMode(kind) ?? guestModes[0];
	const order = request.filter.order;
	return {
		values: valuesOf(kind, request),
		mode: typeof order !== "string" || known.includes(order) ? mode : { ...mode, order: () => ({ text: `Ordered by ${order.replaceAll("_", " ")}.` }) },
	};
}

const units: readonly [string, string][] = [["_ly", "ly"], ["_ls", "ls"], ["_cr", "Cr"], ["_g", "g"], ["_hours", "hours"], ["_percent", "%"], ["_k", "K"], ["_km", "km"]];
const labels: Readonly<Record<string, string>> = {
	center: "Place", radius_ly: "Radius", limit: "Most results", name_prefix: "Name starts with", no_footfall: "No footfall reported", farming: "How to farm it",
	min_quantity: "Minimum stock or demand", min_pad: "Smallest pad", max_market_age_hours: "Oldest report", max_age_hours: "Oldest report", min_age_hours: "Not seen for", farming_order: "Order", classes: "Type",
};
const orders: Readonly<Record<string, string>> = { distance: "nearest first", price: "best price first", value: "highest value first", rank: "best ranked first" };

const unitOf = (name: string) => units.find(([end]) => name.endsWith(end));
const nameOf = (path: string) => path.slice(path.lastIndexOf(".") + 1);
export function labelOf(path: string) {
	const name = nameOf(path);
	const unit = unitOf(name);
	return labels[name] ?? words((unit ? name.slice(0, -unit[0].length) : name).replace(/^min_/, "minimum_").replace(/^max_/, "maximum_"));
}

export const placeText = (place: readonly number[]) => place.every(axis => axis === 0) ? "Sol" : place.map(axis => axis.toLocaleString("en-US", { maximumFractionDigits: 2 })).join(" / ");

/** One value of a request in words. */
export function valueText(path: string, value: unknown): string {
	const name = nameOf(path);
	if (typeof value === "boolean") return value ? "yes" : "no";
	if (!isSet(value)) return "any";
	if (name === "center") return placeText(value as readonly number[]);
	if (typeof value === "number") return `${value.toLocaleString("en-US", { maximumFractionDigits: 20 })}${unitOf(name) ? ` ${unitOf(name)![1]}` : ""}`;
	if (typeof value === "string") return (name === "order" || name === "farming_order") && Object.hasOwn(orders, value) ? orders[value] : value.replaceAll("_", " ");
	if (Array.isArray(value)) return value.map(item => valueText(path, item)).join(", ");
	const { name: what, ...rest } = value as Fields;
	const more = Object.entries(rest).filter(([, value]) => isSet(value) && value !== 0).map(([key, value]) => `${labelOf(key).toLowerCase()} ${valueText(key, value)}`);
	return [...what === undefined ? [] : [valueText("", what)], ...more].join(", ");
}

/** What a search asks for beyond its place, as labels and values. The filters that leave nothing out stay out. */
export function facts({ radius_ly, limit, filter }: PublicRequest): [label: string, value: string][] {
	const found: [string, string][] = [];
	const add = (path: string, value: unknown) => {
		if (path === "filter.station" && typeof value === "object" && value) for (const [key, inner] of Object.entries(value)) add(`${path}.${key}`, inner);
		// Leaving out the carriers is the one thing that "no" says.
		else if (isSet(value) || nameOf(path) === "include_carriers") found.push([labelOf(path), valueText(path, value)]);
	};
	for (const [key, value] of Object.entries(filter)) add(`filter.${key}`, value);
	return [...found, ["Radius", valueText("radius_ly", radius_ly)], ["Most results", valueText("limit", limit)]];
}

/** Reads a field that a refusal names, such as `filter.station.min_pad`. */
const at = (request: PublicRequest, path: string) => path.split(".").reduce<unknown>((value, key) => (value as Fields | undefined | null)?.[key], request);

export interface Change { label: string; from?: string; to: string }
/** What becomes different when the offer runs instead of the search that was asked for. */
export function changes(offer: Offer, asked: PublicRequest, center: PublicRequest["center"]): Change[] {
	const paths = (offer.differs ?? []).filter(path => path !== "center" && path !== "kind");
	const moved = center.some((axis, index) => axis !== asked.center[index]);
	const run = { ...offer.request, center };
	return [...moved ? ["center"] : [], ...paths].map(path => {
		const before = at(asked, path);
		return { label: labelOf(path), from: before === undefined ? undefined : valueText(path, before), to: valueText(path, at(run, path)) };
	});
}

/** The systems of an answer that a search on offer can be centered on. */
export const centers = (rows: readonly Row[], isOffered: (place: PublicRequest["center"]) => boolean) => rows.flatMap(({ coords, system_name, system_address }) => {
	if (coords?.length !== 3 || !coords.every(axis => typeof axis === "number")) return [];
	const place = coords as unknown as PublicRequest["center"];
	return isOffered(place) ? [{ address: system_address, name: system_name ?? "Unnamed system", place }] : [];
});
