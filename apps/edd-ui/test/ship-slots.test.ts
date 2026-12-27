import { expect, test } from "bun:test";
import type { FittedModule } from "../src/next/commander-api";
import { shipLayouts } from "../src/next/commander/ship-layouts";
import { layoutOf, namedSlots, shipSlots, slotsUsed, type SlotGroup } from "../src/next/commander/ship-slots";
import { shipSymbols } from "../src/next/names/ships";
import { drawnShips } from "../src/next/ui/ship-art";

/** Ships that the dashboard knows, but whose slots nobody could confirm. */
const withoutLayout: string[] = [];

const groups: readonly SlotGroup[] = ["core", "optional", "hardpoint", "utility"];
const names = (type: string, group: SlotGroup) => namedSlots(layoutOf(type)!)[group].map(([name]) => name);
const kind = (slot: string): FittedModule["slot_kind"] => slot.startsWith("Tiny") ? "utility" : slot.includes("Hardpoint") ? "hardpoint" : slot.startsWith("Military") ? "military" : /^(?:Slot|Cargo|Passenger|Limpet|FighterBay)/.test(slot) ? "optional" : slot === "PlanetaryApproachSuite" || slot === "PaintJob" ? "other" : "core";
const fitted = (slot: string, size: number | null = null): FittedModule => ({
	slot, slot_kind: kind(slot), slot_size: null, item: "synthetic", module: size === null ? null : { name: "Synthetic", category: null, class: size, rating: "A", mount: null },
	on: true, priority: 1, health: 1, ammo_in_clip: null, ammo_in_hopper: null, value: null, engineering: null,
});
const everything = (type: string) => groups.flatMap(group => names(type, group)).map(name => fitted(name));

test("every ship that the dashboard knows has a layout or is listed as unknown", () => {
	expect(Object.keys(shipLayouts).toSorted()).toEqual(shipSymbols.filter(symbol => !withoutLayout.includes(symbol)).toSorted());
	expect(drawnShips.filter(symbol => !layoutOf(symbol) && !withoutLayout.includes(symbol))).toEqual([]);
	expect(layoutOf("Krait_MkII")).toBe(shipLayouts.krait_mkii);
	expect(layoutOf("constructor")).toBeUndefined();
});

test.each(Object.entries(shipLayouts))("the layout of %s is well-formed", (_, layout) => {
	const slots = namedSlots(layout), all = groups.flatMap(group => slots[group]);
	expect(new Set(all.map(([name]) => name)).size).toBe(all.length);
	expect(slots.core).toHaveLength(8);
	for (const [name, size] of [...slots.core.slice(1), ...slots.optional]) expect([name, Number.isInteger(size) && size! >= 1 && size! <= 8]).toEqual([name, true]);
	for (const [name, size] of slots.optional) expect(name).toMatch(/^(?:Slot\d\d_Size[1-8]|(?:Military|Cargo|Passenger|LimpetController|FighterBay)0[1-9]|PlanetaryApproachSuite)$/);
	for (const [name, size] of slots.hardpoint) expect(name).toMatch(new RegExp(`^${["", "Small", "Medium", "Large", "Huge"][size!]}(?:Mining)?Hardpoint[1-9]$`));
	const sizes = slots.hardpoint.map(([, size]) => size!);
	expect(sizes).toEqual(sizes.toSorted((a, b) => b - a));
	expect(layout.utility).toBeWithin(1, 9);
	expect(layout.seats).toBeWithin(1, 5);
	expect(layout.maker).toBeOneOf(["Core Dynamics", "Faulcon DeLacy", "Gutamaya", "Lakon Spaceways", "Saud Kruger", "Zorgon Peterson"]);
});

test("slots have the names that the journal gives them", () => {
	expect(names("sidewinder", "optional")).toEqual(["Slot01_Size2", "Slot02_Size2", "Slot03_Size1", "Slot04_Size1", "Slot05_Size1", "Slot06_Size1", "PlanetaryApproachSuite"]);
	expect(names("anaconda", "optional").slice(6)).toEqual(["Slot07_Size5", "Military01", "Slot08_Size4", "Slot09_Size4", "Slot10_Size4", "Slot13_Size2", "Slot14_Size1", "PlanetaryApproachSuite"]);
	expect(names("type7", "optional").slice(0, 6)).toEqual(["Slot00_Size7", "Slot00_Size6", "Slot01_Size6", "Slot02_Size6", "Slot03_Size5", "Slot04_Size5"]);
	expect(names("type8", "hardpoint")).toEqual(["MediumHardpoint1", "SmallHardpoint1", "SmallHardpoint2", "SmallHardpoint4", "SmallHardpoint5", "SmallHardpoint6"]);
	expect(names("lakonminer", "hardpoint")).toEqual(["LargeMiningHardpoint1", "MediumMiningHardpoint1", "MediumMiningHardpoint2", "MediumHardpoint3", "SmallMiningHardpoint1", "SmallHardpoint2", "SmallHardpoint3", "SmallHardpoint4"]);
	expect(names("explorer_nx", "hardpoint")).toEqual(["LargeHardpoint1", "MediumHardpoint6", "MediumHardpoint5", "MediumHardpoint1", "MediumHardpoint2", "MediumHardpoint3", "MediumHardpoint4"]);
});

test.each(Object.keys(shipLayouts))("a full %s has no empty slot", type => {
	const slots = shipSlots(layoutOf(type), [...everything(type), fitted("PaintJob")]);
	for (const group of groups) {
		const [used, all] = slotsUsed(slots[group]);
		expect([slots[group].complete, used]).toEqual([true, all]);
	}
});

test("what the journal does not list is empty, with the size of the slot and what fits", () => {
	const slots = shipSlots(layoutOf("panthermkii"), [fitted("Slot05_Size6", 5), fitted("LargeHardpoint2", 1), fitted("TinyHardpoint1", 0), fitted("PowerPlant", 7)]);
	expect(slots.optional.slots.slice(0, 4).map(({ name, size, only, fitted }) => [name, size, only, fitted])).toEqual([["Cargo01", 8, "cargo", null], ["Slot01_Size8", 8, null, null], ["Cargo02", 7, "cargo", null], ["Slot02_Size7", 7, null, null]]);
	const rack = slots.optional.slots.find(({ fitted }) => fitted)!;
	expect([rack.size, rack.fitted!.module!.class]).toEqual([6, 5]);
	expect([slotsUsed(slots.optional), slotsUsed(slots.hardpoint), slotsUsed(slots.utility)]).toEqual([[1, 12], [1, 10], [1, 6]]);
	expect(slots.hardpoint.slots.findIndex(({ fitted }) => fitted)).toBe(1);
	expect(slots.core.slots.find(({ name }) => name === "PowerPlant")).toMatchObject({ size: 8, fitted: { module: { class: 7 } } });
});

test("slots for some modules alone say which", () => {
	const only = (type: string) => { const { optional, hardpoint } = shipSlots(layoutOf(type), []); return [...hardpoint.slots, ...optional.slots].flatMap(({ only, size }) => only && size ? [`${size} ${only}`] : []); };
	expect(only("lakonminer")).toEqual(["3 mining tools", "2 mining tools", "2 mining tools", "1 mining tools", "5 limpet controllers", "5 hangars", "1 planetary approach suite"]);
	expect(only("mediumtransport01")).toEqual(["6 passenger cabins", "6 passenger cabins", "5 passenger cabins", "1 planetary approach suite"]);
	expect(only("anacondamkii")).toEqual(["6 cargo", "5 military", "5 military", "1 planetary approach suite"]);
});

test("the journal is right where it disagrees, and only that group loses its empty slots", () => {
	const python = layoutOf("python");
	const more = shipSlots(python, [fitted("LargeHardpoint4", 3), fitted("LargeHardpoint1", 3), fitted("TinyHardpoint1", 0)]);
	expect(more.hardpoint).toMatchObject({ complete: false, slots: [{ name: "LargeHardpoint1" }, { name: "LargeHardpoint4" }] });
	expect([more.utility.complete, more.utility.slots.length, more.optional.complete]).toEqual([true, 4, true]);
	// The same number with another size is another slot.
	expect(shipSlots(python, [fitted("Slot05_Size6", 6)]).optional).toMatchObject({ complete: false, slots: [{ name: "Slot05_Size6" }] });
	// A module can't be larger than its slot.
	expect(shipSlots(python, [fitted("Radar", 7)]).core).toMatchObject({ complete: false, slots: [{ name: "Radar", size: null }] });
	// The game's own name says 5 for this slot of size 6.
	expect(shipSlots(layoutOf("type7"), [fitted("Slot03_Size5", 6)]).optional.complete).toBe(true);
});

test("an unknown ship has only what is fitted", () => {
	const slots = shipSlots(layoutOf("a_ship_of_tomorrow"), [fitted("PowerPlant", 4), fitted("Armour"), fitted("Military01", 3), fitted("PlanetaryApproachSuite", 1), fitted("PaintJob")]);
	expect(groups.map(group => [slots[group].complete, ...slots[group].slots.map(({ name }) => name)])).toEqual([[false, "Armour", "PowerPlant"], [false, "Military01", "PlanetaryApproachSuite"], [false], [false]]);
});
