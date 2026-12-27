// Shortcuts that fill the search form. None of them searches.
import { listed, type Draft } from "./search-fields";

export interface Preset {
	label: string;
	fields: Draft;
	/** Empties the rest of the form, apart from the place and the radius. Without it, the rest stays. */
	alone?: boolean;
}

/** Whether the form already has everything that the preset would fill in. */
export const filled = ({ fields, alone }: Preset, draft: Draft) => !alone &&
	Object.entries(fields).every(([key, value]) => listed(draft[key] ?? "").sort().join().toLowerCase() === listed(value).sort().join().toLowerCase());

export const commodityPresets: readonly Preset[] = ["Steel", "Titanium", "CMM Composite", "Tritium", "Gold", "Palladium"].map(commodity => ({ label: commodity, fields: { commodity } }));

export const stationPresets: readonly Preset[] = [
	{ label: "Repair and refuel", fields: { services: "Refuel,Repair" } },
	{ label: "Sell exploration data", fields: { services: "Universal Cartographics" } },
	{ label: "Sell biological samples", fields: { services: "Vista Genomics" } },
	{ label: "Trade materials", fields: { services: "Material Trader" } },
	{ label: "Find Interstellar Factors", fields: { services: "Interstellar Factors" } },
];

const emperor = "arissa_lavigny_duval";
const company = "East India Company";
const fill = (label: string, fields: Draft): Preset => ({ label, alone: true, fields: { limit: "100", ...fields } });
export const systemPresets: readonly Preset[] = [
	fill("EIC influence", { faction: company, min_population: "1" }),
	fill("Arissa acquisition targets", { min_population: "1", power_states: "unoccupied", acquisition_power: emperor }),
];

/** What counts most. The other fields stay as they are. */
const weights = (label: string, supplies: number, room: number, special: number, location: number): Preset =>
	({ label, fields: { supplies: String(supplies), room: String(room), special: String(special), location: String(location) } });
const politics = { claim_faction: "", claim_allegiance: "", departure_faction: "", departure_power: "", acquisition_power: "" };
export const colonyPresets: readonly Preset[] = [
	weights("Self-sufficient", 10, 5, 1, 3),
	weights("Sprawling", 3, 10, 2, 3),
	weights("Showpiece", 2, 3, 10, 2),
	weights("Frontline", 3, 3, 0, 10),
	{ label: "EIC colonies", fields: { ...politics, must_have: "landable_rocky", claim_faction: company } },
	{ label: "Imperial colonies in Arissa’s reach", fields: { ...politics, must_have: "landable_rocky", claim_allegiance: "empire", acquisition_power: emperor } },
	{ label: "EIC colonies in Arissa’s space", fields: { ...politics, must_have: "landable_rocky", claim_faction: company, departure_faction: company, departure_power: emperor, acquisition_power: emperor } },
];
