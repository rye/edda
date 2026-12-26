/**
 * The engineering materials: what the game calls each journal symbol, and its
 * place in the grid of a material trader.
 *
 * Sources, read in December 2026:
 * - Names, categories, groups and grades: EDCD FDevIDs, `material.csv`.
 *   https://github.com/EDCD/FDevIDs/blob/master/material.csv
 * - The Thargoid materials that FDevIDs doesn't list (`tg_abrasion01`–`03`,
 *   `tg_causticcrystal`, `tg_causticgeneratorparts`, `tg_causticshard`,
 *   `tg_interdictiondata`, `tg_shutdowndata`, `unknowncorechip`): EDCD EDDI,
 *   `DataDefinitions/Material.cs` and `Properties/Materials.resx`, each checked
 *   against at least one of the Elite Dangerous Wiki, EDSY (`eddb.js`) and
 *   EDEngineer.
 *   https://github.com/EDCD/EDDI/tree/develop/DataDefinitions
 *   https://elite-dangerous.fandom.com/wiki/Materials
 *   https://github.com/taleden/EDSY/blob/master/eddb.js
 *   https://github.com/msarilar/EDEngineer/blob/master/EDEngineer/Resources/Data/entryData.json
 *
 * Where they disagree on a grade or category:
 * - `tg_shipflightdata` is grade 3 in FDevIDs, EDSY and EDEngineer, 4 in EDDI.
 * - `tg_interdictiondata` is grade 3 in the wiki and EDDI. EDEngineer calls it
 *   very rare, grade 5, but gives the cap of grade 3.
 * - `tg_shutdowndata` is encoded in the wiki and EDEngineer, manufactured in
 *   EDDI. It is grade 3 in the wiki and EDDI. EDEngineer calls it rare, grade 4,
 *   and gives a cap of 300, which would be grade 1.
 * - `tg_structuraldata02` is only in EDDI, so its grade is left unknown.
 * - EDEngineer gives most Guardian data and blueprints another rarity than
 *   FDevIDs and EDDI, which agree: the obelisk data except
 *   `ancientlanguagedata`, `guardian_moduleblueprint` and
 *   `guardian_weaponblueprint`.
 *
 * Where they disagree on a name, FDevIDs is used:
 * - EDDI adds a word in brackets to the obelisk data and "Thargoid" to
 *   `tg_biomechanicalconduits`, `tg_propulsionelement`, `tg_weaponparts` and
 *   `tg_wreckagecomponents`, leaves "Segment" out of the Guardian blueprints and
 *   says "Technology" in `unknowntechnologycomponents`.
 * - EDEngineer says "Guardian Wreckage Components" and "Ship System Data".
 * - Both say "Emission" in `compactemissionsdata`.
 *
 * The names are the game's own, including its British spelling.
 */
import { plainSymbol, readableSymbol } from "./readable";

/** The journal's own names for the three kinds. */
export const materialCategories = ["Raw", "Manufactured", "Encoded"] as const;
export type MaterialCategory = typeof materialCategories[number];

export const grades = [1, 2, 3, 4, 5] as const;
export type Grade = typeof grades[number];

/** How many of one material a commander can hold, by its grade. */
export const gradeCaps: Readonly<Record<Grade, number>> = { 1: 300, 2: 250, 3: 200, 4: 150, 5: 100 };

export interface Material {
	/** As in the journal and the inventory read, in lower case. */
	symbol: string;
	name: string;
	category: MaterialCategory;
	/** A row of the material trader, or `Guardian` or `Thargoid`, which no trader takes. */
	group: string;
	/** `null` when no two references agree. */
	grade: Grade | null;
	/** `null` when the grade is. */
	cap: number | null;
}

type Row = readonly [symbol: string, name: string, grade: Grade | null];

/** The groups in the order of a material trader, then those that no trader takes. */
const rows: Readonly<Record<MaterialCategory, Readonly<Record<string, readonly Row[]>>>> = {
	Raw: {
		"Category 1": [
			["carbon", "Carbon", 1],
			["vanadium", "Vanadium", 2],
			["niobium", "Niobium", 3],
			["yttrium", "Yttrium", 4],
		],
		"Category 2": [
			["phosphorus", "Phosphorus", 1],
			["chromium", "Chromium", 2],
			["molybdenum", "Molybdenum", 3],
			["technetium", "Technetium", 4],
		],
		"Category 3": [
			["sulphur", "Sulphur", 1],
			["manganese", "Manganese", 2],
			["cadmium", "Cadmium", 3],
			["ruthenium", "Ruthenium", 4],
		],
		"Category 4": [
			["iron", "Iron", 1],
			["zinc", "Zinc", 2],
			["tin", "Tin", 3],
			["selenium", "Selenium", 4],
		],
		"Category 5": [
			["nickel", "Nickel", 1],
			["germanium", "Germanium", 2],
			["tungsten", "Tungsten", 3],
			["tellurium", "Tellurium", 4],
		],
		"Category 6": [
			["rhenium", "Rhenium", 1],
			["arsenic", "Arsenic", 2],
			["mercury", "Mercury", 3],
			["polonium", "Polonium", 4],
		],
		"Category 7": [
			["lead", "Lead", 1],
			["zirconium", "Zirconium", 2],
			["boron", "Boron", 3],
			["antimony", "Antimony", 4],
		],
	},
	Manufactured: {
		Chemical: [
			["chemicalstorageunits", "Chemical Storage Units", 1],
			["chemicalprocessors", "Chemical Processors", 2],
			["chemicaldistillery", "Chemical Distillery", 3],
			["chemicalmanipulators", "Chemical Manipulators", 4],
			["pharmaceuticalisolators", "Pharmaceutical Isolators", 5],
		],
		Thermic: [
			["temperedalloys", "Tempered Alloys", 1],
			["heatresistantceramics", "Heat Resistant Ceramics", 2],
			["precipitatedalloys", "Precipitated Alloys", 3],
			["thermicalloys", "Thermic Alloys", 4],
			["militarygradealloys", "Military Grade Alloys", 5],
		],
		Heat: [
			["heatconductionwiring", "Heat Conduction Wiring", 1],
			["heatdispersionplate", "Heat Dispersion Plate", 2],
			["heatexchangers", "Heat Exchangers", 3],
			["heatvanes", "Heat Vanes", 4],
			["protoheatradiators", "Proto Heat Radiators", 5],
		],
		Conductive: [
			["basicconductors", "Basic Conductors", 1],
			["conductivecomponents", "Conductive Components", 2],
			["conductiveceramics", "Conductive Ceramics", 3],
			["conductivepolymers", "Conductive Polymers", 4],
			["biotechconductors", "Biotech Conductors", 5],
		],
		"Mechanical components": [
			["mechanicalscrap", "Mechanical Scrap", 1],
			["mechanicalequipment", "Mechanical Equipment", 2],
			["mechanicalcomponents", "Mechanical Components", 3],
			["configurablecomponents", "Configurable Components", 4],
			["improvisedcomponents", "Improvised Components", 5],
		],
		Capacitors: [
			["gridresistors", "Grid Resistors", 1],
			["hybridcapacitors", "Hybrid Capacitors", 2],
			["electrochemicalarrays", "Electrochemical Arrays", 3],
			["polymercapacitors", "Polymer Capacitors", 4],
			["militarysupercapacitors", "Military Supercapacitors", 5],
		],
		Shielding: [
			["wornshieldemitters", "Worn Shield Emitters", 1],
			["shieldemitters", "Shield Emitters", 2],
			["shieldingsensors", "Shielding Sensors", 3],
			["compoundshielding", "Compound Shielding", 4],
			["imperialshielding", "Imperial Shielding", 5],
		],
		Composite: [
			["compactcomposites", "Compact Composites", 1],
			["filamentcomposites", "Filament Composites", 2],
			["highdensitycomposites", "High Density Composites", 3],
			["fedproprietarycomposites", "Proprietary Composites", 4],
			["fedcorecomposites", "Core Dynamics Composites", 5],
		],
		Crystals: [
			["crystalshards", "Crystal Shards", 1],
			["uncutfocuscrystals", "Flawed Focus Crystals", 2],
			["focuscrystals", "Focus Crystals", 3],
			["refinedfocuscrystals", "Refined Focus Crystals", 4],
			["exquisitefocuscrystals", "Exquisite Focus Crystals", 5],
		],
		Alloys: [
			["salvagedalloys", "Salvaged Alloys", 1],
			["galvanisingalloys", "Galvanising Alloys", 2],
			["phasealloys", "Phase Alloys", 3],
			["protolightalloys", "Proto Light Alloys", 4],
			["protoradiolicalloys", "Proto Radiolic Alloys", 5],
		],
		Guardian: [
			["guardian_powercell", "Guardian Power Cell", 1],
			["guardian_sentinel_wreckagecomponents", "Guardian Sentinel Wreckage Components", 1],
			["guardian_powerconduit", "Guardian Power Conduit", 2],
			["guardian_sentinel_weaponparts", "Guardian Sentinel Weapon Parts", 3],
			["guardian_techcomponent", "Guardian Technology Component", 3],
		],
		Thargoid: [
			["tg_abrasion03", "Hardened Surface Fragments", 1],
			["tg_causticshard", "Caustic Shard", 2],
			["unknowncarapace", "Thargoid Carapace", 2],
			["unknowncorechip", "Tactical Core Chip", 2],
			["tg_abrasion02", "Phasing Membrane Residue", 3],
			["tg_biomechanicalconduits", "Bio-Mechanical Conduits", 3],
			["tg_causticgeneratorparts", "Corrosive Mechanisms", 3],
			["tg_wreckagecomponents", "Wreckage Components", 3],
			["unknownenergycell", "Thargoid Energy Cell", 3],
			["tg_causticcrystal", "Caustic Crystal", 4],
			["tg_weaponparts", "Weapon Parts", 4],
			["unknowntechnologycomponents", "Thargoid Technological Components", 4],
			["tg_abrasion01", "Heat Exposure Specimen", 5],
			["tg_propulsionelement", "Propulsion Elements", 5],
			["unknownenergysource", "Sensor Fragment", 5],
			["unknownorganiccircuitry", "Thargoid Organic Circuitry", 5],
		],
	},
	Encoded: {
		"Emission data": [
			["scrambledemissiondata", "Exceptional Scrambled Emission Data", 1],
			["archivedemissiondata", "Irregular Emission Data", 2],
			["emissiondata", "Unexpected Emission Data", 3],
			["decodedemissiondata", "Decoded Emission Data", 4],
			["compactemissionsdata", "Abnormal Compact Emissions Data", 5],
		],
		"Wake scans": [
			["disruptedwakeechoes", "Atypical Disrupted Wake Echoes", 1],
			["fsdtelemetry", "Anomalous FSD Telemetry", 2],
			["wakesolutions", "Strange Wake Solutions", 3],
			["hyperspacetrajectories", "Eccentric Hyperspace Trajectories", 4],
			["dataminedwake", "Datamined Wake Exceptions", 5],
		],
		"Shield data": [
			["shieldcyclerecordings", "Distorted Shield Cycle Recordings", 1],
			["shieldsoakanalysis", "Inconsistent Shield Soak Analysis", 2],
			["shielddensityreports", "Untypical Shield Scans", 3],
			["shieldpatternanalysis", "Aberrant Shield Pattern Analysis", 4],
			["shieldfrequencydata", "Peculiar Shield Frequency Data", 5],
		],
		"Encryption files": [
			["encryptedfiles", "Unusual Encrypted Files", 1],
			["encryptioncodes", "Tagged Encryption Codes", 2],
			["symmetrickeys", "Open Symmetric Keys", 3],
			["encryptionarchives", "Atypical Encryption Archives", 4],
			["adaptiveencryptors", "Adaptive Encryptors Capture", 5],
		],
		"Data archives": [
			["bulkscandata", "Anomalous Bulk Scan Data", 1],
			["scanarchives", "Unidentified Scan Archives", 2],
			["scandatabanks", "Classified Scan Databanks", 3],
			["encodedscandata", "Divergent Scan Data", 4],
			["classifiedscandata", "Classified Scan Fragment", 5],
		],
		"Encoded firmware": [
			["legacyfirmware", "Specialised Legacy Firmware", 1],
			["consumerfirmware", "Modified Consumer Firmware", 2],
			["industrialfirmware", "Cracked Industrial Firmware", 3],
			["securityfirmware", "Security Firmware Patch", 4],
			["embeddedfirmware", "Modified Embedded Firmware", 5],
		],
		Guardian: [
			["ancientbiologicaldata", "Pattern Alpha Obelisk Data", 4],
			["ancientculturaldata", "Pattern Beta Obelisk Data", 4],
			["ancienthistoricaldata", "Pattern Gamma Obelisk Data", 4],
			["ancientlanguagedata", "Pattern Delta Obelisk Data", 4],
			["ancienttechnologicaldata", "Pattern Epsilon Obelisk Data", 4],
			["guardian_moduleblueprint", "Guardian Module Blueprint Segment", 4],
			["guardian_weaponblueprint", "Guardian Weapon Blueprint Segment", 4],
			["guardian_vesselblueprint", "Guardian Vessel Blueprint Segment", 5],
		],
		Thargoid: [
			["tg_structuraldata", "Thargoid Structural Data", 2],
			["tg_compositiondata", "Thargoid Material Composition Data", 3],
			["tg_interdictiondata", "Thargoid Interdiction Telemetry", 3],
			["tg_shipflightdata", "Ship Flight Data", 3],
			["tg_shutdowndata", "Massive Energy Surge Analytics", 3],
			["unknownshipsignature", "Thargoid Ship Signature", 3],
			["tg_residuedata", "Thargoid Residue Data", 4],
			["tg_shipsystemsdata", "Ship Systems Data", 4],
			["unknownwakedata", "Thargoid Wake Data", 4],
			["tg_structuraldata02", "Thargoid Capitol Ship Data", null],
		],
	},
};

export const materials: readonly Material[] = materialCategories.flatMap(category =>
	Object.entries(rows[category]).flatMap(([group, members]) =>
		members.map(([symbol, name, grade]) =>
			({ symbol, name, category, group, grade, cap: grade === null ? null : gradeCaps[grade] }))));

const bySymbol = new Map(materials.map(material => [material.symbol, material]));

/** The material behind a journal symbol, in any case. `undefined` for one this catalog doesn't know. */
export const findMaterial = (symbol: string) => bySymbol.get(plainSymbol(symbol));

/** What to call a material. An unknown symbol becomes readable words, never an empty name. */
export const materialName = (symbol: string) => findMaterial(symbol)?.name ?? readableSymbol(symbol);

export interface MaterialGroup {
	group: string;
	/** Grade 1 first. A trader's group has at most one material in each. */
	grades: readonly (readonly Material[])[];
	/** Materials whose grade is unknown. */
	ungraded: readonly Material[];
}

/** The rows of a grid of group by grade, in the order of a material trader. */
export function materialGrid(category: MaterialCategory): MaterialGroup[] {
	return Object.keys(rows[category]).map(group => {
		const members = materials.filter(material => material.category === category && material.group === group);
		return {
			group,
			grades: grades.map(grade => members.filter(material => material.grade === grade)),
			ungraded: members.filter(material => material.grade === null),
		};
	});
}
