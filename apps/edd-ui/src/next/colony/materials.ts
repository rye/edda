/**
 * What construction sites ask for, and which economies make it. Amounts are rounded, because each
 * real site differs by a few percent. The list of a commander's own site always comes first.
 */
import { amounts, claimTimes } from "./amounts";
import { buildingOf, type Economy } from "./buildings";

type Where = "surface" | "orbit";
export interface Good {
	/** The name in the game's files, as construction sites report it. */
	id: string;
	name: string;
	/** The economies whose markets sell it, whether only those on the ground or in orbit do, and whether that is unsure. */
	from: readonly { economy: Economy; only?: Where; unsure?: boolean }[];
}

/** "refinery/surface" is sold only at refinery markets on the ground. A question mark means that sources disagree, or that only some governments allow it. */
const table: readonly [id: string, name: string, from: string][] = [
	["steel", "Steel", "refinery"], ["titanium", "Titanium", "refinery"], ["aluminium", "Aluminium", "refinery"], ["copper", "Copper", "refinery"],
	["cmmcomposite", "CMM Composite", "refinery/surface"], ["ceramiccomposites", "Ceramic Composites", "refinery/surface"], ["insulatingmembrane", "Insulating Membrane", "refinery/orbit"],
	["polymers", "Polymers", "refinery"], ["semiconductors", "Semiconductors", "refinery"], ["superconductors", "Superconductors", "refinery"],
	["liquidoxygen", "Liquid oxygen", "refinery"], ["surfacestabilisers", "Surface Stabilisers", "refinery"], ["militarygradefabrics", "Military Grade Fabrics", "refinery?"],
	["buildingfabricators", "Building Fabricators", "industrial"], ["computercomponents", "Computer Components", "industrial?"], ["cropharvesters", "Crop Harvesters", "industrial"],
	["emergencypowercells", "Emergency Power Cells", "industrial/surface"], ["foodcartridges", "Food Cartridges", "industrial"], ["geologicalequipment", "Geological Equipment", "industrial"],
	["mineralextractors", "Mineral Extractors", "industrial"], ["powergenerators", "Power Generators", "industrial"], ["survivalequipment", "Survival Equipment", "industrial"],
	["thermalcoolingunits", "Thermal Cooling Units", "industrial"], ["waterpurifiers", "Water Purifiers", "industrial"],
	["advancedcatalysers", "Advanced Catalysers", "high_tech"], ["agriculturalmedicines", "Agri-Medicines", "high_tech"], ["autofabricators", "Auto-Fabricators", "high_tech"],
	["basicmedicines", "Basic Medicines", "high_tech? industrial?"], ["bioreducinglichen", "Bioreducing Lichen", "high_tech"], ["combatstabilisers", "Combat Stabilisers", "high_tech?"],
	["evacuationshelter", "Evacuation Shelter", "high_tech"], ["hazardousenvironmentsuits", "H.E. Suits", "high_tech"], ["heliostaticfurnaces", "Microbial Furnaces", "high_tech"],
	["medicaldiagnosticequipment", "Medical Diagnostic Equipment", "high_tech"], ["microcontrollers", "Micro Controllers", "high_tech"], ["mutomimager", "Muon Imager", "high_tech/surface? industrial/surface?"],
	["pesticides", "Pesticides", "high_tech"], ["resonatingseparators", "Resonating Separators", "high_tech"], ["robotics", "Robotics", "high_tech"],
	["structuralregulators", "Structural Regulators", "high_tech"], ["terrainenrichmentsystems", "Land Enrichment Systems", "high_tech"],
	["battleweapons", "Battle Weapons", "high_tech? industrial? military?"], ["nonlethalweapons", "Non-Lethal Weapons", "high_tech military"], ["reactivearmour", "Reactive Armour", "high_tech military"],
	["animalmeat", "Animal Meat", "agriculture"], ["beer", "Beer", "agriculture"], ["biowaste", "Biowaste", "agriculture? extraction? high_tech? industrial? refinery? terraforming? tourism?"], ["coffee", "Coffee", "agriculture"], ["fish", "Fish", "agriculture"],
	["fruitandvegetables", "Fruit and Vegetables", "agriculture"], ["grain", "Grain", "agriculture"], ["liquor", "Liquor", "agriculture industrial"], ["tea", "Tea", "agriculture"],
	["water", "Water", "agriculture extraction/surface?"], ["wine", "Wine", "agriculture"],
];
export const goods: readonly Good[] = table.map(([id, name, text]) => ({
	id, name,
	from: text.split(" ").map(part => {
		const [economy, only] = part.replace("?", "").split("/");
		return { economy: economy as Economy, ...(only && { only: only as Where }), ...(part.endsWith("?") && { unsure: true }) };
	}),
}));
const byId = new Map(goods.map(good => [good.id, good]));
export const goodOf = (id: string) => byId.get(id);

export interface Need { id: string; name: string; tonnes: number }

type Family = keyof typeof amounts;

const shared: Record<string, Family> = { ocellus: "orbis", asteroid_base: "coriolis", communications: "satellite" };
/** The family of a building, and how many times its list. Medium settlements take two times and large ones three times what a small one does. */
function familyOf(id: string): [Family, times: number] | undefined {
	const [, settlement, size] = id.match(/^(farm|mine|factory|base|bio|resort)_(small|medium|large)$/) ?? [];
	if (settlement) return [settlement as Family, size === "large" ? 3 : size === "medium" ? 2 : 1];
	if (id in amounts) return [id as Family, 1];
	if (shared[id]) return [shared[id], 1];
	if (id.endsWith("_surface_outpost")) return ["surface_outpost", 1];
	return id.endsWith("_outpost") ? ["outpost", 1] : undefined;
}

const listOf = (text: string, times: number) => text.split(", ").map(entry => {
	const [id, tonnes] = entry.split(" ");
	return { id: id!, tonnes: Number(tonnes) * times };
});

/** Adds up lists, and puts what takes the most trips first. */
export function sum(lists: readonly (readonly Need[])[]): Need[] {
	const all = new Map<string, Need>();
	for (const need of lists.flat()) all.set(need.id, { ...need, tonnes: need.tonnes + (all.get(need.id)?.tonnes ?? 0) });
	return [...all.values()].filter(({ tonnes }) => tonnes > 0).sort((a, b) => b.tonnes - a.tonnes || a.name.localeCompare(b.name));
}

/** About what a building asks for. `first` is whether it is the port that claims the system. */
export function materials(id: string, first = false): Need[] {
	const family = familyOf(id), building = buildingOf(id);
	if (!family || !building) return [];
	const lists = [listOf(amounts[family[0]], family[1]), ...first ? [listOf(amounts.colony_ship, claimTimes[building.tier])] : []];
	return sum(lists.map(list => list.map(({ id, tonnes }) => ({ id, name: goodOf(id)!.name, tonnes }))));
}
export const tonnes = (needs: readonly Need[]) => needs.reduce((total, need) => total + need.tonnes, 0);
/** How many trips a ship with so much room needs, or undefined if nobody knows the room. */
export const trips = (total: number, room?: number | null) => room && room > 0 ? Math.ceil(total / room) : undefined;
