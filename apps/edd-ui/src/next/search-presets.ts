// Shortcuts that fill the search form. None of them searches.
import { powerName } from "./places/names";
import { listed, type Draft } from "./search-fields";
import type { OwnPreset } from "./stances/fill";

export interface Preset {
	label: string;
	fields: Draft;
	/** Empties the rest of the form, apart from the place and the radius. Without it, the rest stays. */
	alone?: boolean;
	/** The field that is left for the reader, and what to say there. */
	ask?: { key: string; problem: string };
}

/** Whether the form already has everything that the preset would fill in. */
export const filled = ({ fields, alone, ask }: Preset, draft: Draft) => !alone && !ask &&
	Object.entries(fields).every(([key, value]) => listed(draft[key] ?? "").sort().join().toLowerCase() === listed(value).sort().join().toLowerCase());

export const commodityPresets: readonly Preset[] = ["Steel", "Titanium", "CMM Composite", "Tritium", "Gold", "Palladium"].map(commodity => ({ label: commodity, fields: { commodity } }));

export const stationPresets: readonly Preset[] = [
	{ label: "Repair and refuel", fields: { services: "Refuel,Repair" } },
	{ label: "Sell exploration data", fields: { services: "Universal Cartographics" } },
	{ label: "Sell biological samples", fields: { services: "Vista Genomics" } },
	{ label: "Trade materials", fields: { services: "Material Trader" } },
	{ label: "Find Interstellar Factors", fields: { services: "Interstellar Factors" } },
];

const fill = { alone: true };
const all = { limit: "100", min_population: "1" };
const askPower = { key: "acquisition_power", problem: "Enter the power." };
export const systemPresets: readonly OwnPreset[] = [
	{ ...fill, label: "Influence of my faction", of: ["faction"], named: name => `Influence of ${name}`, fields: faction => ({ ...all, faction }), ask: { key: "faction", problem: "Enter the faction." } },
	{ ...fill, label: "Systems my power can acquire", of: ["power"], named: name => `Systems ${name} can acquire`,
		fields: power => ({ ...all, power_states: "unoccupied", acquisition_power: power && powerName(power) }), ask: askPower },
];

/** What counts most. The other fields stay as they are. */
const weights = (label: string, supplies: number, room: number, special: number, location: number): Preset =>
	({ label, fields: { supplies: String(supplies), room: String(room), special: String(special), location: String(location) } });
const politics = { claim_faction: "", claim_allegiance: "", departure_faction: "", departure_power: "", acquisition_power: "" };
const rocky = { ...politics, must_have: "landable_rocky" };
export const colonyPresets: readonly (Preset | OwnPreset)[] = [
	weights("Self-sufficient", 10, 5, 1, 3),
	weights("Sprawling", 3, 10, 2, 3),
	weights("Showpiece", 2, 3, 10, 2),
	weights("Frontline", 3, 3, 0, 10),
	{ label: "Colonies from my faction", of: ["faction"], named: name => `Colonies from ${name}`, fields: claim_faction => ({ ...rocky, claim_faction }), ask: { key: "claim_faction", problem: "Enter the faction." } },
	{ label: "Colonies in my power’s reach", of: ["power"], named: name => `Colonies in reach of ${name}`, fields: acquisition_power => ({ ...rocky, acquisition_power }), ask: { ...askPower, problem: "Choose the power." } },
	// These need several names, so they are only for those who have them.
	{ label: "Colonies of my superpower in my power’s reach", of: ["superpower", "power"], named: String, fields: (claim_allegiance, acquisition_power) => ({ ...rocky, claim_allegiance, acquisition_power }) },
	{ label: "Colonies from my faction in my power’s space", of: ["faction", "power"], named: String,
		fields: (faction, power) => ({ ...rocky, claim_faction: faction, departure_faction: faction, departure_power: power, acquisition_power: power }) },
];
