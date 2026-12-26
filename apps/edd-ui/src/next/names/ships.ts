/**
 * What each ship is called, by the symbol that the journal writes.
 *
 * Source, read in December 2026: EDCD FDevIDs, `shipyard.csv`, with "MkII"
 * written "Mk II" as in its newer rows.
 * https://github.com/EDCD/FDevIDs/blob/master/shipyard.csv
 */
import { plainSymbol, readableSymbol } from "./readable";

const names = new Map([
	["sidewinder", "Sidewinder"],
	["eagle", "Eagle"],
	["hauler", "Hauler"],
	["adder", "Adder"],
	["viper", "Viper Mk III"],
	["cobramkiii", "Cobra Mk III"],
	["type6", "Type-6 Transporter"],
	["dolphin", "Dolphin"],
	["type7", "Type-7 Transporter"],
	["asp", "Asp Explorer"],
	["vulture", "Vulture"],
	["empire_trader", "Imperial Clipper"],
	["federation_dropship", "Federal Dropship"],
	["orca", "Orca"],
	["type9", "Type-9 Heavy"],
	["python", "Python"],
	["belugaliner", "Beluga Liner"],
	["ferdelance", "Fer-de-Lance"],
	["anaconda", "Anaconda"],
	["federation_corvette", "Federal Corvette"],
	["cutter", "Imperial Cutter"],
	["diamondback", "Diamondback Scout"],
	["empire_courier", "Imperial Courier"],
	["diamondbackxl", "Diamondback Explorer"],
	["empire_eagle", "Imperial Eagle"],
	["federation_dropship_mkii", "Federal Assault Ship"],
	["federation_gunship", "Federal Gunship"],
	["viper_mkiv", "Viper Mk IV"],
	["cobramkiv", "Cobra Mk IV"],
	["independant_trader", "Keelback"],
	["asp_scout", "Asp Scout"],
	["type9_military", "Type-10 Defender"],
	["krait_mkii", "Krait Mk II"],
	["typex", "Alliance Chieftain"],
	["typex_2", "Alliance Crusader"],
	["typex_3", "Alliance Challenger"],
	["krait_light", "Krait Phantom"],
	["mamba", "Mamba"],
	["python_nx", "Python Mk II"],
	["type8", "Type-8 Transporter"],
	["mandalay", "Mandalay"],
	["cobramkv", "Cobra Mk V"],
	["corsair", "Corsair"],
	["panthermkii", "Panther Clipper Mk II"],
	["lakonminer", "Type-11 Prospector"],
	["explorer_nx", "Caspian Explorer"],
	["smallcombat01_nx", "Kestrel Mk II"],
	["mediumtransport01", "Lynx Highliner"],
	["anacondamkii", "Anaconda Mk II"],
	["mediumsmuggler01", "Copperhead"],
]);

export const shipSymbols: readonly string[] = [...names.keys()];

/**
 * What to call a ship type. `stated` is the name in the journal, in the game's
 * language, for a type this catalog doesn't know yet.
 */
export const shipName = (symbol: string, stated?: string | null) =>
	names.get(plainSymbol(symbol)) ?? (stated || readableSymbol(symbol));
