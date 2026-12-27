// Names that lead to a search or a page: goods, materials, services, planets and engineers. All are names that Eddington
// has already, and none of them says that anything is in stock or nearby.
import { findMaterial, materials, type Material } from "../names/materials";
import { planetClasses, serviceLook } from "../places/names";
import type { Draft } from "../search-fields";
import { genera, rawMaterials, stationServices } from "../search-modes";
import { stationPresets } from "../search-presets";
import type { Terms } from "../search-terms";
import type { IconName } from "../ui";
import type { Category } from "./categories";
import { matches, plainText, rank } from "./match";

/** What the bar knows beside its own lists. */
export interface Sources {
	terms: Partial<Record<Terms, readonly string[]>>;
	/** Those that the commander's journal names. */
	engineers?: readonly string[];
	/** How many the commander has. Undefined without leave to read it, and null if the journal does not say. */
	held?: (material: Material) => number | null;
}

export interface Shortcut {
	/** The same for the same place to go. */
	id: string;
	label: string;
	detail: string;
	icon: IconName;
	/** A mode of the Search page with its fields, or a page. */
	form?: { mode: string; fields: Draft };
	page?: { to: string; search: Record<string, string> };
}

const few = 5, many = 20;
/** One match can lead to three places. */
const share = (category: Category) => category === "all" ? few : many;

const form = (mode: string, fields: Draft, label: string, detail: string, icon: IconName): Shortcut =>
	({ id: `${mode} ${JSON.stringify(fields)}`, label, detail, icon, form: { mode, fields } });

/** Takes a size such as "6A" out of the name of a module. */
export function sized(text: string): { name: string; fields: Draft } {
	const size = /(?:^|\s)([0-8])([a-i])(?=\s|$)/i.exec(text);
	if (!size) return { name: text.trim(), fields: {} };
	return {
		name: `${text.slice(0, size.index)} ${text.slice(size.index + size[0].length)}`.trim(),
		fields: { module_class: size[1]!, module_rating: size[2]!.toUpperCase() },
	};
}

/** The API writes the names of raw materials in American English, and the game in British. */
const rawName = ({ name }: Material) => rawMaterials.find(raw => raw === name.toLowerCase().replace("ph", "f") || raw === name.toLowerCase());
const materialNames = (material: Material) => [material.name, ...material.name === "Sulphur" ? ["Sulfur"] : []];
const isTraded = ({ group }: Material) => group !== "Guardian" && group !== "Thargoid";

function materialShortcuts(material: Material, held: Sources["held"]): Shortcut[] {
	const { name, category, cap } = material, kind = category.toLowerCase(), raw = rawName(material);
	const count = held?.(material);
	return [
		...held ? [{
			id: `inventory ${material.symbol}`, label: `${name} in your inventory`, icon: "package-search" as IconName,
			detail: count == null ? "The journal does not say how many" : `${count}${cap ? ` of ${cap}` : ""} in your journal`,
			page: { to: "/commander", search: { tab: "inventory", ...(category !== "Raw" && { kind }) } },
		}] : [],
		...raw ? [form("farming", { material: raw }, `Farm ${name}`, "Bodies whose scans report it", "pickaxe")] : [],
		...isTraded(material) ? [form("stations", { material_trader: kind }, `Trade for ${name}`, `Stations with a trader for ${kind} materials`, "arrow-left-right")] : [],
	];
}

const service = (name: string) => form("stations", { services: name }, serviceLook(name).label, "Stations that offer it", serviceLook(name).icon);
const planet = ([id, name]: readonly [string, string]) => form("exploration", { kind: "class", body_class: id }, name, "Nearest bodies of this type", "globe");
const life = (name: string) => form("exploration", { kind: "biology", genus: name }, name, "Bodies where a scan found it", "dna");

/** What a text can mean in one category. A category that has only places, or whose names are not there, gives nothing. */
export function shortcuts(text: string, category: Exclude<Category, "all">, { terms, engineers, held }: Sources, most = share(category)): readonly Shortcut[] {
	const query = plainText(text);
	if (query.length < 2) return [];
	const first = <Item>(items: readonly Item[] | undefined, name: (item: Item) => string | readonly string[], query = plainText(text)) =>
		matches(query, items ?? [], name).slice(0, most).map(({ item, rank }) => ({ item, rank }));
	switch (category) {
		case "commodities": return first(terms.commodity, name => name).flatMap(({ item: name }) => [
			form("commodities", { commodity: name, side: "buy" }, `Buy ${name}`, "Markets that reported supply", "shopping-cart"),
			form("commodities", { commodity: name, side: "sell" }, `Sell ${name}`, "Markets that reported demand", "store"),
		]).slice(0, most);
		case "materials": return first(materials, materialNames).flatMap(({ item }) => materialShortcuts(item, held)).slice(0, most);
		case "modules": {
			const { name, fields } = sized(text), size = Object.values(fields).join("");
			return first(terms.module, name => name, plainText(name)).map(({ item }) => form("stations", { module: item, ...fields },
				size ? `${item}, ${size}` : item, "Stations that reported selling it", "wrench"));
		}
		case "ships": return first(terms.ship, name => name).map(({ item }) => form("stations", { ship: item }, item, "Stations that reported selling it", "rocket"));
		case "services": {
			const found = first(stationServices, name => [serviceLook(name).label, name]);
			const presets = first(stationPresets, ({ label }) => label);
			const least = Math.min(...[...found, ...presets].map(({ rank }) => rank));
			return [...found.map(({ item, rank }) => ({ item: service(item), rank })),
				...presets.map(({ item, rank }) => ({ item: form("stations", item.fields, item.label, "Quick pick", "flag"), rank }))]
				// A typo in one list is no match if the other has the word as written.
				.filter(({ rank }) => least >= 4 || rank < 4).map(({ item }) => item)
				.filter((one, at, all) => all.findIndex(({ id }) => id === one.id) === at).slice(0, most);
		}
		case "bodies": return [
			...first(Object.entries(planetClasses), ([, name]) => name).map(({ item }) => planet(item)),
			...first(genera, name => name).map(({ item }) => life(item)),
		].slice(0, most);
		case "engineers": return first(engineers, name => name).map(({ item }): Shortcut => ({
			id: `engineer ${item}`, label: item, detail: "Your progress with engineers", icon: "cog",
			page: { to: "/commander", search: { tab: "ranks", view: "engineers" } },
		}));
		default: return [];
	}
}

/** The fields that a text in the box fills on the Search page. Undefined if that search has no place for it. */
export function textFields(category: Category, text: string, { terms }: Sources): Draft | undefined {
	const typed = text.trim();
	/** As the API writes it if that is clear, and as typed if not. */
	const known = (names: readonly string[] | undefined, name = typed) => names?.find(one => rank(plainText(name), one) === 0) ?? name;
	switch (category) {
		case "systems": return { q: typed };
		case "stations": return { name: typed };
		case "commodities": return { commodity: known(terms.commodity) };
		case "ships": return { ship: known(terms.ship) };
		case "modules": {
			const { name, fields } = sized(typed);
			return name ? { module: known(terms.module, name), ...fields } : undefined;
		}
		case "materials": {
			const material = materials.find(one => materialNames(one).some(name => rank(plainText(typed), name) === 0)) ?? findMaterial(typed);
			const raw = material && rawName(material);
			return raw && { material: raw };
		}
		case "services": {
			const name = stationServices.find(name => [name, serviceLook(name).label].some(one => rank(plainText(typed), one) === 0));
			return name && { services: name };
		}
		case "bodies": {
			const type = Object.entries(planetClasses).find(([, name]) => rank(plainText(typed), name) === 0);
			if (type) return { kind: "class", body_class: type[0] };
			const genus = genera.find(name => rank(plainText(typed), name) === 0);
			return genus && { kind: "biology", genus };
		}
		default: return undefined;
	}
}
