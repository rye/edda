// How the bar's filters become a search on the Search page, and which of them cannot.
import { emptyDraft, encodeSearch, isActive, listed, readDraft, readField, type Draft } from "../search-fields";
import { setting } from "../search-form";
import { modes, type Mode } from "../search-modes";
import type { Category, Find } from "./categories";
import { textFields, type Sources } from "./shortcuts";

const [commodities, stations, , , systems, exploration, farming] = modes as readonly [Mode, Mode, Mode, Mode, Mode, Mode, Mode];
/** The search behind each category, and the filters that the bar offers for it. The Search page has all the others. */
const searches: Partial<Record<Category, { mode: Mode; fields: readonly string[] }>> = {
	systems: { mode: systems, fields: ["radius_ly", "min_population", "max_population", "allegiances"] },
	stations: { mode: stations, fields: ["services", "radius_ly", "min_pad", "max_arrival_ls"] },
	bodies: { mode: exploration, fields: ["kind", "body_class", "mineral", "genus", "landable_only", "radius_ly", "max_arrival_ls"] },
	commodities: { mode: commodities, fields: ["radius_ly", "min_pad", "max_arrival_ls", "max_age_days"] },
	materials: { mode: farming, fields: ["farming_order", "radius_ly", "max_gravity_g", "max_arrival_ls"] },
	modules: { mode: stations, fields: ["module_class", "module_rating", "radius_ly", "min_pad", "max_arrival_ls"] },
	ships: { mode: stations, fields: ["radius_ly", "min_pad", "max_arrival_ls"] },
	services: { mode: stations, fields: ["services", "radius_ly", "min_pad", "max_arrival_ls"] },
};
export const searchOf = (category: Category) => searches[category]?.mode;

/** What the panel shows for a category. A module's class waits for no name, because the name is what the box is for. */
export function panelFields({ category, filters }: Find) {
	const search = searches[category];
	if (!search) return [];
	const draft: Record<string, string> = { ...emptyDraft(search.mode), ...filters, ...(category === "modules" && { module: "?" }) };
	return search.fields.map(key => search.mode.fields.find(field => field.key === key)!)
		.filter(field => isActive(field, draft)).map(field => {
			const value = draft[field.key]!;
			return { field, value, problem: readField(field, value).problem };
		});
}

/** One choice of the bar in words. */
export function described(key: string, value: string) {
	const known = modes.flatMap(mode => mode.fields).filter(field => field.key === key);
	const field = known.find(field => !readField(field, value).problem) ?? known[0];
	return field ? setting(field, value) : value;
}

export interface Carried {
	search: Record<string, string | number | boolean>;
	/** The choices that the search has no place for, by key, or that it cannot use. */
	left: readonly string[];
}

/** Takes the filters and the center along to a search. What `fields` asks for comes first, apart from services, which add up. */
export function carry(mode: Mode, { system = "", ...filters }: Find["filters"], fields: Draft = {}): Carried {
	const draft: Record<string, string> = { ...emptyDraft(mode), system: mode.near ? system : "" };
	for (const [key, value] of Object.entries(filters)) {
		const field = mode.fields.find(field => field.key === key);
		if (field && !readField(field, value).problem) draft[key] = value;
	}
	for (const [key, value] of Object.entries(fields)) {
		const field = mode.fields.find(field => field.key === key);
		draft[key] = field?.kind === "many" ? field.options.filter(option => [...listed(draft[key]!), ...listed(value)].includes(option)).join(",") : value;
	}
	const { problems } = readDraft(mode, draft);
	const left = Object.entries(filters).filter(([key, value]) => {
		const field = mode.fields.find(field => field.key === key);
		return !field || !isActive(field, draft) || problems[key] !== undefined || !listed(value).every(one => listed(draft[key]!).includes(one));
	}).map(([key]) => key);
	return { search: encodeSearch(mode, draft), left };
}

/** The Search page with everything that the bar holds. `text` is false if the search cannot use what is in the box. */
export function fullSearch({ text, category, filters }: Find, sources: Sources): Carried & { text: boolean } | undefined {
	const mode = searchOf(category);
	if (!mode) return undefined;
	const fields = text.trim() ? textFields(category, text, sources) : {};
	return { ...carry(mode, filters, fields), text: fields !== undefined };
}
