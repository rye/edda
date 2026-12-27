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
const colony = { survey: "overview", colonizable: "true", max_population: "0", rocky: "true" };
const fill = (label: string, fields: Draft): Preset => ({ label, alone: true, fields: { limit: "100", ...fields } });
export const colonyPresets: readonly Preset[] = [
	fill("EIC influence", { faction: company, min_population: "1" }),
	fill("EIC colonies", { ...colony, claim_faction: company }),
	fill("Imperial colonies in Arissa’s reach", { ...colony, claim_allegiance: "empire", acquisition_power: emperor }),
	fill("Arissa acquisition targets", { min_population: "1", power_states: "unoccupied", acquisition_power: emperor }),
	fill("Fill EIC + Arissa colony search", { ...colony, survey: "footfall", min_leads: "3", claim_faction: company, departure_faction: company, departure_power: emperor, acquisition_power: emperor }),
];
