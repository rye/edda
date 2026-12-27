// Links to searches that are in another tab now.
type Search = Readonly<Record<string, unknown>>;

const politics = ["claim_faction", "claim_allegiance", "departure_faction", "departure_power", "acquisition_power"] as const;
/** What only the search for a colony has had since it got a tab of its own. */
const moved = ["colonizable", "rocky", "metal", "claim_faction", "claim_allegiance", "departure_faction", "departure_power"] as const;
const isSet = (value: unknown) => value !== undefined && value !== "" && value !== false;
/** Powers used to be typed in, as "Arissa Lavigny-Duval" or "arissa_lavigny_duval". */
const powerId = (name: unknown) => typeof name === "string" ? name.trim().toLowerCase().replace(/[^a-z]+/g, "_") : name;

/** Systems used to look for colonies as well. What such a link asked for goes to Colonization, as far as it has a place there. */
export function movedSearch(search: Search): Search {
	if (search.mode !== "systems" || !moved.some(key => isSet(search[key]))) return search;
	const must = [...isSet(search.rocky) ? ["landable_rocky"] : [], ...isSet(search.metal) ? ["landable_metal"] : []];
	const kept = [...politics, "radius_ly", "limit", "system"].filter(key => isSet(search[key]))
		.map(key => [key, key.endsWith("_power") ? powerId(search[key]) : search[key]]);
	return { mode: "colonies", ...Object.fromEntries(kept), ...(must.length > 0 && { must_have: must.join(",") }) };
}
