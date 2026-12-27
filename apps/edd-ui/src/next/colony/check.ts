/** Why something can't be built at a place, or not yet, in sentences for the player. */
import type { Ground } from "./bodies";
import { canBeFirst, fulfills, needs, type Building } from "./buildings";
import { pointsText, type Entry } from "./points";

export interface Obstacle {
	/** "never" is a place where the game doesn't allow it. "later" needs something first. "note" is only good to know. */
	kind: "never" | "later" | "note";
	text: string;
}
interface Neighbor { building: Building; body: number | null }
/** Something that takes up a site of a body. */
export interface Tenant { building: Pick<Building, "place">; body: number | null }

/**
 * What speaks against a building at a body. `before` are the steps before it, and `others` is all
 * else in the system, because it takes up sites whenever it is built.
 */
export function obstacles(building: Building, ground: Ground | undefined, before: readonly Neighbor[], others: readonly Tenant[], entry?: Partial<Pick<Entry, "missing" | "claimed">>): Obstacle[] {
	const found: Obstacle[] = [];
	const add = (kind: Obstacle["kind"], text: string) => { found.push({ kind, text }); };
	const { place } = building;
	if (ground) {
		if (place === "surface" && ground.landable === false) add("never", `It stands on the ground, and ships can't land on ${ground.name}.`);
		if (place === "surface" && ground.landable === null) add("note", `Nobody reported whether ships can land on ${ground.name}. Look at it in the game first.`);
		if (building.id === "asteroid_base" && ground.rings === false) add("never", `It is built into a rock, and ${ground.name} has no rings or belt.`);
		if (building.id === "asteroid_base" && ground.rings === null) add("note", `It needs a ring or belt. Nobody reported whether ${ground.name} has one.`);
		const sites = ground.sites[place], taken = others.filter(other => other.body === ground.id && other.building.place === place).length;
		if (sites !== null && taken >= sites) add("never", sites === 0 ? `You noted that ${ground.name} has no sites ${place === "orbit" ? "in orbit" : "on the ground"}.` : `${sites === 1 ? "The only site" : `All ${sites} sites`} ${place === "orbit" ? "in orbit of" : "on"} ${ground.name} ${sites === 1 ? "is" : "are"} taken.`);
	}
	if (!entry?.claimed && !before.some(({ building }) => canBeFirst(building)) && !canBeFirst(building)) add("later", "The first building in a system has to be a port in orbit.");
	if (building.needs && !before.some(({ building: { id } }) => fulfills(building.needs!, id))) add("later", `It needs ${needs[building.needs].name} in the system first.`);
	const missing = entry?.missing && pointsText(entry.missing);
	if (missing) add("later", `You lack ${missing} at this step.`);
	if (building.id === "dodec") add("note", "You have to buy the right to build one before you can place it.");
	return found;
}
