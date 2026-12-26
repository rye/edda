import { expect, test } from "bun:test";
import { findMaterial, gradeCaps, grades, materialCategories, materialGrid, materialName, materials } from "../src/next/names/materials";
import { readableSymbol } from "../src/next/names/readable";
import { shipName, shipSymbols } from "../src/next/names/ships";

/**
 * Every known material: symbol, name, category, group and grade, `-` for an
 * unconfirmed one. Taken from EDCD FDevIDs, or EDDI for those it lacks, with the
 * exceptions that `names/materials.ts` explains. Not derived from that file.
 */
const known = `
	carbon | Carbon | Raw | Category 1 | 1
	vanadium | Vanadium | Raw | Category 1 | 2
	niobium | Niobium | Raw | Category 1 | 3
	yttrium | Yttrium | Raw | Category 1 | 4
	phosphorus | Phosphorus | Raw | Category 2 | 1
	chromium | Chromium | Raw | Category 2 | 2
	molybdenum | Molybdenum | Raw | Category 2 | 3
	technetium | Technetium | Raw | Category 2 | 4
	sulphur | Sulphur | Raw | Category 3 | 1
	manganese | Manganese | Raw | Category 3 | 2
	cadmium | Cadmium | Raw | Category 3 | 3
	ruthenium | Ruthenium | Raw | Category 3 | 4
	iron | Iron | Raw | Category 4 | 1
	zinc | Zinc | Raw | Category 4 | 2
	tin | Tin | Raw | Category 4 | 3
	selenium | Selenium | Raw | Category 4 | 4
	nickel | Nickel | Raw | Category 5 | 1
	germanium | Germanium | Raw | Category 5 | 2
	tungsten | Tungsten | Raw | Category 5 | 3
	tellurium | Tellurium | Raw | Category 5 | 4
	rhenium | Rhenium | Raw | Category 6 | 1
	arsenic | Arsenic | Raw | Category 6 | 2
	mercury | Mercury | Raw | Category 6 | 3
	polonium | Polonium | Raw | Category 6 | 4
	lead | Lead | Raw | Category 7 | 1
	zirconium | Zirconium | Raw | Category 7 | 2
	boron | Boron | Raw | Category 7 | 3
	antimony | Antimony | Raw | Category 7 | 4
	salvagedalloys | Salvaged Alloys | Manufactured | Alloys | 1
	galvanisingalloys | Galvanising Alloys | Manufactured | Alloys | 2
	phasealloys | Phase Alloys | Manufactured | Alloys | 3
	protolightalloys | Proto Light Alloys | Manufactured | Alloys | 4
	protoradiolicalloys | Proto Radiolic Alloys | Manufactured | Alloys | 5
	gridresistors | Grid Resistors | Manufactured | Capacitors | 1
	hybridcapacitors | Hybrid Capacitors | Manufactured | Capacitors | 2
	electrochemicalarrays | Electrochemical Arrays | Manufactured | Capacitors | 3
	polymercapacitors | Polymer Capacitors | Manufactured | Capacitors | 4
	militarysupercapacitors | Military Supercapacitors | Manufactured | Capacitors | 5
	chemicalstorageunits | Chemical Storage Units | Manufactured | Chemical | 1
	chemicalprocessors | Chemical Processors | Manufactured | Chemical | 2
	chemicaldistillery | Chemical Distillery | Manufactured | Chemical | 3
	chemicalmanipulators | Chemical Manipulators | Manufactured | Chemical | 4
	pharmaceuticalisolators | Pharmaceutical Isolators | Manufactured | Chemical | 5
	compactcomposites | Compact Composites | Manufactured | Composite | 1
	filamentcomposites | Filament Composites | Manufactured | Composite | 2
	highdensitycomposites | High Density Composites | Manufactured | Composite | 3
	fedproprietarycomposites | Proprietary Composites | Manufactured | Composite | 4
	fedcorecomposites | Core Dynamics Composites | Manufactured | Composite | 5
	basicconductors | Basic Conductors | Manufactured | Conductive | 1
	conductivecomponents | Conductive Components | Manufactured | Conductive | 2
	conductiveceramics | Conductive Ceramics | Manufactured | Conductive | 3
	conductivepolymers | Conductive Polymers | Manufactured | Conductive | 4
	biotechconductors | Biotech Conductors | Manufactured | Conductive | 5
	crystalshards | Crystal Shards | Manufactured | Crystals | 1
	uncutfocuscrystals | Flawed Focus Crystals | Manufactured | Crystals | 2
	focuscrystals | Focus Crystals | Manufactured | Crystals | 3
	refinedfocuscrystals | Refined Focus Crystals | Manufactured | Crystals | 4
	exquisitefocuscrystals | Exquisite Focus Crystals | Manufactured | Crystals | 5
	heatconductionwiring | Heat Conduction Wiring | Manufactured | Heat | 1
	heatdispersionplate | Heat Dispersion Plate | Manufactured | Heat | 2
	heatexchangers | Heat Exchangers | Manufactured | Heat | 3
	heatvanes | Heat Vanes | Manufactured | Heat | 4
	protoheatradiators | Proto Heat Radiators | Manufactured | Heat | 5
	mechanicalscrap | Mechanical Scrap | Manufactured | Mechanical components | 1
	mechanicalequipment | Mechanical Equipment | Manufactured | Mechanical components | 2
	mechanicalcomponents | Mechanical Components | Manufactured | Mechanical components | 3
	configurablecomponents | Configurable Components | Manufactured | Mechanical components | 4
	improvisedcomponents | Improvised Components | Manufactured | Mechanical components | 5
	wornshieldemitters | Worn Shield Emitters | Manufactured | Shielding | 1
	shieldemitters | Shield Emitters | Manufactured | Shielding | 2
	shieldingsensors | Shielding Sensors | Manufactured | Shielding | 3
	compoundshielding | Compound Shielding | Manufactured | Shielding | 4
	imperialshielding | Imperial Shielding | Manufactured | Shielding | 5
	temperedalloys | Tempered Alloys | Manufactured | Thermic | 1
	heatresistantceramics | Heat Resistant Ceramics | Manufactured | Thermic | 2
	precipitatedalloys | Precipitated Alloys | Manufactured | Thermic | 3
	thermicalloys | Thermic Alloys | Manufactured | Thermic | 4
	militarygradealloys | Military Grade Alloys | Manufactured | Thermic | 5
	guardian_powercell | Guardian Power Cell | Manufactured | Guardian | 1
	guardian_sentinel_wreckagecomponents | Guardian Sentinel Wreckage Components | Manufactured | Guardian | 1
	guardian_powerconduit | Guardian Power Conduit | Manufactured | Guardian | 2
	guardian_sentinel_weaponparts | Guardian Sentinel Weapon Parts | Manufactured | Guardian | 3
	guardian_techcomponent | Guardian Technology Component | Manufactured | Guardian | 3
	tg_abrasion03 | Hardened Surface Fragments | Manufactured | Thargoid | 1
	tg_causticshard | Caustic Shard | Manufactured | Thargoid | 2
	unknowncarapace | Thargoid Carapace | Manufactured | Thargoid | 2
	unknowncorechip | Tactical Core Chip | Manufactured | Thargoid | 2
	tg_abrasion02 | Phasing Membrane Residue | Manufactured | Thargoid | 3
	tg_biomechanicalconduits | Bio-Mechanical Conduits | Manufactured | Thargoid | 3
	tg_causticgeneratorparts | Corrosive Mechanisms | Manufactured | Thargoid | 3
	tg_wreckagecomponents | Wreckage Components | Manufactured | Thargoid | 3
	unknownenergycell | Thargoid Energy Cell | Manufactured | Thargoid | 3
	tg_causticcrystal | Caustic Crystal | Manufactured | Thargoid | 4
	tg_weaponparts | Weapon Parts | Manufactured | Thargoid | 4
	unknowntechnologycomponents | Thargoid Technological Components | Manufactured | Thargoid | 4
	tg_abrasion01 | Heat Exposure Specimen | Manufactured | Thargoid | 5
	tg_propulsionelement | Propulsion Elements | Manufactured | Thargoid | 5
	unknownenergysource | Sensor Fragment | Manufactured | Thargoid | 5
	unknownorganiccircuitry | Thargoid Organic Circuitry | Manufactured | Thargoid | 5
	bulkscandata | Anomalous Bulk Scan Data | Encoded | Data archives | 1
	scanarchives | Unidentified Scan Archives | Encoded | Data archives | 2
	scandatabanks | Classified Scan Databanks | Encoded | Data archives | 3
	encodedscandata | Divergent Scan Data | Encoded | Data archives | 4
	classifiedscandata | Classified Scan Fragment | Encoded | Data archives | 5
	scrambledemissiondata | Exceptional Scrambled Emission Data | Encoded | Emission data | 1
	archivedemissiondata | Irregular Emission Data | Encoded | Emission data | 2
	emissiondata | Unexpected Emission Data | Encoded | Emission data | 3
	decodedemissiondata | Decoded Emission Data | Encoded | Emission data | 4
	compactemissionsdata | Abnormal Compact Emissions Data | Encoded | Emission data | 5
	legacyfirmware | Specialised Legacy Firmware | Encoded | Encoded firmware | 1
	consumerfirmware | Modified Consumer Firmware | Encoded | Encoded firmware | 2
	industrialfirmware | Cracked Industrial Firmware | Encoded | Encoded firmware | 3
	securityfirmware | Security Firmware Patch | Encoded | Encoded firmware | 4
	embeddedfirmware | Modified Embedded Firmware | Encoded | Encoded firmware | 5
	encryptedfiles | Unusual Encrypted Files | Encoded | Encryption files | 1
	encryptioncodes | Tagged Encryption Codes | Encoded | Encryption files | 2
	symmetrickeys | Open Symmetric Keys | Encoded | Encryption files | 3
	encryptionarchives | Atypical Encryption Archives | Encoded | Encryption files | 4
	adaptiveencryptors | Adaptive Encryptors Capture | Encoded | Encryption files | 5
	shieldcyclerecordings | Distorted Shield Cycle Recordings | Encoded | Shield data | 1
	shieldsoakanalysis | Inconsistent Shield Soak Analysis | Encoded | Shield data | 2
	shielddensityreports | Untypical Shield Scans | Encoded | Shield data | 3
	shieldpatternanalysis | Aberrant Shield Pattern Analysis | Encoded | Shield data | 4
	shieldfrequencydata | Peculiar Shield Frequency Data | Encoded | Shield data | 5
	disruptedwakeechoes | Atypical Disrupted Wake Echoes | Encoded | Wake scans | 1
	fsdtelemetry | Anomalous FSD Telemetry | Encoded | Wake scans | 2
	wakesolutions | Strange Wake Solutions | Encoded | Wake scans | 3
	hyperspacetrajectories | Eccentric Hyperspace Trajectories | Encoded | Wake scans | 4
	dataminedwake | Datamined Wake Exceptions | Encoded | Wake scans | 5
	ancientbiologicaldata | Pattern Alpha Obelisk Data | Encoded | Guardian | 4
	ancientculturaldata | Pattern Beta Obelisk Data | Encoded | Guardian | 4
	ancienthistoricaldata | Pattern Gamma Obelisk Data | Encoded | Guardian | 4
	ancientlanguagedata | Pattern Delta Obelisk Data | Encoded | Guardian | 4
	ancienttechnologicaldata | Pattern Epsilon Obelisk Data | Encoded | Guardian | 4
	guardian_moduleblueprint | Guardian Module Blueprint Segment | Encoded | Guardian | 4
	guardian_weaponblueprint | Guardian Weapon Blueprint Segment | Encoded | Guardian | 4
	guardian_vesselblueprint | Guardian Vessel Blueprint Segment | Encoded | Guardian | 5
	tg_structuraldata02 | Thargoid Capitol Ship Data | Encoded | Thargoid | -
	tg_structuraldata | Thargoid Structural Data | Encoded | Thargoid | 2
	tg_compositiondata | Thargoid Material Composition Data | Encoded | Thargoid | 3
	tg_interdictiondata | Thargoid Interdiction Telemetry | Encoded | Thargoid | 3
	tg_shipflightdata | Ship Flight Data | Encoded | Thargoid | 3
	tg_shutdowndata | Massive Energy Surge Analytics | Encoded | Thargoid | 3
	unknownshipsignature | Thargoid Ship Signature | Encoded | Thargoid | 3
	tg_residuedata | Thargoid Residue Data | Encoded | Thargoid | 4
	tg_shipsystemsdata | Ship Systems Data | Encoded | Thargoid | 4
	unknownwakedata | Thargoid Wake Data | Encoded | Thargoid | 4
`.trim().split("\n").map(line => line.trim().split(" | ") as [symbol: string, name: string, category: string, group: string, grade: string]);

test("every material has the name, group and grade of the references", () => {
	const expected = known.map(([symbol, name, category, group, grade]) =>
		({ symbol, name, category, group, grade: grade === "-" ? null : Number(grade) }));
	const order = (a: { symbol: string }, b: { symbol: string }) => (a.symbol < b.symbol ? -1 : 1);
	expect(materials.map(({ cap: _, ...material }) => material as typeof expected[number]).toSorted(order)).toEqual(expected.toSorted(order));
});

test("every known material symbol has one name, whatever its case", () => {
	expect(known).toHaveLength(147);
	expect(new Set(materials.map(({ name }) => name)).size).toBe(materials.length);
	for (const [symbol] of known) {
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
