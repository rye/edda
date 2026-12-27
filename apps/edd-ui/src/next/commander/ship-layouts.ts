/**
 * The slots of each ship, and a few plain facts about it, by the symbol that the journal writes.
 *
 * The game doesn't export this, so it is a table of our own. Each row was compared with at least two
 * sources in December 2026. `docs/OWNED-SHIPS.md` names them and says where they disagree. Leave a ship
 * out rather than guess: its page then lists only what is fitted.
 */

/** A size, for a slot that the game numbers by the usual rule, or the name of the slot and its size. */
export type Mount = number | readonly [name: string, size: number];

export interface ShipLayout {
	maker: string;
	/** The smallest landing pad it fits on. */
	pad: "small" | "medium" | "large";
	/** With that of the pilot. */
	seats: number;
	/** 1 is small and 4 is huge. */
	hardpoints: readonly Mount[];
	/** How many utility mounts. */
	utility: number;
	/** Power plant, thrusters, frame shift drive, life support, power distributor, sensors and fuel tank. */
	core: readonly [number, number, number, number, number, number, number];
	/** Without the planetary approach suite, which every ship has a slot for. */
	optional: readonly Mount[];
}

/**
 * All in the order of the outfitting screen. A name is here if the slot takes only some modules, if the
 * game skips a number, or if it names another size than the slot has, as `Slot03_Size5` of the Type-7.
 */
export const shipLayouts: Readonly<Record<string, ShipLayout>> = {
	sidewinder: { maker: "Faulcon DeLacy", pad: "small", seats: 1, hardpoints: [1, 1], utility: 2, core: [2, 2, 2, 1, 1, 1, 1], optional: [2, 2, 1, 1, 1, 1] },
	eagle: { maker: "Core Dynamics", pad: "small", seats: 1, hardpoints: [1, 1, 1], utility: 1, core: [2, 3, 3, 1, 2, 2, 2], optional: [3, 2, ["Military01", 2], 1, 1, 1, 1] },
	hauler: { maker: "Zorgon Peterson", pad: "small", seats: 1, hardpoints: [1], utility: 2, core: [2, 2, 2, 1, 1, 1, 2], optional: [3, 3, 2, 1, 1, 1] },
	adder: { maker: "Zorgon Peterson", pad: "small", seats: 2, hardpoints: [2, 1, 1], utility: 2, core: [3, 3, 3, 1, 2, 3, 3], optional: [3, 3, 2, 2, 1, 1, 1] },
	viper: { maker: "Faulcon DeLacy", pad: "small", seats: 1, hardpoints: [2, 2, 1, 1], utility: 2, core: [3, 3, 3, 2, 3, 3, 2], optional: [3, 3, ["Military01", 3], 2, 1, 1, 1] },
	cobramkiii: { maker: "Faulcon DeLacy", pad: "small", seats: 2, hardpoints: [2, 2, 1, 1], utility: 2, core: [4, 4, 4, 3, 3, 3, 4], optional: [4, 4, 4, 2, 2, 2, 1, 1] },
	type6: { maker: "Lakon Spaceways", pad: "medium", seats: 1, hardpoints: [1, 1], utility: 3, core: [3, 4, 4, 2, 3, 2, 4], optional: [["Slot00_Size6", 6], 5, 5, 4, 4, 3, 2, 2, 1] },
	dolphin: { maker: "Saud Kruger", pad: "small", seats: 1, hardpoints: [1, 1], utility: 3, core: [4, 5, 4, 4, 3, 3, 4], optional: [5, 4, 4, 3, 2, 2, 2, 1, 1] },
	type7: { maker: "Lakon Spaceways", pad: "large", seats: 1, hardpoints: [1, 1, 1, 1], utility: 4, core: [5, 5, 5, 4, 4, 3, 5], optional: [["Slot00_Size7", 7], ["Slot00_Size6", 6], 6, 6, ["Slot03_Size5", 6], 5, ["Slot05_Size4", 5], ["Slot06_Size4", 5], ["Slot07_Size2", 3], ["Slot08_Size2", 3], 2, ["Slot09_Size1", 1]] },
	asp: { maker: "Lakon Spaceways", pad: "medium", seats: 2, hardpoints: [2, 2, 1, 1, 1, 1], utility: 4, core: [5, 5, 5, 4, 4, 5, 5], optional: [6, 5, 3, 3, 3, 2, 2, 1] },
	vulture: { maker: "Core Dynamics", pad: "small", seats: 2, hardpoints: [3, 3], utility: 4, core: [4, 5, 4, 3, 5, 4, 3], optional: [5, ["Military01", 5], 4, 2, ["Slot05_Size1", 1], 1, 1, 1] },
	empire_trader: { maker: "Gutamaya", pad: "large", seats: 2, hardpoints: [3, 3, 2, 2], utility: 4, core: [6, 6, 5, 5, 6, 5, 5], optional: [["Slot00_Size7", 7], 7, 6, 4, 4, 3, 3, 2, 2, 1] },
	federation_dropship: { maker: "Core Dynamics", pad: "medium", seats: 2, hardpoints: [3, 2, 2, 2, 2], utility: 4, core: [6, 6, 5, 5, 6, 4, 4], optional: [["Slot00_Size6", 6], 6, 5, 5, 4, ["Military01", 4], ["Military02", 4], 3, 3, ["Slot09_Size2", 2], 1] },
	orca: { maker: "Saud Kruger", pad: "large", seats: 2, hardpoints: [3, 2, 2], utility: 4, core: [5, 6, 5, 6, 5, 4, 5], optional: [6, 5, 5, 5, 4, 3, 2, 2, 1] },
	type9: { maker: "Lakon Spaceways", pad: "large", seats: 4, hardpoints: [2, 2, 2, 1, 1], utility: 4, core: [6, 7, 6, 5, 6, 4, 6], optional: [["Slot00_Size8", 8], 8, 7, 6, 5, 4, 4, 3, 3, ["Slot11_Size2", 2], 1] },
	python: { maker: "Faulcon DeLacy", pad: "medium", seats: 2, hardpoints: [3, 3, 3, 2, 2], utility: 4, core: [7, 6, 5, 4, 7, 6, 5], optional: [6, 6, 6, 5, 5, 4, 3, 3, 2, 1] },
	belugaliner: { maker: "Saud Kruger", pad: "large", seats: 4, hardpoints: [2, 2, 2, 2, 2], utility: 6, core: [6, 7, 7, 8, 6, 5, 7], optional: [6, 6, 6, 6, 5, 5, 4, 3, 3, 3, 3, 1] },
	ferdelance: { maker: "Zorgon Peterson", pad: "medium", seats: 2, hardpoints: [4, 2, 2, 2, 2], utility: 6, core: [6, 5, 4, 4, 6, 4, 3], optional: [5, 4, 4, 2, 1, 1] },
	anaconda: { maker: "Faulcon DeLacy", pad: "large", seats: 4, hardpoints: [4, 3, 3, 3, 2, 2, 1, 1], utility: 8, core: [8, 7, 6, 5, 8, 8, 5], optional: [7, 6, 6, 6, 5, 5, 5, ["Military01", 5], 4, 4, 4, ["Slot13_Size2", 2], 1] },
	federation_corvette: { maker: "Core Dynamics", pad: "large", seats: 4, hardpoints: [4, 4, 3, 2, 2, 1, 1], utility: 8, core: [8, 7, 6, 5, 8, 8, 5], optional: [7, 7, 7, 6, 6, 5, 5, ["Military01", 5], ["Military02", 5], 4, 4, 3, 1] },
	cutter: { maker: "Gutamaya", pad: "large", seats: 4, hardpoints: [4, 3, 3, 2, 2, 2, 2], utility: 8, core: [8, 8, 7, 7, 7, 7, 6], optional: [8, 8, 6, 6, 6, 5, 5, ["Military01", 5], ["Military02", 5], 4, 3, 1] },
	diamondback: { maker: "Lakon Spaceways", pad: "small", seats: 1, hardpoints: [2, 2, 1, 1], utility: 4, core: [4, 4, 4, 2, 3, 2, 4], optional: [3, 3, 3, 2, 1, 1] },
	empire_courier: { maker: "Gutamaya", pad: "small", seats: 1, hardpoints: [2, 2, 2], utility: 4, core: [4, 3, 3, 1, 3, 2, 3], optional: [3, 3, 2, 2, 2, 1, 1, 1] },
	diamondbackxl: { maker: "Lakon Spaceways", pad: "small", seats: 1, hardpoints: [3, 2, 2], utility: 4, core: [4, 4, 5, 3, 4, 3, 5], optional: [4, 4, 3, 3, 2, 2, 1, 1] },
	empire_eagle: { maker: "Gutamaya", pad: "small", seats: 1, hardpoints: [2, 1, 1], utility: 1, core: [3, 3, 3, 1, 2, 2, 2], optional: [3, 2, ["Military01", 2], 1, 1, 1, 1] },
	federation_dropship_mkii: { maker: "Core Dynamics", pad: "medium", seats: 2, hardpoints: [3, 3, 2, 2], utility: 4, core: [6, 6, 5, 5, 6, 4, 4], optional: [5, 5, 4, ["Military01", 4], ["Military02", 4], 3, 2, 2, 1] },
	federation_gunship: { maker: "Core Dynamics", pad: "medium", seats: 2, hardpoints: [3, 2, 2, 2, 2, 1, 1], utility: 4, core: [6, 6, 5, 5, 7, 5, 4], optional: [6, 6, 5, ["Military01", 4], ["Military02", 4], ["Military03", 4], 2, 2, 1] },
	viper_mkiv: { maker: "Faulcon DeLacy", pad: "small", seats: 1, hardpoints: [2, 2, 1, 1], utility: 2, core: [4, 4, 4, 2, 3, 3, 4], optional: [4, 4, 3, ["Military01", 3], 2, 2, 1, 1, 1] },
	cobramkiv: { maker: "Faulcon DeLacy", pad: "small", seats: 2, hardpoints: [2, 2, 1, 1, 1], utility: 2, core: [4, 4, 4, 3, 3, 3, 4], optional: [4, 4, 4, 4, 3, 3, 2, 2, 1, 1] },
	independant_trader: { maker: "Lakon Spaceways", pad: "medium", seats: 2, hardpoints: [2, 2, 1, 1], utility: 3, core: [4, 4, 4, 1, 3, 2, 4], optional: [5, 5, ["Slot03_Size3", 4], 3, 2, 2, 1] },
	asp_scout: { maker: "Lakon Spaceways", pad: "medium", seats: 2, hardpoints: [2, 2, 1, 1], utility: 3, core: [4, 4, 4, 3, 4, 4, 4], optional: [["Slot01_Size4", 5], 4, 3, 3, 2, 2, 1] },
	type9_military: { maker: "Lakon Spaceways", pad: "large", seats: 4, hardpoints: [3, 3, 3, 3, 2, 2, 2, 1, 1], utility: 8, core: [8, 7, 7, 5, 7, 4, 6], optional: [8, 7, 6, 5, 4, 4, 3, 3, ["Slot11_Size2", 2], ["Military01", 5], ["Military02", 5], 1] },
	krait_mkii: { maker: "Faulcon DeLacy", pad: "medium", seats: 3, hardpoints: [3, 3, 3, 2, 2], utility: 4, core: [7, 6, 5, 4, 7, 6, 5], optional: [6, 6, 5, 5, 4, 3, 3, 2, 1] },
	typex: { maker: "Lakon Spaceways", pad: "medium", seats: 2, hardpoints: [3, 3, 2, 1, 1, 1], utility: 4, core: [6, 6, 5, 5, 6, 4, 4], optional: [6, 5, 4, 2, 2, ["Military01", 4], ["Military02", 4], ["Military03", 4], 1] },
	typex_2: { maker: "Lakon Spaceways", pad: "medium", seats: 4, hardpoints: [3, 2, 2, 1, 1, 1], utility: 4, core: [6, 6, 5, 5, 6, 4, 4], optional: [6, 5, 3, 3, 2, 2, ["Military01", 4], ["Military02", 4], ["Military03", 4], 1] },
	typex_3: { maker: "Lakon Spaceways", pad: "medium", seats: 2, hardpoints: [3, 2, 2, 2, 1, 1, 1], utility: 4, core: [6, 6, 5, 5, 6, 4, 4], optional: [6, 6, 3, 3, 2, 2, ["Military01", 4], ["Military02", 4], ["Military03", 4], 1] },
	krait_light: { maker: "Faulcon DeLacy", pad: "medium", seats: 2, hardpoints: [3, 3, 2, 2], utility: 4, core: [7, 6, 5, 4, 7, 6, 5], optional: [6, 5, 5, 5, 3, 3, 3, 2, 1] },
	mamba: { maker: "Zorgon Peterson", pad: "medium", seats: 2, hardpoints: [4, 3, 3, 1, 1], utility: 6, core: [6, 5, 4, 4, 6, 4, 3], optional: [5, 4, 3, 2, 2, 1] },
	python_nx: { maker: "Faulcon DeLacy", pad: "medium", seats: 2, hardpoints: [3, 3, 3, 3, 2, 2], utility: 6, core: [6, 6, 5, 4, 6, 5, 4], optional: [6, 4, 3, 2, 1, 1] },
	type8: { maker: "Lakon Spaceways", pad: "medium", seats: 1, hardpoints: [2, 1, 1, ["SmallHardpoint4", 1], 1, 1], utility: 4, core: [5, 5, 5, 3, 4, 3, 5], optional: [7, 6, 6, 6, 5, 5, 4, 2, 1] },
	mandalay: { maker: "Zorgon Peterson", pad: "medium", seats: 2, hardpoints: [2, 2, 2, 2, 1, 1], utility: 4, core: [5, 5, 5, 4, 5, 5, 5], optional: [6, 5, 4, 4, 3, 3, 2, 1, 1, 1] },
	cobramkv: { maker: "Faulcon DeLacy", pad: "small", seats: 3, hardpoints: [2, 2, 2, 1, 1], utility: 4, core: [4, 4, 4, 3, 4, 3, 4], optional: [5, 4, 4, 4, 3, 3, 3, 2, 1] },
	corsair: { maker: "Gutamaya", pad: "medium", seats: 2, hardpoints: [3, 3, 3, 2, 2, 2], utility: 4, core: [7, 7, 5, 4, 7, 6, 5], optional: [6, 6, 6, 5, 5, 5, 4, 3, 2, 1] },
	panthermkii: { maker: "Zorgon Peterson", pad: "large", seats: 4, hardpoints: [3, 3, 2, 2, 2, 2, 1, 1, 1, 1], utility: 6, core: [8, 8, 7, 5, 7, 5, 7], optional: [["Cargo01", 8], 8, ["Cargo02", 7], 7, 6, 6, 6, 5, 5, 4, 2, 1] },
	lakonminer: { maker: "Lakon Spaceways", pad: "medium", seats: 3, hardpoints: [["LargeMiningHardpoint1", 3], ["MediumMiningHardpoint1", 2], ["MediumMiningHardpoint2", 2], 2, ["SmallMiningHardpoint1", 1], 1, 1, 1], utility: 4, core: [6, 5, 5, 3, 7, 3, 5], optional: [6, 6, 6, 5, 5, ["LimpetController01", 5], ["FighterBay01", 5], 4, 3, 2, 1, 1] },
	explorer_nx: { maker: "Zorgon Peterson", pad: "large", seats: 4, hardpoints: [3, ["MediumHardpoint6", 2], ["MediumHardpoint5", 2], ["MediumHardpoint1", 2], 2, 2, 2], utility: 6, core: [8, 7, 8, 5, 7, 8, 7], optional: [7, 6, 6, 5, 5, 5, 5, 4, 4, 3, 2, 1, 1, 1] },
	smallcombat01_nx: { maker: "Core Dynamics", pad: "small", seats: 1, hardpoints: [3, 3, 3, 1, 1], utility: 4, core: [5, 5, 4, 1, 5, 2, 4], optional: [5, 4, ["Military01", 4], 3, 2, 2, 2, 1] },
	mediumtransport01: { maker: "Zorgon Peterson", pad: "medium", seats: 2, hardpoints: [3, 2, 2, 2, 2], utility: 4, core: [5, 6, 5, 6, 5, 3, 5], optional: [6, ["Passenger01", 6], ["Passenger02", 6], ["Passenger03", 5], 5, 4, 4, 3, 2, 1] },
	anacondamkii: { maker: "Faulcon DeLacy", pad: "large", seats: 4, hardpoints: [4, 3, 3, 3, 3, 1, 1], utility: 8, core: [8, 7, 8, 5, 8, 8, 6], optional: [8, 7, 7, ["Cargo01", 6], 5, 5, 5, ["Military01", 5], ["Military02", 5], 4, 4, 3, 2, 1] },
	mediumsmuggler01: { maker: "Faulcon DeLacy", pad: "medium", seats: 3, hardpoints: [3, 3, 2, 2, 2, 2], utility: 4, core: [6, 6, 5, 4, 7, 6, 5], optional: [6, 6, 5, 5, 5, 5, 4, 4, 2, 1] },
};
