// Links to searches that are in another tab now.
import { decodeSearch, isActive } from "./search-fields";
import type { Mode } from "./search-modes";
import { setting } from "./search-form";

type Search = Readonly<Record<string, unknown>>;

const politics = ["claim_faction", "claim_allegiance", "departure_faction", "departure_power", "acquisition_power"] as const;
const isSet = (value: unknown) => value !== undefined && value !== "" && value !== false;
/** Powers used to be typed in, as "Arissa Lavigny-Duval" or "arissa_lavigny_duval". */
const powerId = (name: unknown) => typeof name === "string" ? name.trim().toLowerCase().replace(/[^a-z]+/g, "_") : name;

/**
 * Systems used to look for colonies as well, with `colonizable`. Such a link opens Colonization, and `left` names the
 * filters that have no place there. Every other link stays a search for systems.
 */
export function movedSearch(modes: readonly Mode[], search: Search): { search: Search; left?: readonly string[] } {
	if (search.mode !== "systems" || !isSet(search.colonizable)) return { search };
	const { mode, draft } = decodeSearch(modes, search);
	const kept = [...politics, "radius_ly", "limit", "system"].filter(key => isSet(search[key]))
		.map(key => [key, key.endsWith("_power") ? powerId(search[key]) : search[key]]);
	const gone = mode.fields.filter(field => isActive(field, draft) && draft[field.key].trim() !== field.initial &&
		!["colonizable", "rocky", "radius_ly", "limit", ...politics].includes(field.key) &&
		// Nobody lives in any of its results.
		!(field.key === "max_population" && Number(draft.max_population) === 0));
	return {
		search: { mode: "colonies", ...Object.fromEntries(kept), ...(draft.rocky === "true" && draft.survey !== "" && { must_have: "landable_rocky" }) },
		left: gone.map(field => setting(field, draft[field.key])),
	};
}
