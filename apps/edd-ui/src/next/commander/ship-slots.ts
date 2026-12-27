/** Puts the modules of a `Loadout`, which has no empty slots, into the slots that the ship has. */
import type { FittedModule } from "../commander-api";
import { plainSymbol } from "../names/readable";
import { shipLayouts, type Mount, type ShipLayout } from "./ship-layouts";

export type SlotGroup = "core" | "optional" | "hardpoint" | "utility";
export interface ShipSlot {
	name: string;
	/** Null if unknown, and for the armor, which has none. */
	size: number | null;
	/** What alone fits, as "cargo". Null if everything does. */
	only: string | null;
	/** Null if the slot is empty. */
	fitted: FittedModule | null;
}
export interface Slots {
	slots: ShipSlot[];
	/** All slots of the group are here. Otherwise only those that the journal names. */
	complete: boolean;
}

const suite = "PlanetaryApproachSuite";
const core = ["PowerPlant", "MainEngines", "FrameShiftDrive", "LifeSupport", "PowerDistributor", "Radar", "FuelTank"];
const mountWords = ["", "Small", "Medium", "Large", "Huge"];
/** What alone fits in the slot that every ship has for its approach suite. */
export const approach = "planetary approach suite";
/** What alone fits in a slot, by a part of its name. */
const restrictions: readonly (readonly [part: string, only: string])[] = [
	["Military", "military"], ["Cargo", "cargo"], ["Passenger", "passenger cabins"], ["LimpetController", "limpet controllers"],
	["FighterBay", "hangars"], ["MiningHardpoint", "mining tools"], [suite, approach],
];

export const layoutOf = (type: string): ShipLayout | undefined => Object.hasOwn(shipLayouts, plainSymbol(type)) ? shipLayouts[plainSymbol(type)] : undefined;

/** The names that the journal gives to the slots of a ship, with their sizes. */
export function namedSlots({ hardpoints, utility, core: sizes, optional }: ShipLayout): Record<SlotGroup, [name: string, size: number | null][]> {
	const named = (mounts: readonly Mount[], series: (size: number) => number, name: (size: number, number: number) => string) => {
		// Numbers go up by one, also after a slot whose name is given.
		const last: number[] = [];
		return mounts.map((mount): [string, number] => {
			const [given, size] = typeof mount === "number" ? [null, mount] : mount, key = series(size), next = (last[key] ?? 0) + 1;
			const own = given?.match(/^Slot(\d+)|Hardpoint(\d+)$/);
			if (given === null) last[key] = next;
			else if (own) last[key] = Number(own[1] ?? own[2]);
			return [given ?? name(size, next), size];
		});
	};
	return {
		core: [["Armour", null], ...core.map((name, index): [string, number] => [name, sizes[index]!])],
		optional: [...named(optional, () => 0, (size, number) => `Slot${String(number).padStart(2, "0")}_Size${size}`), [suite, 1]],
		hardpoint: named(hardpoints, size => size, (size, number) => `${mountWords[size]}Hardpoint${number}`),
		utility: Array.from({ length: utility }, (_, index) => [`TinyHardpoint${index + 1}`, 0]),
	};
}

const groupOf = ({ slot, slot_kind }: FittedModule): SlotGroup | null => slot_kind === "military" || slot === suite ? "optional" : slot_kind === "other" ? null : slot_kind;

/** The larger slots come first, as in the game. */
const order = (a: FittedModule, b: FittedModule) => core.indexOf(a.slot) - core.indexOf(b.slot) || Number(b.slot_size ?? 0) - Number(a.slot_size ?? 0) || a.slot.localeCompare(b.slot, "en", { numeric: true });

/**
 * The slots of a ship, with what is in them. The journal is right where it disagrees with the layout: a group
 * with a slot that the layout lacks, or with a module too large for its slot, has only what the journal lists.
 */
export function shipSlots(layout: ShipLayout | undefined, modules: readonly FittedModule[]): Record<SlotGroup, Slots> {
	const known = layout && namedSlots(layout);
	const bySlot = new Map(modules.map(row => [row.slot, row]));
	const slot = (name: string, size: number | null, fitted: FittedModule | null): ShipSlot => ({ name, size, only: restrictions.find(([part]) => name.includes(part))?.[1] ?? null, fitted });
	const group = (id: SlotGroup): Slots => {
		const listed = modules.filter(row => groupOf(row) === id), names = new Set(known?.[id].map(([name]) => name));
		const complete = known !== undefined && listed.every(row => names.has(row.slot))
			&& known[id].every(([name, size]) => !size || Number(bySlot.get(name)?.module?.class ?? 0) <= size);
		return { complete, slots: complete ? known[id].map(([name, size]) => slot(name, size, bySlot.get(name) ?? null)) : listed.sort(order).map(row => slot(row.slot, row.slot_size === null ? null : Number(row.slot_size), row)) };
	};
	return { core: group("core"), optional: group("optional"), hardpoint: group("hardpoint"), utility: group("utility") };
}

/** How many slots have something in them. The approach suite doesn't count, because nothing else fits there. */
export function slotsUsed({ slots }: Slots) {
	const counted = slots.filter(({ name }) => name !== suite);
	return [counted.filter(({ fitted }) => fitted).length, counted.length] as const;
}
