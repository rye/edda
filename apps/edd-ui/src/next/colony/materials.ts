/**
 * What construction sites ask for, and which economies make it. Amounts are rounded, because each
 * real site differs by a few percent. The list of a commander's own site always comes first.
 */
import { buildingOf, type Economy } from "./buildings";

type Where = "surface" | "orbit";
export interface Good {
	/** The name in the game's files, as construction sites report it. */
	id: string;
	name: string;
	/** The economies whose markets sell it, and whether only those on the ground or in orbit do. */
	from: readonly { economy: Economy; only?: Where }[];
	/** Whether sources disagree about who sells it. */
	unsure: boolean;
}

/** "refinery/surface" is sold only at refinery markets on the ground. A question mark means that sources disagree. */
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
	["basicmedicines", "Basic Medicines", "high_tech industrial?"], ["bioreducinglichen", "Bioreducing Lichen", "high_tech"], ["combatstabilisers", "Combat Stabilisers", "high_tech"],
	["evacuationshelter", "Evacuation Shelter", "high_tech"], ["hazardousenvironmentsuits", "H.E. Suits", "high_tech"], ["heliostaticfurnaces", "Microbial Furnaces", "high_tech"],
	["medicaldiagnosticequipment", "Medical Diagnostic Equipment", "high_tech"], ["microcontrollers", "Micro Controllers", "high_tech"], ["mutomimager", "Muon Imager", "high_tech/surface industrial/surface?"],
	["pesticides", "Pesticides", "high_tech"], ["resonatingseparators", "Resonating Separators", "high_tech"], ["robotics", "Robotics", "high_tech"],
	["structuralregulators", "Structural Regulators", "high_tech"], ["terrainenrichmentsystems", "Land Enrichment Systems", "high_tech"],
	["battleweapons", "Battle Weapons", "high_tech industrial military"], ["nonlethalweapons", "Non-Lethal Weapons", "high_tech military"], ["reactivearmour", "Reactive Armour", "high_tech military"],
	["animalmeat", "Animal Meat", "agriculture"], ["beer", "Beer", "agriculture"], ["biowaste", "Biowaste", "agriculture?"], ["coffee", "Coffee", "agriculture"], ["fish", "Fish", "agriculture"],
	["fruitandvegetables", "Fruit and Vegetables", "agriculture"], ["grain", "Grain", "agriculture"], ["liquor", "Liquor", "agriculture industrial"], ["tea", "Tea", "agriculture"],
	["water", "Water", "agriculture"], ["wine", "Wine", "agriculture"],
];
export const goods: readonly Good[] = table.map(([id, name, text]) => ({
	id, name, unsure: text.endsWith("?"),
	from: text.replace("?", "").split(" ").map(part => {
		const [economy, only] = part.split("/");
		return { economy: economy as Economy, ...(only && { only: only as Where }) };
	}),
}));
const byId = new Map(goods.map(good => [good.id, good]));
export const goodOf = (id: string) => byId.get(id);

export interface Need { id: string; name: string; tonnes: number }

/** Buildings of the same family ask for the same. A settlement is listed at its small size. */
const families = {
	outpost: "steel 5600, titanium 4800, cmmcomposite 3900, liquidoxygen 1600, water 620, ceramiccomposites 500, polymers 500, insulatingmembrane 310, copper 220, superconductors 100, foodcartridges 94, semiconductors 56, computercomponents 50, fruitandvegetables 50, waterpurifiers 38, powergenerators 19, medicaldiagnosticequipment 13, nonlethalweapons 13",
	coriolis: "steel 14000, cmmcomposite 11000, aluminium 10000, titanium 8200, liquidoxygen 3800, water 1600, ceramiccomposites 1200, polymers 1000, copper 640, insulatingmembrane 640, superconductors 280, foodcartridges 240, semiconductors 160, computercomponents 140, fruitandvegetables 140, waterpurifiers 100, powergenerators 65, medicaldiagnosticequipment 25, nonlethalweapons 25",
	orbis: "steel 56000, cmmcomposite 45000, aluminium 40000, titanium 33000, liquidoxygen 15000, water 6400, ceramiccomposites 4800, copper 2600, polymers 2100, insulatingmembrane 1300, superconductors 560, foodcartridges 480, semiconductors 320, computercomponents 290, fruitandvegetables 290, waterpurifiers 210, powergenerators 130, medicaldiagnosticequipment 50, nonlethalweapons 50",
	dodec: "steel 63000, cmmcomposite 51000, aluminium 45000, titanium 37000, liquidoxygen 17000, water 7200, ceramiccomposites 5400, copper 2900, polymers 2600, insulatingmembrane 1600, superconductors 700, foodcartridges 600, semiconductors 400, computercomponents 360, fruitandvegetables 360, autofabricators 310, waterpurifiers 260, powergenerators 160, medicaldiagnosticequipment 63, nonlethalweapons 63",
	surface_outpost: "steel 10000, aluminium 7000, cmmcomposite 6800, titanium 5800, liquidoxygen 2400, ceramiccomposites 810, polymers 680, structuralregulators 680, surfacestabilisers 610, buildingfabricators 410, copper 410, evacuationshelter 200, foodcartridges 140, superconductors 140, computercomponents 100, semiconductors 100, fruitandvegetables 95, emergencypowercells 68, powergenerators 68, terrainenrichmentsystems 68, survivalequipment 55, medicaldiagnosticequipment 48, nonlethalweapons 34",
	planetary_port: "steel 61000, aluminium 42000, cmmcomposite 41000, titanium 35000, liquidoxygen 14000, ceramiccomposites 4900, surfacestabilisers 3700, polymers 2700, structuralregulators 2700, buildingfabricators 2400, copper 2400, evacuationshelter 820, foodcartridges 540, superconductors 540, computercomponents 410, semiconductors 410, fruitandvegetables 380, emergencypowercells 270, powergenerators 270, terrainenrichmentsystems 270, survivalequipment 220, medicaldiagnosticequipment 190, nonlethalweapons 140",
	farm: "steel 770, aluminium 560, biowaste 280, liquidoxygen 220, cropharvesters 210, pesticides 130, polymers 91, emergencypowercells 84, grain 77, terrainenrichmentsystems 70, fruitandvegetables 63, structuralregulators 56, surfacestabilisers 56, buildingfabricators 42, foodcartridges 42, ceramiccomposites 28, copper 21, computercomponents 14, evacuationshelter 14, survivalequipment 14",
	mine: "steel 1000, aluminium 630, liquidoxygen 180, bioreducinglichen 160, polymers 120, emergencypowercells 96, surfacestabilisers 89, structuralregulators 74, buildingfabricators 59, ceramiccomposites 59, robotics 59, geologicalequipment 52, foodcartridges 45, mutomimager 45, computercomponents 30, copper 30, evacuationshelter 30, fruitandvegetables 30, hazardousenvironmentsuits 15, survivalequipment 15",
	factory: "steel 1000, aluminium 580, liquidoxygen 270, mineralextractors 160, polymers 110, heliostaticfurnaces 82, structuralregulators 68, surfacestabilisers 68, buildingfabricators 55, ceramiccomposites 55, robotics 55, advancedcatalysers 41, foodcartridges 41, computercomponents 28, copper 28, emergencypowercells 28, fruitandvegetables 28, evacuationshelter 21, hazardousenvironmentsuits 14, microcontrollers 14, resonatingseparators 14, semiconductors 14, superconductors 14, survivalequipment 14, thermalcoolingunits 14",
	base: "steel 950, aluminium 590, cmmcomposite 360, liquidoxygen 170, polymers 120, structuralregulators 100, buildingfabricators 60, ceramiccomposites 60, surfacestabilisers 60, computercomponents 42, basicmedicines 36, combatstabilisers 36, evacuationshelter 36, foodcartridges 36, copper 30, battleweapons 24, emergencypowercells 24, fruitandvegetables 24, militarygradefabrics 24, reactivearmour 24, survivalequipment 24, microcontrollers 12",
	bio: "steel 940, aluminium 610, liquidoxygen 350, polymers 120, advancedcatalysers 95, mutomimager 95, structuralregulators 81, surfacestabilisers 81, buildingfabricators 54, ceramiccomposites 41, computercomponents 41, foodcartridges 41, medicaldiagnosticequipment 41, copper 34, emergencypowercells 27, evacuationshelter 27, fruitandvegetables 27, geologicalequipment 27, hazardousenvironmentsuits 27, semiconductors 21, superconductors 21, basicmedicines 14, microcontrollers 14, survivalequipment 14",
	resort: "steel 710, aluminium 510, beer 310, liquidoxygen 230, tea 170, wine 160, liquor 130, polymers 110, animalmeat 71, coffee 71, fruitandvegetables 71, structuralregulators 57, surfacestabilisers 57, ceramiccomposites 43, fish 36, buildingfabricators 29, copper 22, evacuationshelter 22, computercomponents 15, emergencypowercells 15, survivalequipment 15",
	satellite: "steel 2500, titanium 1500, aluminium 1300, liquidoxygen 680, polymers 170, insulatingmembrane 110, ceramiccomposites 85, copper 85, superconductors 60, semiconductors 34, foodcartridges 26, computercomponents 22, water 22, microcontrollers 13, waterpurifiers 13, fruitandvegetables 9, powergenerators 9",
	relay: "steel 2400, titanium 1800, aluminium 1000, liquidoxygen 780, polymers 200, insulatingmembrane 120, ceramiccomposites 98, copper 88, superconductors 59, semiconductors 39, foodcartridges 30, computercomponents 25, water 25, waterpurifiers 15, fruitandvegetables 10, powergenerators 10",
	space_farm: "steel 1900, titanium 1500, liquidoxygen 1100, aluminium 840, polymers 230, insulatingmembrane 190, water 170, biowaste 150, pesticides 120, agriculturalmedicines 120, grain 92, ceramiccomposites 77, cropharvesters 77, fruitandvegetables 69, copper 46, foodcartridges 46, waterpurifiers 31, computercomponents 12, powergenerators 8",
	mining_installation: "steel 2100, titanium 1600, liquidoxygen 1000, aluminium 920, polymers 220, bioreducinglichen 170, insulatingmembrane 130, ceramiccomposites 86, water 73, robotics 60, copper 52, foodcartridges 52, mutomimager 43, geologicalequipment 26, resonatingseparators 22, waterpurifiers 22, fruitandvegetables 18, computercomponents 13, hazardousenvironmentsuits 13, powergenerators 9",
	pirate_base: "steel 1700, titanium 1600, aluminium 1200, liquidoxygen 910, beer 380, liquor 230, polymers 190, ceramiccomposites 95, insulatingmembrane 95, water 65, foodcartridges 61, copper 57, battleweapons 23, reactivearmour 23, computercomponents 19, fruitandvegetables 16, waterpurifiers 16, powergenerators 8",
	military_installation: "steel 3000, titanium 2400, liquidoxygen 1400, aluminium 1300, polymers 420, cmmcomposite 360, ceramiccomposites 240, water 240, insulatingmembrane 180, copper 130, foodcartridges 110, combatstabilisers 48, fruitandvegetables 48, computercomponents 42, waterpurifiers 42, militarygradefabrics 36, battleweapons 30, reactivearmour 30, basicmedicines 24, microcontrollers 18, powergenerators 18",
	security_station: "steel 3600, titanium 2300, aluminium 1800, liquidoxygen 1500, polymers 240, insulatingmembrane 180, ceramiccomposites 120, copper 120, foodcartridges 37, computercomponents 31, water 31, combatstabilisers 25, battleweapons 19, militarygradefabrics 19, nonlethalweapons 19, waterpurifiers 19, fruitandvegetables 13, powergenerators 13",
	government_installation: "steel 3100, titanium 2300, aluminium 2000, liquidoxygen 1500, polymers 370, insulatingmembrane 250, ceramiccomposites 150, water 150, copper 93, foodcartridges 93, fruitandvegetables 37, waterpurifiers 31, computercomponents 13, nonlethalweapons 13, powergenerators 13",
	medical_installation: "steel 3100, titanium 2300, liquidoxygen 1700, aluminium 1400, polymers 370, insulatingmembrane 310, water 280, ceramiccomposites 160, copper 110, medicaldiagnosticequipment 99, foodcartridges 75, basicmedicines 50, fruitandvegetables 50, waterpurifiers 38, computercomponents 31, hazardousenvironmentsuits 25, combatstabilisers 19, powergenerators 19",
	research_station: "steel 3100, titanium 2400, liquidoxygen 1500, aluminium 1400, polymers 380, insulatingmembrane 310, ceramiccomposites 160, water 160, copper 130, superconductors 88, foodcartridges 76, medicaldiagnosticequipment 51, semiconductors 51, advancedcatalysers 44, computercomponents 38, mutomimager 38, waterpurifiers 38, hazardousenvironmentsuits 32, fruitandvegetables 26, geologicalequipment 26, basicmedicines 13, microcontrollers 13, powergenerators 13",
	tourist_installation: "steel 2600, liquidoxygen 1800, titanium 1800, aluminium 1300, beer 390, polymers 320, water 320, insulatingmembrane 260, tea 260, wine 260, liquor 200, ceramiccomposites 130, coffee 130, animalmeat 78, copper 78, fruitandvegetables 65, fish 39, waterpurifiers 39, computercomponents 13, powergenerators 13",
	space_bar: "steel 2500, liquidoxygen 1700, titanium 1700, aluminium 1200, wine 620, beer 500, liquor 310, polymers 310, water 310, insulatingmembrane 250, tea 190, ceramiccomposites 120, copper 75, coffee 63, animalmeat 38, fruitandvegetables 38, waterpurifiers 38, fish 19, computercomponents 13, powergenerators 13",
	refinery_hub: "steel 3700, aluminium 2700, polymers 740, surfacestabilisers 560, structuralregulators 460, robotics 420, ceramiccomposites 280, buildingfabricators 230, hazardousenvironmentsuits 120, advancedcatalysers 110, thermalcoolingunits 100, copper 93, resonatingseparators 84, evacuationshelter 56, foodcartridges 56, emergencypowercells 47, computercomponents 42, fruitandvegetables 38, powergenerators 28, survivalequipment 28",
	industrial_hub: "steel 3300, aluminium 2400, polymers 660, structuralregulators 500, surfacestabilisers 500, heliostaticfurnaces 420, mineralextractors 420, robotics 330, ceramiccomposites 250, buildingfabricators 210, cmmcomposite 170, thermalcoolingunits 120, copper 83, hazardousenvironmentsuits 83, semiconductors 75, superconductors 75, evacuationshelter 50, foodcartridges 50, microcontrollers 50, emergencypowercells 42, computercomponents 38, fruitandvegetables 34, powergenerators 25, survivalequipment 25",
	extraction_hub: "steel 3400, aluminium 2400, surfacestabilisers 760, bioreducinglichen 710, polymers 670, structuralregulators 500, ceramiccomposites 250, robotics 250, buildingfabricators 210, geologicalequipment 210, mutomimager 160, hazardousenvironmentsuits 130, copper 84, evacuationshelter 51, foodcartridges 51, emergencypowercells 42, computercomponents 38, fruitandvegetables 34, powergenerators 26, survivalequipment 26",
	high_tech_hub: "steel 3800, aluminium 2500, polymers 670, surfacestabilisers 540, robotics 450, structuralregulators 400, cmmcomposite 270, ceramiccomposites 220, thermalcoolingunits 210, buildingfabricators 140, copper 110, semiconductors 110, superconductors 110, microcontrollers 90, computercomponents 68, emergencypowercells 59, foodcartridges 54, evacuationshelter 45, fruitandvegetables 36, powergenerators 27, survivalequipment 27",
	scientific_hub: "steel 3600, aluminium 2600, polymers 710, surfacestabilisers 530, structuralregulators 440, geologicalequipment 400, ceramiccomposites 220, buildingfabricators 180, advancedcatalysers 170, medicaldiagnosticequipment 160, hazardousenvironmentsuits 160, copper 110, mutomimager 110, basicmedicines 72, semiconductors 72, superconductors 72, computercomponents 67, emergencypowercells 63, foodcartridges 54, microcontrollers 49, evacuationshelter 36, fruitandvegetables 36, powergenerators 36, survivalequipment 27",
	military_hub: "steel 3700, aluminium 2400, polymers 710, surfacestabilisers 580, structuralregulators 540, ceramiccomposites 380, buildingfabricators 330, cmmcomposite 330, foodcartridges 120, basicmedicines 110, copper 100, computercomponents 75, evacuationshelter 75, emergencypowercells 63, microcontrollers 55, survivalequipment 50, battleweapons 42, fruitandvegetables 42, militarygradefabrics 42, reactivearmour 42, powergenerators 38, combatstabilisers 25",
	exploration_hub: "steel 3500, aluminium 2500, surfacestabilisers 1400, polymers 670, geologicalequipment 620, structuralregulators 270, hazardousenvironmentsuits 250, copper 180, ceramiccomposites 130, buildingfabricators 89, foodcartridges 54, computercomponents 49, emergencypowercells 45, evacuationshelter 36, fruitandvegetables 36, powergenerators 32, survivalequipment 18",
	civilian_hub: "steel 3800, aluminium 2400, biowaste 630, polymers 630, surfacestabilisers 590, pesticides 380, structuralregulators 340, agriculturalmedicines 240, cropharvesters 210, ceramiccomposites 130, terrainenrichmentsystems 130, buildingfabricators 84, copper 68, evacuationshelter 68, foodcartridges 68, emergencypowercells 42, fruitandvegetables 42, survivalequipment 38, powergenerators 26, computercomponents 21",
	outpost_hub: "steel 4100, aluminium 2800, surfacestabilisers 1100, polymers 720, structuralregulators 340, buildingfabricators 290, foodcartridges 170, ceramiccomposites 140, fruitandvegetables 87, copper 78, emergencypowercells 49, evacuationshelter 49, survivalequipment 29, computercomponents 25, powergenerators 25",
} satisfies Record<string, string>;
type Family = keyof typeof families;

const shared: Record<string, Family> = { ocellus: "orbis", asteroid_base: "coriolis", communications: "satellite" };
/** The family of a building, and how many times its list. Medium settlements take two times and large ones three times what a small one does. */
function familyOf(id: string): [Family, times: number] | undefined {
	const [, settlement, size] = id.match(/^(farm|mine|factory|base|bio|resort)_(small|medium|large)$/) ?? [];
	if (settlement) return [settlement as Family, size === "large" ? 3 : size === "medium" ? 2 : 1];
	if (id in families) return [id as Family, 1];
	if (shared[id]) return [shared[id], 1];
	if (id.endsWith("_surface_outpost")) return ["surface_outpost", 1];
	return id.endsWith("_outpost") ? ["outpost", 1] : undefined;
}

/** What the colony ship of a new claim asks for on top of its port: once for an outpost, five times for tier 2 and ten times for tier 3. */
const claiming = "steel 1100, titanium 690, cmmcomposite 600, aluminium 500, liquidoxygen 240, water 120, insulatingmembrane 36, ceramiccomposites 24, copper 24, polymers 24, computercomponents 12, semiconductors 12, superconductors 12";
const claimTimes = { 1: 1, 2: 5, 3: 10 };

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
	const lists = [listOf(families[family[0]], family[1]), ...first ? [listOf(claiming, claimTimes[building.tier])] : []];
	return sum(lists.map(list => list.map(({ id, tonnes }) => ({ id, name: goodOf(id)!.name, tonnes }))));
}
export const tonnes = (needs: readonly Need[]) => needs.reduce((total, need) => total + need.tonnes, 0);
/** How many trips a ship with so much room needs, or undefined if nobody knows the room. */
export const trips = (total: number, room?: number | null) => room && room > 0 ? Math.ceil(total / room) : undefined;
