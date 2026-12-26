import { expect, test } from "bun:test";
import { findMaterial, gradeCaps, grades, materialCategories, materialGrid, materialName, materials } from "../src/next/names/materials";
import { readableSymbol } from "../src/next/names/readable";
import { shipName, shipSymbols } from "../src/next/names/ships";

/** Every material symbol in EDCD FDevIDs and EDDI, spelled as there. */
const known = `
	Iron Nickel Tin Zinc Carbon Sulphur Phosphorus Manganese Selenium Chromium Vanadium Germanium Cadmium
	Tungsten Arsenic Molybdenum Niobium Zirconium Mercury Yttrium Tellurium Polonium Technetium Ruthenium
	Antimony Rhenium Lead Boron
	GridResistors CrystalShards TemperedAlloys BasicConductors MechanicalScrap HeatConductionWiring
	WornShieldEmitters CompactComposites SalvagedAlloys ChemicalStorageUnits HybridCapacitors UncutFocusCrystals
	HeatResistantCeramics ConductiveComponents MechanicalEquipment HeatDispersionPlate ShieldEmitters
	FilamentComposites GalvanisingAlloys ChemicalProcessors ElectrochemicalArrays FocusCrystals
	PrecipitatedAlloys ConductiveCeramics MechanicalComponents HeatExchangers ShieldingSensors
	HighDensityComposites PhaseAlloys ChemicalDistillery PolymerCapacitors RefinedFocusCrystals ThermicAlloys
	ConductivePolymers ConfigurableComponents HeatVanes CompoundShielding FedProprietaryComposites
	ProtoLightAlloys ChemicalManipulators MilitarySupercapacitors ExquisiteFocusCrystals MilitaryGradeAlloys
	BiotechConductors ImprovisedComponents ProtoHeatRadiators ImperialShielding FedCoreComposites
	ProtoRadiolicAlloys PharmaceuticalIsolators
	LegacyFirmware EncryptedFiles BulkScanData DisruptedWakeEchoes ScrambledEmissionData ShieldCycleRecordings
	ConsumerFirmware EncryptionCodes ScanArchives FSDTelemetry ArchivedEmissionData ShieldSoakAnalysis
	IndustrialFirmware SymmetricKeys ScanDatabanks WakeSolutions EmissionData ShieldDensityReports
	SecurityFirmware EncryptionArchives EncodedScanData HyperspaceTrajectories DecodedEmissionData
	ShieldPatternAnalysis EmbeddedFirmware AdaptiveEncryptors ClassifiedScanData DataminedWake
	CompactEmissionsData ShieldFrequencyData
	UnknownEnergySource UnknownShipSignature UnknownWakeData TG_CompositionData TG_ResidueData TG_StructuralData
	UnknownCarapace UnknownEnergyCell UnknownOrganicCircuitry UnknownTechnologyComponents
	TG_BioMechanicalConduits TG_PropulsionElement TG_WeaponParts TG_WreckageComponents TG_ShipFlightData
	TG_ShipSystemsData tg_abrasion01 tg_abrasion02 tg_abrasion03 tg_causticcrystal tg_causticgeneratorparts
	tg_causticshard unknowncorechip tg_interdictiondata tg_shutdowndata tg_structuraldata02
	AncientLanguageData AncientBiologicalData AncientCulturalData AncientHistoricalData AncientTechnologicalData
	Guardian_PowerCell Guardian_PowerConduit Guardian_TechComponent Guardian_Sentinel_WeaponParts
	Guardian_Sentinel_WreckageComponents Guardian_WeaponBlueprint Guardian_ModuleBlueprint Guardian_VesselBlueprint
`.trim().split(/\s+/);

test("every known material symbol has one name, whatever its case", () => {
	expect(known).toHaveLength(147);
	expect(materials.map(({ symbol }) => symbol).toSorted()).toEqual(known.map(symbol => symbol.toLowerCase()).toSorted());
	expect(new Set(materials.map(({ name }) => name)).size).toBe(materials.length);
	for (const symbol of known) {
		const material = findMaterial(symbol);
		expect(material?.name).toMatch(/^[A-Z][^_]*\S$/);
		expect(findMaterial(`$${symbol.toUpperCase()}_NAME;`)).toBe(material!);
		expect(materialName(symbol)).toBe(material!.name);
	}
	expect(materialName("fedcorecomposites")).toBe("Core Dynamics Composites");
});

test("a grade gives the cap, and an unconfirmed grade gives none", () => {
	expect(gradeCaps).toEqual({ 1: 300, 2: 250, 3: 200, 4: 150, 5: 100 });
	expect(findMaterial("fedcorecomposites")).toEqual({
		symbol: "fedcorecomposites", name: "Core Dynamics Composites", category: "Manufactured", group: "Composite", grade: 5, cap: 100,
	});
	for (const { grade, cap } of materials) expect(cap).toBe(grade === null ? null : gradeCaps[grade]);
	expect(materials.filter(({ grade }) => grade === null).map(({ symbol }) => symbol)).toEqual(["tg_structuraldata02"]);
});

test("the grid holds every material once, and a trader's group has one of each grade", () => {
	const placed = materialCategories.flatMap(category =>
		materialGrid(category).flatMap(row => [...row.grades.flat(), ...row.ungraded]));
	expect(placed.map(({ symbol }) => symbol).toSorted()).toEqual(materials.map(({ symbol }) => symbol).toSorted());
	const shape = { Raw: [7, 4], Manufactured: [10, 5], Encoded: [6, 5] } as const;
	for (const category of materialCategories) {
		const groups = materialGrid(category).filter(({ group }) => group !== "Guardian" && group !== "Thargoid");
		const [count, highest] = shape[category];
		expect(groups).toHaveLength(count);
		for (const row of groups) {
			expect(row.grades.map(cell => cell.length)).toEqual(grades.map(grade => grade <= highest ? 1 : 0));
			expect(row.ungraded).toEqual([]);
		}
	}
	const composite = materialGrid("Manufactured").find(({ group }) => group === "Composite")!;
	expect(composite.grades.map(([material]) => material!.name)).toEqual([
		"Compact Composites", "Filament Composites", "High Density Composites", "Proprietary Composites", "Core Dynamics Composites",
	]);
});

test("every ship in the galaxy model has the same name here", async () => {
	const table = await Bun.file(new URL("../../../edd-galaxy-model/data/ships.tsv", import.meta.url)).text();
	const ships = table.split("\n").filter(line => line && !line.startsWith("#")).map(line => line.split("\t"));
	expect(shipSymbols.toSorted()).toEqual(ships.map(row => row[1]!).toSorted());
	const compact = (name: string) => name.replaceAll(" ", "");
	for (const [, symbol, , name] of ships) if (name) expect(compact(shipName(symbol!))).toBe(compact(name));
	expect(shipName("Krait_MkII")).toBe("Krait Mk II");
	expect(shipName("anacondamkii")).toBe("Anaconda Mk II");
	expect(shipName("mediumsmuggler01")).toBe("Copperhead");
});

test("an unknown symbol falls back to the journal's own name or to readable words", () => {
	expect(findMaterial("future_material")).toBeUndefined();
	expect(materialName("$Future_Material_Name;")).toBe("Future Material");
	expect(materialName("constructor")).toBe("Constructor");
	expect(shipName("future_ship_mkii")).toBe("Future Ship Mk II");
	expect(shipName("future_ship", "Zukunft")).toBe("Zukunft");
	expect(shipName("future_ship", "")).toBe("Future Ship");
	expect(readableSymbol("FutureShipMkIV")).toBe("Future Ship Mk IV");
	expect(readableSymbol("  ")).toBe("Unknown");
});
